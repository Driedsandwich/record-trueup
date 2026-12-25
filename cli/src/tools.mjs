// One table of tools, served both as CLI commands and as MCP tools.
// Nothing here signs: `prepare_*` returns an unsigned transaction to review and sign elsewhere.
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { StrKey } from '@stellar/stellar-sdk';
import { z } from 'zod';
import { openBook } from './book.mjs';
import { baseAddress } from './chain.mjs';
import { cost, difference, formatAmount, parseAmount } from './money.mjs';
import { isHolder, readRecordList } from './records.mjs';

const contract = z.string().refine(StrKey.isValidContract, 'a contract id starting with C')
  .describe('Contract id (C…) of the distributions');
const holder = z.string().refine(isHolder, 'a G… or M… address')
  .describe('Holder of record: a G… address, or M… for one client of a shared account');
const record = z.coerce.number().int().min(0).describe('Distribution number, from 0');
const list = z.string().describe('CSV file with the record list: holder,shares');
const rate = z.string().regex(/^\d+(\.\d{1,7})?$/, 'a decimal number with up to 7 places')
  .describe('Cash per share, e.g. "0.12"');

export const tools = {
  record_list: {
    description: 'Check a record list file and compute what declare needs: its Merkle root and total shares.',
    input: { list },
    run: async ({ list: file }) => {
      const { root, totalShares, rows } = await readRecordList(file);
      return { root: root.toString('hex'), total_shares: formatAmount(totalShares), holders: rows.length };
    },
  },
  history: {
    description: 'Every distribution with its current rate, and every correction with the hash of its notice.',
    input: { contract },
    run: async ({ contract: id }) => {
      const book = await openBook(id);
      const { records, entries } = await book.counts();
      return {
        distributions: await each(records, async (i) => {
          const { rate: now, total_shares: total, claimed_shares: claimed, root } = await book.record(i);
          return { record: i, rate_now: formatAmount(now), total_shares: formatAmount(total), claimed_shares: formatAmount(claimed), root: hex(root) };
        }),
        corrections: (await each(entries, (i) => book.entry(i))).map(correction),
      };
    },
  },
  statement: {
    description: 'One holder: the shares they have claimed for each distribution, the corrections to those distributions, cash waiting, and any overpayment still to be recovered.',
    input: { contract, holder },
    run: async ({ contract: id, holder: who }) => {
      const book = await openBook(id);
      const { records, entries } = await book.counts();
      const [account, holdings, log] = [
        await book.account(who),
        await each(records, (i) => book.holding(who, i)),
        await each(entries, (i) => book.entry(i)),
      ];
      return {
        cash_waiting: formatAmount(account.accrued),
        still_owed_from_overpayment: formatAmount(account.owed),
        distributions: holdings.flatMap((shares, i) => (shares === 0n ? [] : [{
          record: i,
          shares: formatAmount(shares),
          corrections: log.filter((entry) => entry.record === i).map((entry) => ({
            ...correction(entry),
            difference_if_claimed_before: formatAmount(difference(shares, entry.old_rate, entry.new_rate)),
          })),
        }])),
      };
    },
  },
  impact: {
    description: 'Before correcting a rate: the cash the manager must bring, and what changes for each holder of record.',
    input: { contract, record, list, new_rate: rate },
    run: async ({ contract: id, record: index, list: file, new_rate: text }) => {
      const book = await openBook(id);
      const [now, { recoup_bps: bps }, holders] = [await book.record(index), await book.config(), await matchingList(book, index, file)];
      const next = parseAmount(text);
      return {
        rate_now: formatAmount(now.rate),
        rate_after: formatAmount(next),
        cash_to_bring: formatAmount(next > now.rate ? cost(now.total_shares, next - now.rate) : 0n),
        ...(next < now.rate && { recovery: `only from cash not paid out yet: uncollected corrections, then at most ${bps / 100}% of each later payment` }),
        holders: holders.rows.map((row) => ({
          holder: row.holder,
          shares: formatAmount(row.shares),
          difference: formatAmount(difference(row.shares, now.rate, next)),
        })),
      };
    },
  },
  prepare_restate: {
    description: 'For the manager: unsigned transaction that corrects the rate of a past distribution. Records the SHA-256 of the notice file.',
    input: { contract, record, new_rate: rate, notice: z.string().describe('File with the published explanation') },
    run: async ({ contract: id, record: index, new_rate: text, notice }) => {
      const { manager } = await (await openBook(id)).config();
      const args = { record: index, new_rate: parseAmount(text), notice: await noticeHash(notice) };
      return prepare(id, manager, 'restate', args, `Correct distribution ${index} to ${text} per share`);
    },
  },
  prepare_claim: {
    description: 'Unsigned transaction that proves a holding on the record date and pays it at the current rate. Anyone may send it; the money only goes to the holder.',
    input: { contract, record, list, holder, payer: payer() },
    run: async ({ contract: id, record: index, list: file, holder: who, payer: from }) => {
      const { shares, proof } = (await matchingList(await openBook(id), index, file)).entry(who);
      return prepare(id, baseAddress(from ?? who), 'claim', { holder: who, record: index, shares, proof },
        `Pay ${who} for ${formatAmount(shares)} shares held on record date ${index}`);
    },
  },
  prepare_collect: {
    description: 'Unsigned transaction that applies corrections to a holder who already claimed and pays the difference. No proof needed.',
    input: { contract, holder, payer: payer() },
    run: ({ contract: id, holder: who, payer: from }) =>
      prepare(id, baseAddress(from ?? who), 'collect', { holder: who }, `Pay ${who} what corrections left them due`),
  },
};

function payer() {
  return holder.optional().describe('Who pays the network fee (default: the holder)');
}

export async function noticeHash(path) {
  return createHash('sha256').update(await readFile(path)).digest();
}

/** The list from `file`, after checking that it is the one the contract knows. */
async function matchingList(book, index, file) {
  const [{ root }, holders] = [await book.record(index), await readRecordList(file)];
  if (!holders.root.equals(Buffer.from(root))) throw new Error(`${file} is not the record list of distribution ${index}`);
  return holders;
}

async function prepare(id, source, method, args, summary) {
  const book = await openBook(id, { publicKey: source });
  return { summary, sign_with: source, network: 'testnet', transaction_xdr: await book.prepare(method, args) };
}

const correction = (entry) => ({
  record: entry.record, from: formatAmount(entry.old_rate), to: formatAmount(entry.new_rate), notice_sha256: hex(entry.notice),
});
const each = (count, read) => Promise.all(Array.from({ length: count }, (_, i) => read(i)));
const hex = (bytes) => Buffer.from(bytes).toString('hex');
