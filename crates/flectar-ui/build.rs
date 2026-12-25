// Cross builds don't link this script with the host's /STACK flag, and Slint's
// compiler overflows Windows' default 1 MB main-thread stack.
fn main() {
    // Slint 1.19 derives its gettext domain from the package name. Keep
    // using lang/*/LC_MESSAGES/flectar-mail.po for both compilation units.
    // SAFETY: this build script is single-threaded until the spawn below.
    unsafe { std::env::set_var("CARGO_PKG_NAME", "flectar-mail") };

    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(build)
        .expect("build script thread")
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}

fn build() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crates/flectar-ui lives under the repository root");

    // Application controls are painted from primitives in app.slint. Fluent is
    // only the deterministic implementation for the remaining layout/scroll
    // infrastructure and never selects a platform widget toolkit.
    let config = slint_build::CompilerConfiguration::new()
        // The `slint!` UI tests use the same edition, so they see the layout
        // and state behavior that the application gets.
        .with_edition((1, 19))
        .with_style("fluent".into())
        // A source phrase has one meaning throughout this application. Keeping
        // catalogs context-free avoids duplicate entries for shared controls.
        .with_default_translation_context(slint_build::DefaultTranslationContext::None)
        // Bundle the small gettext catalogs so desktop and mobile builds use
        // the same translations without depending on a system gettext install.
        .with_bundled_translations(root.join("lang"));

    // Compile the non-visual tray separately from app.slint. Slint otherwise
    // registers app.slint's embedded font through the tray's shared
    // globals, which creates an unintended native WindowAdapter for a
    // SystemTrayIcon-rooted component. Keep the same style and translation
    // configuration for both compilation units.
    let out_dir =
        std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    let tray_dependencies = slint_build::compile_with_output_path(
        root.join("ui/tray.slint"),
        out_dir.join("tray.rs"),
        config.clone(),
    )
    .expect("failed to compile Slint tray UI");
    for dependency in tray_dependencies {
        println!("cargo:rerun-if-changed={}", dependency.display());
    }

    // The UI reaches the look it is drawn with, a folder in ui/looks, as the
    // `look` library (docs/design-system.md, Looks). slint-project.json names
    // the UI's main file, and Flectar Mail's own look for this build and for
    // every tool. A build for another look names that one's folder here
    // instead.
    let config = match look() {
        Some(look) => config.with_library_paths(std::collections::HashMap::from([(
            "look".to_string(),
            root.join("ui/looks").join(look),
        )])),
        None => config,
    };
    slint_build::compile_with_config(root.join("slint-project.json"), config)
        .expect("failed to compile Slint UI");
}

/// The look this build is drawn with, when it isn't Flectar Mail's own. A
/// build has one look, so the default one pays nothing for the others.
fn look() -> Option<&'static str> {
    let asked: Vec<&str> = ["windows", "material", "apple"]
        .into_iter()
        .filter(|look| {
            let feature = format!("CARGO_FEATURE_LOOK_{}", look.to_uppercase());
            std::env::var_os(feature).is_some()
        })
        .collect();
    assert!(
        asked.len() < 2,
        "a build has one look, and its features ask for {}",
        asked.join(" and ")
    );
    asked.first().copied()
}
