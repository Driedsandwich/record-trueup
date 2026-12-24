#![no_std]
//! Distributions that can be corrected after they were paid.
//!
//! A distribution belongs to the holders of its record date. When its rate is
//! restated, underpaid holders receive the difference even if they sold since,
//! and overpaid holders give it back only out of later payments.
//! See `docs/SPEC.md` for the accounting rules and invariants.

mod math;
mod proof;
mod storage;

use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, panic_with_error, token::TokenClient,
    Address, BytesN, Env, MuxedAddress, Vec,
};

pub use storage::{Account, Config, Counts, Entry, Record};

/// Fixed-point scale of `rate`: cash units per `UNIT` share units.
pub const UNIT: i128 = 10_000_000;
/// Most log entries one call applies, to stay inside the ledger footprint.
pub const MAX_WALK: u32 = 24;
const BPS: i128 = 10_000;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Error {
    BadConfig = 1,
    BadAmount = 2,
    NoSuchRecord = 3,
    NoSuchEntry = 4,
    AlreadyClaimed = 5,
    BadProof = 6,
    /// More shares claimed on a record than its list declared.
    OverClaimed = 7,
    /// The account is more than `MAX_WALK` entries behind: call `collect` first.
    TooFarBehind = 8,
    SameRate = 9,
}

#[contractevent]
pub struct Declared {
    #[topic]
    pub record: u32,
    pub root: BytesN<32>,
    pub total_shares: i128,
    pub rate: i128,
}

#[contractevent]
pub struct Restated {
    #[topic]
    pub record: u32,
    pub entry: u32,
    pub old_rate: i128,
    pub new_rate: i128,
    pub notice: BytesN<32>,
}

#[contractevent]
pub struct Claimed {
    #[topic]
    pub record: u32,
    #[topic]
    pub holder: Address,
    pub sub_id: Option<u64>,
    pub shares: i128,
}

#[contractevent]
pub struct Paid {
    #[topic]
    pub holder: Address,
    pub sub_id: Option<u64>,
    pub cash: i128,
    /// Overpayment still to be recovered after this payment.
    pub owed: i128,
}

#[contract]
pub struct RecordTrueup;

#[contractimpl]
impl RecordTrueup {
    pub fn __constructor(env: Env, manager: Address, cash: Address, recoup_bps: u32) {
        if recoup_bps as i128 > BPS {
            panic_with_error!(&env, Error::BadConfig);
        }
        storage::set_config(&env, &Config { manager, cash, recoup_bps });
        storage::set_released(&env, 0);
    }

    /// Fund a distribution to everyone on the record list behind `root`.
    pub fn declare(env: Env, root: BytesN<32>, total_shares: i128, rate: i128) -> u32 {
        let config = manager_only(&env);
        if total_shares <= 0 || rate <= 0 {
            panic_with_error!(&env, Error::BadAmount);
        }
        let record = Record { root: root.clone(), total_shares, rate, claimed_shares: 0 };
        let index = storage::add_record(&env, &record);
        pull(&env, &config, total_shares, rate);
        Declared { record: index, root, total_shares, rate }.publish(&env);
        index
    }

    /// Correct the rate of a past distribution. Raising it needs the extra cash now.
    pub fn restate(env: Env, record: u32, new_rate: i128, notice: BytesN<32>) -> u32 {
        let config = manager_only(&env);
        if new_rate < 0 {
            panic_with_error!(&env, Error::BadAmount);
        }
        let mut restated = existing_record(&env, record);
        let old_rate = restated.rate;
        if new_rate == old_rate {
            panic_with_error!(&env, Error::SameRate);
        }
        restated.rate = new_rate;
        storage::set_record(&env, record, &restated);
        let entry = Entry { record, old_rate, new_rate, notice: notice.clone() };
        let index = storage::add_entry(&env, &entry);

        if new_rate > old_rate {
            pull(&env, &config, restated.total_shares, new_rate - old_rate);
        } else {
            let unclaimed = restated.total_shares - restated.claimed_shares;
            release(&env, math::mul_div_floor(&env, unclaimed, old_rate - new_rate, UNIT));
        }
        Restated { record, entry: index, old_rate, new_rate, notice }.publish(&env);
        index
    }

    /// Prove a holding on a record date and receive its payment at the current
    /// rate. Anyone may call; the money can only go to the holder.
    pub fn claim(
        env: Env,
        holder: MuxedAddress,
        record: u32,
        shares: i128,
        proof: Vec<BytesN<32>>,
    ) -> i128 {
        if shares <= 0 {
            panic_with_error!(&env, Error::BadAmount);
        }
        let mut claimed = existing_record(&env, record);
        if storage::holding(&env, &holder, record) > 0 {
            panic_with_error!(&env, Error::AlreadyClaimed);
        }
        if !proof::verify(&env, &claimed.root, proof::leaf(&env, &holder, shares), &proof) {
            panic_with_error!(&env, Error::BadProof);
        }
        if shares > claimed.total_shares - claimed.claimed_shares {
            panic_with_error!(&env, Error::OverClaimed);
        }
        let mut balance = Balance::load(&env, &holder);
        if !balance.catch_up(&env, &holder) {
            panic_with_error!(&env, Error::TooFarBehind);
        }

        claimed.claimed_shares += shares;
        storage::set_record(&env, record, &claimed);
        storage::set_holding(&env, &holder, record, shares);
        balance.credit(&env, math::mul_div_floor(&env, shares, claimed.rate, UNIT));
        Claimed { record, holder: holder.address(), sub_id: holder.id(), shares }.publish(&env);
        balance.pay(&env, &holder)
    }

