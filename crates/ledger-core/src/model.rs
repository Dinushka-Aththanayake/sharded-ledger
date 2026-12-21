//! Reference model: a deliberately simple ledger used as the test oracle.
//!
//! The property tests run the same transfers through `Ledger` and `Model`
//! and demand identical outcomes and balances. For that to mean anything,
//! the model must be obviously correct by reading it, and must be built
//! differently from `Ledger`, so the two are unlikely to share a bug:
//!
//! | `Ledger`                         | `Model`                               |
//! |----------------------------------|---------------------------------------|
//! | `BTreeMap` lookups               | `Vec` + linear search                 |
//! | `u64` with `checked_sub/add`     | `u128`, plain `<` and `+`/`-`         |
//! | `seen` map keyed by key          | full history, scanned from the start  |
//! | checks the log index             | no index: only outcomes and balances  |
//!
//! Speed does not matter here: tests use at most ~5 accounts and ~400 transfers.
//! It is public only so `tests/ledger_props.rs` (a separate crate) can use it.

use crate::types::{AccountId, Outcome, RejectReason, Transfer};

#[derive(Clone, Debug)]
pub struct Model {
    /// u128, so `+` cannot overflow for any realistic test: no checked math
    /// to get wrong. Converted back to u64 only when read.
    balances: Vec<(AccountId, u128)>,
    /// Every decision ever made, in order. KeyConflict is never pushed.
    history: Vec<(Transfer, Outcome)>,
}

impl Model {
    /// Panics on duplicate ids: the tests only build valid genesis lists.
    pub fn new(accounts: &[(AccountId, u64)]) -> Model {
        let mut balances: Vec<(AccountId, u128)> = Vec::new();
        for &(id, balance) in accounts {
            assert!(
                balances.iter().all(|&(other, _)| other != id),
                "model: duplicate account {id:?}"
            );
            balances.push((id, u128::from(balance)));
        }
        Model {
            balances,
            history: Vec::new(),
        }
    }

    pub fn apply(&mut self, t: &Transfer) -> Outcome {
        // Has this key been decided before?
        for &(earlier, outcome) in &self.history {
            if earlier.key == t.key {
                if earlier == *t {
                    return outcome;
                }
                return Outcome::Rejected(RejectReason::KeyConflict);
            }
        }

        let outcome = self.decide(t);
        self.history.push((*t, outcome));
        outcome
    }

    /// Same check order as `Ledger`: zero, same account, unknown, funds.
    fn decide(&mut self, t: &Transfer) -> Outcome {
        use RejectReason::*;

        if t.amount == 0 {
            return Outcome::Rejected(ZeroAmount);
        }
        if t.from == t.to {
            return Outcome::Rejected(SameAccount);
        }
        let (Some(from), Some(to)) = (self.position(t.from), self.position(t.to)) else {
            return Outcome::Rejected(UnknownAccount);
        };
        let amount = u128::from(t.amount);
        if self.balances[from].1 < amount {
            return Outcome::Rejected(InsufficientFunds);
        }
        self.balances[from].1 -= amount;
        self.balances[to].1 += amount;
        Outcome::Applied
    }

    fn position(&self, id: AccountId) -> Option<usize> {
        self.balances.iter().position(|&(other, _)| other == id)
    }

    /// Panics if a balance no longer fits in u64. The model has no
    /// conservation guarantee of its own, so it reports this loudly.
    pub fn balance(&self, id: AccountId) -> Option<u64> {
        let i = self.position(id)?;
        Some(u64::try_from(self.balances[i].1).expect("model: balance exceeds u64"))
    }

    pub fn total(&self) -> u128 {
        self.balances.iter().map(|&(_, b)| b).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::IdempotencyKey;

    const A: AccountId = AccountId(1);
    const B: AccountId = AccountId(2);

    fn tr(key: u128, from: AccountId, to: AccountId, amount: u64) -> Transfer {
        Transfer {
            key: IdempotencyKey(key),
            from,
            to,
            amount,
        }
    }

    #[test]
    fn moves_money_once_even_when_retried() {
        let mut m = Model::new(&[(A, 100), (B, 0)]);
        let t = tr(1, A, B, 40);
        assert_eq!(m.apply(&t), Outcome::Applied);
        assert_eq!(m.apply(&t), Outcome::Applied);
        assert_eq!(m.balance(A), Some(60));
        assert_eq!(m.balance(B), Some(40));
        assert_eq!(m.total(), 100);
    }

    #[test]
    fn conflict_is_not_recorded() {
        let mut m = Model::new(&[(A, 100), (B, 0)]);
        assert_eq!(
            m.apply(&tr(1, A, B, 500)),
            Outcome::Rejected(RejectReason::InsufficientFunds)
        );
        assert_eq!(
            m.apply(&tr(1, A, B, 5)),
            Outcome::Rejected(RejectReason::KeyConflict)
        );
        assert_eq!(
            m.apply(&tr(1, A, B, 500)),
            Outcome::Rejected(RejectReason::InsufficientFunds)
        );
        assert_eq!(m.balance(A), Some(100));
    }

    #[test]
    fn unknown_account_has_no_balance() {
        let m = Model::new(&[(A, 1)]);
        assert_eq!(m.balance(AccountId(99)), None);
    }
}
