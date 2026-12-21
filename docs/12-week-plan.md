# Sharded Payments Ledger in Rust — 12-Week Plan (v2)

Purpose: an interview portfolio project to show deep software engineering skill for an entry-level SWE role. Not a research paper; novelty is not a goal. Small scope, finished properly, fully understood.

One-line pitch: a small sharded payments ledger in Rust with my own Raft, atomic cross-shard transfers, and safe handling of one hot account, tested from week 1 with deterministic simulation that injects crashes, partitions and slow disks.

## Scope

**Core (must finish)**
- Ledger state machine: accounts, transfers, idempotency keys
- Own append-only WAL and snapshots
- Own Raft: leader election, log replication, persistence, restart
- Group-commit batching
- Fixed sharding: 3 shards x 3 replicas
- Cross-shard 2PC, coordinator state stored through Raft
- Hot-account splitting with escrow quotas and a simple reactive rule
- Deterministic simulator and invariant checker, used from week 1

**Cut**
- Kubernetes operator (a 9-node local cluster run by a script is enough)
- ML predictor
- QUIC / custom protocol (use plain TCP with length-prefixed frames)
- RocksDB (own WAL instead)
- Live resharding, Raft membership changes

**Stretch (only after core is green)**
- EWMA vs fixed-threshold split policy
- Basic Kubernetes manifests (not an operator)
- Raft membership change

## Timeline (about 15-20 hours a week)

| Weeks | Build | Done when |
|---|---|---|
| 1-2 | Ledger state machine, WAL, simulator skeleton (fake network, clock and disk behind traits) | Property tests pass; crash-and-restart in the simulator loses no committed transfer |
| 3-5 | Raft: elections, replication, commit, persistence, restart | 10,000 simulated runs with random crashes and partitions, zero invariant violations |
| 6 | Real TCP networking, 3-node cluster, leader redirect, idempotent client retries, group-commit batching | First benchmark (batching on/off), leader killed while transfers continue |
| 7-8 | 3 shards, cross-shard 2PC, holds, recovery of in-doubt transfers | Coordinator crash at every 2PC step: no money lost or created, nothing applied twice |
| 9-10 | Hot-account escrow: sub-accounts with quotas, local debits, borrow from sibling, merge, consistent total read | Spike on one account with faults on: lower p99 than no split, zero violations |
| 11 | Benchmarks vs Postgres row locks, single shard, sharded no split, sharded with split | One clear results table and graph |
| 12 | README, architecture diagram, demo video, "worst bugs I found" write-up, interview practice | Explain the system in 2 minutes and go deep for 20 |

Weeks 3-5 are the heart of the project; protect them. If behind, cut from weeks 9-10.

## Invariants the checker enforces

1. Total money in the system never changes.
2. No balance ever goes below zero.
3. Every transfer is applied exactly once or not at all.
4. All replicas of a shard apply the same transfers in the same order.
5. The sum of a hot account's sub-account quotas always equals its real balance.

## Habit

Keep a bug diary from day 1: what broke, the seed that reproduced it, how it was fixed.
