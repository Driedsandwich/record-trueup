use proptest::prelude::*;
use record_trueup::{Error, RecordTrueup, RecordTrueupClient, MAX_WALK, UNIT};
use soroban_sdk::{
    symbol_short,
    testutils::{
        Address as _, EnvTestConfig, Events as _, MockAuth, MockAuthInvoke, MuxedAddress as _,
    },
    token,
    xdr::{ContractEventBody, ScVal, ToXdr},
    Address, Bytes, BytesN, Env, IntoVal, Map, MuxedAddress, Symbol, TryFromVal, Val, Vec as SVec,
};

const SHARE_UNIT: i128 = 10_000_000;
const WALK_LIMIT: u32 = 24;
const MANAGER_FUNDS: i128 = 1_000_000;

struct Fixture {
    env: Env,
    manager: Address,
    cash: Address,
    contract: Address,
}

impl Fixture {
    fn new(bps: u32) -> Self {
        Self::setup(bps, true)
    }

    fn setup(bps: u32, mock_all: bool) -> Self {
        let env = Env::new_with_config(EnvTestConfig {
            capture_snapshot_at_drop: false,
        });
        env.cost_estimate().budget().reset_unlimited();
        if mock_all {
            env.mock_all_auths();
        }
        let admin = Address::generate(&env);
        let manager = Address::generate(&env);
        let cash = env
            .register_stellar_asset_contract_v2(admin.clone())
            .address();
        let asset = token::StellarAssetClient::new(&env, &cash);
        if !mock_all {
            env.mock_auths(&[MockAuth {
                address: &admin,
                invoke: &MockAuthInvoke {
                    contract: &cash,
                    fn_name: "mint",
                    args: (&manager, MANAGER_FUNDS).into_val(&env),
                    sub_invokes: &[],
                },
            }]);
        }
        asset.mint(&manager, &MANAGER_FUNDS);
        let contract = env.register(RecordTrueup, (&manager, &cash, bps));
        Self {
            env,
            manager,
            cash,
            contract,
        }
    }

    fn client(&self) -> RecordTrueupClient<'_> {
        RecordTrueupClient::new(&self.env, &self.contract)
    }

    fn holder(&self) -> MuxedAddress {
        MuxedAddress::from(Address::generate(&self.env))
    }

    fn balance(&self, address: &Address) -> i128 {
        token::TokenClient::new(&self.env, &self.cash).balance(address)
    }

    fn assert_cash(&self, cash: i128, released: i128) {
        assert_eq!(self.balance(&self.contract), cash, "contract cash");
        assert_eq!(self.client().released(), released, "released cash");
    }

    fn assert_account(&self, holder: &MuxedAddress, accrued: i128, owed: i128, next: u32) {
        let account = self.client().account(holder);
        assert_eq!(
            (account.accrued, account.owed, account.next_entry),
            (accrued, owed, next)
        );
    }

    fn notice(&self, label: &[u8]) -> BytesN<32> {
        hash(&self.env, label)
    }

    fn assert_muxed_transfer(&self, to: &Address, id: u64, amount: i128) {
        // Read the events immediately after the true-up call.
        let actual = self.env.events().all().filter_by_contract(&self.cash);
        let events = actual.events();
        assert_eq!(events.len(), 1);
        let ContractEventBody::V0(event) = &events[0].body;
        let topics: [Val; 3] = [
            symbol_short!("transfer").into_val(&self.env),
            self.contract.into_val(&self.env),
            to.into_val(&self.env),
        ];
        let topics =
            topics.map(|topic| ScVal::try_from_val(&self.env, &topic).expect("event topic"));
        // Stellar Asset Contract events also carry the asset name as a fourth topic.
        assert_eq!(event.topics.as_slice().get(..3), Some(topics.as_slice()));
        let mut data = Map::<Symbol, Val>::new(&self.env);
        data.set(symbol_short!("amount"), amount.into_val(&self.env));
        data.set(
            Symbol::new(&self.env, "to_muxed_id"),
            Some(id).into_val(&self.env),
        );
        let expected = ScVal::try_from_val(&self.env, &data).expect("event data");
        assert_eq!(event.data, expected);
    }
}

fn hash(env: &Env, bytes: &[u8]) -> BytesN<32> {
    env.crypto().sha256(&Bytes::from_slice(env, bytes)).into()
}

fn leaf(env: &Env, holder: &MuxedAddress, shares: i128) -> BytesN<32> {
    let mut preimage = vec![0x00];
    preimage.extend(holder.address().to_xdr(env).iter());
    let id = holder.id();
    preimage.push(u8::from(id.is_some()));
    preimage.extend(id.unwrap_or(0).to_be_bytes());
    preimage.extend(shares.to_be_bytes());
    hash(env, &preimage)
}

fn parent(env: &Env, left: &BytesN<32>, right: &BytesN<32>) -> BytesN<32> {
    let mut children = [left.to_array(), right.to_array()];
    children.sort_unstable();
    let mut preimage = [0u8; 65];
    preimage[0] = 0x01;
    preimage[1..33].copy_from_slice(&children[0]);
    preimage[33..].copy_from_slice(&children[1]);
    hash(env, &preimage)
}

struct RecordList {
    env: Env,
    members: Vec<(MuxedAddress, i128)>,
    levels: Vec<Vec<BytesN<32>>>,
}

