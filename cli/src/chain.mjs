// Everything that touches the network: accounts, deployment, contract calls.
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import {
  Account, Keypair, MuxedAccount, Networks, Operation, StrKey, TransactionBuilder, contract, rpc,
} from '@stellar/stellar-sdk';

export const TESTNET = {
  rpcUrl: process.env.TRUEUP_RPC_URL ?? 'https://soroban-testnet.stellar.org',
  networkPassphrase: Networks.TESTNET,
  explorer: 'https://stellar.expert/explorer/testnet',
};

export const server = new rpc.Server(TESTNET.rpcUrl);

export async function newFundedAccount() {
  const keypair = Keypair.random();
  await server.fundAddress(keypair.publicKey());
  return keypair;
}

/** Client options that let `keypair` pay for and sign its own calls. */
export function signer(keypair) {
  return {
    ...TESTNET,
    publicKey: keypair.publicKey(),
    ...contract.basicNodeSigner(keypair, TESTNET.networkPassphrase),
  };
}

export async function loadWasm(name) {
  const bytes = await readFile(new URL(`../../artifacts/${name}.wasm`, import.meta.url));
  return { bytes, hash: createHash('sha256').update(bytes).digest('hex') };
}

/** Upload (only if the network does not have it yet) and deploy one contract. */
export async function deploy(keypair, name, args) {
  const { bytes, hash } = await loadWasm(name);
  const upload = await contract.Client.deploy(args, {
    ...signer(keypair),
    wasmHash: await uploadWasm(keypair, bytes, hash),
  });
  const sent = await upload.signAndSend();
  return { client: sent.result, id: sent.result.options.contractId, hash: txHash(sent), wasmHash: hash };
}

async function uploadWasm(keypair, bytes, hash) {
  try {
    await server.getContractWasmByHash(hash, 'hex');
    return hash;
  } catch {
    // Not on this network yet: upload it below.
  }
  const source = await server.getAccount(keypair.publicKey());
  const built = new TransactionBuilder(source, { fee: '10000000', networkPassphrase: TESTNET.networkPassphrase })
    .addOperation(Operation.uploadContractWasm({ wasm: bytes }))
    .setTimeout(120)
    .build();
  const ready = await server.prepareTransaction(built);
  ready.sign(keypair);
  await submit(ready);
  return hash;
}

/**
 * A client for `contractId`. `account` is a Keypair (signs its own calls),
 * `{ publicKey }` (builds calls for someone else to sign), or absent (read-only).
 */
export function connect(contractId, account) {
  const options = account instanceof Keypair ? signer(account) : { ...TESTNET, ...account };
  return contract.Client.from({ ...options, contractId });
}

/** Throws unless `contractId` runs exactly the code in artifacts/<name>.wasm. */
export async function requireCode(contractId, name) {
  const [{ hash }, deployed] = await Promise.all([loadWasm(name), server.getContractWasmByContractId(contractId)]);
  if (createHash('sha256').update(deployed).digest('hex') !== hash) {
    throw new Error(`${contractId} does not run this repository's ${name} contract`);
  }
}

/** Sign and send an assembled call; returns its result and transaction hash. */
export async function send(call) {
  const tx = await call;
  const sent = await tx.signAndSend();
  return { result: sent.result, hash: txHash(sent) };
}

/** Sign a prepared transaction and wait for it, as a wallet would. */
export async function signAndSend(xdr, keypair) {
  const transaction = TransactionBuilder.fromXDR(xdr, TESTNET.networkPassphrase);
  transaction.sign(keypair);
  return submit(transaction);
}

async function submit(transaction) {
  const { hash } = await server.sendTransaction(transaction);
  const done = await server.pollTransaction(hash, { attempts: 30 });
  if (done.status !== 'SUCCESS') throw new Error(`transaction ${done.status}: ${hash}`);
  return hash;
}

export function txHash(sent) {
  return sent.sendTransactionResponse.hash;
}

/** One client's sub-account under a shared account: the M… form of G… plus an id. */
export function subAccount(address, id) {
  return new MuxedAccount(new Account(address, '0'), String(id)).accountId();
}

/** The G… address behind a G… or M… address. */
export function baseAddress(address) {
  return StrKey.isValidMed25519PublicKey(address) ? MuxedAccount.fromAddress(address, '0').baseAccount().accountId() : address;
}
