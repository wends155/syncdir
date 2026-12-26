# syncdir v0.2.0 implementation plan — Scheduled project backups

**Status** — Planning complete for review. No implementation or release authorization is implied.

**Baseline** — [v0.1.15](https://github.com/wends155/syncdir/tree/5f29a87) plus the [requirements proposal](proposal_v0.2.0.md) at `779f372` and the subsequent single-file configuration decision.

**Execution companion** — [Phase and file checklist](tasks_v0.2.0.md). One integration branch, seven ordered checkpoints, regression tests first.

## 1. Delivery contract

An engineer can schedule independent full-folder copies of active ABB Compact Control Builder or GE PAC Machine Edition projects, typically 100 MB to 1 GB. A snapshot is successful only after the destination is independently verified and recoverable. A missing, partial or uncertain copy must never justify skipping the next backup.

### Plan Objectives

| ID | Outcome | Acceptance |
|---|---|---|
| O1 | One config supports sync only, backup only and both | B01–B04, B21 |
| O2 | Publish complete, dated folders with deterministic BLAKE3 evidence | B05–B10 |
| O3 | Recover interrupted work without overwrites, duplicate commits or deletion | B11–B14 |
| O4 | Honor schedules, manual requests, retries and bandwidth limits | B15–B19 |
| O5 | Remain responsive and preserve existing Windows behavior | B19–B23 |
| O6 | Prove recovery and document operational limits | B24–B26, M01–M04 |

**Boundary.** v0.2.0 creates full snapshots, skips verified duplicates when enabled and supports manual Explorer recovery. It never compresses or deletes published backup history. Keep the existing sync deletion archive (`.syncdir_archive`) separate. Reserve `Archive` for v0.2.1 opt-in, idle or manual, verified ZIP64 archival by year after a default six months. v0.2.2 adds retention across all revisions, history, periodic audits and full catalog reconstruction. Keep the latest healthy snapshot per job uncompressed in every release. Neither future policy runs in v0.2.0. Defer VSS, vendor exports, a restore wizard, multiple destinations per job, services and scheduling while logged out.

## 2. Delegation and handoffs

| Role | Assignment | Accountability |
|---|---|---|
| Codex | Coordinating session | Verify base SHA, own decisions and integration branch, resolve conflicts, validate evidence, run Windows workflows, maintain checklist and report release readiness. |
| Astra | GPT-6.3 Astra, extra-high reasoning | Read-only architecture and QA/QC. Define counterexamples before each phase. Review the exact diff and test evidence independently, including every write, cleanup and recovery transition. |
| Sol | GPT-6.2 Sol, high reasoning | Sole implementation writer. First produce a failing regression or characterization control. Implement the smallest passing change, refactor, document and return files, commands, results and known gaps. |
| Engineering owner | Authorized test operator | Perform isolated NAS and vendor restores. Confirm project usability and record manual evidence. |

At execution, check model availability and record actual assignments. Report any unavailable role before substituting a model. Share only the phase scope, repository root, base SHA, agreed contracts and test IDs with each role. No concurrent writers to the same files. Astra can design the next failure cases while Sol works. Neither subagent pushes, tags or publishes.

**Checkpoint for every phase** — Codex records baseline → Astra specifies risks and expected failures → Sol demonstrates red tests, implements and shows green → Astra reviews changed paths and challenges failure behavior → Sol remediates → Codex independently verifies and commits one coherent passing change per phase. Record severity, reproduction, expected versus observed outcome, fix and retest SHA. Block advancement on data loss, false success, duplicate writers, compatibility regressions or failing required gates. Record deferred low-risk issues with an owner. Never count a skipped test as passed.

## 3. Configuration and compatibility

**One operator file** at `%APPDATA%\syncdir\config.toml`. Existing sync keys stay at the top level **before** any backup table. Append optional `[backup_settings]` once and one `[[backups]]` per job. Each `[backups.schedule]` belongs to the preceding job. No separate `backup.toml`. Open Config and Reload Config cover the entire file.

### Combined example for parser and documentation fixtures

```toml
source_dir = 'C:\Projects\Mirror'
dest_dir = 'Z:\Mirror'
debounce_seconds = 3
propagate_deletions = false
block_sync_threshold_bytes = 10485760
block_size_bytes = 1048576
verify_writes = true
retry_interval_seconds = 10

[backup_settings]
max_concurrent_jobs = 1
bandwidth_limit_mbps = 0
retry_interval_minutes = 15

[[backups]]
id = "abb-sagmill"
name = "ABB SAG Mill"
enabled = true
source_dir = 'C:\ABB\Programs\SAGMill'
destination_dir = '\\NAS\Backups\ABB'
folder_pattern = "{year}/{month_name}/{source_name}_{MM}_{DD}_{YYYY}"
skip_unchanged = true

[backups.schedule]
frequency = "monthly"
day_of_month = 26
time = "22:00"

[[backups]]
id = "ge-crusher"
name = "GE Crusher"
source_dir = 'C:\GE\Projects\Crusher'
destination_dir = '\\FILESERVER\Backups\GE'

[backups.schedule]
frequency = "weekly"
day_of_week = "Sunday"
time = "21:00"
```

For backup only, remove the root sync keys. For sync only, keep the existing root settings. The two-key illustration from early discussion omits required legacy fields. Use the complete example above. Template generation adds commented examples only and preserves exclusive first-run creation.

### Input contract

- Read once into an application configuration with optional **complete** `Config`, typed settings and ordered jobs. Presence of any known root sync field requires a valid legacy block. Preserve legacy defaults, validation, destination order, double-quoted Windows paths, literal strings and multiline `dest_dirs`. Scope backslash preprocessing by exact key and table. The existing prefix check also sees nested `source_dir` and misses `destination_dir`. Test drive and UNC values without double escaping.
- Keep `Config::load`, builders, serialization and sync-only library behavior intact. Never serialize the sync projection over a combined file. Reject an empty application, incomplete sync block, duplicate/case-equivalent IDs, invalid nested fields or a configuration with no active mode. Preserve legacy handling of unrelated keys in sync-only files. Reject unsupported backup tables including archive, retention and idle controls with a useful field path. Never silently accept a disabled safety option.
- Each job requires a stable path-safe ID, nonblank display name, one absolute source, one absolute destination and a schedule. Allow letters, digits, hyphens and underscores for IDs, validate Windows reserved names and reject case collisions. Keep identity independent of display name. Validate disabled jobs too. Daily takes local `HH:MM`, weekly adds an English weekday, monthly adds an integer 1–31. Reject conflicting selectors and malformed times. Manual commands work independently of the scheduled slot.
- Template expansion is relative to the destination. Support `{year}`, `{YYYY}`, `{YY}`, `{month_name}`, `{month_short}`, `{MM}`, `{DD}`, `{HH}`, `{mm}`, `{ss}`, `{weekday}`, `{source_name}`, `{job_name}` and `{computer_name}`. Use English month and weekday names, zero-padded numbers and the actual snapshot start time. Validate substitutions as single components. Reject unknown tokens, path traversal, drives, reserved components, trailing dots/spaces, invalid characters and paths too long for the backend. Expected default output is `2026\December\SAGMill_12_26_2026`. Distinct same-day copies use `_02`, `_03` and so on.

### Planning defaults to confirm during P0

These choices resolve details left open by the proposal. Document any revision in the decision log and adjust its tests before coding.

| Decision | Proposed behavior |
|---|---|
| Activation | Jobs default enabled, `skip_unchanged = true`. One backup worker globally. Only accept `max_concurrent_jobs = 1` for v0.2.0. Retries default to 15 minutes after short retries. |
| Calendar | Use Windows local time. Clamp a missing monthly day to month end, returning to the configured day next month. Run at the first valid instant after a DST gap and once at the earlier occurrence of a repeated time. |
| First enable and edits | First enable schedules the next future slot. An explicit manual run can create the first snapshot immediately. Schedule edits and re-enabling start a new generation. Never replay disabled periods or silently retarget pending requests. |
| Decreased content | Reject zero regular files, including directory-only trees. Warn on a drop of at least 50% in file count **or** total bytes from a nonzero latest verified baseline. Allow a verified nonempty revision and preserve history. |
| Local state | Keep config and logs in the existing app directory. Prefer `%LOCALAPPDATA%\syncdir\backup_state.db` on a verified local disk for the workstation journal and owner identity. This refines the earlier roaming APPDATA sketch. Never put SQLite on SMB. |
| File semantics | Include hidden files, empty subdirectories and standard file data. Record times separately and preserve last-write times where supported. Treat hard-linked files as independent copies. Reject links, reparse points, named streams or unrepresentable entries rather than silently omitting data. Do not promise ACL, ownership or application-state restoration. |
| Throughput | `bandwidth_limit_mbps` is a nonnegative integer in decimal megabits per second. Zero is unlimited. Limit combined backup payload reads and writes including verification. Exclude mirror traffic. |

## 4. Integration design and impact

```mermaid
flowchart TD
    F[One config.toml] --> V[Application loader and path validation]
    V --> A[Application coordinator]
    A --> S[Optional existing SyncDaemon]
    A --> B[Optional backup manager]
    T[One tray event loop] -->|Typed requests| B
    B -->|Status snapshots| T
    B --> J[Local journal and scheduler]
    J --> W[One cancellable worker]
    W --> P[Strict scan and staging]
    P --> D[Verified destination and separate manifests]
    S -->|Activity hint| W
```

| Current boundary | Change and compatibility requirement |
|---|---|
| [config.rs](../src/config.rs) and [main.rs](../src/main.rs) | `RawConfig` requires sync fields. Add a whole-file loader around the existing type. Share parsing, validation and safe diagnostic formatting between first launch, template creation races and reload. Keep CLI dispatch before mutex acquisition. |
| [daemon.rs](../src/daemon.rs) | `DaemonTrayHandler::on_reload_config` currently checks only sync. Use a combined handler at the application boundary. Retain existing constructors, `SyncDaemon::start`, sync commands and loop validation for existing consumers. |
| [tray.rs](../src/tray.rs) | `UserEvent` is public and exhaustively matchable. Preserve it, `TrayActionHandler`, `TrayMenuIds` and existing constructors. Add an opt-in application tray adapter with private menu IDs and a bounded status channel. Drain via a timed wake only when backups are active. No I/O or hashing on the UI thread. |
| [net.rs](../src/net.rs), [path_util.rs](../src/path_util.rs) | Reuse resolver and mocks as hints. Validate raw paths before lossy normalization. Confirm actual root identity and access with handles. Keep resolution outside config and avoid circular imports. |
| [sync scanner](../src/sync/scanner.rs), [signature store](../src/db.rs) | Sync can skip entries or rebuild a disposable cache. A backup must account for every entry. Use separate strict enumeration, independently written files and a durable journal. No mirror deletion, delta writes, hard-link deduplication or signature-cache shortcut. |
| [sync worker](../src/sync/worker.rs) | Use an internal activity signal around actual work, with no change to public observer methods. Backups yield between chunks to foreground work. Bound deferrals and show starvation. |
| [lib.rs](../src/lib.rs) and [error.rs](../src/error.rs) | Keep backup internals private to the library. Expose only the narrow additive application entry points needed by the binary. Translate typed errors to existing `SyncError` with causes, stage and retry classification. No breaking changes or planned deprecations. |

Use Rust 2024 stable and the [repository standards](../.agents/rules/coding-standard.md). Prefer validated newtypes, owned worker handles, bounded channels, checked arithmetic, structured `tracing` and fallible APIs. No production panic shortcuts. Document unsafe Win32 calls and handle ownership. Reuse serde, TOML, rusqlite and BLAKE3. In P0 evaluate a timezone-aware calendar library with Windows support, UUID generation, a versioned manifest encoder and narrowly scoped Windows bindings. Confirm license, MSRV, locked builds and static CRT packaging before adding dependencies. No ZIP dependency in this milestone.

## 5. Snapshot and recovery protocol

### Before any write

1. Check all configured source and destination pairs, application directories, local state and reserved metadata trees. Read-only sources can coincide. Reject any writer overlapping a reader, another writer or a protected tree in either direction. Allow jobs to share **exactly** the same backup destination root only with separate ownership and serialized publication. Never allow nested backup roots. Staging is an internal exception under the destination.
2. Compare path components case-insensitively on Windows. Resolve mapped drives, UNC aliases and final handle identities. Reject device paths, drive-relative paths, alternate streams and reparse ancestors. Recheck after reconnect, before creating entries and before publication. Avoid following swapped links. If an offline path prevents proving isolation, defer affected writes until safe. Keep independent safe work running.
3. Bind a persistent random workstation identity, job ID, destination identity and configuration generation. Acquire a server-enforced exclusive lock on a stable file in `.syncdir` for the shared root. Hold it through recovery, target selection and commit. Verify exclusive access and no-replace semantics on each target type. Reject unsupported storage, foreign ownership and ambiguous lock loss. Never steal locks based on age. A new workstation requires explicit recovery of the existing identity or a new isolated job.
4. Validate expanded names under the lock. Reserve `.syncdir` and `Archive`. Do not create a snapshot within an existing or foreign snapshot, replace another job's directory or allow overlapping final leaves. Distinguish safe date grouping directories from project folders using destination catalog records. Treat unknown pre-existing trees as conflicts. Preserve foreign sentinels.

### Data and commit sequence

| Step | Required durable evidence or action |
|---|---|
| 1. Accept | Journal the job, due slot or unique manual request, immutable operation ID, force flag, generation, original due time and attempt state before acknowledging. Only one worker may claim it. |
| 2. Inspect | Under the lock, reconcile prior attempts. Build source manifest A. Fail on incomplete enumeration, unsupported entries, inaccessible files or an empty source. Record large reductions. |
| 3. Decide | Compare only with the latest committed revision. When skipping is enabled, fully reread and verify that copy and confirm source stability before recording an unchanged check. A missing or corrupt copy prompts a fresh copy and warning. Uncertain access defers the job. Force bypasses deduplication alone. |
| 4. Stage | Exclusively create `.syncdir/staging/<operation-id>/<attempt-id>` on the destination volume. Keep one durable operation ID across retries and assign a unique attempt ID each time. Stream fresh files into it with fixed buffers. Flush and close. Traverse the staged tree independently, verify every hash and directory, then rescan the source as B. Require A, B and the staged content inventory to match exactly. |
| 5. Prepare | Persist the intended final relative path, ownership, operation ID, attempt ID, numbered intent, configuration generation, destination ID and manifest digest locally and as a flushed immutable pending sidecar. Use paths relative to a validated root. Validate the staging directory identity for recovery. |
| 6. Publish | Use a same-volume Windows directory rename that fails if the target exists. No replace, merge or copy fallback. On a proven collision with staging intact, select a suffix under lock and persist a new numbered intent. On an uncertain response stop and reconcile first. |
| 7. Commit | Reopen and verify the final directory. Publish the committed sidecar under `.syncdir/manifests/<job-id>/<operation-id>.json` exclusively, then atomically update local history, last check, last snapshot and schedule progress. Only now report successful publication. |

Write every pending and committed JSON record through a unique temporary file, flush and close it, then rename without replacement. Never treat a torn record as authoritative. The committed record must independently identify the validated final relative snapshot root (including any suffix), destination ID, configuration generation, selected attempt ID, intent number and committed status. Resolve the exact folder from this record even if the local database is lost. Validate containment and hashes before recovery. Reading this record alone never grants permission to write.

Use schema-versioned manifests with normalized relative paths, entry type, length, BLAKE3 digest, original timestamps, counts, source label, owner/job/operation identity, actual local start with offset, UTC completion and original due time. Sort deterministically, use unambiguous length-prefixed fields and separate file and directory records. Exclude timestamps, display names and run metadata from the content fingerprint. Preserve path spelling, reject normalization collisions. Hash ordinary file contents even if size and time match. Separate metadata keeps the engineering project clean.

### Recovery rules

Use one local SQLite writer, migrations, foreign keys, uniqueness constraints on operation ID and scheduled occurrence per job generation, durable transactions and full synchronization. Store jobs, scheduled slots, requests, attempts and immutable completion records separately. Never hold a SQLite transaction across network I/O. Never silently reset a damaged journal. No transaction spans SQLite and SMB.

| Observation after crash or disconnect | Required action after reacquiring lock and validating ownership |
|---|---|
| Intent only or interrupted stage | Resume the same request. Isolate incomplete material and use a fresh exclusive attempt path. Remove only positively owned, unpublished scratch data if safe. |
| Prepared sidecar and staging still present | Revalidate source, stage and target before continuing. A changed source requires a new attempt. |
| Rename outcome uncertain | Inspect staging, final path, pending intent and directory identity. Finish only with proof of the same owned directory and matching hashes. If proof is unavailable, show a recovery warning and leave everything intact. |
| Committed destination sidecar, local commit missing | Verify and import exactly once. Replaying recovery twice produces one snapshot record and one consumed slot. |
| Local success, destination missing or corrupt | Flag damage. Never report unchanged. Preserve remaining revisions and create a fresh verified copy when safe. |
| Foreign, unowned, contradictory, missing local identity or remapped share | Pause affected publication, preserve all evidence, require operator review. No automatic ownership transfer or catalog rebuild. |

A completed folder may be visible between rename and catalog commit. Never advertise it through the tray until verified. SMB flush and rename guarantees vary by device. File verification cannot prove application consistency or protect writable shares against malicious alteration.

## 6. Scheduling, lifecycle and user experience

- Separate the wall clock and timezone from monotonic retry and throttling timers. Persist local schedule keys, timezone, resolved UTC instants and the last consumed occurrence. Recalculate on wake, logon, clock changes or network recovery. Prevent duplicate execution after a backward clock step. Coalesce multiple missed slots into one catch-up and advance only after a verified copy or verified unchanged result.
- Example — December 26 missed, December 28 share returns. Name the snapshot `SAGMill_12_28_2026`, retain the original December 26 due time, schedule January 26. Do not claim a December 26 restore point.
- Use a bounded queue with fair scheduling between jobs. Deduplicate repeat delivery of the same request ID. Never swallow a distinct Force request or let a manual action consume a future schedule. Record acceptance before UI acknowledgment. Signal queue-full explicitly. Do not reroute pending requests if job source, destination or schedule changes. Park incompatible requests with a visible explanation.
- Retry inaccessible or changing files as whole attempts after 30 seconds, two minutes and five minutes, then report failure and use the configured delayed retry. Avoid busy looping on an offline share. Separate temporary errors from permanent path, identity and permission failures. Never skip an unreadable entry. Pause other work on that root if publication is uncertain.
- Share one cancellable token bucket across backup reads, writes and verification. Debit actual transferred bytes, avoid a second debit for local hashing of the same buffer and document burst tolerance. Yield during foreground mirror work. Record scan duration, bytes transferred, retries, queue depth and status without project contents or credentials.
- Keep one tray and one instance mutex. Backup-only mode starts no watcher, mirror worker or signature cache. Hide Sync Now and mirror health in this mode. Sync-only creates no backup state. Combined mode shows distinct health and preserves existing **Sync Now** semantics. Offer **Back Up All Now**, per-job **Back Up Now**, **Force New Snapshot**, **Open Latest Backup** and **Open Backup Location**. Disable unavailable actions. Report separate last snapshot, last verified check, next due, running, offline, retry and recovery states.
- Validate reload off the UI thread using the same full-file rules as startup. An invalid reload leaves the current generation running. For accepted reload or exit, stop accepting new work, persist outstanding requests, cancel between chunks and drain both managers. Handle blocked SMB I/O with platform cancellation where supported and bounded wait reporting. A thread timeout alone cannot stop a Windows filesystem call. Keep the UI responsive and report waiting. Never release the mutex, spawn a replacement or acknowledge clean exit while an old writer can still publish. Preserve startup CLI, logging lifetime, first-run handling and silent sign-in.

## 7. Test contracts before implementation

Add the specified regression first. Use seeded fixtures, controlled time and operation barriers. Real sleeps belong only in bounded process-level probes. Check integrity against an independently generated expected inventory. Every failure case must preserve source contents, all prior complete snapshots and unrelated sentinel files.

| ID | Setup and observable pass criteria |
|---|---|
| B01 | Parse existing template, archived legacy fixtures, single and multiple destinations and quoted UNC paths. Compare effective sync settings and builders with v0.1.15. |
| B02 | Parse the combined example, backup-only subset, two jobs and disabled jobs. Verify exact path strings, defaults, table ownership and no automatic file rewrite. |
| B03 | Reject partial sync, invalid job IDs, unknown backup fields, conflicting schedule selectors, zero active modes, unsupported limits and future policies. Return field-specific errors without dumping TOML. |
| B04 | Reject invalid reload without worker restart. Missing config creates a template exactly once. Concurrent first-run creation cannot overwrite another writer. |
| B05 | Property-test templates, Unicode, reserved names, separators, case aliases, bad tokens, maximum lengths, date boundaries and suffix allocation. No expansion escapes its root. |
| B06 | Exercise mapped drive and UNC equivalence, nested paths, aliases after reconnect, inaccessible ancestors, swapped junctions, hard links and streams. Prove no unsafe write. |
| B07 | Shuffle enumeration, change timestamps only, rename files and directories, add empty folders, edit bytes at fixed length and time. Verify deterministic manifest round-trip and content sensitivity. |
| B08 | Missing, locked, changing, empty, truncated and unreadable trees fail safely. Verify warning threshold just below, at and above the boundary. |
| B09 | Copy nested trees including hidden, zero-byte and large files. Inject extra, missing and corrupt stage entries or mutate the source mid-copy. Only equal inventories publish. |
| B10 | Verify unchanged skip, disabled skip, forced repeat, same-day changed revision, A→B→A, missing or corrupt latest and unknown accessibility. Check exact snapshot and check counts. |
| B11 | Two jobs and competing processes target the same name and root. Verify one owner per job, no replacement, no nesting and suffix only after a confirmed collision. |
| B12 | Terminate before and after journal intent, stage creation, mid-copy, flush, pending sidecar, rename, final verification, committed sidecar and local success. Inject torn sidecars. Restart twice at each boundary. At most one committed revision per request. |
| B13 | Inject disk full, permission loss, stale lock, lost rename acknowledgment, remapping and reconnection. Assert no stale lock theft, guessed cleanup or double publication. |
| B14 | Test SQLite migrations, future schema, corruption, identity loss, duplicate slot and conflicting sidecar. Preserve records and surface recovery state. |
| B15 | Fake daily, weekly, leap year, day 31, DST gap/fold, timezone change and backward clock. Exactly one attempt chain per occurrence. |
| B16 | Test first enable, long outage, December catch-up, sleep/resume, restart during retry and schedule edits. No historical date fabrication or repeated catch-up. |
| B17 | Race manual, scheduled, forced and all-job requests. Check queue overflow, fairness, immutable force intent and job isolation when one target is offline. |
| B18 | Fake clock verifies rate in bytes over elapsed time plus one permitted burst, unlimited mode, cancellation during throttling and mirror progress during contention. |
| B19 | Block I/O at copy and rename during exit or reload. Verify responsive status, durable retry, no second writer and exactly one restart after quiescence. |
| B20 | Drive tray actions with mocks. Verify job routing, missing latest, offline diagnostics, distinct last-check and last-copy dates and no interactive prompts at sign-in. |
| B21 | Hosted backup-only launch creates no mirror artifacts. Combined mode mirrors a changed file while a backup runs. Verify both through real tray handlers and independent file hashes. |
| B22 | Exercise valid and rejected reload, duplicate process, graceful exit, forced snapshot after an unchanged check, restart and recovery using a disposable profile. |
| B23 | Keep existing Rust, startup, shell, desktop and extracted-package assertions. Run a backup smoke test on the extracted binary and validate downgrade with a saved sync-only file. |
| B24 | Benchmark 100 MB and 1 GB representative synthetic projects, many small files and one large file. Record memory, CPU, read/write volume, wall time and mirror delay. No whole-project buffering. |
| B25 | Parse every shipped TOML fixture with the actual loader. Render diagrams, resolve links and verify commands, log examples and documented status labels. |
| B26 | Locate a suffixed snapshot using committed metadata alone without the local database. Verify a copied restore against an independent inventory. Reject altered bytes, missing files and unexpected entries. Record manual application acceptance separately. |

## 8. Global execution order

Start from a clean verified main and create the feature branch only when implementation is requested. P0 → P1 → P2 → P3 → P4 → P5 → P6. The tests listed identify coverage to write or extend first in each phase. For later integration points use characterization controls now and repeat against the live application in P5 and P6. File tags indicate planned scope. A test tag on a new path includes creating that test file. No files are scheduled for removal.

### P0 — Baseline and feasibility

**Tests first** — B01, B06, B11, B23, B24.

Record commit, OS, shell, toolchain, registry test exclusion and baseline workflow URLs. Characterize public consumers and run disposable filesystem probes for stable identity, no-replace rename, locks, timestamps, streams and resource use. Define deterministic clock, fault hooks and protected sentinel fixtures. Agree defaults, supported storage capabilities and performance budget before coding.

- [TEST] `tests/backup_baseline.rs`
- [TEST] `tests/support/backup.rs`
- [MODIFY] `Cargo.toml`
- [MODIFY] `Cargo.lock`

**Exit** — Baseline reproducible, unsupported targets explicitly classified and no real profile touched.

### P1 — Single configuration and typed validation

**Tests first** — B01–B04.

Build typed settings and a pure app loader. Extract shared validation without changing legacy behavior. Exercise combined input via fixtures and validate at the handler boundary. Reject activation of configured jobs with a clear unsupported message until P5 wires the worker.

- [TEST] `tests/backup_config.rs`
- [TEST] `src/config.rs`
- [TEST] `src/launch_tests.rs`
- [NEW] `src/config/application.rs`
- [MODIFY] `src/config.rs`
- [MODIFY] `src/main.rs`
- [MODIFY] `src/daemon.rs`

**Exit** — All three modes parse and legacy controls remain green. Unsupported input fails before writes.

### P2 — Strict inventory, paths and naming

**Tests first** — B05–B09.

Create validated identities, path graph and template types, strict cancellable inventory, versioned manifest and independently verified staging primitives. Introduce internal directory and clock seams. Exercise in isolated roots only. Defer publication until P3.

- [TEST] `tests/property_tests.rs`
- [TEST] `src/backup/manifest.rs`
- [TEST] `src/backup/paths.rs`
- [TEST] `src/backup/snapshot.rs`
- [NEW] `src/backup/mod.rs`
- [NEW] `src/backup/manifest.rs`
- [NEW] `src/backup/paths.rs`
- [NEW] `src/backup/naming.rs`
- [NEW] `src/backup/snapshot.rs`
- [MODIFY] `src/lib.rs`
- [MODIFY] `src/error.rs`

**Exit** — No partial inventory can succeed and no test writes outside staging.

### P3 — Journal, ownership and safe publication

**Tests first** — B09–B14.

Build local migrations, operation state transitions, lock guards and immutable destination records. Wire duplicate checks, exclusive publication and idempotent reconciliation. Run fault injection in a subprocess using test-only hooks. No release test switch.

- [TEST] `src/backup/catalog.rs`
- [TEST] `src/backup/recovery.rs`
- [TEST] `tests/backup_recovery.rs`
- [NEW] `src/backup/catalog.rs`
- [NEW] `src/backup/locking.rs`
- [NEW] `src/backup/recovery.rs`
- [NEW] `src/backup/publish.rs`
- [MODIFY] `src/backup/snapshot.rs`

**Exit** — Every failpoint recovers to one verified success or an explicit unresolved operation. Previous and foreign data remain intact.

### P4 — Scheduler and background execution

**Tests first** — B15–B19, B24.

Implement injected civil and monotonic clocks, persisted slot reconciliation, bounded queue, cancellable single worker, backoff and shared limiter. Signal mirror activity at worker boundaries. Benchmark chunking and rate limits. Keep SQLite access serialized and independent of UI work.

- [TEST] `src/backup/scheduler.rs`
- [TEST] `src/backup/manager.rs`
- [TEST] `src/backup/bandwidth.rs`
- [TEST] `benches/backup.rs`
- [NEW] `src/backup/scheduler.rs`
- [NEW] `src/backup/manager.rs`
- [NEW] `src/backup/bandwidth.rs`
- [MODIFY] `src/backup/mod.rs`
- [MODIFY] `src/sync/worker.rs`
- [MODIFY] `src/sync/mod.rs`
- [MODIFY] `src/daemon.rs`

**Exit** — Prove bounded queue behavior, no lost force request, correct catch-up, aggregate rate control and foreground progress.

### P5 — Application integration, tray and shutdown

**Tests first** — B02–B04, B17, B19–B22.

Wire the coordinator into startup and reload. Keep the winit loop on the main thread. Pass optional engine handles and typed backup commands to the tray. Connect first-run template, statuses, Explorer actions and shutdown fencing. Test construction errors and partial startup teardown.

- [TEST] `src/launch_tests.rs`
- [TEST] `src/tray.rs`
- [TEST] `tests/integration_tests.rs`
- [TEST] `scripts/test-windows-backups.ps1`
- [NEW] `src/application.rs`
- [NEW] `src/tray/backups.rs`
- [MODIFY] `src/main.rs`
- [MODIFY] `src/lib.rs`
- [MODIFY] `src/daemon.rs`
- [MODIFY] `src/tray.rs`
- [MODIFY] `.github/workflows/windows-desktop-tests.yml`

**Exit** — Real backup-only and combined desktop runs pass. Invalid reload is nondisruptive. No orphan writer, extra console or stale UI state.

### P6 — Release evidence and documentation

**Tests first** — B01–B26, M01–M04.

Run full regression and restore drills, package smoke tests and docs validation. Deliver operator guides, examples, compatibility evidence, risk register and downgrade evidence. Run on an exact candidate SHA. Keep publishing a separate decision.

- [TEST] `tests/backup_examples.rs`
- [TEST] `scripts/test-windows-desktop.ps1`
- [TEST] `scripts/test-windows-startup.ps1`
- [TEST] `scripts/test-windows-shells.ps1`
- [TEST] `scripts/test-windows-backups.ps1`
- [NEW] `docs/backups.md`
- [MODIFY] `.github/workflows/windows.yml`
- [MODIFY] `.github/workflows/package.yml`
- [MODIFY] `CONTRIBUTING.md`
- [MODIFY] `README.md`
- [MODIFY] `TROUBLESHOOTING.md`
- [MODIFY] `architecture.md`
- [MODIFY] `spec.md`
- [MODIFY] `context.md`
- [MODIFY] `CHANGELOG.md`
- [MODIFY] `src/lib.rs`

**Exit** — Astra records findings and independent verdict. Codex attaches results, confirms manual gates or marks release blocked and lists outstanding work.

## 9. Verification and release evidence

Use the [Windows contributor guide](../CONTRIBUTING.md) and isolated synthetic profiles. Capture the exact commit, tool versions, command, return code, duration, failed IDs and artifact links. Each phase must restore passing checks before integration.

```powershell
cargo +stable fmt --all -- --check
cargo +stable clippy --locked --all-targets --all-features -- -D warnings
cargo +stable test --locked --all-features --no-fail-fast
cargo +stable test --locked --doc --all-features
$env:RUSTDOCFLAGS = '-D warnings'
cargo +stable doc --locked --no-deps --all-features
sg scan
cargo +stable build --locked
cargo +stable build --locked --release
./scripts/test-windows-startup.ps1 -ReleaseExe ./target/release/syncdir.exe -DebugExe ./target/debug/syncdir.exe
./scripts/test-windows-shells.ps1 -Exe ./target/release/syncdir.exe -EvidenceDir ./evidence/shells
```

Run commands separately and fail on nonzero status. Use the ast-grep `sg` for this repository's `sgconfig.yml`. From P4 add `cargo +stable bench --locked --bench backup` with Criterion. Exercise new internal contracts through unit tests within the owning modules. Integration tests use public surfaces or child processes. Do not make internals public for testing.

### GitHub Actions

- [Windows CI](../.github/workflows/windows.yml) runs legacy Rust tests plus deterministic units, properties and process fixtures. Preserve the v0.1.15 baseline of 290 passing Rust tests and one isolated registry mutation test intentionally ignored on shared runners. Compare named cases and investigate count changes.
- [Desktop workflow](../.github/workflows/windows-desktop-tests.yml) retains the 20 desktop checks, including existing rollback evidence. Add a separate disposable backup suite using a verified v0.1.15 rollback archive. Pass the release executable, test root and evidence directory explicitly. Use a process-local APPDATA and LOCALAPPDATA, fake clocks for calendar logic, real tray menu actions for manual runs, unique process paths, bounded waits and cleanup scoped to those processes. Require the live taskbar for desktop coverage. No production data or real startup registry writes.
- [Packaging](../.github/workflows/package.yml) preserves the locked build, CRT, SHA-256, PE subsystem, extracted CLI and version checks. Exercise the extracted candidate in an isolated backup-only smoke test. Record archive hash and verify the README matches the candidate. Avoid production failure switches in distributed builds.
- Manually dispatch all three workflows on the integration branch for the same SHA. A push to an arbitrary feature branch does not trigger all of them. Recheck after any relevant change. Upload redacted JSON outcomes by ID, diagnostic events, inventories with synthetic names and target-only dialog images on failure where available. Mark missing or partial coverage explicitly. Keep customer data, credentials and live share names out of public artifacts.

### Manual acceptance

| ID | Required environment and scenario | Evidence required for sign-off |
|---|---|---|
| M01 | Disposable Windows SMB share and representative NAS. Interrupt staging, publication and post-rename acknowledgment. Reconnect and restart twice. Run two authorized workstations against isolated jobs with a shared root and test a deliberate name collision. | OS and storage versions, lock behavior, directory identity, no replacement, old and foreign sentinels, final counts and hashes. Block unsupported targets. |
| M02 | Isolated ABB Compact Control Builder working project. Exercise save or compilation during copy, then a stable retry. Restore the verified folder to a clean path. | Source and restored inventory comparison, engineering software version, library resolution, offline open and validation or compilation result. |
| M03 | Repeat M02 with GE PAC Machine Edition, including an inaccessible or locked project file. | Confirm no partial success, then verify the stable restore and record version, dependencies and offline validation. |
| M04 | Real Windows user session. Sign in after a missed run, resume after sleep, observe tray responsiveness under load, reload and exit. Downgrade in a disposable profile. | One catch-up, correct dates, no console flash, clear status, no orphan worker and successful legacy sync with preserved backup data. |

Use project copies isolated from production controllers. File hashes alone cannot prove that either engineering tool can open a project. If a vendor requires an export or the file set is incomplete, document the limitation, block the affected compatibility claim and reassess scope before release.

## 10. Documentation, rollback and completion

| Deliverable | Required content |
|---|---|
| README and backup guide | Quick start for all three modes, complete copyable TOML, single-file ordering, defaults, daily/weekly/monthly examples, manual versus forced backups, actual dates, bandwidth units, login dependency, storage growth and no automatic pruning. |
| Operator recovery guide | Explain last check versus last snapshot. Locate a committed sidecar, copy the entire project into a clean restore folder, compare all paths and BLAKE3 hashes using an independent reader, then open offline. Explain missing shares, damaged metadata, locked files, ambiguous publication, warnings and safe escalation. Never suggest deleting state to bypass ownership. |
| Architecture, specification and context | Update dependency rules, flow diagrams, state transitions, file-format versions, ownership boundaries, failure guarantees, unresolved risks, named tests and decision history. Distinguish sync archives from future backup ZIPs. |
| Contributor guide and Rustdoc | Commands, deterministic fixtures, failpoint protocol, performance baselines, Windows evidence and manual sign-off templates. Include module purpose, API examples, errors, safety invariants and cancellation semantics. |
| Changelog | Add implemented changes under Unreleased. Date and version only at release. Clearly distinguish delivered features from v0.2.1 archival and v0.2.2 retention. |

**Rollback drill.** Save a known-good v0.1.15 executable and original sync-only configuration outside monitored trees before upgrading. Disable new scheduling, ensure the old writer has stopped, exit the tray and preserve the local journal, destination metadata, pending evidence and snapshots. Restore the prior executable and exact sync-only config together. A backup-only user must stop the candidate and keep it stopped unless a valid legacy sync configuration exists. Never invent a mirror pair or enable deletion as a fallback. Recheck the tray, logs, existing startup path and disposable mirror. Downgrade does not schedule backups.

**Definition of done.** Each checkpoint has a reviewed commit, passing regression evidence and documented residual risks. All B and M cases have results for the release candidate. Verify no production data was altered by tests and no history deletion path was introduced. Codex reports exact SHAs, workflow URLs, performance comparisons, manual evidence and open limitations. Release readiness requires independent QA and engineering restore sign-off. Keep changes on `feat/scheduled-backups-v0.2.0` until integration is authorized. This planning task creates no branch, tag or release.
