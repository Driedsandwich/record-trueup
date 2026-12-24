# Working in this repository

- Demo: `npm ci && npm run demo` (testnet, two to three minutes, no keys needed).
- Fast checks: `npm test`, `npm run test:testnet`, then `npm run test:contracts` (run it from this folder, so the pinned Rust version applies).
- `docs/SPEC.md` is the source of truth. Change it first, then the tests, then the contract.
- After a contract change run `npm run build:contracts` and commit `artifacts/`. The demo deploys that file, not your local build folder.
- Amounts are integers with 7 decimals: `BigInt` in JavaScript, `i128` in Rust. Do not use floating point for money.
- `cli/src/tools.mjs` is the only list of commands. The command line and the MCP server both read it.
- Commands never sign. Keep it that way: a new `prepare_*` tool returns an unsigned transaction.
