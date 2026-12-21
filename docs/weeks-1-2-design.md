# Weeks 1–2 Design: Ledger State Machine, WAL, Snapshots, Simulator Skeleton

Companion to the 12-week plan (`docs/12-week-plan.md` in the repo). This is the design the implementation follows. Signatures here are a starting point and may change during review; when a decision changes, update this doc.

Done when: property tests pass, and crash-and-restart in the simulator loses no acknowledged transfer across thousands of seeds.

## How we work (teacher mode)

- Claude implements one step at a time (one file, or a few small related files when they only make sense together), following the build order below. Claude never jumps ahead to the next step.
- After each step, Claude runs `cargo build`, `cargo test` and `cargo clippy` and reports the real results.
- After each step, Claude stops and explains in plain prose and simple English: what each file does, the important design decisions and why, the edge cases an interviewer would probe, and anything Kaveesha should study more. Then Claude asks 1–2 interview-style questions about that code and waits.
- Kaveesha reviews the code, asks questions and answers the interview questions. Claude moves to the next step only when Kaveesha says so. Good answers end with "...because ___"; Claude says plainly when an answer is weak and gives the stronger version.
- Kaveesha must be able to explain every line. If Kaveesha asks to write a part himself, Claude gives the signatures and hints instead of the code, then reviews his version.
- When a test fails or a bug is found, Claude adds a draft entry to `BUGS.md` (date, symptom, seed or regression file, root cause, fix) and leaves the one-line lesson for Kaveesha to write in his own words.
- Claude suggests a commit message at the end of each step; Kaveesha commits.
- When a step is done, Claude ticks it in the Progress section of this doc.

## Repository structure

```
sharded-ledger/
├── Cargo.toml                  # workspace: members = crates/*
├── CLAUDE.md                   # instructions for Claude Code (teacher mode)
├── BUGS.md                     # bug diary (date, symptom, seed/regression file, root cause, fix, lesson)
├── README.md                   # stub now; grows into the final write-up
├── test-results/               # test-run history: README.md (index + template) and one file per run
├── docs/
│   ├── 12-week-plan.md
│   └── weeks-1-2-design.md     # this file
└── crates/
    ├── ledger-core/            # deterministic core: NO tokio, NO std::fs, NO std::time, NO rand
    │   ├── Cargo.toml          # deps: crc32c. dev-deps: proptest
    │   ├── clippy.toml         # bans HashMap/HashSet, SystemTime::now, Instant::now
    │   ├── src/
    │   │   ├── lib.rs          # module declarations and re-exports
    │   │   ├── types.rs        # AccountId, IdempotencyKey, Transfer, Outcome, RejectReason
    │   │   ├── ledger.rs       # Ledger state machine: genesis, apply, balance, total, applied_index
    │   │   ├── model.rs        # reference model: a deliberately simple ledger used as the test oracle
    │   │   ├── codec.rs        # Transfer and snapshot <-> bytes (own fixed-width little-endian format)
    │   │   ├── frame.rs        # record framing [len u32][crc32c u32][payload]; detects torn tail vs corruption
    │   │   ├── disk.rs         # trait Disk (the only way core touches storage)
    │   │   ├── wal.rs          # WAL over Disk: append, sync, read back, truncate torn tail
    │   │   ├── snapshot.rs     # save (tmp -> sync -> rename -> sync_dir), load latest valid
    │   │   ├── recovery.rs     # latest snapshot + WAL replay -> Ledger
    │   │   ├── clock.rs        # trait Clock (used from step 6)
    │   │   ├── net.rs          # trait Network — stub only in weeks 1–2, real use from week 3
    │   │   └── node.rs         # Node: handle a transfer request (log, sync, apply, reply), snapshot policy
    │   └── tests/
    │       ├── ledger_props.rs # property tests: ledger vs model, conservation, determinism, idempotency
    │       └── frame_props.rs  # round-trip, torn tail detected, corruption detected
    └── ledger-sim/             # simulator: everything nondeterministic is faked and seeded here
        ├── Cargo.toml          # deps: ledger-core, rand, rand_chacha (ChaCha8Rng: reproducible across versions)
        ├── src/
        │   ├── lib.rs
        │   ├── fake_disk.rs    # FakeDisk: synced vs unsynced bytes; crash keeps a prefix; torn tail; fsync errors
        │   ├── fake_clock.rs   # FakeClock: time moves only when the simulator says
        │   ├── fake_net.rs     # stub for week 3
        │   ├── workload.rs     # seeded, trouble-biased transfer generator (incl. retries with same key)
        │   ├── checker.rs      # records every acknowledged transfer; checks invariants after each recovery
        │   └── sim.rs          # run(seed, config) -> Result<Stats, Failure>: requests, crashes, recoveries
        ├── src/bin/sim.rs      # CLI: run a seed range, print failing seeds
        └── tests/
            └── crash_recovery.rs # runs a fixed seed range in `cargo test`
```