impl RecordList {
    fn new(env: &Env, members: &[(MuxedAddress, i128)]) -> Self {
        assert!(!members.is_empty());
        let mut level: Vec<_> = members
            .iter()
            .map(|(holder, shares)| leaf(env, holder, *shares))
            .collect();
        let mut levels = vec![level.clone()];
        while level.len() > 1 {
            level = level
                .chunks(2)
                .map(|pair| match pair {
                    [left, right] => parent(env, left, right),
                    [only] => only.clone(),
                    _ => unreachable!(),
                })
                .collect();
            levels.push(level.clone());
        }
        Self {
            env: env.clone(),
            members: members.to_vec(),
            levels,
        }
    }

    fn root(&self) -> &BytesN<32> {
        &self.levels.last().expect("root level")[0]
    }

    fn total(&self) -> i128 {
        self.members.iter().map(|(_, shares)| shares).sum()
    }

    fn proof(&self, member: usize) -> SVec<BytesN<32>> {
        assert!(member < self.members.len());
        let mut index = member;
        let mut proof = SVec::new(&self.env);
        for level in &self.levels[..self.levels.len() - 1] {
            if let Some(sibling) = level.get(index ^ 1) {
                proof.push_back(sibling.clone());
            }
            index /= 2;
        }
        proof
    }

    fn declare(&self, client: &RecordTrueupClient<'_>, rate: i128) -> u32 {
        client.declare(self.root(), &self.total(), &rate)
    }

    fn claim(&self, client: &RecordTrueupClient<'_>, record: u32, member: usize) -> i128 {
        let (holder, shares) = &self.members[member];
        client.claim(holder, &record, shares, &self.proof(member))
    }
}

#[test]
fn invariant_1_corrections_follow_the_odd_record_list_after_a_sale() {
    let f = Fixture::new(2_500);
    let c = f.client();
    let members: Vec<_> = (1..=5).map(|i| (f.holder(), i * SHARE_UNIT)).collect();
    let list = RecordList::new(&f.env, &members);
    let seller = &members[4].0;
    let buyer = f.holder();
    let fund = f
        .env
        .register_stellar_asset_contract_v2(f.manager.clone())
        .address();
    token::StellarAssetClient::new(&f.env, &fund).mint(&seller.address(), &members[4].1);
    assert_eq!(list.declare(&c, 3), 0);
    f.assert_cash(45, 0);
    assert_eq!(list.proof(4).len(), 1);
    assert_eq!(list.claim(&c, 0, 4), 15);
    token::TokenClient::new(&f.env, &fund).transfer(&seller.address(), &buyer, &members[4].1);
    assert_eq!(
        token::TokenClient::new(&f.env, &fund).balance(&seller.address()),
        0
    );
    assert_eq!(
        token::TokenClient::new(&f.env, &fund).balance(&buyer.address()),
        5 * SHARE_UNIT
    );

    assert_eq!(c.restate(&0, &5, &f.notice(b"corrected valuation")), 0);
    assert_eq!(
        c.try_claim(&buyer, &0, &members[4].1, &list.proof(4)),
        Err(Ok(Error::BadProof.into()))
    );
    assert_eq!(c.collect(&buyer), 0);
    assert_eq!(c.collect(seller), 10);
    assert_eq!(f.balance(&buyer.address()), 0);
    assert_eq!(f.balance(&seller.address()), 25);
    assert_eq!(c.holding(seller, &0), 5 * SHARE_UNIT);
    assert_eq!(c.holding(&buyer, &0), 0);
    assert_eq!(c.record(&0).claimed_shares, 5 * SHARE_UNIT);
    f.assert_cash(50, 0);
}

#[test]
fn invariant_2_early_and_late_claims_differ_only_by_rounding() {
    let f = Fixture::new(2_500);
    let c = f.client();
    let early = f.holder();
    let late = f.holder();
    let shares = SHARE_UNIT / 2 + 1;
    let list = RecordList::new(&f.env, &[(early.clone(), shares), (late.clone(), shares)]);
    assert_eq!(list.declare(&c, 3), 0);
    f.assert_cash(4, 0);
    let initial = list.claim(&c, 0, 0);
    assert_eq!(initial, 1);
    assert_eq!(c.restate(&0, &6, &f.notice(b"first increase")), 0);
    f.assert_cash(7, 0);
    assert_eq!(c.restate(&0, &9, &f.notice(b"second increase")), 1);
    f.assert_cash(11, 0);
    let correction = c.collect(&early);
    let late_payment = list.claim(&c, 0, 1);
    assert_eq!((correction, late_payment), (2, 4));
    assert!((initial + correction - late_payment).abs() <= i128::from(c.counts().entries));
    f.assert_account(&early, 0, 0, 2);
    f.assert_account(&late, 0, 0, 2);
    f.assert_cash(5, 0);
}

