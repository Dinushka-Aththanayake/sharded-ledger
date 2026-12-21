//! Property tests for the ledger state machine (step 1).
//!
//! Every test runs on random scenarios that are biased toward trouble:
//! a tiny id range, reused keys, amounts at the exact edges of a balance,
//! huge balances near u64::MAX, self-transfers, unknown accounts and retries.
//!
//! Invariants from docs/12-week-plan.md checked here:
//!
//! 1. Total money never changes: `total_never_changes`.
//! 2. No balance ever goes below zero: `no_balance_goes_below_zero`.
//! 3. Every transfer is applied exactly once or not at all:
//!    `each_transfer_moves_money_once_or_not_at_all`, `retries_change_nothing`.
//!
//! Plus determinism (`same_log_gives_identical_ledgers`), the single-node
//! groundwork for invariant 4, and `ledger_matches_model`, which checks the
//! exact rules (outcomes and balances) that the invariants cannot pin down.
//! Invariants 4 (replicas) and 5 (hot-account quotas) come in later weeks.

use std::collections::{BTreeMap, BTreeSet};

use ledger_core::{AccountId, IdempotencyKey, Ledger, Model, Outcome, Transfer};
use proptest::prelude::*;
use proptest::sample::Index;
use proptest::strategy::ValueTree;
use proptest::test_runner::{FileFailurePersistence, TestRunner};

// ---------------------------------------------------------------------------
// Generators
// ---------------------------------------------------------------------------

/// Accounts are 1..=n with n in 2..=5. Ids 0 and MAX_ID never exist.
/// Balances are checked for every id in 0..=MAX_ID.
const MAX_ID: u64 = 6;

/// Which account a transfer names.
///
/// Mostly a real account: picking ids uniformly from 0..=6 made 50% of all
/// outcomes UnknownAccount and only 5.9% Applied. Random u64 ids would be even
/// worse (almost never a real account): the "weak generator" trap. Picking
/// among only n real accounts also makes from == to common (1 in n).
#[derive(Clone, Copy, Debug)]
enum IdSpec {
    Real(Index),
    /// Id 0 (false) or MAX_ID (true): never an account.
    Unknown(bool),
}

/// Which idempotency key a new transfer uses.
///
/// Not "random key from a small range": with 40 keys and 200 transfers, every
/// transfer after the first ~40 was a KeyConflict (56% of all outcomes), so
/// long histories almost never moved money. Fresh keys by default, plus an
/// explicit "reuse an earlier key" choice, keeps conflicts common but not
/// dominant.
#[derive(Clone, Copy, Debug)]
enum KeySpec {
    Fresh,
    /// Reuse the key of an earlier transfer, with new contents. Usually a
    /// KeyConflict; occasionally the contents match and it is a plain retry.
    ReuseEarlier(Index),
}

/// How to choose an amount. Resolved against the sender's balance at the
/// moment of the transfer, so "exactly the balance" really is exact.
#[derive(Clone, Copy, Debug)]
enum AmountSpec {
    Zero,
    Small(u64),
    ExactBalance,
    BalancePlusOne,
    Huge,
}

#[derive(Clone, Copy, Debug)]
enum OpSpec {
    New {
        key: KeySpec,
        from: IdSpec,
        to: IdSpec,
        amount: AmountSpec,
    },
    /// Send an earlier transfer again, byte for byte (a client retry).
    RetryEarlier(Index),
}

/// A concrete test input: a genesis list and the exact transfers to apply.
#[derive(Clone, Debug)]
struct Scenario {
    genesis: Vec<(AccountId, u64)>,
    transfers: Vec<Transfer>,
}

fn balance_strategy() -> impl Strategy<Value = u64> {
    prop_oneof![
        Just(0u64),
        1..=1_000u64,
        // u64::MAX is divisible by 5, so five of these can add up to exactly
        // u64::MAX: all money can pile into one account and test the
        // "receiver add cannot overflow" argument at its very edge.
        (u64::MAX / 5 - 1_000)..=(u64::MAX / 5),
    ]
}

