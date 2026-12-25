//! Compiling the generated window and tray here lets Cargo reuse them when
//! application code changes or the application is compiled as a test harness.
// Explicit --all-targets can still request a separate unit-test harness.
#![cfg(all(feature = "bindings", not(test)))]
#![recursion_limit = "256"]

slint::include_modules!();

pub mod tray_ui {
    include!(concat!(env!("OUT_DIR"), "/tray.rs"));
}
