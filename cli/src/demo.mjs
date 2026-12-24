// A full story on testnet with throwaway accounts: one distribution paid too little, one paid too much.
import { mkdir, writeFile } from 'node:fs/promises';
import { Asset } from '@stellar/stellar-sdk';
import { TESTNET, deploy, newFundedAccount, signAndSend, subAccount } from './chain.mjs';
import { openBook } from './book.mjs';
import { UNIT, contractError, earned, formatAmount, parseAmount } from './money.mjs';
import { readRecordList } from './records.mjs';
import { noticeHash, tools } from './tools.mjs';

const RECOUP_BPS = 2500; // at most a quarter of a later payment goes towards an overpayment
const file = (name) => new URL(`../../example/${name}`, import.meta.url);
const total = (amounts) => amounts.reduce((sum, amount) => sum + amount, 0n);

/** Throwaway accounts, the contract, and the record lists of three dates. Dana sells to Evan after the first. */
export async function openStory({ log, note, listDirectory }) {
  log('1. Accounts: a fund manager, a broker with two clients, Dana, and Evan');
  const [manager, broker, dana, evan] = await Promise.all([1, 2, 3, 4].map(newFundedAccount));
  const people = {
    'Client 1001': { key: broker, holder: subAccount(broker.publicKey(), 1001), shares: 600n * UNIT },
    'Client 1002': { key: broker, holder: subAccount(broker.publicKey(), 1002), shares: 400n * UNIT },
    Dana: { key: dana, holder: dana.publicKey(), shares: 500n * UNIT },
    Evan: { key: evan, holder: evan.publicKey(), shares: 500n * UNIT },
  };
  const dates = [['Client 1001', 'Client 1002', 'Dana'], ['Client 1001', 'Client 1002', 'Evan'], ['Client 1001', 'Client 1002', 'Evan']];
  await mkdir(listDirectory, { recursive: true });
  const lists = [];
  for (const [i, names] of dates.entries()) {
    const path = `${listDirectory}/record-${i}.csv`;
    const lines = names.map((name) => `${people[name].holder},${formatAmount(people[name].shares)}`);
    await writeFile(path, `holder,shares\n${lines.join('\n')}\n`);
    lists.push({ path, names, ...(await readRecordList(path)) });
  }

  log('2. Contract: distributions are paid in testnet XLM');
  const cash = Asset.native().contractId(TESTNET.networkPassphrase);
  const deployed = await deploy(manager, 'trueup', { manager: manager.publicKey(), cash, recoup_bps: RECOUP_BPS });
  note('deploy', deployed.hash);
  const book = await openBook(deployed.id, manager);
  return { manager, people, lists, book, contracts: { trueup: deployed.id, cash, wasm: deployed.wasmHash } };
}