fn genesis_strategy() -> impl Strategy<Value = Vec<(AccountId, u64)>> {
    prop::collection::vec(balance_strategy(), 2..=5).prop_map(|balances| {
        balances
            .into_iter()
            .zip(1..)
            .map(|(balance, id)| (AccountId(id), balance))
            .collect()
    })
}

fn amount_strategy() -> impl Strategy<Value = AmountSpec> {
    prop_oneof![
        1 => Just(AmountSpec::Zero),
        4 => (1..=500u64).prop_map(AmountSpec::Small),
        2 => Just(AmountSpec::ExactBalance),
        2 => Just(AmountSpec::BalancePlusOne),
        1 => Just(AmountSpec::Huge),
    ]
}

fn id_strategy() -> impl Strategy<Value = IdSpec> {
    prop_oneof![
        9 => any::<Index>().prop_map(IdSpec::Real),
        1 => any::<bool>().prop_map(IdSpec::Unknown),
    ]
}

fn key_strategy() -> impl Strategy<Value = KeySpec> {
    prop_oneof![
        6 => Just(KeySpec::Fresh),
        1 => any::<Index>().prop_map(KeySpec::ReuseEarlier),
    ]
}

fn op_strategy() -> impl Strategy<Value = OpSpec> {
    prop_oneof![
        4 => (key_strategy(), id_strategy(), id_strategy(), amount_strategy())
            .prop_map(|(key, from, to, amount)| OpSpec::New { key, from, to, amount }),
        1 => any::<Index>().prop_map(OpSpec::RetryEarlier),
    ]
}

fn scenario_strategy() -> impl Strategy<Value = Scenario> {
    (
        genesis_strategy(),
        prop::collection::vec(op_strategy(), 0..=200),
    )
        .prop_map(|(genesis, ops)| resolve(genesis, &ops))
}

/// Turn op specs into concrete transfers. Uses the model to know the sender's
/// current balance. Deterministic: the same specs always give the same list.
fn resolve(genesis: Vec<(AccountId, u64)>, ops: &[OpSpec]) -> Scenario {
    let mut model = Model::new(&genesis);
    let mut transfers: Vec<Transfer> = Vec::with_capacity(ops.len());
    let mut next_fresh_key: u128 = 0;
    let account = |spec: IdSpec| match spec {
        IdSpec::Real(i) => genesis[i.index(genesis.len())].0,
        IdSpec::Unknown(high) => AccountId(if high { MAX_ID } else { 0 }),
    };
    for op in ops {
        let t = match *op {
            OpSpec::New {
                key,
                from,
                to,
                amount,
            } => {
                let (from, to) = (account(from), account(to));
                // Unknown sender: any amount will do, it is rejected anyway.
                let balance = model.balance(from).unwrap_or(100);
                let amount = match amount {
                    AmountSpec::Zero => 0,
                    AmountSpec::Small(a) => a,
                    AmountSpec::ExactBalance => balance,
                    // Saturates only if balance == u64::MAX (whole supply in
                    // one account); then it is just "exact balance" again.
                    AmountSpec::BalancePlusOne => balance.saturating_add(1),
                    AmountSpec::Huge => u64::MAX,
                };
                let key = match key {
                    KeySpec::ReuseEarlier(i) if !transfers.is_empty() => {
                        transfers[i.index(transfers.len())].key
                    }
                    _ => {
                        next_fresh_key += 1;
                        IdempotencyKey(next_fresh_key)
                    }
                };
                Transfer {
                    key,
                    from,
                    to,
                    amount,
                }
            }
            OpSpec::RetryEarlier(i) => {
                if transfers.is_empty() {
                    continue;
                }
                transfers[i.index(transfers.len())]
            }
        };
        model.apply(&t);
        transfers.push(t);
    }
    Scenario { genesis, transfers }
}

fn all_ids() -> impl Iterator<Item = AccountId> {
    (0..=MAX_ID).map(AccountId)
}

/// Log indexes start at 1 (0 means genesis).
fn indexed(transfers: &[Transfer]) -> impl Iterator<Item = (u64, &Transfer)> {
    (1..).zip(transfers)
}

// ---------------------------------------------------------------------------
// Properties
// ---------------------------------------------------------------------------

