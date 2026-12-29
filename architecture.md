# Project Architecture: syncdir

This document outlines the architecture, design patterns, and contracts for the Windows user-session background sync utility `syncdir`.

## 1. Project Overview
`syncdir` is a lightweight, low-footprint Windows background utility that mirrors a local source folder to one or more destination directories (local folders or mapped network shares) in real-time. It is written in Rust, runs completely in user-space, and manages its user interface and health status indicators via a Windows system tray icon.

## 2. Project Objectives & Key Features

### Primary Objectives
* **Bandwidth Optimization**: Minimize network traffic by only writing modified blocks of large files over the local network (SMB).
* **Zero Admin Requirements**: Run completely within the standard user's Windows login session without needing administrator privileges.
* **Instant & Reliable Sync**: Provide real-time sync for active folders and use fallback scans to reconcile missed events.
* **Sleek UX**: Run silently in the background with a clean Windows system tray interface and dynamic status reporting.

### Key Features
* By default files of at least 10 MiB use 1 MiB blocks. A trusted target permits selective writes. Otherwise the engine rewrites the entire file.
* Each destination has its own SQLite cache. It avoids reading unchanged blocks during ordinary sync. Verification scans intentionally read both copies.
* A watcher forwards events through a broadcaster to independent workers. Each worker debounces changes for three seconds by default.
* **Deletion archive** — With deletion propagation enabled, syncdir moves deleted target entries into `.syncdir_archive`. Normal overwrites do not retain previous versions.
* **Startup Target Telemetry & Diagnostic Logging**: On launch, `syncdir` queries Windows Registry (`HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion`) for OS version/edition, build number, arch, hostname, username, and app version (`SystemDiagnosticInfo::collect()`). It tests reachability (`dest.exists()`) for each resolved target and logs `INFO` (online) or `WARN` (unreachable).
* **System Tray Menu**: Right-click menu displaying status details for each configured destination, with options to "Open Config", "Reload Config" (validates configuration, returns `TrayExitReason::Restart` to `main()`, unregisters tray icon, and re-launches process), "View Logs", "Sync Now", "Start on System Startup" (registry auto-start toggle), "About" (version & copyright modal), and "Exit".
* **Single-Instance Process Execution**: On boot, `syncdir` acquires a session-local named Win32 mutex (`Local\syncdir_single_instance`) wrapped in a `SingleInstanceGuard` RAII handle. If another instance is already running, the secondary process outputs a message to stderr and exits with code 0 without spawning duplicate tray icons.

### Non-Goals
* Two-way directory synchronization (strictly one-way source -> destination).
* WAN/Cloud optimization (designed purely for high-speed, local network/SMB shares).
* Complex Graphical Restore Interface (restore is handled manually via standard file explorer).

## 3. Language & Runtime
* **Language**: Rust (Edition 2024)
* **Runtime**: Windows 10 and above (User login session)
* **Toolchain**: `stable-x86_64-pc-windows-msvc` (MSVC Linker)

## 4. Project Layout
```
syncdir/
├── Cargo.toml            # Project dependencies and workspace config
├── Cargo.lock            # Cargo lockfile
├── build.rs              # Windows PE executable resource compilation script (winres)
├── syncdir.ico           # 32x32 32bpp Windows application icon asset
├── LICENSE               # Project MIT license
├── README.md             # Project README documentation
├── architecture.md       # Technical design (this file)
├── spec.md               # Behavioral specifications
├── context.md            # Decisions and history
├── .agents/              # TARS rules, workflows, and scripts
├── tests/
│   ├── integration_tests.rs # Integration testing suite (12 scenarios)
│   ├── property_tests.rs    # Proptest generative invariant suites (8 properties)
│   ├── snapshot_tests.rs    # Insta golden snapshot tests (20 snapshots)
│   └── snapshots/           # Insta snapshot golden files
└── src/
    ├── lib.rs            # Crate library root and module declarations
    ├── main.rs           # Daemon entry point, runner orchestration, and telemetry
    ├── daemon.rs         # Background daemon lifecycle and worker orchestration
    ├── config.rs         # Configuration parsing and TOML path validation
    ├── path_util.rs      # Path canonicalization and normalization leaf
    ├── net.rs            # Win32 network UNC and mapped drive FFI
    ├── db.rs             # SQLite local database cache layer
    ├── error.rs          # Project-wide error definitions
    ├── monitor.rs        # ReadDirectoryChangesW event monitor
    ├── startup.rs        # Platform-specific registry auto-start hook
    ├── sync/             # Block delta sync engine and background workers
    │   ├── mod.rs        # Module facade and public exports
    │   ├── archive.rs    # Deletion archiving and archive retention pruning
    │   ├── delta.rs      # Blake3 block hashing and delta sync logic
    │   ├── engine.rs     # Core SyncEngine trait implementation and file operations
    │   ├── mock.rs       # In-memory MockSyncEngine for unit and integration testing
    │   ├── path_safety.rs# Reparse point and path traversal security checks
    │   ├── scanner.rs    # Recursive directory scanning and change detection
    │   ├── small_file.rs # Fast path small file copying and verification
    │   └── worker.rs     # Worker thread lifecycle, debouncing, and retry queues
    ├── tray.rs           # System tray icon event loop, menus, and process execution
    └── tray/
        └── assets.rs     # Compile-time icon RGBA buffer generation, .rdata tables, and icon cache
```

