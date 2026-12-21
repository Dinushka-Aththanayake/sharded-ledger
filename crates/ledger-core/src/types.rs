//! Plain data types shared by the ledger, the codec and the simulator.
//!
//! No logic lives here. Every type is `Copy`: they are a few integers each,
//! so copying is as cheap as passing a reference and avoids borrow noise.
//! `Ord` is derived only on the ids, because they are `BTreeMap` keys.

/// An account. A newtype around `u64` so an account id can never be passed
/// where an amount or a key is expected: `AccountId(5)` and `5u64` are
/// different types to the compiler.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct AccountId(pub u64);

/// Client-chosen id for one transfer request (for example a UUID, which is
/// 128 bits). A retry of the same request carries the same key, so the
/// ledger can answer it again instead of moving the money twice.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct IdempotencyKey(pub u128);

/// A request to move `amount` from `from` to `to`.
/// The key travels inside the transfer so both are written in one WAL
/// record and become durable together.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Transfer {
    pub key: IdempotencyKey,
    pub from: AccountId,
    pub to: AccountId,
    /// Minor units (e.g. cents). Never a float: 0.1 + 0.2 != 0.3 in floats.
    pub amount: u64,
}

/// What the ledger decided about a transfer. A rejection is a decision too:
/// it is stored and returned again if the same key is retried.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Applied,
    Rejected(RejectReason),
}

/// Why a transfer was rejected. Each variant is a normal, expected answer to
/// a bad request; bugs are never reported through this enum (they panic).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RejectReason {
    /// `amount == 0`. Moves nothing and is almost always a client bug, so we
    /// say so instead of reporting a successful payment.
    ZeroAmount,
    /// `from == to`. Rejected because a careless read-read-write-write on a
    /// self-transfer creates money.
    SameAccount,
    /// `from` or `to` does not exist.
    UnknownAccount,
    /// `from` has less than `amount`.
    InsufficientFunds,
    /// The key was already used for a transfer with a different from/to/amount.
    /// The only outcome that is NOT stored, so the original decision stays.
    KeyConflict,
}
