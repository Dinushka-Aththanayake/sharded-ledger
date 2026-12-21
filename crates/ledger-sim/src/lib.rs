//! Simulator for `ledger-core`.
//!
//! Fakes the disk, the clock and (from week 3) the network, and drives the node
//! from a single seed so that any failing run can be replayed exactly.
//!
//! Modules are declared here as each build step adds them.
