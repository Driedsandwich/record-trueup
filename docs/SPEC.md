# SPEC — paying a correction to the people who held on the day

## Who and what
A fund, an issuer or its paying agent pays a distribution to everyone on the record list of a given day. Later an input turns out to be wrong: a valuation, a day count, a fee. The people who were underpaid may have sold since; the people who were overpaid have already spent the money. This contract pays the difference to the holders **of that record date**, and takes overpayments back only from cash it has not paid out yet to the same holder: first from corrections not collected, then from later payments, never faster than a limit fixed at deployment.

## Terms
- `cash`: the SEP-41 token that is paid out. `UNIT` = 10^7. `rate` = cash units per UNIT share units.
- A *holder* is an address plus an optional 64-bit sub-account id (`M…` or `W…`), so a broker's clients are separate holders of record.
- A *record* is one distribution: the Merkle root of its record list, the total shares on that list, and its current rate. The list never changes; the rate can be restated.
- A *restatement* is an entry `{record, old_rate, new_rate, notice}` in an append-only log. `notice` is the SHA-256 of the published explanation.
- An *account* is what the contract keeps per holder: `accrued` (cash ready to be paid), `owed` (overpayment still to be recovered), `next_entry` (first log entry not applied yet).

## Record list
- Leaf = sha256(0x00 || XDR of the holder's address as ScVal || id as 1 byte flag (0 or 1) and 8 bytes big-endian (zero when absent) || shares as 16 bytes big-endian).
- Node = sha256(0x01 || smaller child || larger child), comparing the 32-byte hashes as big-endian numbers. An odd node at the end of a level moves up unchanged. A list with one leaf has the leaf as its root.

## Functions
- `__constructor(manager, cash, recoup_bps)`; 0 <= recoup_bps <= 10000. It cannot be changed later.
- `declare(root, total_shares, rate) -> record`: manager auth; total_shares > 0, rate > 0. Pulls exactly ceil(total_shares * rate / UNIT) cash from the manager. Records are numbered from 0.
- `restate(record, new_rate, notice) -> entry`: manager auth; new_rate >= 0 and different from the current rate. Appends to the log and sets the record's rate. If the rate goes up, pulls exactly ceil(total_shares * (new_rate - old_rate) / UNIT) cash from the manager. If it goes down, no cash moves; the part of the original funding that belonged to shares nobody has claimed yet is released: released += floor((total_shares - claimed_shares) * (old_rate - new_rate) / UNIT).
- `claim(holder, record, shares, proof) -> cash`: anyone may call; shares > 0. The first time for this holder and record: checks the proof, checks that the shares claimed on this record so far plus `shares` do not exceed `total_shares`, brings the account up to date, remembers `shares`, and credits floor(shares * rate / UNIT) at the **current** rate. Then pays everything accrued to the holder. A second claim of the same record fails with `AlreadyClaimed`. An account more than 24 entries behind fails with `TooFarBehind` and must `collect` first.
- `collect(holder) -> cash`: anyone may call. Applies up to 24 log entries to the account and pays what is accrued. This is how a holder who already claimed receives a correction; no proof is needed again.
- `withdraw_released(to) -> cash`: manager auth. Sends out the cash that restatements and recovery have released (see below), and nothing else.
- views: `record(i) -> {root, total_shares, rate, claimed_shares}`, `entry(i)`, `counts() -> {records, entries}`, `account(holder) -> {accrued, owed, next_entry}` (with up to 24 entries applied; reading it changes nothing), `holding(holder, record) -> shares` (0 if not claimed), `released() -> cash`, `config()`.

## Accounting
- *Credit* c > 0: back = min(owed, floor(c * recoup_bps / 10000)); owed -= back; released += back; accrued += c - back.
- *Entry applied* to a holder who claimed that record with s shares, with d = new_rate - old_rate: if d > 0, credit floor(s * d / UNIT). If d < 0, let x = floor(s * -d / UNIT); taken = min(accrued, x); accrued -= taken; released += taken; owed += x - taken.
- An entry for a record the holder has not claimed changes nothing for them: their later claim uses the current rate.
- When `claim` first touches a holder without an account, `next_entry` starts at the end of the log.
- Payments carry the sub-account id in the token's `to_muxed_id`.

## Invariants (must be tested)
1. The correction goes to the holder of the record date: whoever holds the fund's token today is irrelevant, and only a holder on that record list can receive it.
2. Timing: for one record and only upward restatements, a holder who claims before the restatements and collects after ends with the same total as one who claims at the end, within one cash unit per restatement.
3. Nobody is ever asked to send money: the only recovery is a smaller later payment, or cash that was credited but not paid out yet. With any single credit c the holder still receives at least c - floor(c * recoup_bps / 10000).
4. Solvency: contract cash >= sum of accrued + released, always, including unclaimed parts of every record at its current rate.
5. The manager can take out only what `released` shows. Unclaimed money cannot be withdrawn.
6. No one can claim a record twice, with someone else's shares, with a different sub-account id, or with a proof that belongs to another record list. (Two records with the same list share its proofs, and each can be claimed once.)
7. History cannot be rewritten: every rate change is in the log with its notice, and old entries never change.
8. `collect` called by a stranger pays only the holder. Calling it twice pays nothing the second time.

## Errors
BadConfig = 1, BadAmount = 2, NoSuchRecord = 3, NoSuchEntry = 4, AlreadyClaimed = 5, BadProof = 6, OverClaimed = 7, TooFarBehind = 8, SameRate = 9.

## Known limits
- The manager is trusted for the record list and for the corrected rate. The contract records the list's fingerprint and every rate, has no function that rewrites them, and cannot tell whether they are right.
- A holder who was overpaid and never receives another payment keeps the difference. That is deliberate: chasing people for refunds is not something a contract should do.
- Rounding can cost a holder up to one cash unit per credit.
