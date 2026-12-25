//! A quick check of mail and UI logic with no third-party dependencies.
//! Include the original modules so the test cases and implementation stay
//! together. Keep modules that depend on build-script cfgs in the full suite.
#![cfg(test)]
#![allow(dead_code)] // Only the tests call these modules in this crate.

#[path = "../../src/avatar_tone.rs"]
mod avatar_tone;
#[path = "../../src/file_kinds.rs"]
mod file_kinds;
#[path = "../../src/notification_claim.rs"]
mod notification_claim;
#[path = "../../src/open_messages.rs"]
mod open_messages;
#[path = "../../src/composer/placeholders.rs"]
mod placeholders;
#[path = "../../src/preview_controls.rs"]
mod preview_controls;
#[path = "../../src/qr_scanner.rs"]
mod qr_scanner;
#[path = "../../src/sidebar_drag.rs"]
mod sidebar_drag;
#[path = "../../src/translation/names.rs"]
mod translation_names;
#[path = "../windows_clipboard.rs"]
mod windows_clipboard;

#[path = "../../crates/flectar-mail-core/src/jmap/css_colors.rs"]
mod css_colors;
#[path = "../../crates/flectar-mail-core/src/embed/store.rs"]
mod embedding_store;
#[path = "../../crates/flectar-mail-core/src/net/metered.rs"]
mod metered;
#[path = "../../crates/flectar-mail-core/src/mid_url.rs"]
mod mid_url;
#[path = "../../crates/flectar-mail-core/src/migration/prefs.rs"]
mod prefs;
#[path = "../../crates/flectar-mail-core/src/net/proxy/bypass.rs"]
mod proxy_bypass;
