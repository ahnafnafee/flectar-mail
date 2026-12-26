// Settings backups write every preference in one `serde_json::json!` object,
// and past about 40 keys its expansion needs more than the default 128 levels.
#![recursion_limit = "256"]

// Desktop and mobile launchers share the application. Keep generated Slint
// code in flectar-ui so editing a controller rechecks only this layer.
pub use flectar_mail_core;
#[cfg(target_os = "android")]
#[macro_use]
mod android_locals;
include!("main.rs");

/// Slint installs just one event loop proxy per process. Tests with their
/// own callback queue must run in separate processes even when Cargo runs
/// tests serially. Return true in the parent once the child has passed.
#[cfg(test)]
fn run_event_loop_test_in_child() -> bool {
    const CHILD: &str = "FLECTAR_EVENT_LOOP_TEST_CHILD";
    let thread = std::thread::current();
    let name = thread.name().expect("libtest names the test thread");
    if std::env::var(CHILD).as_deref() == Ok(name) {
        return false;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, name)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    // An unmatched filter would also exit successfully.
    assert!(
        output.status.success() && stdout.contains(name),
        "{name} in a separate process ({}):\n{stdout}{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    true
}
