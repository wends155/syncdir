# Contributing to syncdir

## Build and check on Windows

Install Git, stable Rust through rustup, Visual Studio Build Tools with the desktop C++ workload and a Windows SDK. Use PowerShell 7 in the repository root. The application targets the Windows user session and uses the registry and notification area.

```powershell
rustup toolchain install stable --profile minimal --component rustfmt,clippy
cargo +stable build --locked
cargo +stable fmt --all -- --check
cargo +stable clippy --locked --all-targets --all-features -- -D warnings
cargo +stable test --locked --all-features --no-fail-fast
cargo +stable test --locked --doc --all-features
$env:RUSTDOCFLAGS = '-D warnings'
cargo +stable doc --locked --no-deps --all-features
```

Run the commands individually and resolve failures before submitting. The full test command includes doctests. The separate doc test command isolates example failures. Open `target\doc\syncdir\index.html` to review the generated API. The project script `./scripts/check-quality.ps1` also runs ast-grep when its `sg` command is installed.

Update the [operator guide](README.md), [architecture](architecture.md) and [specification](spec.md) when behavior changes. Preview Mermaid diagrams on GitHub and follow local links. Check the [Windows workflow](.github/workflows/windows.yml) on the proposed commit.

## Exercise recovery safely

Use a dedicated Windows test account, a disposable local source, an empty local target and a separate disposable SMB share. Keep these paths disjoint. Do not point a test instance at an existing mirror. Run under the account that owns the drive mapping.

1. Sync one small file and one file above the delta threshold. Compare both destinations using [the hash check](TROUBLESHOOTING.md#compare-a-stable-file).
2. Shorten the target without touching the source. Run **Sync Now** and compare again.
3. Change destination bytes while preserving size and timestamp. Enable content verification and confirm repair.
4. During a large update, disconnect only the disposable share. Reconnect and check the repaired bytes, logs and unaffected local target. Repeat after restarting the process.
5. Delete a disposable source file with propagation enabled and confirm that its archive copy can be recovered.

Record operating system, filesystem, share type, timestamps and results. Hosted Windows tests alone do not establish behavior during a real SMB disconnect.

## Release checklist for maintainers

1. Align the Cargo package and lockfile versions, date the changelog, and review Windows CI. Check that the tag is new and points to the intended commit.
2. Pushing a version tag triggers [Windows packaging](.github/workflows/package.yml). The [release script](scripts/build-release.ps1) runs quality checks, builds the optimized binary, checks CRT dependencies when dumpbin is available and packages the executable, license and README. Check the log for skipped checks.
3. Create a draft release for the same tag. Run [Stage Windows release assets](.github/workflows/stage.yml) from main with the successful tag packaging run ID. This uploads the ZIP and checksum to the draft.
4. Download both files, compare SHA-256 using the [installation instructions](README.md#install-on-windows-x64), inspect the archive and review release notes before publishing. Verify the public links afterwards.
