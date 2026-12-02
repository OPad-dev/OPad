//! Board test: what the pad measures on the carrier and input module PCBs
//! (`BoardTestResult` in `protocol/opad.proto`), and the pass/fail checks
//! the CLI and GUI show for it.
//!
//! The pad only measures; every judgement is made here so it can change
//! without a firmware update. Pinout and part names: `hardware/pcb/V3/README.md`
//! and `hardware/verify/golden/he_v3.toml`. The ADS7028 notes:
//! `docs/hardware/components/ads7028.md`.

mod checks;
mod report;

pub use checks::*;
pub use report::*;

#[cfg(test)]
mod tests;
