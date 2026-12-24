// The deployed contract as plain JavaScript.
import { connect, requireCode, send } from './chain.mjs';

/** Opens only contracts that run our code: another one could give the same calls another meaning. */
export async function openBook(contractId, account) {
  await requireCode(contractId, 'trueup');
  const client = await connect(contractId, account);
  const read = async (call) => (await call).result;
  return {
    id: contractId,
    config: () => read(client.config()),
    counts: () => read(client.counts()),
    record: (index) => read(client.record({ index })),
    entry: (index) => read(client.entry({ index })),
    account: (holder) => read(client.account({ holder })),
    holding: (holder, record) => read(client.holding({ holder, record })),
    released: () => read(client.released()),
    declare: (list, rate) => send(client.declare({ root: list.root, total_shares: list.totalShares, rate })),
    restate: (record, rate, notice) => send(client.restate({ record, new_rate: rate, notice })),
    claim: (holder, record, { shares, proof }) => send(client.claim({ holder, record, shares, proof })),
    collect: (holder) => send(client.collect({ holder })),
    withdrawReleased: (to) => send(client.withdraw_released({ to })),
    /** The unsigned transaction, for a wallet or an agent's own signer. */
    prepare: async (method, args) => (await client[method](args)).toXDR(),
  };
}
