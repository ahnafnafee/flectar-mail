# Contributing to Flectar Mail

Thank you for helping improve Flectar Mail. Keep changes focused, reviewable,
and safe for a mail client that handles private user data.

## Flectar Mail Sync, free for contributors

Anyone with a non-trivial contribution in the past 12 months gets a year of
Flectar Mail Sync for free: a merged pull request, a meaningful translation
on Weblate, or a valid security report. The maintainers decide what counts
as non-trivial. Email [hello@flectar.com](mailto:hello@flectar.com) with a
link to your contribution, and you'll get a code to enter in Flectar Mail
under Settings → Sync → Redeem a code. The year covers all your devices and
starts after any trial or paid time you have left. Contribute again for
another year.

## Before starting

- Search existing issues and pull requests before opening a duplicate.
- Open an issue before substantial features, architecture changes, new
  dependencies, protocol changes, or user-visible licensing changes.
- Never submit real mailbox contents, credentials, OAuth tokens, signing
  material, or personal fixture data. Use reserved `.example` domains.

## Translations

Translate the application through [Weblate](https://translate.flectar.com/).
Translations come with the same
[additional permissions](LICENSING.md#additional-permissions) as code, and
Weblate asks you to accept them before you translate.
Weblate owns the catalogs in `lang/*/LC_MESSAGES/` and sends them back as pull
requests, so other pull requests must not edit them. When a change adds, edits
or moves translatable strings in `.slint` files, run
`scripts/update-translation-template.sh` (it needs `slint-tr-extractor` 1.19.0)
and commit only `lang/flectar-mail.pot`. Weblate merges the template into every
language after the change reaches `main`. Releases require complete Spanish and
Russian translations, which `scripts/check-translation-completeness.sh es ru`
checks.

README translations are maintained directly in this repository:

- Use [README.md](README.md) as the source and add
  `docs/readme/README.<locale>.md`, following
  [Spanish](docs/readme/README.es.md) or
  [Simplified Chinese](docs/readme/README.zh_Hans.md).
- Translate the complete document, including image alternative text, while
  preserving link destinations, commands, filenames, and technical identifiers.
  Resolve relative links from `docs/readme/`: use `../../resources/` for images,
  `../../README.md` for English, and sibling filenames for other translations.
- Add the language's native name to the language selector in every README
  translation and in the English README. Highlight each file's own language.
- Keep the same sections and shared screenshots. When updating documentation,
  update translations where possible and note any remaining gaps in the pull
  request.

## Accessibility and security

Read [ACCESSIBILITY.md](ACCESSIBILITY.md) when changing the interface or
reporting an accessibility barrier. Report vulnerabilities privately using
[SECURITY.md](SECURITY.md), rather than opening a public issue.

## Platform code

Shared code selects platform behaviour with capability aliases such as
`mobile`, `desktop` and `linux_desktop`, not operating-system names. Only the
platform layer names a mobile operating system. Read
[Platform architecture](platform/README.md) before changing platform-specific
code or proposing a new platform; new platforms start as community-maintained
ports.

## Contribution licensing

Contributions are licensed under the same license that applies to the files
being changed, usually `AGPL-3.0-only`. By submitting a contribution to files
under the AGPL, you give it the two
[additional permissions](LICENSING.md#additional-permissions) in
`LICENSING.md`, which let the iPhone and iPad app be offered through Apple's App
Store and TestFlight. Contributors retain copyright and must have the right to
submit their work under those terms. If an employer or
another organization owns your work, obtain its authorization before
contributing.

## Pull requests

- Keep one logical change per pull request.
- Explain the problem, the chosen solution, tests, and user-visible effects.
- Add or update tests for behavior changes.
- Disclose material use of generative tools. You remain responsible for every
  submitted line and for confirming that generated material has valid
  provenance and compatible licensing.
- Preserve third-party copyright and license notices.
- Do not add dependencies or copied assets without documenting their source,
  version, license, and required notices.
- After a dependency change, run `scripts/update-flatpak-cargo-sources.py`:
  the Flatpak builds offline from the crates that file lists.

## Local validation

### Short edit and test cycles

From the repository root, pick the smallest suite that covers the edit.
Append a test name to any test command to filter it.

| Command | What it builds |
| --- | --- |
| `cargo test-fast` | Selected dependency-free tests from the original source files in [the focused suite](tests/fast/lib.rs). |
| `cargo check-core` or `cargo test-core` | The mail engine without the desktop UI. |
| `cargo check-ui` | The Slint project, tray and translations. Skips compiling the generated Rust. Add `--features look-windows`, `look-material` or `look-apple` to check another look. |
| `cargo test-component tray_tooltip` | One [headless component harness](crates/flectar-component-tests/tests) by filename without `.rs`. It builds the software renderer and the imported components without the app window, mail engine or GPU backend. |
| `cargo check --bin flectar-mail` or `cargo test-app` | The application with its normal features. The latter runs library unit tests without linking every integration test. |
| `cargo check-cpu`, `cargo run-cpu`, `cargo test-cpu` | The software renderer with remote-content support. |

The window and tray compile once per profile, target and feature set in
`flectar-ui`. Keep the same renderer and look while iterating. Changing a
Slint source, bundled resource or translation can rebuild this crate.
Use `slint-viewer .` to preview layout changes without a Rust build.
To check cache reuse, run `cargo check --bin flectar-mail --timings` before
and after a Rust-only application edit. The second report should omit
`flectar-ui` from the rebuilt crates.

Run `cargo test -p flectar-component-tests` for all the independent component
tests. Put new standalone Slint harnesses in that package and keep those that
use `AppWindow` or the mail engine in `tests/`. Both packages participate in
`cargo test` from the repository root and in the workspace checks.

For hard-drive builds, keep intermediate and final files together in
`target/` so Cargo can use hard links. This is the default. If you previously
set `build.build-dir` in `.cargo/local.toml`, remove that setting to use the
checkout's drive again. Changing build directories can require a one-time
rebuild. Keep the cache between edits and use the narrowest command above
that covers your change.

For a Windows installer, run
`pwsh -NoProfile -File platform/windows/package.ps1 -BuildRelease` from the
repository root. This builds the executable and the Windows-style DLL with
matching compiler flags so they can share release dependencies. Add
`-SkipLook` to package only the default look, or `-Install` to install it.

On Windows, `pwsh -File scripts/build-android-dev.ps1` makes an ARM64
debug APK with the default look. Add `-Abi x86_64` for an x86-64 emulator.
Its `android-dev` Cargo profile keeps the desktop debug build lock free.
On the same volume, the development script hard-links the native library
into the Gradle staging directory. Release builds retain separate copies
of the two looks.
The APK is under `target/android/dev/<abi>/gradle/app/outputs/apk/debug/`.
Use `scripts/build-android-universal.ps1` for both looks and architectures.

### Full checks

Run the checks relevant to your change:

```bash
cargo fmt --all -- --check
python3 scripts/check-platform-gates.py
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
slint-viewer --check .
```

CI runs the tests with [cargo-nextest](https://nexte.st/), which gives each
test a process of its own. To run them the same way, use
`cargo nextest run --workspace --all-targets --locked`.

Development and test builds give handwritten workspace crates line tables only, enough
for file and line numbers in a panic backtrace. Dependencies, including the
patched crates under `crates/`, and the generated UI get no debug info, so their frames show a
function name without a file or line. For a debugger session, build with
`--profile debugging`, for example `cargo build --profile debugging --bin
flectar-mail` or `cargo test --profile debugging -p flectar-mail-core`. Its
output goes to `target/debugging`. Cargo's own `--profile debug` doesn't give
full debug info here.

UI changes must be rendered and inspected in light and dark themes. Responsive
changes must also be checked at the documented phone and tablet preview sizes.
Use fictional data in screenshots.

Icon sources, generation and sizing are documented in
[Lucide icons](ui/icons/lucide/README.md).

## Licensing of accepted contributions

Accepted contributions are published as part of Flectar Mail under
`AGPL-3.0-only` with the additional permissions in `LICENSING.md`, unless a file
is explicitly identified as third-party material under another compatible
license.