proptest! {
    // Save failing cases to crates/ledger-core/proptest-regressions/ (tests run
    // with the package root as working directory) and replay them first on
    // every later run. Without this, proptest finds no lib.rs above tests/ and
    // saves next to the test file instead (tests/ledger_props.proptest-regressions).
    // Both work; this keeps all saved cases in the one folder the design doc
    // says to commit.
    #![proptest_config(ProptestConfig {
        failure_persistence: Some(Box::new(
            FileFailurePersistence::Direct("proptest-regressions/ledger_props.txt"),
        )),
        ..ProptestConfig::default()
    })]

    /// The ledger agrees with the simple model on every outcome and every
    /// balance, after every single transfer (not just at the end, so the
    /// first wrong step is reported, not a symptom much later).
    #[test]
    fn ledger_matches_model(s in scenario_strategy()) {
        let mut ledger = Ledger::genesis(&s.genesis).unwrap();
        let mut model = Model::new(&s.genesis);
        for (index, t) in indexed(&s.transfers) {
            prop_assert_eq!(ledger.apply(index, t), model.apply(t), "outcome of #{}: {:?}", index, t);
            for id in all_ids() {
                prop_assert_eq!(ledger.balance(id), model.balance(id), "balance of {:?} after #{}", id, index);
            }
            prop_assert_eq!(ledger.applied_index(), index);
        }
    }

    /// Invariant 1 (conservation): money is never created or destroyed by a
    /// transfer. On its own this is a WEAK property (a do-nothing apply
    /// passes it), which is why it sits next to the stronger checks below.
    #[test]
    fn total_never_changes(s in scenario_strategy()) {
        let mut ledger = Ledger::genesis(&s.genesis).unwrap();
        let genesis_total: u128 = s.genesis.iter().map(|&(_, b)| u128::from(b)).sum();
        prop_assert_eq!(ledger.total(), genesis_total);
        for (index, t) in indexed(&s.transfers) {
            ledger.apply(index, t);
            prop_assert_eq!(ledger.total(), genesis_total, "total after #{}: {:?}", index, t);
        }
    }

    /// Invariant 2: no balance ever goes below zero.
    /// A u64 cannot hold a negative number, so this invariant breaks by
    /// WRAPAROUND instead: 0 - 1 becomes u64::MAX with `wrapping_sub`, or with
    /// a plain `-` in a release build (overflow checks are off there by
    /// default). A wrapped balance is bigger than all the money in the
    /// system, so: every balance <= genesis total, after every transfer.
    #[test]
    fn no_balance_goes_below_zero(s in scenario_strategy()) {
        let mut ledger = Ledger::genesis(&s.genesis).unwrap();
        let genesis_total: u128 = s.genesis.iter().map(|&(_, b)| u128::from(b)).sum();
        for (index, t) in indexed(&s.transfers) {
            ledger.apply(index, t);
            for id in all_ids() {
                if let Some(balance) = ledger.balance(id) {
                    prop_assert!(
                        u128::from(balance) <= genesis_total,
                        "{:?} has {} > total {} after #{}: {:?} (wrapped below zero?)",
                        id, balance, genesis_total, index, t
                    );
                }
            }
        }
    }

    /// Invariant 3: every transfer is applied exactly once or not at all.
    /// Checked per step, without the model: the first time a key is decided
    /// as Applied, `from` loses exactly `amount`, `to` gains exactly `amount`
    /// and nobody else changes. Every other entry (any rejection, any retry,
    /// any KeyConflict) changes no balance at all.
    #[test]
    fn each_transfer_moves_money_once_or_not_at_all(s in scenario_strategy()) {
        let mut ledger = Ledger::genesis(&s.genesis).unwrap();
        let mut decided: BTreeSet<IdempotencyKey> = BTreeSet::new();
        for (index, t) in indexed(&s.transfers) {
            let before: Vec<Option<u64>> = all_ids().map(|id| ledger.balance(id)).collect();
            let outcome = ledger.apply(index, t);
            let first_time = decided.insert(t.key);
            let moves = outcome == Outcome::Applied && first_time;

            for (id, before) in all_ids().zip(before) {
                // checked_*: if the ledger wrongly applied an impossible
                // transfer, `expected` becomes None and the assert says so,
                // instead of this test panicking on its own arithmetic.
                let expected = match before {
                    Some(b) if moves && id == t.from => b.checked_sub(t.amount),
                    Some(b) if moves && id == t.to => b.checked_add(t.amount),
                    unchanged => unchanged,
                };
                prop_assert_eq!(
                    ledger.balance(id), expected,
                    "{:?} after #{} ({:?}, first time: {}): {:?}",
                    id, index, outcome, first_time, t
                );
            }
        }
    }

    /// Determinism: two fresh ledgers fed the same log end in identical
    /// state (balances, seen and applied_index, via the derived PartialEq).
    /// Single-node groundwork for invariant 4: Raft makes replicas apply the
    /// same log in the same order; this is what makes that enough.
    #[test]
    fn same_log_gives_identical_ledgers(s in scenario_strategy()) {
        let mut a = Ledger::genesis(&s.genesis).unwrap();
        let mut b = Ledger::genesis(&s.genesis).unwrap();
        for (index, t) in indexed(&s.transfers) {
            prop_assert_eq!(a.apply(index, t), b.apply(index, t));
        }
        prop_assert_eq!(a, b);
    }

    /// Invariant 3, retry side (idempotency): sending every transfer twice in a row, and then the whole
    /// log once more, ends with the same balances as sending it once. Every
    /// retry gets exactly the answer the first attempt got.
    #[test]
    fn retries_change_nothing(s in scenario_strategy()) {
        let mut once = Ledger::genesis(&s.genesis).unwrap();
        for (index, t) in indexed(&s.transfers) {
            once.apply(index, t);
        }

        let mut retried = Ledger::genesis(&s.genesis).unwrap();
        let mut index = 0;
        for t in &s.transfers {
            index += 1;
            let first = retried.apply(index, t);
            index += 1;
            let retry = retried.apply(index, t);
            prop_assert_eq!(retry, first, "immediate retry of {:?}", t);
        }
        for t in &s.transfers {
            index += 1;
            retried.apply(index, t);
        }

        for id in all_ids() {
            prop_assert_eq!(once.balance(id), retried.balance(id), "balance of {:?}", id);
        }
    }
}

