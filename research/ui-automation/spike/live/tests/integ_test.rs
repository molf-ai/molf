//! Integration tests against a running molf window.
//!
//! They require the application to be up with an accessibility provider. On
//! Linux that means Xvfb + D-Bus + AT-SPI2, which `spike/integ.sh` sets up —
//! it follows xa11y's own harness step for step.
//!
//! Run with: ./scripts/live-tests
//!
//! They are not `#[ignore]`: the crate is outside `default-members`, so an
//! ordinary `cargo test` never builds it, and `#[ignore]` keeps its own
//! meaning — a test that is temporarily broken.

mod integ;
