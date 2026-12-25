// Settings backups write every preference in one `serde_json::json!` object,
// and past about 40 keys its expansion needs more than the default 128 levels.
#![recursion_limit = "256"]

// Desktop and mobile launchers share the application. Keep generated Slint
// code in flectar-ui so editing a controller rechecks only this layer.
pub use flectar_mail_core;
include!("main.rs");