## 5. Module Boundaries

### `config`
* **Owns**: Parsing `config.toml` from `%APPDATA%\syncdir\config.toml`, strongly-typed path domain modeling via `TargetDir` (`TargetDir::new` enforcing drive roots `R:\`, UNC repair `\\172...`, and slash conversion at construction) and `DestinationCollection` (encapsulating destination lists with Windows case-insensitive deduplication while strictly preserving insertion order), encapsulated `TargetSyncConfig` with private fields and `TargetSyncConfigBuilder` enforcing construction invariants (non-empty destination collections, path format validation, recursive sync loop containment via `validate_target_containment`, strictly positive debounce and retry intervals, block size caps $\le 64$MB and positivity, and `block_sync_threshold_bytes >= block_size_bytes`), zero-copy `destinations()` slice, Serde backward-compatibility bridging via `RawConfig`, quote-aware TOML bracket parsing (`preprocess_config_toml`), strict path format validation (`Config::validate()` and `TargetDir::validate()` enforcing UNC network prefixes `\\` or drive letter targets `C:\`, `X:\`), and runtime settings.
* **Does NOT own**: Network path resolution (delegated to `net`), filesystem synchronization, database access.
* **Trait Interfaces**: None.

### `path_util`
* **Owns**: Crate-private path canonicalization leaf (`normalize_path`), drive root slash repair (`C:` -> `C:\`), single-backslash root normalization (`\` -> `\`), UNC backslash preservation, UNC host/share parsing (`parse_unc_host_and_share`), and lexical parent component collapsing (`collapse_components`). Pure leaf module with zero internal crate dependencies, resolving the historical circular dependency between `config` and `net`.
* **Does NOT own**: Filesystem access, configuration modeling, network resolution.
* **Trait Interfaces**: None.

### `net`
* **Owns**: Win32 network UNC and mapped drive FFI (`WNetGetConnectionW`, `WNetAddConnection2W`), `find_mapped_drive_for_unc` with `GetLogicalDrives()` bitmask optimization and Unicode prefix boundary detection, `try_resolve_alternate_path` translating between drive letters and UNC paths, and stack-allocated `[0u16; 512]` buffer management with clamped slice length.
* **Does NOT own**: Config parsing, database operations, sync worker logic.
* **Trait Interfaces**:
  * `NetworkResolver`: Trait abstraction for UNC alternate path resolution and authenticated SMB sessions.
* **Mock Availability**: `MockNetworkResolver` (implemented in `src/net.rs`) with configurable mappings and simulated SMB connection failures for unit testing.

### `daemon`
* **Owns**: Background daemon lifecycle (`SyncDaemon`), generic worker orchestration via `SyncEngineFactory` (`SqliteEngineFactory`), non-blocking asynchronous startup (deferring network checks to background threads), central directory watcher thread coordination (`spawn_watcher_coordinator`), command broadcasting (`spawn_command_broadcaster`), target sync loop validation against network shares (`SyncDaemon::validate_target_loops` accepting `&dyn NetworkResolver`), reconnection scan triggering, `DaemonHandle`, and RAII shutdown (`perform_shutdown`).
* **Does NOT own**: Low-level delta sync hashing, schema migrations, tray UI event loop.
* **Trait Interfaces**:
  * `SyncEngineFactory`: Abstract factory interface for engine instantiation per target directory.

### `db`
* Each target has an isolated SQLite store. See the [schema](#sqlite-cache-schema) for keys and the [migration rules](#migration-strategy) for invalidation. The scanner loads records in bulk. Directory deletions use indexed prefix ranges.
* **Does NOT own**: Calculating block hashes or filesystem read/writes.
* **Trait Interfaces**:
  * `HashStore`: Interface for persisting and querying file block signatures (`BlockHash`).
* **Mock Availability**: `MockHashStore` (implemented in `src/db.rs`) for in-memory unit testing.

### `sync`
* The sync engine checks source and target metadata before consulting cached block hashes. Each worker owns a debounce queue, reachability state and reusable buffer. Scans skip reparse points and suppress deletion propagation after incomplete traversal.
* **Submodules**:
  * `sync::engine`: Core `SyncEngine` trait and concrete implementation for file sync/deletion and scan execution.
  * `sync::delta`: In-place delta synchronization, chunked file reading, Blake3 block hashing, and dirty range management.
  * `sync::small_file`: Fast-path atomic small-file streaming, write verification, and staging.
  * `sync::scanner`: Directory traversal, case-insensitive deletion detection, cancellation, and safety threshold checks.
  * `sync::archive`: Retention-based archive subfolder management, timestamped backups, and safe directory pruning.
  * `sync::path_safety`: Win32 reparse point validation, ancestor junction guards, and path traversal defenses.
  * `sync::worker`: Background worker lifecycle, debounce priority queues, exponential backoff, and reachability tracking.
  * `sync::mock`: Thread-safe mock implementation (`MockSyncEngine`) for unit and integration testing.
* **Does NOT own**: Watching directories, UI interactions, daemon lifecycle.
* **Trait Interfaces**:
  * `SyncEngine`: Core sync execution controller (featuring `sync_file`, `run_verification_scan`, `sync_file_to_dest_buffered`, `delete_file`, `delete_file_from_dest`, `prune_archive`, `run_full_scan`).
  * `SyncStatusObserver`: Decoupled listener interface for target destination connectivity transitions.
* **Mock Availability**: `MockSyncEngine` (implemented in `src/sync/mock.rs`) with dynamic sync/delete handlers, failure injection, and thread-safe call recording.

### `monitor`
* **Owns**: Starting the central directory watcher thread (`ReadDirectoryChangesW`) wrapped in `#[must_use]` `DirectoryWatcher`, empty relative path filtering, debouncing file events, and broadcasting `SyncCommand` events to destination sync workers via crossbeam/std mpsc channels. Visibility of `dispatch_event` restricted to `pub(crate)`. Decoupled from `Config` (ISP fix accepting `impl AsRef<Path>`).
* **Does NOT own**: Config parsing, sync execution (delegates to `SyncEngine` worker threads).

### `main`
* **Owns**: The entry point and daemon initialization. Private modules handle launch routing, startup reports, process restart and Win32 console, mutex and dialog operations. The `WinitStatusObserver` forwards worker status to the tray event loop.
* **Does NOT own**: Filesystem watching, tray menu construction, or SQLite database operations.

### `tray`
* **Owns**: Creating the system tray icon, registering menu event handlers, executing the windowless message pump, displaying system toast notifications, signaling clean process restart via `TrayExitReason` enum return from `run_tray`, displaying native error modal dialogs (`show_error_dialog`), event dispatching and UI loop abstraction via `TrayController`, managing `TrayState` (pure state container tracking strongly-typed `ConnectivityState` and `WatcherState` domain enum transitions, online destination counts, scan notices, and tooltip text formatting without Win32/winit UI side-effects), `DestinationState` parameter grouping with encapsulated precomputed `display_label`, state-transition-gated repaint Win32 IPC (suppressing duplicate `Shell_NotifyIconW` calls), guarded config reload background thread execution, qualified `%SystemRoot%\explorer.exe` process execution (`open_path`), and toggling Windows startup registration through the tray action handler.
* **Submodules**:
  * `tray::assets`: Compile-time 32×32 RGBA icon buffer generation (`const fn generate_status_rgba`), static `.rdata` tables (`STATUS_RGBA`), zero-panic array caching (`ICON_CACHE` via `OnceLock<[Icon; EngineStatus::COUNT]>`), and graceful healthy fallback.
* **Does NOT own**: Filesystem watching or database execution.

### `startup`
* **Owns**: Reading, registering, and unregistering Windows startup registry keys (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`).
* **Does NOT own**: Configuration validation, system diagnostic telemetry collection, or UI execution.
* **Trait Interfaces**:
  * `RegistryBackend`: Interface for Windows startup registry operations.
* **Mock Availability**: `MockStartupRegistry` (implemented in `src/startup.rs`) for cross-platform unit testing.

---

## 6. Dependency Direction Rules

| Module | May Import | Must NOT Import |
|--------|-----------|-----------------|
| `main` | `daemon`, `tray`, `config`, `sync`, `startup`, `error` | `db` (direct) |
| `daemon` | `config`, `net`, `monitor`, `sync`, `db` (via factory), `tray`, `startup`, `path_util`, `error` | `main` |
| `tray` | `sync`, `config`, `error`, `startup` (trait), `tray::assets` | `db` (direct), `main`, `daemon` |
| `tray::assets` | `EngineStatus` (super), `error`, `tray-icon` | All other modules |
| `monitor` | `sync`, `error` | `config`, `db`, `tray`, `main`, `daemon` |
| `sync` | `db` (trait), `config`, `net`, `path_util`, `error` | `monitor`, `tray`, `main`, `daemon` |
| `db` | `config`, `error` | `sync`, `monitor`, `tray`, `main`, `daemon` |
| `startup` | `config`, `error` | `sync`, `db`, `monitor`, `tray`, `main`, `daemon` |
| `net` | `path_util`, `error` | `config`, `sync`, `db`, `monitor`, `tray`, `main`, `daemon` |
| `config` | `path_util`, `error` | `net`, `sync`, `db`, `monitor`, `tray`, `main`, `daemon` |
| `path_util` | `std::path` only | All internal modules |
| `error` | None | All |

> **Cycle Resolution Note**: The historical circular dependency between `config` and `net` is permanently resolved by extracting path canonicalization into `path_util`. `config` imports `path_util` and `error` only; `net` imports `path_util` and `error` only. `monitor` does not import `config`, accepting `impl AsRef<Path>` instead.

---

## 7. Toolchain
* **Formatter**: `cargo fmt --check`
* **Linter**: `cargo clippy -- -D warnings`
* **Test Runner**: `cargo test`
* **Verification Command**: `cargo fmt --check && cargo clippy -- -D warnings && cargo test`

## 8. Error Handling Strategy
* We use `thiserror` to define a single project-wide `SyncError` enum with `#[non_exhaustive]`.
* Swallowing errors is strictly prohibited. If a sync fails (e.g. network share disconnects), it logs the warning and schedules a retry.
* Error propagation uses the standard `?` operator.
* **Causal Error Chains**: `SyncError` variants (`Db`, `Config`, `LockPoison`, `Watcher`, `Tray`, `Registry`) preserve causal error sources via `(String, #[source] Option<Box<dyn std::error::Error + Send + Sync>>)`. Dual constructors (`name` and `name_with_source`) exist for all multi-parameter variants.
* A write mismatch carries a target path and optional block index and hashes. The worker retries an event with exponential backoff up to ten times, then signals the observer if present.
* **Lock Poisoning Generalization**: `SyncError::LockPoison` represents general mutex poisoning across all modules rather than being coupled to database locks.
* The tray delegates startup changes to its action handler, which uses the configured registry backend.
* **Prevention Linting**: An ast-grep rule (`error-stringification-in-map-err`) enforces that errors inside `.map_err()` closures use `_with_source` constructors rather than lossy stringification.
* **Network Disconnect Classification**: `SyncError::is_network_offline()` inspects `std::io::Error::raw_os_error()` for Win32 SMB disconnect codes (53 `ERROR_BAD_NETPATH`, 59 `ERROR_UNEXP_NET_ERR`, 64 `ERROR_NETNAME_DELETED`, 67 `ERROR_BAD_NET_NAME`).
* Worker creation returns `Result<JoinHandle<()>, SyncError>`. Callers must handle thread creation failures separately from errors during synchronization.
* **Timestamp Safety**: File modification timestamps are normalized via `safe_modified_millis()` (clamping pre-1970 timestamps to 0 with warning logs) and restored via `safe_epoch_duration_millis()` (preventing wrapping integer underflow on `src_mod as u64`).


## 9. Observability & Logging
* **Framework**: `tracing` with `tracing-subscriber`.
* Both profiles write to `%APPDATA%\syncdir\logs\syncdir.log.YYYY-MM-DD` with daily rotation and a seven-file limit. Debug builds also trace to stdout. The CLI dispatches before tracing is initialized.
* **Log Levels**: `INFO` for file copy telemetry and target reachability, `WARN` for recoverable errors/unreachable targets, `ERROR` for crashes/network loss, `DEBUG` for file block comparisons.

## 10. Testing Strategy
* [Windows CI results](https://github.com/wends155/syncdir/actions/workflows/windows.yml) track the current suite.
* **Unit Tests**: Co-located `#[cfg(test)]` modules across `src/config.rs` (path normalization, mapped drive resolution, block size/threshold validation, builder invariants), `src/net.rs` (Win32 FFI buffer safety and mapped drive lookups), `src/db.rs` (CRUD, exact prefix cascade deletion, BlockHash signatures), `src/path_util.rs` (lexical parent component collapsing, UNC parsing), `src/startup.rs`, `src/tray.rs` (testing `TrayState` status transitions, open_path qualification, and tooltip text formatting), and the decomposed `src/sync/` submodules:
  * `src/sync/engine.rs`: Metadata timestamp tolerances, TOCTOU size protection, and directory creation.
  * `src/sync/delta.rs`: Blake3 chunk hashing, delta sync dirty block updates, and read-back verification.
  * `src/sync/small_file.rs`: Fast-path atomic staging, sampled verification, and zero-byte files.
  * `src/sync/scanner.rs`: Directory traversal recursion limits, permission bypass, and case-insensitive deletion detection.
  * `src/sync/path_safety.rs`: Traversal defense, reserved DOS devices, ADS rejection, and ancestor junction caching.
  * `src/sync/worker.rs`: Debounce min-heap queue stress testing, exponential backoff, and reachability tracking.
  * `src/sync/mock.rs`: Recording mock engine verification.
* **Integration Tests**: `tests/integration_tests.rs` simulating standard files, deletions, directory updates, configuration reload validation, rename event pairing, worker reachability offline drain guards, subsecond precision, and `run_tray` interface compilation.
* **Snapshot Tests**: `tests/snapshot_tests.rs` using `insta` (v1) for regression-guarding snapshot assertions on `Config` debug formatting, validation errors (including zero block size/threshold and zero debounce), `SyncError` display output (including `SyncError::WriteVerificationFailed` and `SyncError::Registry`), `TargetSyncConfig`, and `FileRecord` structures.
* **Property-Based Tests**: `tests/property_tests.rs` using `proptest` (v1) for invariant validation (block boundary division, TOML round-tripping, `is_metadata_up_to_date_raw` timestamp delta evaluation across ±10000ms, `DirtyBlockRange` chunk coalescing, path traversal safety wired directly to `is_safe_relative_path`, sync idempotency, and delta sync single-block isolation).
* **Assertions & Structural Diffing**: `pretty_assertions` (v1) for colorized diff output on test failure assertions across all test modules.
* **Shared Test Fixtures**: `Config::test_default()` helper for consistent test configuration across unit and integration tests.
* **Comprehensive In-Memory Mocks**: Four isolated mock implementations for isolated tests:
  * `MockHashStore` (`src/db.rs`): In-memory signature store without SQLite I/O.
  * `MockStartupRegistry` (`src/startup.rs`): In-memory registry backend without HKCU mutation.
  * `MockNetworkResolver` (`src/net.rs`): In-memory drive/UNC translator and SMB failure simulator.
  * `MockSyncEngine` (`src/sync/mock.rs`): Thread-safe recording sync engine with dynamic handler injection.

## 11. Documentation Conventions
* Every public struct, trait, and function must be documented using standard triple-slash `///` comments.
* Module-level documentation must be present at the top of each file.

## 12. Dependencies & External Systems
* **Production Dependencies**:
  * `notify` (v6): Cross-platform file monitoring wrapping `ReadDirectoryChangesW` on Windows.
  * `rusqlite`: Connection to local embedded SQLite database.
  * `blake3`: Extremely fast cryptographic hashing.
  * `tray-icon` (v0.14) & `winit` (v0.29): For system tray creation and event loop.
  * `serde` & `toml`: Parsing `config.toml`.
  * `thiserror`: Unified error handling.
  * `winres` (v0.1, Windows target build-dependency): Windows PE binary resource compilation embedding `syncdir.ico` application icon.
* **Development & Testing Dependencies**:
  * `tempfile` (v3): Temporary directory creation for integration tests.
  * `pretty_assertions` (v1): Colorized structural diff assertions.
  * `insta` (v1): Snapshot testing engine.
  * `proptest` (v1): Generative property-based testing framework.
* **Developer & Agent Tooling**:
  * `Narsil MCP`: Code intelligence for blast radius analysis, import graph, symbol discovery, and security scanning.
  * `Sequential Thinking MCP`: Structured multi-step reasoning for planning and audit phases.
  * `Context7 MCP`: Upstream documentation lookup for external crate APIs.
  * `Knowledge-RAG MCP` (`search_knowledge`): Local knowledge index for pre-ingested dependency API docs and TARS rule context. Query-first convention across `/toolcheck`, `/build`, `/plan-making`, `/feature`, `/issue`.

## 13. Architecture Diagrams

### Module Interaction Graph
```mermaid
graph TD
    main --> daemon & tray & config & sync & startup & error
    daemon --> config & net & monitor & sync & tray & startup & path_util & error
    daemon -.->|via factory| db
    tray --> sync & config & error & startup
    monitor --> sync & error
    sync --> db & config & net & path_util & error
    db --> config & error
    config --> path_util & error
    net --> path_util & error
    startup --> error
```

### Changes, scans and archive cleanup

```mermaid
flowchart TD
    Event[Watcher event] --> Fan[Broadcast to target workers] --> Queue[Debounce per target]
    Queue -->|file change| Check
    Scan[Scan source tree] --> Check{Tracked target size and time match?}
    Check -->|No| Rewrite[Copy all source bytes]
    Check -->|Yes| Verify{Verification scan?}
    Verify -->|Yes| Compare{Bytes match?}
    Compare -->|No| Rewrite
    Compare -->|Yes| Source
    Verify -->|No| Source{Source snapshot unchanged?}
    Source -->|Yes| Skip[Skip write]
    Source -->|No| Update[Stage small file or compare large blocks]
    Queue -->|delete| Policy
    Scan -->|eligible missing entries after complete scan| Policy{Propagate deletions?}
    Policy -->|Yes| Archive[Rename under archive root]
    Policy -->|No| Keep[Keep target]
    Cleanup[Periodic or post-scan pruning] --> Age[Remove expired entries] --> Capacity[Evict oldest eligible files above cap]
```

The engine checks the target against the **previous** record. A source edit can therefore reuse unchanged target blocks. The two-second tolerance applies only to destination time. A verification pass reads matching candidates before trusting them. Unknown or future archive times count toward the 10 GiB cap but are protected from pruning. The 30-day age limit does not guarantee 30 days of retention.

### Executable launch and restart

```mermaid
flowchart TD
    Entry[Classify launch arguments] --> Mode{Launch mode}
    Mode -->|CLI| Streams[Preserve redirects and attach to parent console if needed]
    Streams --> Command[Run command, flush streams and return status]
    Mode -->|Interactive or sign-in| Lock{Acquire session mutex}
    Lock -->|Existing instance| Duplicate[Exit successfully]
    Lock -->|Acquired| Logging[Initialize file logging and hold writer guard]
    Lock -->|Error| Report{Report startup outcome}
    Logging -->|Error| Report
    Logging -->|Ready| Config{Load and validate configuration}
    Config -->|Template created or fatal error| Report
    Config -->|Valid| Tray[Run daemon and tray]
    Tray -->|Fatal error| Report
    Tray -->|Exit or accepted reload| Stop[Shut down workers and tray]
    Stop -->|Exit| Flush[Drop log writer guard and return status]
    Stop -->|Reload| Restart[Release mutex and spawn current executable directly]
    Restart -->|Spawned| Flush
    Restart -->|Lookup or spawn failed| Report
    Report -->|Interactive or reload| Dialog[Show native guidance]
    Report -->|Sign-in| Flush
    Dialog --> Flush
```

Reports go to the file log when logging has started, or stderr when available before initialization. The writer guard stays in scope through the final diagnostic on ordinary exit. The panic hook requests immediate process exit, which can interrupt log delivery.

### Worker startup, recovery and shutdown

```mermaid
sequenceDiagram
    participant D as Daemon
    participant W as Watcher
    participant B as Broadcaster
    participant T as Target worker
    D->>T: Start one worker per destination
    D->>W: Start watcher coordinator
    D->>B: Start event distribution
    W->>B: Relative path event
    B->>T: Queue change
    opt Target unreachable
        T->>T: Suspend draining and check reachability
        T->>T: Reconcile after reconnect when source is online
    end
    opt Verification due and both sides online
        T->>T: Compare contents and repair
        T->>T: Use normal interval on success or retry delay on failure
    end
    D->>T: Signal cancellation
    D->>W: Join watcher
    D->>B: Join broadcaster
    D->>T: Join workers
```

Cancellation is cooperative. A blocking filesystem call can delay shutdown. A later scan reconciles work left in a queue.

### Large-file recovery boundary

```mermaid
sequenceDiagram
    participant W as Worker
    participant C as Target cache
    participant F as Destination
    opt Trusted snapshot
        W->>C: Read previous hashes
    end
    W->>C: Invalidate record before writing
    W->>F: Write dirty ranges in place
    alt Interrupted before publication
        Note over C,F: Destination may contain mixed bytes
        W->>F: Rebuild on next successful sync
    else Stream and configured checks succeed
        W->>C: Publish record and hashes together
    end
```

A scan may batch publication for up to 500 records. SQLite transactions cannot undo filesystem writes. Small files instead use a temporary sibling and rename it after checks.

## 14. Known Constraints & Technical Debt
* **Network Latency & Disconnect Resiliency**: If the network connection to a destination mapped share drops, `syncdir` records the failure for that specific target worker, falls back to the resolved UNC path via `NetworkResolver`, skips sync for the file, and retries with exponential backoff or during the next periodic scan when the share becomes reachable.
* **Local DB Location**: Stored in `%APPDATA%\syncdir\sigcache_<hash>.db` (where `<hash>` is the Blake3 hash of the destination directory path). If deleted, it will rebuild automatically during the next full scan by hashing the source directory.
* **UNC Path TOML Escaping Gotcha**: In standard TOML, double-quoted strings (`"\\172.16.0.60\share"`) unescape `\\` to a single backslash (`\172.16...`). `syncdir` works around this by pre-processing TOML strings to convert `\\` to `\\\\` before parsing, defensively auto-correcting single-leading-backslash UNC paths (`\172...` -> `\\172...`), and recommending single-quoted literal strings (`'\\172.16.0.60\share'`) or forward slashes (`"//172.16.0.60/share"`).
* The tray delegates startup changes to its action handler, which uses the configured registry backend.
* The active cache format is version 5. See the migration rules below.
* **Intermediate Ancestor Junction Protection**: Windows directory junctions and symlinks are actively audited via `verify_destination_not_reparse` along every ancestor component between the destination root and the target file, guarding against junction traversal attacks.

## 15. Data Model

### SQLite Cache Schema

| Column | Type | Constraints | Notes |
|--------|------|-------------|-------|
| **Table: file_metadata** | | | |
| `id` | INTEGER | PK, AUTOINCREMENT | File record ID |
| `relative_path` | TEXT | NOT NULL, UNIQUE | Relative file path from source root |
| `file_size` | INTEGER | NOT NULL | Last known size of the file |
| `last_modified` | INTEGER | NOT NULL | Source modification time in Unix milliseconds |
| | | | |
| **Table: block_hashes** | | | |
| `id` | INTEGER | PK, AUTOINCREMENT | Block record ID |
| `file_id` | INTEGER | FK (file_metadata.id) ON DELETE CASCADE | Reference to file |
| `block_index` | INTEGER | NOT NULL | Zero-indexed chunk position |
| `hash` | BLOB | NOT NULL | Blake3 256-bit hash (32 bytes: `BlockHash`) |

* **Indexes**: `idx_block_hashes_file_block` on `block_hashes (file_id, block_index)` for O(log N) block lookup performance.
* **PRAGMAs**: `journal_mode = WAL`, `synchronous = NORMAL`, `foreign_keys = ON`, `temp_store = MEMORY`.

```mermaid
erDiagram
    db_metadata {
        text key PK
        text value
    }
    file_metadata ||--o{ block_hashes : "has blocks"
    file_metadata {
        integer id PK
        text relative_path
        integer file_size
        integer last_modified
    }
    block_hashes {
        integer id PK
        integer file_id FK
        integer block_index
        blob hash
    }
```

### Migration Strategy
At startup, `SqliteHashStore::enforce_metadata` checks `db_metadata` for the format version, block size and threshold. A mismatch or partial metadata causes the file and block tables to be recreated. The absence of all three keys is treated as a fresh store. Rebuilding signatures requires source reads and may trigger full copies.

## 16. Environment Configuration
See the [configuration reference](README.md#configuration-reference) for TOML keys. Workers read `SYNCDIR_VERIFY_SECONDS` at startup. The logging filter reads `RUST_LOG` and defaults to info.

```toml
source_dir = "C:/Users/username/Documents"

# Multiple destinations:
dest_dirs = [
    "Z:/Backup",
    "Y:/SecondaryBackup"
]

# Single destination fallback (backward-compatible):
# dest_dir = "Z:/Backup"

debounce_seconds = 3
retry_interval_seconds = 10
propagate_deletions = true
block_sync_threshold_bytes = 10485760 # 10 MiB
block_size_bytes = 1048576 # 1 MiB
verify_writes = true # Verify rewritten blocks by hashing read-back bytes
```

## Scheduled backup subsystem

In the hardened v0.2.0 build, the daemon owns each worker immediately after spawn. Tray folder probes and Explorer requests use bounded channels separate from backup submission. The local receipt supplies the expected folder identity. The tray repeats checks before dispatching Explorer. Probes never create destination metadata or take a writer lock. Attempt counters are local to the worker thread and reset for each request attempt.

The application loader combines an optional complete legacy mirror with independent jobs. The library coordinator owns the optional mirror and passes a backup session to the tray. The tray submits actions off the UI thread, polls in-memory status and waits for the backup worker to stop before returning a restart request. The backup manager serializes local journal updates separately from file transfers. The mirror worker signals activity so backup chunks can yield. The snapshot path never invokes mirror deletion, signature-cache migration or in-place delta writes.

```mermaid
flowchart TD
    Config[ApplicationConfig] --> Sync[Optional SyncDaemon]
    Config --> Tray[One Windows tray]
    Tray --> Actions[Backup actions]
    Actions --> Manager[Schedule controller]
    Manager <--> Journal[Local SQLite journal]
    Manager --> Worker[Single snapshot worker]
    Worker --> Scan[Source inventory and strict staging]
    Scan --> Verify[Independent stage and source reads]
    Verify --> Publish[Exclusive rename and manifest commit]
    Publish --> Manager
```

Each request has an immutable operation ID. Attempts receive distinct staging paths. A server-side file lock serializes publication to the destination root. Prepared records bridge the gap between a directory rename and a committed manifest. SQLite and SMB do not share a transaction. Reconciliation must establish ownership and identity before treating an existing folder as a completed request. Ambiguity must preserve existing data.

The backup journal is separate from the mirror cache. Its schema v2 adds a nullable publication intent number to each request. On first use the controller upgrades a valid v1 journal transactionally after verifying workstation ownership. Queued requests without attempts keep a null marker. Previously attempted, incomplete requests receive a zero marker that permits only reconciliation of an existing publication. A positive marker records the exact authorized intent number for new attempts. The destination manifest format remains v1.

For each new publication, the worker persists the destination and local receipts, waits for the controller to record the intent against its active attempt and checks cancellation and the destination lock before renaming. Losing both receipts after that point leaves a journal marker. A restart must report uncertain recovery instead of issuing a second rename. Loss of the journal and all independent evidence requires external recovery.

An unchanged decision also depends on the previous publication for the same job and destination. Its committed record must match the local receipt and the most recent visible revision. A missing record blocks publication before bootstrapping new destination metadata. A damaged payload with intact records can instead trigger a fresh verified revision.
