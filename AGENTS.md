# Flectar Mail — working agreements

## After every change: commit, push, install

1. **Commit** all changes on the current branch (default:
   `upstream-merge2`). One logical change = one commit.
   Keep the untracked `session.v4.jsonl.zstd` out of commits.
2. **Push** to the fork: `git push fork <branch>`.
   (`origin` is upstream `flectar/mail`; `fork` is
   `ahnafnafee/flectar-mail`.)
3. **Install**: verify with
   `rustup run 1.99.1-x86_64-pc-windows-msvc cargo check --bin flectar-mail`,
   then build the release and install it:
   `cargo build --release` followed by
   `pwsh -NoProfile -File platform/windows/package.ps1`
   (Inno Setup installer). Do not report "done" until the
   check passes and the installer is staged.
