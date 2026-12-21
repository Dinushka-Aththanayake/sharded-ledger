# Sharded Payments Ledger

A sharded payments ledger in Rust: own Raft, cross-shard two-phase commit,
hot-account escrow, and deterministic simulation testing.

Work in progress. See `docs/` for the plan and design.

## Layout

- `crates/ledger-core` — deterministic core (ledger, WAL, snapshots, recovery).
- `crates/ledger-sim` — simulator that fakes disk, clock and network from a seed.
- `test-results/` — history of test runs (one file per run).
- `BUGS.md` — bug diary.
