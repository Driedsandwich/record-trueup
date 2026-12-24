// Record lists: who held how many shares on the record date, as a CSV file and as a Merkle tree.
// The tree format is specified in docs/SPEC.md, "Record list".
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { Address, MuxedAccount, StrKey } from '@stellar/stellar-sdk';
import { parseAmount } from './money.mjs';

const LEAF = Buffer.from([0]);
const NODE = Buffer.from([1]);
const sha256 = (...parts) => createHash('sha256').update(Buffer.concat(parts)).digest();

/** Reads `holder,shares` lines; a header line, blank lines and # comments are allowed. */
export async function readRecordList(path) {
  const rows = [];
  for (const [i, line] of (await readFile(path, 'utf8')).split(/\r?\n/).entries()) {
    if (!line.trim() || line.startsWith('#') || (rows.length === 0 && line.startsWith('holder,'))) continue;
    const [holder, amount, ...rest] = line.split(',').map((cell) => cell.trim());
    if (rest.length || !isHolder(holder) || !/^\d+(\.\d{1,7})?$/.test(amount ?? '')) {
      throw new Error(`${path}, line ${i + 1}: expected "holder address,shares"`);
    }
    rows.push({ holder, shares: parseAmount(amount) });
  }
  return recordList(rows);
}

/** Checks the rows and builds the tree. */
export function recordList(rows) {
  if (rows.length === 0) throw new Error('the record list is empty');
  if (new Set(rows.map((row) => row.holder)).size !== rows.length) throw new Error('a holder is listed twice');
  if (rows.some((row) => row.shares <= 0n)) throw new Error('every holder needs more than zero shares');
  const levels = [rows.map((row) => leaf(row.holder, row.shares))];
  while (levels.at(-1).length > 1) levels.push(parents(levels.at(-1)));
  return {
    rows,
    root: levels.at(-1)[0],
    totalShares: rows.reduce((sum, row) => sum + row.shares, 0n),
    /** The holder's shares and the hashes that prove them. */
    entry(holder) {
      const index = rows.findIndex((row) => row.holder === holder);
      if (index < 0) throw new Error(`${holder} is not on this record list`);
      return { shares: rows[index].shares, proof: proofFor(levels, index) };
    },
  };
}

export const isHolder = (text) => StrKey.isValidEd25519PublicKey(text) || StrKey.isValidMed25519PublicKey(text);

export function leaf(holder, shares) {
  const muxed = StrKey.isValidMed25519PublicKey(holder) ? MuxedAccount.fromAddress(holder, '0') : null;
  const address = muxed ? muxed.baseAccount().accountId() : holder;
  const id = Buffer.alloc(9);
  if (muxed) {
    id[0] = 1;
    id.writeBigUInt64BE(BigInt(muxed.id()), 1);
  }
  const amount = Buffer.alloc(16);
  amount.writeBigUInt64BE(shares >> 64n, 0);
  amount.writeBigUInt64BE(shares & 0xffffffffffffffffn, 8);
  return sha256(LEAF, Address.fromString(address).toScVal().toXDR(), id, amount);
}

function parents(level) {
  const next = [];
  for (let i = 0; i < level.length; i += 2) next.push(i + 1 < level.length ? node(level[i], level[i + 1]) : level[i]);
  return next;
}

function node(a, b) {
  return Buffer.compare(a, b) < 0 ? sha256(NODE, a, b) : sha256(NODE, b, a);
}

function proofFor(levels, index) {
  const proof = [];
  for (const level of levels.slice(0, -1)) {
    const sibling = level[index ^ 1];
    if (sibling) proof.push(sibling);
    index >>= 1;
  }
  return proof;
}
