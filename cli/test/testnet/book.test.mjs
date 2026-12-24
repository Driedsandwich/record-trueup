// Reads the finished book on testnet; run with `npm run test:testnet`.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { readRecordList } from '../../src/records.mjs';
import { noticeHash, tools } from '../../src/tools.mjs';

const { contracts } = JSON.parse(readFileSync(new URL('../../../artifacts/testnet.json', import.meta.url), 'utf8'));
const contract = contracts.trueup;
const sha256File = async (name) => (await noticeHash(new URL(`../../../example/${name}`, import.meta.url))).toString('hex');
const list = (i) => fileURLToPath(new URL(`../../../example/record-${i}.csv`, import.meta.url));

test('the history shows both corrections, and the published lists match', async () => {
  const { distributions, corrections } = await tools.history.run({ contract });
  assert.deepEqual(corrections.map(({ record, from, to }) => [record, from, to]), [[0, '0.10', '0.12'], [1, '0.15', '0.12']]);
  for (const [i, { notice_sha256 }] of corrections.entries()) assert.equal(notice_sha256, await sha256File(`notice-${i}.md`));
  for (const { record, root } of distributions) assert.equal((await tools.record_list.run({ list: list(record) })).root, root);
});

test('a preview adds up to the cash the manager has to bring', async () => {
  const preview = await tools.impact.run({ contract, record: 0, list: list(0), new_rate: '0.13' });
  assert.equal(preview.cash_to_bring, '15.00');
  assert.equal(preview.holders.reduce((sum, row) => sum + Number(row.difference), 0), 15);
});

test('a list from another date is refused', async () => {
  await assert.rejects(tools.impact.run({ contract, record: 0, list: list(1), new_rate: '0.13' }), /is not the record list of distribution 0/);
});

test('an agent gets an unsigned collect for a holder who sold', async () => {
  const holder = (await readRecordList(list(0))).rows.at(-1).holder;
  const prepared = await tools.prepare_collect.run({ contract, holder });
  assert.equal(prepared.sign_with, holder);
  assert.ok(prepared.transaction_xdr.length > 100);
});

test('a contract that runs other code is refused', async () => {
  await assert.rejects(tools.history.run({ contract: contracts.cash }));
});