#[test]
fn invariant_3_recovery_only_reduces_later_payments_at_the_configured_cap() {
    for bps in [0, 2_500, 10_000] {
        let f = Fixture::new(bps);
        let c = f.client();
        let holder = f.holder();
        let list = RecordList::new(&f.env, &[(holder.clone(), SHARE_UNIT)]);
        assert_eq!(list.declare(&c, 11), 0);
        assert!(list.proof(0).is_empty());
        assert_eq!(list.claim(&c, 0, 0), 11);
        f.assert_cash(0, 0);
        assert_eq!(c.restate(&0, &0, &f.notice(b"zero distribution")), 0);
        f.assert_account(&holder, 0, 11, 1);
        f.env.set_auths(&[]);
        assert_eq!(c.collect(&holder), 0);
        assert_eq!(f.balance(&holder.address()), 11);
        f.assert_cash(0, 0);

        let mut owed = 11;
        let mut released = 0;
        let mut received = 11;
        for (step, credit) in [7, 11, 31, 9].into_iter().enumerate() {
            let cap = credit * i128::from(bps) / 10_000;
            let recovered = owed.min(cap);
            let payment = credit - recovered;
            f.env.mock_all_auths();
            let actual = if step == 0 {
                assert_eq!(
                    c.restate(&0, &credit, &f.notice(b"restore distribution")),
                    1
                );
                f.assert_cash(released + credit, released);
                f.env.set_auths(&[]);
                c.collect(&holder)
            } else {
                let record = step as u32;
                assert_eq!(list.declare(&c, credit), record);
                f.assert_cash(released + credit, released);
                f.env.set_auths(&[]);
                list.claim(&c, record, 0)
            };
            assert_eq!(actual, payment, "bps {bps}, step {step}");
            assert!(actual >= credit - cap);
            owed -= recovered;
            released += recovered;
            received += payment;
            assert_eq!(f.balance(&holder.address()), received);
            f.assert_account(&holder, 0, owed, 2);
            f.assert_cash(released, released);
        }
        assert_eq!(owed, if bps == 0 { 11 } else { 0 });
        f.env.mock_all_auths();
        let recipient = Address::generate(&f.env);
        assert_eq!(c.withdraw_released(&recipient), released);
        assert_eq!(f.balance(&recipient), released);
        f.assert_cash(0, 0);
    }
}

#[test]
fn invariant_4_cash_backs_pending_credits_releases_and_unclaimed_shares() {
    let f = Fixture::new(2_500);
    let c = f.client();
    let first = f.holder();
    let second = f.holder();
    let list = RecordList::new(
        &f.env,
        &[(first.clone(), SHARE_UNIT), (second.clone(), SHARE_UNIT)],
    );
    assert_eq!(list.declare(&c, 100), 0);
    f.assert_cash(200, 0);
    assert_eq!(list.claim(&c, 0, 0), 100);
    f.assert_cash(100, 0);

    assert_eq!(c.restate(&0, &140, &f.notice(b"increase")), 0);
    f.assert_cash(180, 0);
    f.assert_account(&first, 40, 0, 1);
    assert!(f.balance(&f.contract) >= 40 + 140);
    assert_eq!(c.restate(&0, &110, &f.notice(b"partial reversal")), 1);
    f.assert_cash(180, 30);
    f.assert_account(&first, 10, 0, 2);
    assert!(f.balance(&f.contract) >= 10 + c.released() + 110);

    assert_eq!(c.collect(&first), 10);
    f.assert_cash(170, 60);
    f.assert_account(&first, 0, 0, 2);
    assert_eq!(c.withdraw_released(&f.manager), 60);
    f.assert_cash(110, 0);
    assert_eq!(list.claim(&c, 0, 1), 110);
    f.assert_cash(0, 0);
    assert_eq!(f.balance(&first.address()), 110);
    assert_eq!(f.balance(&second.address()), 110);
}

#[test]
fn invariant_5_withdrawals_exclude_unclaimed_cash_and_rounding_residue() {
    let f = Fixture::new(2_500);
    let c = f.client();
    let first = f.holder();
    let second = f.holder();
    let recipient = Address::generate(&f.env);
    let list = RecordList::new(
        &f.env,
        &[
            (first.clone(), SHARE_UNIT / 2),
            (second, SHARE_UNIT / 2 + 1),
        ],
    );
    assert_eq!(list.declare(&c, 7), 0);
    assert_eq!(f.balance(&f.manager), MANAGER_FUNDS - 8);
    f.assert_cash(8, 0);
    assert_eq!(c.withdraw_released(&recipient), 0);
    f.assert_cash(8, 0);
    assert_eq!(list.claim(&c, 0, 0), 3);
    f.assert_cash(5, 0);
    assert_eq!(c.restate(&0, &4, &f.notice(b"smaller payment")), 0);
    assert_eq!(f.balance(&f.manager), MANAGER_FUNDS - 8);
    f.assert_cash(5, 1);
    assert_eq!(c.collect(&first), 0);
    f.assert_account(&first, 0, 1, 1);
    f.assert_cash(5, 1);
    assert_eq!(c.withdraw_released(&recipient), 1);
    f.assert_cash(4, 0);
    assert_eq!(list.claim(&c, 0, 1), 2);
    f.assert_cash(2, 0);
    assert_eq!(c.withdraw_released(&recipient), 0);
    f.assert_cash(2, 0);
    assert_eq!(f.balance(&recipient), 1);
}

