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
cargo +stable build --locked --release
./scripts/test-windows-startup.ps1 -ReleaseExe ./target/release/syncdir.exe -DebugExe ./target/debug/syncdir.exe
```

Run the commands individually and resolve failures before submitting. The full test command includes doctests. The separate doc test command isolates example failures. Open `target\doc\syncdir\index.html` to review the generated API. The project script `./scripts/check-quality.ps1` also runs ast-grep when its `sg` command is installed.

Update the [operator guide](README.md), [architecture](architecture.md) and [specification](spec.md) when behavior changes. Preview Mermaid diagrams on GitHub and follow local links. Check the [Windows workflow](.github/workflows/windows.yml) on the proposed commit.

The startup checker requires a session free of any running syncdir. Its subprocesses use disposable APPDATA directories and bounded waits. The routing tests use mock registry, dialog and restart callbacks. Keep the ignored HKCU registry test disabled on shared runners. To check a ZIP and its adjacent `.sha256` file, use `./scripts/test-windows-startup.ps1 -ZipPath ./dist/<archive>.zip` with the actual archive name.

## Hosted Windows desktop tests

The [desktop workflow](.github/workflows/windows-desktop-tests.yml) builds the release executable on a disposable Windows runner. It runs on pull requests, pushes to main and manual dispatch. To repeat a run after the workflow lands on main, select **Actions → Windows desktop tests → Run workflow** and choose the branch. Match the run SHA to the commit under review.

The [shell checks](scripts/test-windows-shells.ps1) exercise help and version in a CMD batch file and via `Start-Process -Wait -PassThru` in Windows PowerShell and PowerShell 7. Inspect the exit status in the job log and the separate output files in the seven-day `windows-desktop` artifact. The workflow checks the published v0.1.14 ZIP against a pinned SHA-256 before running the rollback test. Update the URL and digest together after verifying any new baseline.

The [desktop harness](scripts/test-windows-desktop.ps1) needs a disposable Windows session free of other syncdir instances. It uses temporary profiles and test folders. Debug logging records process-specific menu IDs so the harness can send Reload and Exit directly to the candidate's tray window. Keep the real registry test disabled. Launching with `--autostart` exercises the login code path without signing out.

Check the evidence for skipped cases. A passing hosted job cannot establish visible tray placement, momentary console flashes, actual sign-in or interactive shell prompt timing. Use the checklist below before release.

## Interactive Windows sign-off

Use a disposable profile or VM and independent local test folders. Record the Windows build, shell and terminal host, rustc version, tested executable and observed results.

1. From Explorer, launch the extracted release with no config and follow the setup dialog. Run the configured executable twice and confirm one icon and no console flash. Sync a test file and compare hashes.
2. Register from a path containing spaces and non-ASCII characters, sign out and back in, then check the icon, log trigger and sync. Check for a console flash or modal. Unregister and restore the test account's original setting.
3. Reload three times after valid configuration changes and check that each leaves one working daemon. Reject an invalid reload and check that the current worker continues. Try an invalid configuration with manual and unattended startup and check the diagnostics and exit status.
4. In interactive cmd.exe, Windows PowerShell and PowerShell 7, including Windows Terminal, record prompt timing, output, redirection and status. Compare direct invocation, pipelines and the [explicit-wait example](README.md#cli-options) against the previous executable.
5. Exit from the tray, confirm workers shut down and the final log entry is present. Start the known-good previous version at the same path and confirm it can still use the disposable configuration and cache.

Run the Windows and packaging workflows manually on the branch and record both run URLs and the commit. Complete desktop sign-off before publishing.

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
2. Pushing a version tag triggers [Windows packaging](.github/workflows/package.yml). The [release script](scripts/build-release.ps1) runs quality checks, builds and checks the optimized binary, checks CRT dependencies when dumpbin is available and packages the executable, license and README. The workflow verifies the checksum and extracted executable before uploading the artifact. Check the log for skipped checks.
3. Create a draft release for the same tag. Run [Stage Windows release assets](.github/workflows/stage.yml) from main with the successful tag packaging run ID. This uploads the ZIP and checksum to the draft.
4. Download both files, compare SHA-256 using the [installation instructions](README.md#install-on-windows-x64), inspect the archive and review release notes before publishing. Verify the public links afterwards.

## Backup acceptance

Use disposable APPDATA and LOCALAPPDATA trees, disjoint sources and outputs and a session without another instance. The desktop workflow verifies the v0.1.15 rollback ZIP before using its executable. For a local run with a verified previous executable, use PowerShell 7.

```powershell
./scripts/test-windows-backups.ps1 -Exe ./target/release/syncdir.exe -TestRoot $env:TEMP -EvidenceDir ./evidence/backups -PreviousExe ./rollback-015/syncdir.exe
```

The package workflow uses `-Smoke` against the extracted binary. Review the JSON evidence for skipped or failed cases. Keep actual workstation and project data out of artifacts. Record the tested commit, Windows and storage versions, times, inventory counts and result for each [manual gate](proposal/implementation_plan_v0.2.0.md#manual-acceptance). Require real SMB reconnects, two-host locking, verified file recovery, actual sign-in and downgrade. M02 and M03 are optional vendor checks under existing site procedures. Stop release if a required result is missing.

Run `cargo test --locked --lib journal_and_publication_crash_matrix` for the subprocess recovery drill. The extra receipt-loss case removes both receipts after a rename and expects a recovery warning and exactly one existing folder. The test creates a temporary project for each boundary, exits the child without unwinding and starts the manager twice against the same state. Expect no copy before request acceptance and one verified copy afterward. The termination hooks compile only into tests.

For the local storage probe, allow at least 3 GB of free space and run `cargo test --locked --release --lib snapshot_storage_probe -- --ignored --nocapture`. Compare elapsed time and logical payload I/O on equivalent machines. Windows CI also samples test-process memory and CPU. Run the desktop fixture separately for mirror latency under load. These synthetic measurements cannot predict NAS throughput.

### Isolated SMB fixture

Windows CI runs `scripts/test-windows-smb.ps1` on a disposable Windows runner. It needs an interactive desktop, PowerShell 7, SMB server cmdlets, a debug library test executable and the release application. The script uses a unique temporary share accessible to the runner identity and removes only that fixture. It exercises conflicting writers, three share interruptions, two fresh processes per recovery and a rate-limited combined run. No fault controls are present in the packaged executable.

Check the `windows-smb` artifact and the workflow log for the outcome and cleanup. A blocked capability requires a Windows lab run. A successful local loopback still leaves two-host and NAS testing open. Use the [site acceptance record](docs/backup-acceptance.md) for M01 and M04.
