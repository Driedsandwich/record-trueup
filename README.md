# Record Trueup

**For the paying agent of a tokenised fund, on the day a distribution turns out to have been wrong.** Record Trueup is a Stellar contract that corrects a payment after it was made. The difference goes to whoever held shares on the record date, even if they have sold since. Nobody is asked to send money back.

![Dana held 500 shares on the record date and sold them to Evan. When the rate is corrected from 0.10 to 0.12, Dana gets the missing 10.00 and Evan gets nothing.](docs/card.png)

In the demo a fund pays 0.10 per share, Dana sells to Evan, and then the rate is corrected to 0.12. Amounts are in testnet XLM:

| Holder | Shares on the record date | Paid first | Correction, if sent to today's holders | Correction with Record Trueup |
|---|---:|---:|---:|---:|
| Client 1001 | 600 | 60.00 | 12.00 | 12.00 |
| Client 1002 | 400 | 40.00 | 8.00 | 8.00 |
| Dana (sold) | 500 | 50.00 | **0.00** | **10.00** |
| Evan (bought later) | 0 | 0.00 | **10.00** | **0.00** |

## How to run

You need Node 22.12 or newer. No wallet, no Rust, no keys: the demo makes throwaway testnet accounts.

```sh
git clone https://github.com/Driedsandwich/record-trueup.git
cd record-trueup
npm ci
npm run demo
```

It takes two to three minutes. It deploys the contract, runs three distributions and two corrections on Stellar testnet, prints a link for every transaction, and ends with five checks. It exits with an error if any check fails. The transaction hashes are saved in `.trueup/evidence.json`.

### Look at a finished run

One run of the demo is kept on testnet, a network that Stellar resets from time to time. After `npm ci`, reading it takes seconds:

```sh
npx trueup history --contract CAFDIRACYOBR6ETEJXM324TZEN2DHWHUGULZXJ2U57TZNPW7D35GHGHO
npx trueup impact --contract CAFDIRACYOBR6ETEJXM324TZEN2DHWHUGULZXJ2U57TZNPW7D35GHGHO \
  --record 0 --list example/record-0.csv --new_rate 0.13
```

`history` lists the distributions and corrections. `impact` is the question to ask before a correction, here a change of distribution 0 to 0.13: how much cash is needed, and what changes for each holder.

### Tests

```sh
npm test                  # record lists, arithmetic, command line and agent interface; no network
npm run test:testnet      # reads the finished run and prepares a transaction
npm run test:contracts    # the contract; needs Rust, the version is pinned in rust-toolchain.toml
npm run build:contracts   # rebuilds artifacts/trueup.wasm; needs Stellar CLI 30
```

## On testnet

