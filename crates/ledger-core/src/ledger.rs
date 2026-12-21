//! The ledger state machine: balances plus the memory of every decision.
//!
//! `apply` is a pure function of (current state, index, transfer). Given the
//! same genesis and the same log, every replica ends in exactly the same state.

use std::collections::BTreeMap;

use crate::types::{AccountId, IdempotencyKey, Outcome, RejectReason, Transfer};

/// Why a genesis account list was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GenesisError {
    /// The same id appears twice. Which balance would win? Refuse instead.
    DuplicateAccount(AccountId),
    /// The balances add up to more than `u64::MAX`. The "receiver add cannot
    /// overflow" argument in `apply` depends on this check.
    TotalOverflow,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Ledger {
    balances: BTreeMap<AccountId, u64>,
    seen: BTreeMap<IdempotencyKey, SeenEntry>,
    /// Index of the last log entry applied; 0 = genesis, nothing applied.
    applied_index: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct SeenEntry {
    transfer: Transfer, // to detect KeyConflict
    outcome: Outcome,   // returned again on duplicate
}

impl Ledger {
    /// Build the starting state. Money is only ever created here.
    pub fn genesis(accounts: &[(AccountId, u64)]) -> Result<Ledger, GenesisError> {
        let mut balances = BTreeMap::new();
        let mut total: u64 = 0;
        for &(id, balance) in accounts {
            if balances.insert(id, balance).is_some() {
                return Err(GenesisError::DuplicateAccount(id));
            }
            total = total
                .checked_add(balance)
                .ok_or(GenesisError::TotalOverflow)?;
        }
        Ok(Ledger {
            balances,
            seen: BTreeMap::new(),
            applied_index: 0,
        })
    }

    /// Apply log entry number `index`. Every log entry advances
    /// `applied_index`, whatever its outcome (applied, rejected, duplicate,
    /// conflict), because every entry occupies one slot in the log.
    ///
    /// Panics if `index != applied_index + 1`.
    /// Decision (2026-12-21): this catches recovery replaying from the wrong
    /// position, e.g. an off-by-one after loading a snapshot that skips an
    /// acknowledged entry, and double replay that the idempotency check would
    /// otherwise hide (a replayed entry would just return its stored outcome).
    /// That is why WAL records carry their own index and replay passes that
    /// stored index here, never a loop counter.
    pub fn apply(&mut self, index: u64, t: &Transfer) -> Outcome {
        assert_eq!(
            Some(index),
            self.applied_index.checked_add(1),
            "log index out of order: expected {} + 1",
            self.applied_index
        );
        let outcome = self.decide(t);
        self.applied_index = index;
        outcome
    }

    /// Rule 1 of the design: the idempotency key is checked before anything else.
    fn decide(&mut self, t: &Transfer) -> Outcome {
        if let Some(entry) = self.seen.get(&t.key) {
            return if entry.transfer == *t {
                // Retry of the same request: same answer, nothing changes.
                entry.outcome
            } else {
                // Same key, different request. Not stored, so the original
                // decision is still what a real retry gets back.
                Outcome::Rejected(RejectReason::KeyConflict)
            };
        }

        let outcome = self.validate_and_move(t);

        // Rule 3: store every outcome except KeyConflict (handled above).
        // Decision (2026-12-21): rejections are stored too, including
        // UnknownAccount, because a key stands for ONE decision. If accounts
        // could be created later, a late duplicate must not turn an earlier
        // "no" into a real payment. Trade-off: `seen` also grows with
        // invalid requests.
        self.seen.insert(
            t.key,
            SeenEntry {
                transfer: *t,
                outcome,
            },
        );
        outcome
    }

    /// Rule 2: validate everything and compute both new balances before
    /// writing either one.
    ///
    /// The order of the checks is part of the spec: a transfer that is both
    /// zero and a self-transfer is `ZeroAmount`. The model must use the same
    /// order.
    fn validate_and_move(&mut self, t: &Transfer) -> Outcome {
        use RejectReason::*;

        if t.amount == 0 {
            return Outcome::Rejected(ZeroAmount);
        }
        // Rule 4. Must come before the balance math: with from == to, the
        // read-read-write-write below would read the same balance twice and
        // the second write would create `amount` out of nothing.
        if t.from == t.to {
            return Outcome::Rejected(SameAccount);
        }
        let (Some(&from_balance), Some(&to_balance)) =
            (self.balances.get(&t.from), self.balances.get(&t.to))
        else {
            return Outcome::Rejected(UnknownAccount);
        };
        let Some(new_from) = from_balance.checked_sub(t.amount) else {
            return Outcome::Rejected(InsufficientFunds);
        };
        // Decision (2026-12-21): this add cannot fail. The funds check above
        // gives amount <= from_balance, and from != to (checked above), so
        //   to_balance + amount <= to_balance + from_balance <= total <= u64::MAX
        // (genesis checked the total, and transfers never change it).
        // So a failure here is a bug, not a decision: panic rather than
        // reject, because a rejection would record a corrupted state as a
        // normal outcome.
        let new_to = to_balance
            .checked_add(t.amount)
            .expect("conservation violated: receiver balance overflowed u64");

        // Both values are known to be valid; only now write them.
        self.balances.insert(t.from, new_from);
        self.balances.insert(t.to, new_to);
        Outcome::Applied
    }

    /// `None` if the account does not exist (different from a zero balance).
    pub fn balance(&self, id: AccountId) -> Option<u64> {
        self.balances.get(&id).copied()
    }

    /// Sum of all balances. Returned as `u128` so that, if a bug ever created
    /// money, a test sees a wrong total instead of an overflow panic in here.
    pub fn total(&self) -> u128 {
        self.balances.values().map(|&b| u128::from(b)).sum()
    }

    pub fn applied_index(&self) -> u64 {
        self.applied_index
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use RejectReason::*;

    const A: AccountId = AccountId(1);
    const B: AccountId = AccountId(2);
    const NOBODY: AccountId = AccountId(99);

    fn tr(key: u128, from: AccountId, to: AccountId, amount: u64) -> Transfer {
        Transfer {
            key: IdempotencyKey(key),
            from,
            to,
            amount,
        }
    }

    fn two_accounts() -> Ledger {
        Ledger::genesis(&[(A, 100), (B, 50)]).unwrap()
    }

    #[test]
    fn genesis_rejects_duplicate_ids() {
        assert_eq!(
            Ledger::genesis(&[(A, 1), (A, 2)]),
            Err(GenesisError::DuplicateAccount(A))
        );
    }

    #[test]
    fn genesis_rejects_total_over_u64() {
        assert_eq!(
            Ledger::genesis(&[(A, u64::MAX), (B, 1)]),
            Err(GenesisError::TotalOverflow)
        );
        // Exactly u64::MAX is fine.
        assert!(Ledger::genesis(&[(A, u64::MAX - 1), (B, 1)]).is_ok());
    }

    #[test]
    fn applied_transfer_moves_money_and_keeps_total() {
        let mut l = two_accounts();
        assert_eq!(l.apply(1, &tr(1, A, B, 30)), Outcome::Applied);
        assert_eq!(l.balance(A), Some(70));
        assert_eq!(l.balance(B), Some(80));
        assert_eq!(l.total(), 150);
        assert_eq!(l.applied_index(), 1);
    }

    #[test]
    fn sending_exactly_the_whole_balance_is_allowed() {
        let mut l = two_accounts();
        assert_eq!(l.apply(1, &tr(1, A, B, 100)), Outcome::Applied);
        assert_eq!(l.balance(A), Some(0));
        // One more cent than the balance is not.
        assert_eq!(
            l.apply(2, &tr(2, B, A, 151)),
            Outcome::Rejected(InsufficientFunds)
        );
    }

    #[test]
    fn each_rejection_changes_no_balance() {
        let mut l = two_accounts();
        let cases = [
            (tr(1, A, B, 0), ZeroAmount),
            (tr(2, A, A, 10), SameAccount),
            (tr(3, A, NOBODY, 10), UnknownAccount),
            (tr(4, NOBODY, A, 10), UnknownAccount),
            (tr(5, A, B, 101), InsufficientFunds),
        ];
        for (i, (t, reason)) in cases.iter().enumerate() {
            assert_eq!(l.apply(i as u64 + 1, t), Outcome::Rejected(*reason));
        }
        assert_eq!(l.balance(A), Some(100));
        assert_eq!(l.balance(B), Some(50));
    }

    #[test]
    fn check_order_zero_beats_same_account() {
        let mut l = two_accounts();
        assert_eq!(l.apply(1, &tr(1, A, A, 0)), Outcome::Rejected(ZeroAmount));
    }

    #[test]
    fn duplicate_returns_stored_outcome_and_moves_nothing() {
        let mut l = two_accounts();
        let t = tr(7, A, B, 30);
        assert_eq!(l.apply(1, &t), Outcome::Applied);
        assert_eq!(l.apply(2, &t), Outcome::Applied); // same answer...
        assert_eq!(l.balance(A), Some(70)); // ...but money moved once
        assert_eq!(l.applied_index(), 2); // the duplicate still used a log slot
    }

    #[test]
    fn stored_rejection_stays_a_rejection() {
        let mut l = two_accounts();
        let t = tr(7, A, B, 500);
        assert_eq!(l.apply(1, &t), Outcome::Rejected(InsufficientFunds));
        // A now has enough money...
        l.apply(2, &tr(8, B, A, 50));
        assert_eq!(l.balance(A), Some(150));
        // ...but a retry of key 7 still gets the original "no".
        assert_eq!(l.apply(3, &t), Outcome::Rejected(InsufficientFunds));
        assert_eq!(l.balance(A), Some(150));
    }

    #[test]
    fn key_conflict_is_not_stored() {
        let mut l = two_accounts();
        let original = tr(7, A, B, 30);
        assert_eq!(l.apply(1, &original), Outcome::Applied);
        assert_eq!(l.apply(2, &tr(7, A, B, 31)), Outcome::Rejected(KeyConflict));
        // The original decision is still what a real retry gets.
        assert_eq!(l.apply(3, &original), Outcome::Applied);
        assert_eq!(l.balance(A), Some(70));
    }

    #[test]
    #[should_panic(expected = "log index out of order")]
    fn skipped_index_panics() {
        let mut l = two_accounts();
        l.apply(2, &tr(1, A, B, 1));
    }

    #[test]
    #[should_panic(expected = "log index out of order")]
    fn repeated_index_panics() {
        let mut l = two_accounts();
        l.apply(1, &tr(1, A, B, 1));
        l.apply(1, &tr(1, A, B, 1));
    }
}