## Build order

| Step | Files | Done when |
|---|---|---|
| 0 | workspace `Cargo.toml`, crate skeletons, `clippy.toml`, `BUGS.md` | `cargo build` and `cargo clippy` clean |
| 1 | `types.rs`, `ledger.rs`, `model.rs`, `tests/ledger_props.rs` | property tests pass; outcome counts show every path exercised |
| 2 | `codec.rs`, `frame.rs`, `tests/frame_props.rs` | round-trip passes; torn tail and mid-log corruption both detected |
| 3 | `disk.rs`, `fake_disk.rs` | FakeDisk unit tests: unsynced data lost on crash, prefix kept |
| 4 | `wal.rs`, `recovery.rs` (WAL-only first) | write, crash, recover gives same ledger |
| 5 | `snapshot.rs`, genesis as snapshot 0 | crash at every step of the snapshot dance recovers correctly |
| 6 | `clock.rs`, `node.rs` | node replies only after fsync; duplicate key returns stored outcome |
| 7 | `workload.rs`, `checker.rs`, `sim.rs`, `bin/sim.rs`, `tests/crash_recovery.rs` | thousands of seeds, zero lost acknowledged transfers, zero invariant violations; a planted bug (reply before fsync) is caught |

## Step 1 design: ledger state machine

```rust
// types.rs
pub struct AccountId(pub u64);          // Clone, Copy, Eq, Ord, Debug
pub struct IdempotencyKey(pub u128);    // Clone, Copy, Eq, Ord, Debug
pub struct Transfer { pub key: IdempotencyKey, pub from: AccountId, pub to: AccountId, pub amount: u64 }
pub enum Outcome { Applied, Rejected(RejectReason) }
pub enum RejectReason { ZeroAmount, SameAccount, UnknownAccount, InsufficientFunds, KeyConflict }

// ledger.rs
pub struct Ledger {
    balances: BTreeMap<AccountId, u64>,
    seen: BTreeMap<IdempotencyKey, SeenEntry>,
    applied_index: u64,                  // 0 = genesis
}
struct SeenEntry { transfer: Transfer, outcome: Outcome }

impl Ledger {
    pub fn genesis(accounts: &[(AccountId, u64)]) -> Result<Ledger, GenesisError>; // no duplicate ids; total fits u64
    pub fn apply(&mut self, index: u64, t: &Transfer) -> Outcome;                 // panics if index != applied_index + 1
    pub fn balance(&self, id: AccountId) -> Option<u64>;
    pub fn total(&self) -> u128;
    pub fn applied_index(&self) -> u64;
}
```

Rules for `apply`, in order:
1. Idempotency key first. Known key with same transfer: return stored outcome, change nothing. Known key with different transfer: return `KeyConflict`, do not store or overwrite.
2. Validate everything, compute both new balances with `checked_sub` / `checked_add`, then write both. Never write one balance before the other is known to succeed.
3. Store every outcome except `KeyConflict` in `seen` (rejections are decisions too).
4. Reject `SameAccount` (careless read-read-write-write on a self-transfer creates money).

Property tests (`proptest`): 2–5 accounts, up to ~200 transfers, biased toward trouble (small id range, amount 0 / exactly balance / balance+1 / near u64::MAX, self-transfers, unknown accounts, reused keys with same and different contents). Check: same outcomes and balances as the model; total never changes (invariant 1); every balance <= genesis total, i.e. no wraparound below zero (invariant 2); the first Applied for a key moves exactly `amount` from `from` to `to` and every other entry moves nothing (invariant 3); two fresh ledgers given the same list end identical (determinism, groundwork for invariant 4); duplicating every transfer gives the same final balances (invariant 3, retries). Count outcomes once to see every path is hit. Commit `proptest-regressions/`.

