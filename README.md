# syncdir

> Windows tray utility for real-time folder synchronization and scheduled, verified backups.

## Scheduled backups in v0.2.0

Choose **backup only**, **real-time sync only** or **both** in the same `%APPDATA%\syncdir\config.toml`. Append backup tables after the existing root settings. [Set up a project backup](docs/backups.md) for complete, dated folders with BLAKE3 verification. If you downloaded the ZIP, open the [online backup guide](https://github.com/wends155/syncdir/blob/main/docs/backups.md).

For ABB and GE, use a folder containing completed vendor backups or exports by default. Working-folder snapshots are optional. Test with disposable files and verify recovery to a clean folder. Backups skip unchanged content by default. Budget space for each full revision. There is no automatic ZIP compression or backup deletion.

Choose the **hardened** Windows x64 download for improved mirror isolation, [tray availability checks and run metrics](https://github.com/wends155/syncdir/blob/main/docs/backups.md#checking-a-run-in-a-hardening-build). Both downloads report v0.2.0. Verify the filename and checksum before installing.

## Overview

`syncdir` is a lightweight, low-footprint Windows background utility that mirrors a local source folder to one or more target destination directories (such as local folders or mapped network shares) in real-time. It operates within the user login session to inherit appropriate permissions for accessing network drives.

While you are signed in and syncdir is running, backup jobs can run daily, weekly or monthly. Test your share and sign-in behavior with the [site checklist](docs/backup-acceptance.md) before deployment.

For real-time mirrors, syncdir chooses a write strategy by file size.
- Files smaller than 10 MiB are staged beside the target and renamed after the configured checks.
- Files 10 MiB or larger are segmented into 1 MiB blocks. When the destination still matches its cached snapshot, syncdir writes only changed blocks. Otherwise it rebuilds the file from the source.

## Install on Windows x64

1. Download the ZIP and its matching `.sha256` file from the [latest release](https://github.com/wends155/syncdir/releases/latest). Put both in the same folder.
2. In PowerShell, run the following from that folder. Adjust the version for a different release.

```powershell
$zip = 'syncdir-v0.2.0-hardened-x86_64-windows.zip'
$expected = (Get-Content "$zip.sha256" -Raw).Split(' ')[0]
if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $expected) { throw 'Checksum mismatch' }
Expand-Archive $zip -DestinationPath .\syncdir-0.2.0-hardened
```

3. Exit any running instance. Start `syncdir.exe` from the extracted folder under the account that can access all shares. When upgrading, review your existing configuration first. Syncing can overwrite target edits.
4. For a first mirror test, use two separate, disposable directories. Add a file to the source, choose **Sync Now**, and compare both copies with `Get-FileHash`. Check `%APPDATA%\syncdir\logs` for errors. Logs rotate daily with up to seven files.

**Upgrading from v0.1.x** — Choose **Exit** in the tray before replacing `syncdir.exe`. You can keep your configuration and cache. If you use **Start on System Startup**, keep the executable at the same path or run `--register-startup` from the new location to update the sign-in command.

## Usage / Quick Start

The release executable runs in the Windows notification area without a console. Debug builds retain a console and also write daemon logs to stdout.

If the configuration file is missing, syncdir creates `%APPDATA%\syncdir\config.toml` and exits. An interactive launch shows the full path in a setup dialog. At Windows sign-in, syncdir writes the instructions to its log and exits without a dialog. Edit the paths, save the file and start syncdir again. Look for the icon in the notification area, including its overflow menu.

Choose **View Logs** from the tray menu or open `%APPDATA%\syncdir\logs`. Choose **Exit** from the tray menu to stop synchronization and shut down.

### Configuration

For backup-only operation, replace the generated mirror example with a [backup configuration](docs/backups.md). For both modes, keep the mirror settings first and append the backup tables below them.

Mirror settings and defaults in `config.toml`
```toml
# Source directory to sync
source_dir = "C:/Users/Example/source_folder"

# Primary destination directory
dest_dir = "Z:/dest_folder"

# Optional additional destination directories for multiple targets
# dest_dirs = [
#     "Y:/backup_folder_1",
#     "X:/backup_folder_2"
# ]

# Real-time change notification debounce duration in seconds
debounce_seconds = 3

# Directory presence check retry/polling interval in seconds (default: 10)
retry_interval_seconds = 10

# Whether to propagate file deletions from source to destination
propagate_deletions = true

# Minimum file size to trigger block-level delta sync (default: 10 MiB)
block_sync_threshold_bytes = 10485760

# Size of segments for delta sync (default: 1 MiB)
block_size_bytes = 1048576

# Verify written blocks by reading back and comparing Blake3 signatures
verify_writes = true
```

### Configuration reference

The values below are from the generated template. Keep all required fields when writing TOML manually. After editing, use **Reload Config** and check the logs.

| Key | Template | Rules |
|---|---|---|
| `source_dir` | Placeholder | Required absolute folder. An unavailable source can start offline. |
| `dest_dir`, `dest_dirs` | One placeholder | Supply a single path, an array, or both. At least one destination is required. Keep all roots separate and non-nested. |
| `debounce_seconds` | 3 | Positive integer seconds to wait after changes. |
| `retry_interval_seconds` | 10 | Optional positive integer seconds for reachability checks and failed verification scans. |
| `propagate_deletions` | true | Required boolean. False leaves deleted source files at the target. |
| `block_sync_threshold_bytes` | 10485760 | Required integer at least as large as a block. Equality with the threshold selects delta sync. |
| `block_size_bytes` | 1048576 | Required integer from 1 to 67108864 bytes. Changing either block setting invalidates cached signatures. |
| `verify_writes` | true | Required boolean. True selects full readback and false disables it unless overridden. |
| `verification_mode` | Omitted | Optional string overriding `verify_writes`. See below. |

Use `"C:/Data"` or a literal string such as `'C:\Data'`. For a UNC share use `'\\server\share\mirror'`. A mapped drive must be visible in the session running syncdir.

### What gets checked

| Mode | Staged small file | In-place large file |
|---|---|---|
| `disabled` | No optional readback | No optional readback |
| `metadata_and_flush` | Check length and flush | Flush and check length |
| `sampled` | Read back the full staged copy | Read up to four modified blocks |
| `full` | Read back the full staged copy | Read every modified block |

**Sync Now** performs ordinary reconciliation. Even full write verification skips blocks that were never rewritten. Use [content verification](#detecting-and-repairing-destination-drift) if you suspect damage to existing bytes.

### CLI Options

`syncdir` can also be run with specific command-line arguments:
- `syncdir --help` or `-h`: Prints help and usage details.
- `syncdir --version` or `-v`: Prints current package version.
- `syncdir --register-startup`: Adds `syncdir` to the Windows Startup Registry (HKCU Run key).
- `syncdir --unregister-startup`: Removes `syncdir` from the Windows Startup Registry.
- `syncdir --autostart`: Starts the daemon unattended. Windows passes this flag at sign-in.

For scripts that need an exit code or complete output before continuing, wait for the process and redirect both streams. For example, run this in PowerShell from the directory containing `syncdir.exe`.

```powershell
$process = Start-Process -FilePath .\syncdir.exe -ArgumentList '--help' -Wait -PassThru `
    -RedirectStandardOutput .\syncdir-stdout.txt -RedirectStandardError .\syncdir-stderr.txt
$process.ExitCode
Get-Content -LiteralPath .\syncdir-stdout.txt
```

An interactive `cmd.exe` prompt can return before a GUI application exits. The command still has its own exit code, which an explicit wait can retrieve.

## Operational limits

- Keep independent backups. Deletion archiving does not preserve previous versions of overwritten files.
- Avoid a top-level `.syncdir_archive` in the source. It can collide with cleanup on the destination.
- A normal scan can skip inaccessible subfolders and still report success. Review warnings before relying on the result. Incomplete enumeration suppresses the scan's deletion pass.

## API Surface

For integration details, refer to the library crate modules:
- `syncdir::config`: Configuration parsing, validation models, and `ConfigBuilder`.
- `syncdir::daemon`: `SyncDaemon` orchestrator, background thread management, and `DaemonTrayHandler`.
- `syncdir::db`: Local SQLite signature caching database, `HashStore` trait, and `StoreConfig`.
- `syncdir::error`: Structured error types and causal error chaining with `SyncError`.
- `syncdir::monitor`: Filesystem event watcher (`DirectoryWatcher`).
- `syncdir::net`: Win32 UNC and SMB connection resolution (`try_resolve_alternate_path`).
- `syncdir::startup`: Platform-specific Startup Registry configuration (`StartupRegistry`).
- `syncdir::sync`: Delta synchronization engine, `DirtyBlockRange` batching, and worker routines.
- `syncdir::tray`: Tray-icon menus, tooltip state machine (`TrayState`), and event loops.

## Archive retention

This cleanup applies only to deleted mirror files. Scheduled snapshots are kept until you remove them.

The first component under `.syncdir_archive` records the time of deletion in epoch milliseconds and a four-digit nonce. Cleanup uses that time for nested files too. Files expire after 30 days. Above 10 GiB, cleanup can remove younger entries, oldest first. Unknown or future timestamps count toward the limit but are preserved with a warning. Review those entries manually if the archive stays over capacity.

## Detecting and repairing destination drift

Ordinary scans check the source against its recorded size and timestamp. They also check the target size and allow up to two seconds of target timestamp rounding for SMB. If the destination was shortened, extended or visibly changed, run **Sync Now** to repair it. Large-file updates invalidate the stored snapshot before writing. If interrupted, the next sync rebuilds the file. A partial file can remain visible until that repair finishes.

Changes that preserve size and fall inside the timestamp tolerance can escape ordinary scans. To compare file contents, exit the running instance and launch from PowerShell with an interval in seconds.

```powershell
$env:SYNCDIR_VERIFY_SECONDS = "86400"
.\syncdir.exe
```

Each target worker runs a verification scan when both sides are online, then waits the configured interval after success. Incomplete scans retry after the configured retry interval. Leave the variable unset or set it to zero before launch to disable scheduling. The default is off. Invalid numeric input logs a warning and disables scheduling. This variable is separate from TOML.

A verification scan performs normal reconciliation, including configured deletion archiving, and compares bytes before trusting cached files. It repairs differences from the source. Expect reads of both copies of unchanged files and extra network traffic on SMB. Schedule accordingly. Library callers can request one pass with `SyncEngine::run_verification_scan` on a local engine and a cancellation flag.

## Further reading

[Troubleshooting and recovery](TROUBLESHOOTING.md) · [Build, test and release](CONTRIBUTING.md)

[Architecture](architecture.md) · [Behavioral specification](spec.md) · [Release history](CHANGELOG.md) · [MIT license](LICENSE)