// ---------------------------------------------------------------------------
// Generator honesty check
// ---------------------------------------------------------------------------

/// A property test that never reaches a code path proves nothing about it.
/// Generate a fixed set of scenarios (deterministic runner, so this test is
/// reproducible) and require every outcome path to be hit at least once.
/// Run with `cargo test -- --nocapture` to see the counts.
#[test]
fn every_outcome_path_is_exercised() {
    let mut runner = TestRunner::deterministic();
    let strategy = scenario_strategy();
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();

    for _ in 0..256 {
        let s = strategy.new_tree(&mut runner).unwrap().current();
        let mut ledger = Ledger::genesis(&s.genesis).unwrap();
        let mut first_seen: BTreeMap<IdempotencyKey, Transfer> = BTreeMap::new();

        for (index, t) in indexed(&s.transfers) {
            let outcome = ledger.apply(index, t);
            *counts.entry(format!("{outcome:?}")).or_default() += 1;

            if first_seen.get(&t.key) == Some(t) {
                *counts.entry("(exact retry)".into()).or_default() += 1;
            }
            first_seen.entry(t.key).or_insert(*t);

            if outcome == Outcome::Applied && ledger.balance(t.to) > Some(u64::MAX / 2) {
                *counts
                    .entry("(applied, receiver above u64::MAX/2)".into())
                    .or_default() += 1;
            }
        }
    }

    println!("outcome counts over 256 scenarios:");
    for (name, n) in &counts {
        println!("  {n:>6}  {name}");
    }

    let expected = [
        "Applied",
        "Rejected(ZeroAmount)",
        "Rejected(SameAccount)",
        "Rejected(UnknownAccount)",
        "Rejected(InsufficientFunds)",
        "Rejected(KeyConflict)",
        "(exact retry)",
        "(applied, receiver above u64::MAX/2)",
    ];
    for name in expected {
        assert!(
            counts.get(name).copied().unwrap_or(0) > 0,
            "path never exercised: {name}"
        );
    }
}