#[test]
fn invariant_6_claims_bind_record_holder_shares_and_muxed_id() {
    let f = Fixture::new(2_500);
    let c = f.client();
    let broker = Address::generate(&f.env);
    let first = MuxedAddress::new(&broker, 0);
    let second_id = 0x0123_4567_89ab_cdef;
    let second = MuxedAddress::new(&broker, second_id);
    let bare = MuxedAddress::from(broker.clone());
    let outsider = f.holder();
    let members: Vec<_> = [
        (first.clone(), 2 * SHARE_UNIT),
        (second.clone(), SHARE_UNIT),
    ]
    .into_iter()
    .chain((2..17).map(|i| (f.holder(), i * SHARE_UNIT)))
    .collect();
    let large = RecordList::new(&f.env, &members);
    let other = RecordList::new(
        &f.env,
        &[
            (first.clone(), 2 * SHARE_UNIT),
            (outsider.clone(), SHARE_UNIT),
        ],
    );
    assert_eq!(large.declare(&c, 5), 0);
    assert_eq!(other.declare(&c, 5), 1);
    assert_eq!(large.proof(0).len(), 5);
    assert_eq!(large.proof(16).len(), 1);
    for (holder, shares, proof) in [
        (&outsider, 2 * SHARE_UNIT, large.proof(0)),
        (&bare, 2 * SHARE_UNIT, large.proof(0)),
        (&second, 2 * SHARE_UNIT, large.proof(0)),
        (&first, SHARE_UNIT, large.proof(0)),
        (&first, 2 * SHARE_UNIT, other.proof(0)),
    ] {
        assert_eq!(
            c.try_claim(holder, &0, &shares, &proof),
            Err(Ok(Error::BadProof.into()))
        );
    }
    assert_eq!(
        c.try_claim(&first, &1, &(2 * SHARE_UNIT), &large.proof(0)),
        Err(Ok(Error::BadProof.into()))
    );
    assert_eq!(c.record(&0).claimed_shares, 0);
    assert_eq!(c.record(&1).claimed_shares, 0);
    assert_eq!(f.balance(&broker), 0);
    let funding = (large.total() + other.total()) * 5 / SHARE_UNIT;
    f.assert_cash(funding, 0);

    assert_eq!(large.claim(&c, 0, 0), 10);
    f.assert_muxed_transfer(&broker, 0, 10);
    assert_eq!(
        c.try_claim(&first, &0, &(2 * SHARE_UNIT), &large.proof(0)),
        Err(Ok(Error::AlreadyClaimed.into()))
    );
    assert_eq!(large.claim(&c, 0, 16), 80);
    f.assert_cash(funding - 90, 0);

    assert_eq!(c.restate(&0, &3, &f.notice(b"decrease")), 0);
    let released = (large.total() - 18 * SHARE_UNIT) * 2 / SHARE_UNIT;
    f.assert_cash(funding - 90, released);
    assert_eq!(large.claim(&c, 0, 1), 3);
    f.assert_muxed_transfer(&broker, second_id, 3);
    assert_eq!(c.holding(&first, &0), 2 * SHARE_UNIT);
    assert_eq!(c.holding(&second, &0), SHARE_UNIT);
    assert_eq!(c.holding(&bare, &0), 0);
    f.assert_account(&first, 0, 4, 1);
    f.assert_account(&second, 0, 0, 1);
    f.assert_cash(funding - 93, released);

    assert_eq!(c.restate(&0, &5, &f.notice(b"restore")), 1);
    let refunding = large.total() * 2 / SHARE_UNIT;
    f.assert_cash(funding - 93 + refunding, released);
    assert_eq!(c.collect(&first), 3);
    f.assert_muxed_transfer(&broker, 0, 3);
    f.assert_account(&first, 0, 3, 2);
    f.assert_cash(funding - 96 + refunding, released + 1);
    assert_eq!(c.collect(&second), 2);
    f.assert_muxed_transfer(&broker, second_id, 2);
    f.assert_account(&second, 0, 0, 2);
    assert_eq!(c.record(&0).claimed_shares, 19 * SHARE_UNIT);
    assert_eq!(f.balance(&broker), 18);
    f.assert_cash(funding - 98 + refunding, released + 1);
}

#[test]
fn invariant_7_rate_history_and_notices_are_append_only() {
    let f = Fixture::new(2_500);
    let c = f.client();
    let config = c.config();
    assert_eq!(UNIT, SHARE_UNIT);
    assert_eq!(MAX_WALK, WALK_LIMIT);
    assert_eq!(
        (config.manager, config.cash, config.recoup_bps),
        (f.manager.clone(), f.cash.clone(), 2_500)
    );
    assert_eq!((c.counts().records, c.counts().entries), (0, 0));
    let a = RecordList::new(&f.env, &[(f.holder(), SHARE_UNIT)]);
    let b = RecordList::new(&f.env, &[(f.holder(), 2 * SHARE_UNIT)]);
    assert_eq!(a.declare(&c, 4), 0);
    assert_eq!(b.declare(&c, 9), 1);
    f.assert_cash(22, 0);
    let changes = [
        (0, 4, 6, f.notice(b"corrected day count")),
        (1, 9, 0, f.notice(b"distribution cancelled")),
        (0, 6, 1, f.notice(b"corrected fee")),
        (1, 0, 5, f.notice(b"distribution restored")),
    ];
    for (i, (record, _, new, notice)) in changes.iter().enumerate() {
        assert_eq!(c.restate(record, new, notice), i as u32);
        assert_eq!((c.counts().records, c.counts().entries), (2, i as u32 + 1));
        for (j, (expected_record, old, new, notice)) in changes[..=i].iter().enumerate() {
            let entry = c.entry(&(j as u32));
            assert_eq!(
                (entry.record, entry.old_rate, entry.new_rate, &entry.notice),
                (*expected_record, *old, *new, notice)
            );
        }
        let (cash, released) = [(24, 0), (24, 18), (24, 23), (34, 23)][i];
        f.assert_cash(cash, released);
    }
    for (i, (list, rate)) in [(&a, 1), (&b, 5)].into_iter().enumerate() {
        let record = c.record(&(i as u32));
        assert_eq!(
            (
                &record.root,
                record.total_shares,
                record.rate,
                record.claimed_shares
            ),
            (list.root(), list.total(), rate, 0)
        );
    }
}