    /// Apply corrections to a holder who already claimed, and pay what they are
    /// due. Anyone may call; the money can only go to the holder.
    pub fn collect(env: Env, holder: MuxedAddress) -> i128 {
        let mut balance = Balance::load(&env, &holder);
        balance.catch_up(&env, &holder);
        balance.pay(&env, &holder)
    }

    /// Take out the cash that lowered rates and recovery have released.
    pub fn withdraw_released(env: Env, to: Address) -> i128 {
        let config = manager_only(&env);
        let cash = storage::released(&env);
        storage::set_released(&env, 0);
        if cash > 0 {
            TokenClient::new(&env, &config.cash).transfer(&env.current_contract_address(), &to, &cash);
        }
        cash
    }

    pub fn record(env: Env, index: u32) -> Record {
        existing_record(&env, index)
    }

    pub fn entry(env: Env, index: u32) -> Entry {
        storage::entry(&env, index).unwrap_or_else(|| panic_with_error!(&env, Error::NoSuchEntry))
    }

    pub fn counts(env: Env) -> Counts {
        storage::counts(&env)
    }

    /// The account after up to `MAX_WALK` waiting entries are applied.
    pub fn account(env: Env, holder: MuxedAddress) -> Account {
        let mut balance = Balance::load(&env, &holder);
        balance.catch_up(&env, &holder);
        balance.account
    }

    pub fn holding(env: Env, holder: MuxedAddress, record: u32) -> i128 {
        storage::holding(&env, &holder, record)
    }

    pub fn released(env: Env) -> i128 {
        storage::released(&env)
    }

    pub fn config(env: Env) -> Config {
        storage::config(&env)
    }
}

/// An account being brought up to date, with the cash that frees on the way.
struct Balance {
    account: Account,
    recoup_bps: i128,
    freed: i128,
}

impl Balance {
    fn load(env: &Env, holder: &MuxedAddress) -> Self {
        Balance {
            account: storage::account(env, holder),
            recoup_bps: storage::config(env).recoup_bps as i128,
            freed: 0,
        }
    }

    /// Apply waiting log entries. Returns false if some are still left.
    fn catch_up(&mut self, env: &Env, holder: &MuxedAddress) -> bool {
        let entries = storage::counts(env).entries;
        let end = entries.min(self.account.next_entry.saturating_add(MAX_WALK));
        while self.account.next_entry < end {
            let entry = storage::entry(env, self.account.next_entry)
                .unwrap_or_else(|| panic_with_error!(env, Error::NoSuchEntry));
            let shares = storage::holding(env, holder, entry.record);
            if entry.new_rate > entry.old_rate {
                self.credit(env, math::mul_div_floor(env, shares, entry.new_rate - entry.old_rate, UNIT));
            } else {
                self.debit(math::mul_div_floor(env, shares, entry.old_rate - entry.new_rate, UNIT));
            }
            self.account.next_entry += 1;
        }
        end == entries
    }

    /// Add a payment, keeping back at most the agreed part of it for an earlier
    /// overpayment.
    fn credit(&mut self, env: &Env, cash: i128) {
        let limit = math::mul_div_floor(env, cash, self.recoup_bps, BPS);
        let back = self.account.owed.min(limit);
        self.account.owed -= back;
        self.freed += back;
        self.account.accrued += cash - back;
    }

    /// Undo an overpayment: first from cash not paid out yet, the rest later.
    fn debit(&mut self, cash: i128) {
        let taken = self.account.accrued.min(cash);
        self.account.accrued -= taken;
        self.freed += taken;
        self.account.owed += cash - taken;
    }

    fn pay(mut self, env: &Env, holder: &MuxedAddress) -> i128 {
        let cash = self.account.accrued;
        self.account.accrued = 0;
        storage::set_account(env, holder, &self.account);
        release(env, self.freed);
        if cash > 0 {
            let token = TokenClient::new(env, &storage::config(env).cash);
            token.transfer(&env.current_contract_address(), holder, &cash);
            let (address, sub_id) = (holder.address(), holder.id());
            Paid { holder: address, sub_id, cash, owed: self.account.owed }.publish(env);
        }
        cash
    }
}

fn manager_only(env: &Env) -> Config {
    let config = storage::config(env);
    config.manager.require_auth();
    config
}

fn existing_record(env: &Env, index: u32) -> Record {
    storage::record(env, index).unwrap_or_else(|| panic_with_error!(env, Error::NoSuchRecord))
}

/// Take the cash that pays `rate` on every share of a record list.
fn pull(env: &Env, config: &Config, shares: i128, rate: i128) {
    let cost = math::mul_div_ceil(env, shares, rate, UNIT);
    let contract = env.current_contract_address();
    TokenClient::new(env, &config.cash).transfer(&config.manager, &contract, &cost);
}

fn release(env: &Env, cash: i128) {
    if cash > 0 {
        storage::set_released(env, storage::released(env) + cash);
    }
}
