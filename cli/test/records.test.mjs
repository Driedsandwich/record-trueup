import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { test } from 'node:test';
import { Keypair } from '@stellar/stellar-sdk';
import { subAccount } from '../src/chain.mjs';
import { UNIT, cost, difference, earned } from '../src/money.mjs';
import { leaf, recordList } from '../src/records.mjs';

const sha256 = (...parts) => createHash('sha256').update(Buffer.concat(parts)).digest();
const people = (count) => Array.from({ length: count }, (_, i) => ({ holder: Keypair.random().publicKey(), shares: BigInt(i + 1) * UNIT }));

function walk(hash, proof) {
  return proof.reduce((a, b) => sha256(Buffer.from([1]), ...(Buffer.compare(a, b) < 0 ? [a, b] : [b, a])), hash);
}

test('every holder can be proven, for even, odd and single-holder lists', () => {
  for (const count of [1, 2, 3, 5, 8, 13]) {
    const list = recordList(people(count));
    for (const row of list.rows) {
      const { shares, proof } = list.entry(row.holder);
      assert.deepEqual(walk(leaf(row.holder, shares), proof), list.root);
    }
  }
});

test('the same address with and without a client id are different holders', () => {
  const address = Keypair.random().publicKey();
  const leaves = [address, subAccount(address, 0), subAccount(address, 1)].map((holder) => leaf(holder, UNIT).toString('hex'));
  assert.equal(new Set(leaves).size, 3);
});

test('a list with a repeated holder, no shares or no rows is refused', () => {
  const [row] = people(1);
  assert.throws(() => recordList([row, row]), /listed twice/);
  assert.throws(() => recordList([{ ...row, shares: 0n }]), /more than zero/);
  assert.throws(() => recordList([]), /empty/);
});

test('payments round down, funding rounds up, and a correction keeps its sign', () => {
  assert.equal(earned(3n, 5_000_000n), 1n);
  assert.equal(cost(3n, 5_000_000n), 2n);
  assert.equal(difference(500n * UNIT, 1_000_000n, 1_200_000n), 10n * UNIT);
  assert.equal(difference(500n * UNIT, 1_500_000n, 1_200_000n), -15n * UNIT);
});