Contract [`CAFDIRACYOBR6ETEJXM324TZEN2DHWHUGULZXJ2U57TZNPW7D35GHGHO`](https://stellar.expert/explorer/testnet/contract/CAFDIRACYOBR6ETEJXM324TZEN2DHWHUGULZXJ2U57TZNPW7D35GHGHO). Every transaction behind it is in [`artifacts/testnet.json`](artifacts/testnet.json), and its three record lists are in `example/`. The deployed code is `artifacts/trueup.wasm`; its hash is in `artifacts/SHA256SUMS`.

## How it works

1. **Declare.** The fund's manager, or an agent acting as the manager, publishes the fingerprint (Merkle root) of the record list, names a rate, and brings all the cash. The record list says who held how many shares on the record date.
2. **Claim.** A holder, or anyone for them, submits one line of the list with a proof that it belongs there. `prepare_claim` builds the proof from the list. The cash can only go to that holder.
3. **Restate.** The manager corrects the rate of a past distribution. The contract keeps the old rate, the new rate and the hash of the notice in which the manager explains the correction. If the rate goes up, the missing cash is due in the same transaction.
4. **Collect.** Each holder who already claimed gets the difference with one call, which needs no new proof and no signature from them. One call applies up to 24 corrections. Someone who had not claimed yet simply gets the corrected rate.

If the rate goes **down**, the contract records what each holder was overpaid. It takes that back only from money it has not paid out yet: first from any correction the holder has not collected, then from later payments. From each later payment it keeps at most a fixed share, set when the contract was deployed (a quarter in the demo, zero if the fund prefers).

A correction costs the manager one transaction, however many holders there are. A broker can hold for many clients under one address: each client is a separate holder of record, through Stellar's muxed addresses, and gets their own payment tagged with their id.

The accounting rules and eight properties that must always hold are in [docs/SPEC.md](docs/SPEC.md). The contract tests `invariant_1` to `invariant_8` check them one by one.

## Why these rules

Rates do get corrected after the payment, and the main US securities depository has a procedure for it. [DTC's distributions guide](https://www.dtcc.com/-/media/Files/Downloads/legal/service-guides/Service-Guide-Distributions.pdf) (6 May 2026, PDF page 33) says that a payment may be followed by a rate change that credits or debits the participant's account, and that an over-allocated participant is charged back. When a contract pays the holders of a token directly, no such desk stands in between, so the contract has to carry the rule for corrections.

Luxembourg's fund regulator describes the same problem for errors in a fund's price: investors who redeemed at too low a price must be compensated, asking retail investors to repay what they gained is "in principle, not appropriate", and compensation has to reach the final beneficiaries behind an intermediary ([Circular CSSF 24/856](https://www.cssf.lu/wp-content/uploads/CSSF24_856eng.pdf), points 42, 44 and 121). Record Trueup applies those three ideas to distributions. It is not a compliance product.

## Close to this

Paying whoever held a token on the record date is not new. [IncomeVault](https://github.com/CMTA/IncomeVault) does it in Solidity. [Its guide](https://github.com/CMTA/IncomeVault/blob/main/doc/README.md#new-dividend-after-claim) advises against adding money for a date once claims have opened, because holders who have already claimed would miss it. [record-date-contracts](https://github.com/record-date/record-date-contracts) pays dividends on Stellar from the fingerprint of a record list. In 1inch's [cumulative Merkle drop](https://github.com/1inch/merkle-distribution/blob/master/contracts/CumulativeMerkleDrop.sol), also in Solidity, the owner can publish a new list with higher totals, and each claim pays the difference.

Record Trueup is for a payment that was already made and turns out to be wrong. The manager corrects the rate and leaves the list as it is. Holders who already claimed need no new proof. An overpayment comes out of money not yet paid, at most a fixed share of each later payment.

## For AI agents

Every command except the demo prints JSON and is also a tool over the Model Context Protocol. Add this to the MCP settings of your agent, with the full path to `cli/trueup.mjs` if it does not start in this folder:

```json
{ "mcpServers": { "record-trueup": { "command": "node", "args": ["cli/trueup.mjs", "mcp"] } } }
```

An agent can check a record list, preview a correction, and prepare a transaction. None of these tools signs: `prepare_restate`, `prepare_claim` and `prepare_collect` return an unsigned transaction and say whose signature it needs. Every command that reads or prepares something for a contract first checks that it runs the code in `artifacts/trueup.wasm`. In step 4 of the demo's output an agent tool prepares the correction and the manager's key signs it.

## What it does not do

- It cannot tell whether the record list or the corrected rate is right. The manager is trusted for both. The contract records the list's fingerprint and every rate, and has no function that rewrites them.
- An overpaid holder who never receives another payment keeps the difference. That is deliberate.
- The record list has to reach the holders outside the contract, because only its fingerprint is on the ledger.
- It has not been audited, and it runs on testnet only.

## Layout

```
contracts/trueup   the contract (Rust, Soroban)
cli/               the demo, the commands and the agent server
example/           the notices and record lists of the finished run
artifacts/         the built contract and the testnet record
docs/SPEC.md       rules, properties and known limits
```

MIT licence. The contracts are built with [soroban-sdk](https://github.com/stellar/rs-soroban-sdk) (Apache-2.0, text in `artifacts/LICENSE-APACHE-2.0`).