#[test]
fn invariant_8_permissionless_collect_pays_the_holder_once() {
    let f = Fixture::new(2_500);
    let c = f.client();
    let holder = f.holder();
    let stranger = f.holder();
    let list = RecordList::new(&f.env, &[(holder.clone(), SHARE_UNIT)]);
    assert_eq!(list.declare(&c, 3), 0);
    f.env.set_auths(&[]);
    assert_eq!(list.claim(&c, 0, 0), 3);
    assert!(f.env.auths().is_empty());
    f.env.mock_all_auths();
    assert_eq!(c.restate(&0, &8, &f.notice(b"additional payment")), 0);

    f.env.set_auths(&[]);
    assert_eq!(c.collect(&holder), 5);
    assert!(f.env.auths().is_empty());
    assert_eq!(f.balance(&holder.address()), 8);
    assert_eq!(f.balance(&stranger.address()), 0);
    assert_eq!(c.collect(&holder), 0);
    assert_eq!(f.balance(&holder.address()), 8);
    assert_eq!(f.balance(&stranger.address()), 0);
    f.assert_account(&holder, 0, 0, 1);
    f.assert_cash(0, 0);
}

#[test]
fn a_claim_at_zero_rate_keeps_its_shares_for_a_later_correction() {
    let f = Fixture::new(2_500);
    let c = f.client();
    let holder = f.holder();
    let list = RecordList::new(&f.env, &[(holder.clone(), SHARE_UNIT)]);
    assert_eq!(list.declare(&c, 6), 0);
    f.assert_cash(6, 0);
    assert_eq!(c.restate(&0, &0, &f.notice(b"cancel distribution")), 0);
    f.assert_cash(6, 6);
    assert_eq!(list.claim(&c, 0, 0), 0);
    assert_eq!(c.holding(&holder, &0), SHARE_UNIT);
    assert_eq!(c.record(&0).claimed_shares, SHARE_UNIT);
    f.assert_account(&holder, 0, 0, 1);
    f.assert_cash(6, 6);
    assert_eq!(c.restate(&0, &4, &f.notice(b"reinstate distribution")), 1);
    f.assert_cash(10, 6);
    assert_eq!(c.collect(&holder), 4);
    assert_eq!(f.balance(&holder.address()), 4);
    f.assert_cash(6, 6);
}

#[test]
fn constructor_bounds_and_bad_config() {
    for bps in [0, 10_000] {
        let f = Fixture::new(bps);
        let config = f.client().config();
        assert_eq!(
            (config.manager, config.cash, config.recoup_bps),
            (f.manager, f.cash, bps)
        );
    }

    let f = Fixture::new(0);
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        f.env
            .register(RecordTrueup, (&f.manager, &f.cash, 10_001u32))
    }))
    .expect_err("an out-of-range recovery limit must fail deployment");
    let diagnostic = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .expect("registration failure should include a host diagnostic");
    let expected: soroban_sdk::Error = Error::BadConfig.into();
    // The host masks constructor errors at the boundary and logs the original code.
    assert!(
        diagnostic.contains("constructor invocation has failed with error"),
        "{diagnostic}"
    );
    assert!(
        diagnostic.contains(&format!("{expected:?}")),
        "{diagnostic}"
    );
}

#[test]
fn rejects_bad_amounts_missing_indices_and_unchanged_rates() {
    let f = Fixture::new(0);
    let c = f.client();
    let holder = f.holder();
    let invalid = RecordList::new(&f.env, &[(holder.clone(), 0), (holder.clone(), -1)]);
    for (total, rate) in [(0, 5), (-1, 5), (SHARE_UNIT, 0), (SHARE_UNIT, -1)] {
        assert_eq!(
            c.try_declare(invalid.root(), &total, &rate),
            Err(Ok(Error::BadAmount.into()))
        );
    }
    assert_eq!(c.counts().records, 0);
    assert_eq!(f.balance(&f.manager), MANAGER_FUNDS);
    f.assert_cash(0, 0);
    assert!(matches!(c.try_record(&0), Err(Ok(e)) if e == Error::NoSuchRecord.into()));
    assert!(matches!(c.try_entry(&0), Err(Ok(e)) if e == Error::NoSuchEntry.into()));
    let notice = f.notice(b"invalid change");
    assert_eq!(
        c.try_restate(&0, &3, &notice),
        Err(Ok(Error::NoSuchRecord.into()))
    );
    assert_eq!(
        c.try_claim(&holder, &0, &SHARE_UNIT, &SVec::new(&f.env)),
        Err(Ok(Error::NoSuchRecord.into()))
    );

    assert_eq!(c.declare(invalid.root(), &SHARE_UNIT, &5), 0);
    assert_eq!(
        c.try_claim(&holder, &0, &0, &invalid.proof(0)),
        Err(Ok(Error::BadAmount.into()))
    );
    assert_eq!(
        c.try_claim(&holder, &0, &-1, &invalid.proof(1)),
        Err(Ok(Error::BadAmount.into()))
    );
    assert_eq!(
        c.try_restate(&0, &-1, &notice),
        Err(Ok(Error::BadAmount.into()))
    );
    assert_eq!(
        c.try_restate(&0, &5, &notice),
        Err(Ok(Error::SameRate.into()))
    );
    assert_eq!((c.counts().records, c.counts().entries), (1, 0));
    let record = c.record(&0);
    assert_eq!((record.rate, record.claimed_shares), (5, 0));
    assert_eq!(c.holding(&holder, &0), 0);
    assert_eq!(f.balance(&holder.address()), 0);
    f.assert_cash(5, 0);
}

