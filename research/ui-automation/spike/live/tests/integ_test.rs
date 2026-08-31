//! Integration tests against a running molf window.
//!
//! They require the application to be up with an accessibility provider. On
//! Linux that means Xvfb + D-Bus + AT-SPI2, which `spike/integ.sh` sets up —
//! it follows xa11y's own harness step for step.
//!
//! Run with: ./integ.sh
//!
//! All tests are `#[ignore]` — the harness runs them with `--ignored`.

mod integ;
