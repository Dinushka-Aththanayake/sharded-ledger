//! Deterministic core of the sharded payments ledger.
//!
//! Everything in this crate is a pure function of its inputs: same inputs, same
//! bytes out, on every machine. That is what lets the simulator replay a seed.
//! So this crate never touches real time, real files, threads or randomness;
//! those come in through traits (`Disk`, `Clock`) that the simulator fakes.
//!
//! Modules are declared here as each build step adds them.

pub mod types;

pub use types::{AccountId, IdempotencyKey, Outcome, RejectReason, Transfer};