#[test]
fn valid_merkle_leaves_cannot_overclaim_the_declared_total() {
    let f = Fixture::new(0);
    let c = f.client();
    let first = f.holder();
    let second = f.holder();
    let list = RecordList::new(&f.env, &[(first, SHARE_UNIT), (second.clone(), SHARE_UNIT)]);
    assert_eq!(c.declare(list.root(), &(SHARE_UNIT + 1), &5), 0);
    assert_eq!(list.claim(&c, 0, 0), 5);
    assert_eq!(
        c.try_claim(&second, &0, &SHARE_UNIT, &list.proof(1)),
        Err(Ok(Error::OverClaimed.into()))
    );
    assert_eq!(c.record(&0).claimed_shares, SHARE_UNIT);
    assert_eq!(c.holding(&second, &0), 0);
    assert_eq!(f.balance(&second.address()), 0);
    f.assert_cash(1, 0);
}

#[test]
fn forty_eight_pending_entries_require_two_collects_and_exactly_twenty_four_are_allowed() {
    let f = Fixture::new(0);
    let c = f.client();
    let stale = f.holder();
    let boundary = f.holder();
    let fresh = f.holder();
    let original = RecordList::new(
        &f.env,
        &[(stale.clone(), SHARE_UNIT), (boundary.clone(), SHARE_UNIT)],
    );
    let later = RecordList::new(
        &f.env,
        &[
            (stale.clone(), SHARE_UNIT),
            (boundary.clone(), SHARE_UNIT),
            (fresh.clone(), SHARE_UNIT),
        ],
    );
    assert_eq!(original.declare(&c, 1), 0);
    assert_eq!(later.declare(&c, 4), 1);
    assert_eq!(original.claim(&c, 0, 0), 1);
    assert_eq!(original.claim(&c, 0, 1), 1);
    for i in 0..2 * WALK_LIMIT {
        assert_eq!(
            c.restate(&0, &(2 + i128::from(i)), &f.notice(&i.to_be_bytes())),
            i
        );
        f.assert_cash(12 + 2 * i128::from(i + 1), 0);
    }
    let page = i128::from(WALK_LIMIT);
    f.assert_account(&stale, page, 0, WALK_LIMIT);
    f.assert_account(&stale, page, 0, WALK_LIMIT);
    assert_eq!(
        c.try_claim(&stale, &1, &SHARE_UNIT, &later.proof(0)),
        Err(Ok(Error::TooFarBehind.into()))
    );
    assert_eq!(c.record(&1).claimed_shares, 0);
    assert_eq!(c.holding(&stale, &1), 0);
    f.assert_cash(108, 0);

    assert_eq!(later.claim(&c, 1, 2), 4);
    f.assert_account(&fresh, 0, 0, 48);
    f.assert_cash(104, 0);
    assert_eq!(c.collect(&stale), page);
    f.assert_account(&stale, page, 0, 48);
    f.assert_cash(80, 0);
    assert_eq!(c.collect(&stale), page);
    f.assert_account(&stale, 0, 0, 48);
    f.assert_cash(56, 0);
    assert_eq!(later.claim(&c, 1, 0), 4);
    f.assert_cash(52, 0);

    assert_eq!(c.collect(&boundary), page);
    f.assert_cash(28, 0);
    assert_eq!(later.claim(&c, 1, 1), page + 4);
    f.assert_account(&boundary, 0, 0, 48);
    assert_eq!(c.collect(&stale), 0);
    f.assert_cash(0, 0);
}

