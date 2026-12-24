use soroban_sdk::{contracttype, Address, BytesN, Env, MuxedAddress};

const DAY: u32 = 17_280; // ledgers, at five seconds each
const TTL_LOW: u32 = 30 * DAY;
const TTL_HIGH: u32 = 120 * DAY;

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Config {
    pub manager: Address,
    pub cash: Address,
    /// Most of a later payment that may go towards an earlier overpayment.
    pub recoup_bps: u32,
}

/// One distribution to the holders of one record date.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Record {
    pub root: BytesN<32>,
    pub total_shares: i128,
    pub rate: i128,
    pub claimed_shares: i128,
}

/// One line of the correction log.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub record: u32,
    pub old_rate: i128,
    pub new_rate: i128,
    /// SHA-256 of the published explanation.
    pub notice: BytesN<32>,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Counts {
    pub records: u32,
    pub entries: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Account {
    /// Cash ready to be paid.
    pub accrued: i128,
    /// Overpayment still to be recovered from later payments.
    pub owed: i128,
    /// First log entry not applied to this account yet.
    pub next_entry: u32,
}

/// A muxed address cannot be a storage key, so the id is stored beside the address.
#[contracttype]
enum Key {
    Config,
    Counts,
    Released,
    Record(u32),
    Entry(u32),
    Account(Address, Option<u64>),
    Holding(Address, Option<u64>, u32),
}

pub fn config(env: &Env) -> Config {
    env.storage().instance().get(&Key::Config).unwrap()
}

pub fn set_config(env: &Env, config: &Config) {
    env.storage().instance().set(&Key::Config, config);
}

pub fn counts(env: &Env) -> Counts {
    env.storage().instance().get(&Key::Counts).unwrap_or(Counts { records: 0, entries: 0 })
}

pub fn released(env: &Env) -> i128 {
    env.storage().instance().get(&Key::Released).unwrap_or(0)
}

pub fn set_released(env: &Env, amount: i128) {
    env.storage().instance().set(&Key::Released, &amount);
    env.storage().instance().extend_ttl(TTL_LOW, TTL_HIGH);
}

pub fn record(env: &Env, index: u32) -> Option<Record> {
    env.storage().persistent().get(&Key::Record(index))
}

pub fn set_record(env: &Env, index: u32, record: &Record) {
    keep(env, &Key::Record(index), record);
}

pub fn add_record(env: &Env, record: &Record) -> u32 {
    let mut counts = counts(env);
    let index = counts.records;
    counts.records += 1;
    set_counts(env, &counts);
    set_record(env, index, record);
    index
}

pub fn entry(env: &Env, index: u32) -> Option<Entry> {
    env.storage().persistent().get(&Key::Entry(index))
}

pub fn add_entry(env: &Env, entry: &Entry) -> u32 {
    let mut counts = counts(env);
    let index = counts.entries;
    counts.entries += 1;
    set_counts(env, &counts);
    keep(env, &Key::Entry(index), entry);
    index
}

/// A holder nobody has seen before starts at the end of the log: their first
/// claims already use the corrected rates.
pub fn account(env: &Env, holder: &MuxedAddress) -> Account {
    env.storage()
        .persistent()
        .get(&Key::Account(holder.address(), holder.id()))
        .unwrap_or_else(|| Account { accrued: 0, owed: 0, next_entry: counts(env).entries })
}

pub fn set_account(env: &Env, holder: &MuxedAddress, account: &Account) {
    keep(env, &Key::Account(holder.address(), holder.id()), account);
}

pub fn holding(env: &Env, holder: &MuxedAddress, record: u32) -> i128 {
    let key = Key::Holding(holder.address(), holder.id(), record);
    env.storage().persistent().get(&key).unwrap_or(0)
}

pub fn set_holding(env: &Env, holder: &MuxedAddress, record: u32, shares: i128) {
    keep(env, &Key::Holding(holder.address(), holder.id(), record), &shares);
}

fn set_counts(env: &Env, counts: &Counts) {
    env.storage().instance().set(&Key::Counts, counts);
    env.storage().instance().extend_ttl(TTL_LOW, TTL_HIGH);
}

fn keep<V: soroban_sdk::IntoVal<Env, soroban_sdk::Val>>(env: &Env, key: &Key, value: &V) {
    env.storage().persistent().set(key, value);
    env.storage().persistent().extend_ttl(key, TTL_LOW, TTL_HIGH);
}
