# Record Trueup

**For the paying agent of a tokenised fund, on the day a distribution turns out to have been wrong.** Record Trueup is a Stellar contract that corrects a payment after it was made. The difference goes to whoever held shares on the record date, even if they have sold since. Nobody is asked to send money back.

![Dana held 500 shares on the record date and sold them to Evan. When the rate is corrected from 0.10 to 0.12, Dana gets the missing 10.00 and Evan gets nothing.](docs/card.png)

In the demo a fund pays 0.10 per share, Dana sells to Evan, and then the rate is corrected to 0.12:

| Holder | Shares on the record date | Paid first | Correction, if sent to today's holders | Correction with Record Trueup |
|---|---:|---:|---:|---:|
| Client 1001 | 600 | 60.00 | 12.00 | 12.00 |
| Client 1002 | 400 | 40.00 | 8.00 | 8.00 |
| Dana (sold) | 500 | 50.00 | **0.00** | **10.00** |
| Evan (bought later) | 0 | 0.00 | **10.00** | **0.00** |

## How to run

You need Node 22.12 or newer. No wallet, no Rust, no keys: the demo makes throwaway testnet accounts.

```sh
npm ci
npm run demo
```

It takes two to three minutes. It deploys the contract, runs three distributions and two corrections on Stellar testnet, prints a link for every transaction, and ends with five checks. It exits with an error if any check fails. The transaction hashes are saved in `.trueup/evidence.json`.

### Look at a finished book

One run of the demo stays on testnet until Stellar resets that network. Reading it takes seconds:

```sh
npx trueup history --contract CAFDIRACYOBR6ETEJXM324TZEN2DHWHUGULZXJ2U57TZNPW7D35GHGHO
npx trueup impact --contract CAFDIRACYOBR6ETEJXM324TZEN2DHWHUGULZXJ2U57TZNPW7D35GHGHO \
  --record 0 --list example/record-0.csv --new_rate 0.13
```

`impact` is the question to ask before a correction: how much cash is needed, and what changes for each holder.

### Tests

```sh
npm test                  # record lists, arithmetic, command line and agent interface; no network
npm run test:testnet      # reads the finished book and prepares a transaction
npm run test:contracts    # the contract; needs Rust, the version is pinned in rust-toolchain.toml
npm run build:contracts   # rebuilds artifacts/trueup.wasm; needs Stellar CLI 30
```

## On testnet

Contract [`CAFDIRACYOBR6ETEJXM324TZEN2DHWHUGULZXJ2U57TZNPW7D35GHGHO`](https://stellar.expert/explorer/testnet/contract/CAFDIRACYOBR6ETEJXM324TZEN2DHWHUGULZXJ2U57TZNPW7D35GHGHO). Every transaction behind it is in [`artifacts/testnet.json`](artifacts/testnet.json), and its three record lists are in `example/`. The deployed code is `artifacts/trueup.wasm`; its hash is in `artifacts/SHA256SUMS`.

## How it works

1. **Declare.** The manager publishes the fingerprint (Merkle root) of the record list, names a rate, and brings all the cash.
2. **Claim.** A holder, or anyone for them, proves one line of the list. The cash can only go to that holder.
3. **Restate.** The manager corrects the rate of a past distribution. The contract keeps the old rate, the new rate and the hash of the published notice for good. If the rate goes up, the missing cash is due in the same transaction.
4. **Collect.** Everyone who already claimed gets the difference in one call, with no proof and no signature from them. Someone who had not claimed yet simply gets the corrected rate.

If the rate goes **down**, the overpayment becomes a note on the holder's account. It is recovered only from later payments, and never more than a share of each one that was fixed when the contract was deployed (a quarter in the demo, zero if the fund prefers).

A correction costs the manager one transaction, however many holders there are. A broker can hold for many clients under one address: each client is a separate holder of record, through Stellar's muxed addresses, and gets their own payment tagged with their id.

The accounting rules and the eight properties the tests check are in [docs/SPEC.md](docs/SPEC.md).

## Why these rules

Rates do get corrected after the payment, and the main US securities depository has a procedure for it. [DTC's distributions guide](https://www.dtcc.com/-/media/Files/Downloads/legal/service-guides/Service-Guide-Distributions.pdf) (6 May 2026, PDF page 33) says that a payment may be followed by a rate change that credits or debits the participant's account, and that an over-allocated participant is charged back. A token has no such desk between the fund and its holders, so the rule sits in the contract.

Luxembourg's fund regulator describes the same problem for errors in a fund's price: people who have already redeemed must be compensated, asking retail investors to repay what they gained is "in principle, not appropriate", and compensation has to reach the final beneficiaries behind an intermediary ([Circular CSSF 24/856](https://www.cssf.lu/wp-content/uploads/CSSF24_856eng.pdf), points 42, 44 and 121). Record Trueup applies those three ideas to distributions. It is not a compliance product.

## For AI agents

Every command prints JSON and is also a tool over the Model Context Protocol:

```json
{ "mcpServers": { "record-trueup": { "command": "node", "args": ["cli/trueup.mjs", "mcp"] } } }
```

An agent can check a record list, preview a correction, and prepare a transaction. None of these tools signs: `prepare_restate`, `prepare_claim` and `prepare_collect` return an unsigned transaction and say whose signature it needs. Every command first checks that the contract runs the code in `artifacts/trueup.wasm`. In step 4 of the demo an agent tool prepares the correction and the manager's key signs it.

## What it does not do

- It cannot tell whether the record list or the corrected rate is right. The manager is trusted for both; the contract makes them public and permanent.
- An overpaid holder who never receives another payment keeps the difference. That is deliberate.
- The record list has to reach the holders outside the contract, because only its fingerprint is on the ledger.
- It has not been audited, and it runs on testnet only.

## Layout

```
contracts/trueup   the contract (Rust, Soroban)
cli/               the demo, the commands and the agent server
example/           the notices and record lists of the finished book
artifacts/         the built contract and the testnet record
docs/SPEC.md       rules, properties and known limits
```

MIT licence. The contracts are built with [soroban-sdk](https://github.com/stellar/rs-soroban-sdk) (Apache-2.0, text in `artifacts/LICENSE-APACHE-2.0`).