#[test]
fn only_manager_authorization_can_declare_restate_and_withdraw() {
    let f = Fixture::setup(2_500, false);
    let c = f.client();
    let outsider = Address::generate(&f.env);
    let list = RecordList::new(&f.env, &[(f.holder(), SHARE_UNIT)]);
    let declare_args: SVec<Val> = (list.root(), SHARE_UNIT, 7i128).into_val(&f.env);
    let contract_as_recipient = MuxedAddress::from(f.contract.clone());

    f.env.mock_auths(&[MockAuth {
        address: &outsider,
        invoke: &MockAuthInvoke {
            contract: &f.contract,
            fn_name: "declare",
            args: declare_args.clone(),
            sub_invokes: &[],
        },
    }]);
    assert!(c.try_declare(list.root(), &SHARE_UNIT, &7).is_err());
    assert_eq!(c.counts().records, 0);
    f.assert_cash(0, 0);
    f.env.mock_auths(&[MockAuth {
        address: &f.manager,
        invoke: &MockAuthInvoke {
            contract: &f.contract,
            fn_name: "declare",
            args: declare_args,
            sub_invokes: &[MockAuthInvoke {
                contract: &f.cash,
                fn_name: "transfer",
                args: (&f.manager, &contract_as_recipient, 7i128).into_val(&f.env),
                sub_invokes: &[],
            }],
        },
    }]);
    assert_eq!(list.declare(&c, 7), 0);
    assert_eq!(
        f.env
            .auths()
            .iter()
            .map(|(address, _)| address)
            .collect::<Vec<_>>(),
        vec![&f.manager]
    );
    f.assert_cash(7, 0);

    let notice = f.notice(b"authorized reduction");
    f.env.set_auths(&[]);
    assert!(c.try_restate(&0, &3, &notice).is_err());
    assert_eq!((c.record(&0).rate, c.counts().entries), (7, 0));
    f.assert_cash(7, 0);
    f.env.mock_auths(&[MockAuth {
        address: &f.manager,
        invoke: &MockAuthInvoke {
            contract: &f.contract,
            fn_name: "restate",
            args: (0u32, 3i128, &notice).into_val(&f.env),
            sub_invokes: &[],
        },
    }]);
    assert_eq!(c.restate(&0, &3, &notice), 0);
    assert_eq!(c.entry(&0).notice, notice);
    f.assert_cash(7, 4);

    f.env.mock_auths(&[MockAuth {
        address: &outsider,
        invoke: &MockAuthInvoke {
            contract: &f.contract,
            fn_name: "withdraw_released",
            args: (&outsider,).into_val(&f.env),
            sub_invokes: &[],
        },
    }]);
    assert!(c.try_withdraw_released(&outsider).is_err());
    assert_eq!(f.balance(&outsider), 0);
    f.assert_cash(7, 4);
    f.env.mock_auths(&[MockAuth {
        address: &f.manager,
        invoke: &MockAuthInvoke {
            contract: &f.contract,
            fn_name: "withdraw_released",
            args: (&outsider,).into_val(&f.env),
            sub_invokes: &[],
        },
    }]);
    assert_eq!(c.withdraw_released(&outsider), 4);
    assert_eq!(f.balance(&outsider), 4);
    f.assert_cash(3, 0);
}

const MODEL_HOLDERS: usize = 5;

#[derive(Clone, Copy, Default)]
struct ModelAccount {
    accrued: i128,
    owed: i128,
    next: usize,
}

impl ModelAccount {
    fn credit(&mut self, credit: i128, bps: i128) -> i128 {
        let recovered = self.owed.min(credit * bps / 10_000);
        self.owed -= recovered;
        self.accrued += credit - recovered;
        recovered
    }
}

struct ModelRecord {
    shares: i128,
    rate: i128,
    holdings: [i128; MODEL_HOLDERS],
}

#[derive(Default)]
struct Model {
    bps: i128,
    records: Vec<ModelRecord>,
    changes: Vec<(usize, i128)>,
    accounts: [Option<ModelAccount>; MODEL_HOLDERS],
    released: i128,
    cash: i128,
}

fn funding(shares: i128, rate: i128) -> i128 {
    (shares * rate + SHARE_UNIT - 1) / SHARE_UNIT
}

impl Model {
    fn declare(&mut self, shares: i128, rate: i128) {
        self.cash += funding(shares, rate);
        self.records.push(ModelRecord {
            shares,
            rate,
            holdings: [0; MODEL_HOLDERS],
        });
    }

    fn restate(&mut self, record: usize, new_rate: i128) {
        let row = &mut self.records[record];
        let delta = new_rate - row.rate;
        if delta > 0 {
            self.cash += funding(row.shares, delta);
        } else {
            let unclaimed = row.shares - row.holdings.iter().sum::<i128>();
            self.released += unclaimed * -delta / SHARE_UNIT;
        }
        row.rate = new_rate;
        self.changes.push((record, delta));
    }

    fn preview(&self, holder: usize) -> (ModelAccount, i128) {
        let mut account = self.accounts[holder].unwrap_or_default();
        let stop = self.changes.len().min(account.next + WALK_LIMIT as usize);
        let mut release = 0;
        for &(record, delta) in &self.changes[account.next..stop] {
            let correction = self.records[record].holdings[holder] * delta.abs() / SHARE_UNIT;
            if delta > 0 {
                release += account.credit(correction, self.bps);
            } else {
                let taken = account.accrued.min(correction);
                account.accrued -= taken;
                account.owed += correction - taken;
                release += taken;
            }
        }
        account.next = stop;
        (account, release)
    }

    fn pay(&mut self, holder: usize, mut account: ModelAccount, release: i128) -> i128 {
        let payment = std::mem::take(&mut account.accrued);
        self.released += release;
        self.cash -= payment;
        self.accounts[holder] = Some(account);
        payment
    }

    fn claim(&mut self, holder: usize, record: usize, shares: i128) -> Result<i128, Error> {
        if self.records[record].holdings[holder] != 0 {
            return Err(Error::AlreadyClaimed);
        }
        let (mut account, mut release) = if self.accounts[holder].is_some() {
            self.preview(holder)
        } else {
            (
                ModelAccount {
                    next: self.changes.len(),
                    ..ModelAccount::default()
                },
                0,
            )
        };
        let row = &mut self.records[record];
        row.holdings[holder] = shares;
        release += account.credit(shares * row.rate / SHARE_UNIT, self.bps);
        Ok(self.pay(holder, account, release))
    }

    fn collect(&mut self, holder: usize) -> i128 {
        let (account, release) = self.preview(holder);
        self.pay(holder, account, release)
    }