As built (2026-12-21): "small id range" and "reused keys" are done as explicit choices, not small uniform ranges, because uniform ranges skewed the counts (56% KeyConflict, then 50% UnknownAccount with 5.9% Applied; see BUGS.md). Ids: a real account 90%, an always-unknown id 10%. Keys: fresh by default, "reuse an earlier key" 1 in 7, plus "retry an earlier transfer exactly". Amounts are resolved against the sender's current balance, so exact-balance and balance+1 are really exact. Integration tests set `FileFailurePersistence::Direct("proptest-regressions/<name>.txt")` so saved cases live in `proptest-regressions/`; proptest's default for files in `tests/` is a `<name>.proptest-regressions` file next to the test.

Decisions for step 1 (decided 2026-12-21; also recorded as code comments):
- `checked_add` on the receiver cannot fail if the funds check runs first: `receiver + amount <= receiver + sender <= total <= u64::MAX` (sender and receiver are different accounts, and genesis checks the total). So a failure is a bug, not a decision: `.expect("conservation violated")`, never a rejection, because a rejection would record a corrupted state as a normal decision.
- `Rejected(UnknownAccount)` is stored in `seen`, because a key stands for one decision. If accounts could be created later, a late duplicate must not turn a "no" into a real payment. Trade-off: `seen` also grows with invalid requests.
- The wrong-index panic catches recovery replaying from the wrong position (e.g. an off-by-one after loading a snapshot that skips an acknowledged entry) and double replay that the idempotency check would otherwise hide.

## Key decisions already made (from the concept lessons)

- Money is `u64` minor units, never floats. Fixed supply set at genesis; genesis state is written as snapshot 0 so every replica starts from the same bytes.
- `overflow-checks = true` in the release profile (workspace `Cargo.toml`): release builds otherwise wrap `0 - 1` to `u64::MAX` silently. Code still uses `checked_*`; this catches a forgotten one. (Decided 2026-12-21, for invariant 2.)
- The log is the truth; in-memory state is a cache rebuilt by replay. Once a record is durable, the transfer has happened.
- WAL rule: append, fsync, apply, reply. Never reply before fsync. An fsync error is fatal: crash and recover (fsyncgate).
- Transfer and its idempotency key are one WAL record, so they are durable together.
- Every WAL record stores its own log index (step 2 codec). Replay passes that stored index to `apply`, never a loop counter, so a skipped or repeated record makes `apply` panic instead of being silently renumbered. (Decided 2026-12-21.)
- Record framing `[len u32][crc32c u32][payload]`. Bad record with nothing valid after it = torn tail: truncate (safe because it was never acknowledged). Bad record followed by valid records = corruption: fail loudly, never truncate.
- FakeDisk crash model: on crash, keep some prefix of unsynced bytes (no reordering). Document this assumption in the README as weaker-than-real-disks.
- Snapshot dance: write tmp, fsync tmp, rename, fsync dir, then delete old WAL segments. Never destroy the old copy before the new one is durable. Leftover `.tmp` on startup is deleted, never read.
- New files need a directory fsync too.
- Determinism: `ledger-core` has no tokio/fs/time/rand; `HashMap`/`HashSet` banned via clippy; anything nondeterministic is decided before logging and carried in the record.
- Node logic is sans-IO / event-driven so the simulator can drive it; week 6 adds a thin Tokio shell.
- Simulator events at the same simulated time are ordered by a sequence number, not by map iteration.
- Simulator honesty checks: count faults injected per run; plant a known bug and confirm it is caught.

## Weak spots to probe during reviews

Concept questions that were skipped or answered thinly — weave these into the per-step questions:
- Torn tail vs mid-log corruption, and why truncating a torn tail is safe (WAL lesson).
- Snapshot overwrite-in-place crash and the tmp/rename fix (WAL lesson).
- Weak properties (a do-nothing `apply` passes conservation) and weak generators (random u64 ids) (property testing lesson).
- What DST gives for a 1-in-500 flaky test; same-time event ordering; "100,000 seeds passed — is it correct?" (DST lesson).
- General habit: answers should end with "...because ___".

## Progress

- [x] Step 0 — workspace skeleton
- [x] Step 1 — ledger state machine + property tests (invariants 1–3 + determinism)
- [ ] Step 2 — codec + framing
- [ ] Step 3 — Disk trait + FakeDisk
- [ ] Step 4 — WAL + recovery
- [ ] Step 5 — snapshots
- [ ] Step 6 — node
- [ ] Step 7 — simulator loop + checker