export async function runDemo({ log = console.log, evidencePath = '.trueup/evidence.json' } = {}) {
  const evidence = { network: 'testnet', contracts: {}, transactions: {}, refusals: {}, checks: {} };
  const note = (label, hash) => {
    evidence.transactions[label] = hash;
    log(`  ${label.padEnd(40)} ${TESTNET.explorer}/tx/${hash}`);
  };
  const { manager, people, lists, book, contracts } = await openStory({ log, note, listDirectory: '.trueup' });
  evidence.contracts = contracts;

  const claimAll = async (index) => {
    const paid = {};
    for (const name of lists[index].names) {
      const { holder } = people[name];
      const sent = await book.claim(holder, index, lists[index].entry(holder));
      note(`claim ${index} by ${name}`, sent.hash);
      paid[name] = sent.result;
    }
    return paid;
  };

  log('3. Distribution 0 goes out at 0.10 per share, and everyone on the record list claims');
  note('declare 0 at 0.10', (await book.declare(lists[0], parseAmount('0.10'))).hash);
  const first = await claimAll(0);

  log('4. Dana sells everything to Evan. Then an error is found: the rate should have been 0.12');
  const preview = await tools.impact.run({ contract: book.id, record: 0, list: lists[0].path, new_rate: '0.12' });
  log(`  impact, before anything is sent: bring ${preview.cash_to_bring}, ${preview.holders.length} holders of record are due more`);
  const prepared = await tools.prepare_restate.run({ contract: book.id, record: 0, new_rate: '0.12', notice: file('notice-0.md') });
  note('an agent prepares, the manager signs', await signAndSend(prepared.transaction_xdr, manager));
  evidence.refusals['Evan claims the date he did not hold'] = await refusal(
    () => book.claim(people.Evan.holder, 0, lists[0].entry(people.Dana.holder)),
  );
  const corrected = {};
  for (const name of lists[0].names) {
    const sent = await book.collect(people[name].holder);
    note(`collect by ${name}`, sent.hash);
    corrected[name] = sent.result;
  }
  const again = (await book.collect(people.Dana.holder)).result;
  table(log, ['holder', 'paid first', 'if paid to holders today', 'Record Trueup'], [...lists[0].names, 'Evan'].map((name) => {
    const extra = lists[1].names.includes(name) ? earned(people[name].shares, parseAmount('0.02')) : 0n;
    return [name, first[name] ?? 0n, extra, corrected[name] ?? 0n];
  }));

  log('5. Distribution 1 goes out at 0.15, which is too much: it is corrected to 0.12');
  note('declare 1 at 0.15', (await book.declare(lists[1], parseAmount('0.15'))).hash);
  const second = await claimAll(1);
  note('restate 1 to 0.12', (await book.restate(1, parseAmount('0.12'), await noticeHash(file('notice-1.md')))).hash);
  const owed = {};
  for (const name of lists[1].names) owed[name] = (await book.account(people[name].holder)).owed;
  log('  nobody is asked to send money back');

  log('6. Distribution 2 at 0.10 pays at least three quarters; the rest recovers the overpayment');
  note('declare 2 at 0.10', (await book.declare(lists[2], parseAmount('0.10'))).hash);
  const third = await claimAll(2);
  const left = {};
  for (const name of lists[2].names) left[name] = (await book.account(people[name].holder)).owed;
  table(log, ['holder', 'overpaid', 'distribution 2', 'received', 'still owed'], lists[2].names.map((name) =>
    [name, owed[name], earned(people[name].shares, parseAmount('0.10')), third[name], left[name]]));
  const released = await book.withdrawReleased(manager.publicKey());
  note('manager takes out what was recovered', released.hash);

  for (const [what, name] of Object.entries(evidence.refusals)) log(`  refused: ${what} (${name})`);
  const names = lists[2].names;
  evidence.checks = {
    'everyone on record date 0 ends with 0.12 per share, Dana included':
      lists[0].names.every((name) => first[name] + corrected[name] === earned(people[name].shares, parseAmount('0.12'))),
    'collecting twice pays nothing more': again === 0n,
    'every overpayment is the exact difference':
      names.every((name) => owed[name] === second[name] - earned(people[name].shares, parseAmount('0.12'))),
    'nobody lost more than a quarter of a payment':
      names.every((name) => third[name] * 4n >= earned(people[name].shares, parseAmount('0.10')) * 3n),
    'the manager could take out exactly what was recovered':
      released.result === total(names.map((name) => owed[name] - left[name])),
  };
  log('7. Checks');
  for (const [what, ok] of Object.entries(evidence.checks)) log(`  ${ok ? 'PASS' : 'FAIL'}  ${what}`);
  await writeFile(evidencePath, `${JSON.stringify(evidence, null, 2)}\n`);
  log(`\nContract: ${TESTNET.explorer}/contract/${book.id}\nEvidence: ${evidencePath}`);
  return Object.values(evidence.checks).every(Boolean);
}

/** Run a call that must be refused; returns the contract's error name. */
async function refusal(call) {
  try {
    await call();
  } catch (error) {
    const name = contractError(error);
    if (name) return name;
    throw error;
  }
  throw new Error('the call was accepted, but it should have been refused');
}

function table(log, head, rows) {
  const widths = head.map((title, i) => (i === 0 ? 14 : title.length + 3));
  log('');
  log(`  ${head.map((title, i) => (i === 0 ? title.padEnd(widths[i]) : title.padStart(widths[i]))).join('')}`);
  for (const [name, ...amounts] of rows) {
    log(`  ${name.padEnd(widths[0])}${amounts.map((amount, i) => formatAmount(amount).padStart(widths[i + 1])).join('')}`);
  }
  log('');
}