    fn withdraw(&mut self) -> i128 {
        let amount = std::mem::take(&mut self.released);
        self.cash -= amount;
        amount
    }

    fn unclaimed_reserve(&self) -> i128 {
        self.records
            .iter()
            .map(|row| (row.shares - row.holdings.iter().sum::<i128>()) * row.rate / SHARE_UNIT)
            .sum()
    }
}

#[derive(Clone, Debug)]
enum Operation {
    Claim(usize, usize),
    Restate(usize, i128),
    Collect(usize),
    Withdraw,
}

fn operations() -> impl Strategy<Value = Vec<Operation>> {
    let operation = prop_oneof![
        4 => (0usize..12, 0usize..15).prop_map(|(r, m)| Operation::Claim(r, m)),
        4 => (0usize..12, 0i128..50).prop_map(|(r, rate)| Operation::Restate(r, rate)),
        3 => (0usize..MODEL_HOLDERS).prop_map(Operation::Collect),
        2 => Just(Operation::Withdraw),
    ];
    // The separate long-log test exercises pagination. These sequences keep the
    // complete log within one walk, so every pending credit is visible to the oracle.
    proptest::collection::vec(operation, 20..=WALK_LIMIT as usize)
}

fn record_lists() -> impl Strategy<Value = Vec<(i128, usize, Vec<i128>)>> {
    proptest::collection::vec(
        (
            1i128..50,
            0usize..MODEL_HOLDERS,
            proptest::collection::vec(1i128..24, 1..=MODEL_HOLDERS),
        ),
        2..=4,
    )
}

fn compare_model(
    f: &Fixture,
    model: &Model,
    holders: &[MuxedAddress; MODEL_HOLDERS],
) -> Result<(), proptest::test_runner::TestCaseError> {
    let c = f.client();
    let mut accrued = 0;
    for (index, holder) in holders.iter().enumerate() {
        let actual = c.account(holder);
        let (expected, _) = model.preview(index);
        prop_assert_eq!(
            (actual.accrued, actual.owed),
            (expected.accrued, expected.owed),
            "holder {}",
            index
        );
        if model.accounts[index].is_some() {
            prop_assert_eq!(actual.next_entry, expected.next as u32, "holder {}", index);
        }
        accrued += actual.accrued;
    }
    let released = c.released();
    let cash = f.balance(&f.contract);
    prop_assert_eq!(released, model.released);
    prop_assert_eq!(cash, model.cash);
    let reserve = model.unclaimed_reserve();
    prop_assert!(
        cash >= accrued + released + reserve,
        "cash {} cannot cover accrued {} + released {} + unclaimed {}",
        cash,
        accrued,
        released,
        reserve,
    );
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 48,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn random_accounting_matches_the_model_and_preserves_solvency(
        bps in prop_oneof![Just(0u32), Just(2_500u32), Just(10_000u32), 0u32..=10_000],
        inputs in record_lists(),
        steps in operations(),
    ) {
        let f = Fixture::new(bps);
        let c = f.client();
        let holders: [MuxedAddress; MODEL_HOLDERS] = std::array::from_fn(|_| f.holder());
        let recipient = Address::generate(&f.env);
        let mut withdrawn = 0;
        let mut model = Model { bps: i128::from(bps), ..Model::default() };
        let mut lists = Vec::new();
        compare_model(&f, &model, &holders)?;
        for (rate, start, sizes) in inputs {
            let members: Vec<_> = sizes.into_iter().enumerate().map(|(offset, size)| {
                (holders[(start + offset) % MODEL_HOLDERS].clone(), size * SHARE_UNIT / 7 + 1)
            }).collect();
            let list = RecordList::new(&f.env, &members);
            prop_assert_eq!(list.declare(&c, rate), lists.len() as u32);
            model.declare(list.total(), rate);
            lists.push((start, list));
            compare_model(&f, &model, &holders)?;
        }
        for (step, operation) in steps.into_iter().enumerate() {
            match operation {
                Operation::Claim(record, member) => {
                    let record = record % lists.len();
                    let (start, list) = &lists[record];
                    let member = member % list.members.len();
                    let holder_index = (start + member) % MODEL_HOLDERS;
                    let (holder, shares) = &list.members[member];
                    let expected = model.claim(holder_index, record, *shares)
                        .map(Ok).map_err(|e| Ok(e.into()));
                    prop_assert_eq!(c.try_claim(holder, &(record as u32), shares, &list.proof(member)), expected);
                }
                Operation::Restate(record, rate) => {
                    let record = record % lists.len();
                    let notice = f.notice(&(step as u32).to_be_bytes());
                    if rate == model.records[record].rate {
                        prop_assert_eq!(c.try_restate(&(record as u32), &rate, &notice), Err(Ok(Error::SameRate.into())));
                    } else {
                        prop_assert_eq!(c.restate(&(record as u32), &rate, &notice), model.changes.len() as u32);
                        model.restate(record, rate);
                    }
                }
                Operation::Collect(holder) => {
                    prop_assert_eq!(c.collect(&holders[holder]), model.collect(holder));
                }
                Operation::Withdraw => {
                    let expected = model.withdraw();
                    prop_assert_eq!(c.withdraw_released(&recipient), expected);
                    withdrawn += expected;
                    prop_assert_eq!(f.balance(&recipient), withdrawn);
                }
            }
            compare_model(&f, &model, &holders)?;
        }
    }
}
