# Test results

A history of test runs: one file per run worth keeping (end of a build step,
after a bug fix, before a big refactor). Files are never edited after the fact;
a new run gets a new file. Bugs found go in `../BUGS.md`; this folder records
what was run and what it showed.

## History

Newest first. One line per run file.

| Date | File | Step | Commit | Result | Notes |
|---|---|---|---|---|---|
| 2026-12-21 | [2026-12-21-step-1.md](2026-12-21-step-1.md) | 1 | `03203e7` + uncommitted step-1 changes | 21/21 pass; 60,000-case deep run pass; 2/2 planted bugs caught | First run. Ledger + model + property tests for invariants 1–3 |

## How to add a run

1. Copy the template below into `YYYY-MM-DD-<what>.md` (add `-2`, `-3` for a
   second run on the same day).
2. Run the commands and paste the real numbers. Never fill in a number that
   was not produced by a command in this run.
3. Commit first if you can, so the Commit field is a real hash. If not, write
   the base hash and "+ uncommitted".
4. Add one line to the History table above.

Commands:

```
cargo fmt --check
cargo build
cargo clippy --all-targets
cargo test
cargo test -p ledger-core --test ledger_props every_outcome -- --nocapture   # outcome counts
PROPTEST_CASES=10000 cargo test --release -p ledger-core --test ledger_props # deep run
```

Planted-bug check (by hand): break one rule in `src/`, run the property tests,
record which tests fail, then restore with `git checkout -- <file>` (or a
backup) and delete any `proptest-regressions/` cases it created.

## Template

```
# Test run: YYYY-MM-DD, <what>

- Commit:
- Toolchain: (rustc --version)
- Why this run:

## Results
| Check | Result |
|---|---|
| cargo fmt --check | |
| cargo build | |
| cargo clippy --all-targets | |
| cargo test (unit) | x/y |
| cargo test (property, 256 cases each) | x/y |
| deep run (PROPTEST_CASES=10000, release) | x/y, time |

## Outcome counts (every_outcome_path_is_exercised)

## Planted-bug checks
| Bug planted | Tests that failed | Caught? |
|---|---|---|

## Changes since the last run

## Known gaps
```
