# syncdir v0.2.0 proposal — Scheduled project backups and archival

**Status** — Proposal for review before implementation planning. The released baseline is [v0.1.15](https://github.com/wends155/syncdir/tree/v0.1.15). The examples below describe proposed behavior and configuration.

An engineer should be able to recover a complete, dated project from Windows Explorer even after the working copy changes. Scheduled backups preserve project revisions independently of real-time synchronization. Once a job has a healthy snapshot, **keep its latest verified copy uncompressed, regardless of age**.

## 1. Requirements and scope

| Area | Agreed behavior |
|---|---|
| Operating modes | Sync only, backup only or both. Existing v0.1.15 configurations continue to work unchanged. |
| Sources | Active ABB Compact Control Builder and GE PAC Machine Edition project directories, typically 100 MB to 1 GB each |
| Storage | One destination per job on a local disk, NAS or Windows share. Multiple workstations use separate project folders. |
| Format | Complete, independent folders with mandatory BLAKE3 content verification and separate metadata |
| Schedule | Daily, weekly, monthly and manual in the signed-in Windows user session |
| Missed runs | Persist pending work across restarts. Catch up at the next opportunity when the user session, source and destination are available. |
| Duplicate handling | Skip identical content when enabled per job. Support an explicit forced snapshot. |
| Source protection | Reject empty sources, warn on significant reductions, retry inaccessible or changing files and fail the whole backup if retries are exhausted. |
| Resource management | Global configurable backup bandwidth limit, unlimited by default. Give real-time sync priority. |
| Archival from v0.2.1 | Opt in per job. After six months by default, compress eligible snapshots into verified ZIP files grouped by year. Run during idle periods or manually. |
| Retention from v0.2.2 | Keep indefinitely by default. Optional count or age limits cover active and archived history together. |
| Recovery | Tray shortcuts open the latest folder and, once available, the archive directory. Restore manually through Explorer. |

### Example outcome

A monthly job copies `C:\ABB\Programs\SAGMill` to a share. The example uses a placeholder NAS hostname. The default pattern is `{year}/{month_name}/{source_name}_{MM}_{DD}_{YYYY}`.

```text
\\NAS\Backups\ABB\
├── .syncdir\
│   ├── manifests\abb-sagmill\
│   ├── jobs\
│   ├── staging\
│   └── locks\
├── 2026\
│   ├── March\BallMill_03_26_2026\
│   └── December\SAGMill_12_26_2026\
└── Archive\
    └── 2026\SAGMill_01_26_2026.zip
```

The March BallMill folder stays uncompressed if it is that job's latest healthy snapshot. A newer SAGMill backup cannot make a BallMill snapshot eligible for removal.

## 2. Proposed architecture

```mermaid
flowchart TD
    App[Windows tray application] --> Config[Configuration manager]
    Config --> Sync[Real-time sync engine]
    Config --> Manager[Backup manager]
    Manager --> Scheduler[Persistent scheduler]
    Scheduler --> Queue[Job queue]
    App --> Manual[Manual requests]
    Manual --> Queue
    Queue --> Engine[Snapshot engine]
    Engine --> Verify[Source consistency and BLAKE3 verification]
    Verify --> Publish[Publish complete folder]
    Publish --> Catalog[Backup catalog]
    Catalog --> Archive[Idle or manual ZIP archival]
    Archive --> Check[Verify archive before removing original]
    Catalog --> Retention[Retention policy]
    Sync --> Logs[Logging and diagnostics]
    Manager --> Logs
```

The backup manager owns its jobs, scheduling and recovery. Shared copy, connectivity, verification and logging components are candidates for reuse where they preserve snapshot safety. Mirror deletion rules must never apply to backup history.

### Candidate Rust module boundaries

```text
src/
├── backup/
│   ├── mod.rs
│   ├── config.rs
│   ├── manager.rs
│   ├── scheduler.rs
│   ├── job.rs
│   ├── snapshot.rs
│   ├── fingerprint.rs
│   ├── manifest.rs
│   ├── verification.rs
│   ├── consistency.rs
│   ├── naming.rs
│   ├── catalog.rs
│   ├── locking.rs
│   ├── recovery.rs
│   ├── bandwidth.rs
│   ├── archive.rs
│   └── retention.rs
├── config.rs
├── daemon.rs
├── tray.rs
├── startup.rs
└── main.rs
```

These boundaries are provisional. Archive and retention modules belong to later releases.

### State, ownership and recovery

- A proposed local `%APPDATA%\syncdir\backup_state.db` tracks attempts, successful checks, snapshots, next runs, pending retries and interrupted operations.
- Destination metadata under `.syncdir` keeps engineering folders clean and supports rebuilding history after workstation replacement. Record schema version, stable job and snapshot identities, scheduled and actual times, status, file counts, relative paths, sizes, hashes, timestamps and empty directories.
- Keep the job ID stable when renaming a display label. Record a persistent owner identity and acquire a destination-side lock before publishing, archiving or pruning. Suspend destructive work if ownership, lock state or catalog integrity is uncertain.
- After an outage, consolidate missed schedules into one proposed catch-up snapshot. Use the actual copy date for the folder and retain the original due time in history. A December 26 job completed on December 28 produces `SAGMill_12_28_2026`. The next regular run remains January 26.

## 3. Proposed configuration

### Minimal v0.2.0 job

```toml
[[backups]]
id = "abb-sagmill"
name = "ABB SAG Mill"
source_dir = 'C:\ABB\Programs\SAGMill'
destination_dir = '\\NAS\Backups\ABB'

[backups.schedule]
frequency = "monthly"
day_of_month = 26
time = "22:00"
```

### Full v0.2.x example

The following example includes future archival and retention options. Archival is disabled unless explicitly enabled. Concurrency, retry timing, idle threshold and compression level are suggested defaults.

```toml
[backup_settings]
max_concurrent_jobs = 1
bandwidth_limit_mbps = 0 # Unlimited
retry_interval_minutes = 15
idle_threshold_minutes = 15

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

[backups.archive]
enabled = true
after_months = 6
directory = "Archive"
compression_level = 6

[backups.retention]
policy = "keep_all"

[[backups]]
id = "ge-crusher"
name = "GE Crusher"
enabled = true
source_dir = 'C:\GE\Projects\Crusher'
destination_dir = '\\NAS\Backups\GE'
skip_unchanged = true

[backups.schedule]
frequency = "weekly"
day_of_week = "Sunday"
time = "21:00"

[backups.archive]
enabled = true
after_months = 6

[backups.retention]
policy = "keep_all"
```

Allow templates to include source, job, computer and date/time components. Validate expanded Windows paths, reserved names and destination containment. Distinct revisions on the same date receive suffixes such as `_02` and `_03`. Never overwrite an existing snapshot.

## 4. Working project consistency

Compute a deterministic BLAKE3 fingerprint over relative paths, file sizes, content hashes and directory structure, including empty directories. Record timestamps for restoration. A timestamp-only change should leave the fingerprint unchanged. Compare with the latest healthy snapshot so a rollback to an older project revision is recorded.

```mermaid
flowchart TD
    Scan[Scan source and build manifest A] --> Healthy{Readable and nonempty?}
    Healthy -->|No| Fail[Report failure and preserve history]
    Healthy -->|Yes| Skip{Skipping enabled, unchanged and not forced?}
    Skip -->|Yes| Prior{Latest copy exists and verifies?}
    Prior -->|Yes| Record[Record successful check]
    Prior -->|No| Stage[Copy into isolated staging folder]
    Skip -->|No| Stage
    Stage --> Hash[Hash destination and rescan source as manifest B]
    Hash --> Match{A, B and destination agree?}
    Match -->|Yes| Publish[Publish and update catalog]
    Match -->|No| Retry[Isolate incomplete data and retry]
    Retry -->|Attempts remain| Scan
    Retry -->|Exhausted| Fail
```

Proposed retry delays are 30 seconds, two minutes and five minutes. After exhaustion record a failed attempt and schedule a later retry. Flag unexpected drops in file count or total bytes. A forced snapshot bypasses deduplication only.

**File integrity does not guarantee application consistency.** A project save or compilation may span several files. Even two matching scans cannot establish that an engineering application can reopen the project. Validate restoration with representative isolated projects, their dependencies and the installed engineering software versions. Keep tests disconnected from production controllers.

## 5. Snapshot lifecycle and safeguards

```mermaid
stateDiagram-v2
    [*] --> Pending
    Pending --> Scanning
    Scanning --> Unchanged
    Unchanged --> [*]
    Scanning --> Copying
    Copying --> Verifying
    Verifying --> Completed
    Scanning --> Failed
    Copying --> Failed
    Verifying --> Failed
    Failed --> Pending
    Completed --> ArchiveEligible
    ArchiveEligible --> Compressing
    Compressing --> ArchiveVerification
    Compressing --> Completed : failure
    ArchiveVerification --> Completed : failure
    ArchiveVerification --> Archived : verified and published
    Archived --> RetentionEligible
    Completed --> RetentionEligible
    RetentionEligible --> Removed
```

Only eligible historical revisions may enter archival or retention. For example, a January snapshot remains uncompressed through August if monthly checks find no changes. If September produces a new verified snapshot, January may then be archived during idle time.

1. Never modify or delete source project files.
2. Never overwrite a completed snapshot.
3. Keep incomplete copies isolated from published snapshots. Recover or quarantine them after interruption.
4. Preserve the latest healthy uncompressed snapshot of each job. Revalidate its health before destructive work.
5. Verify a published archive and recheck its original before removing the original folder.
6. Establish ownership using trusted job records and manifests. Folder names alone are insufficient.
7. Never modify another job's history or unrelated user files.
8. Suspend deletion when metadata is inconsistent, missing or uncertain.
9. Treat network failures as availability problems. Never infer deletion from an inaccessible share.
10. Reject unsafe overlap among source, destination, staging, archive and real-time synchronization paths.

### Archival and retention

For eligible snapshots strictly older than the configured threshold, check available space and write one temporary Deflate ZIP per snapshot with ZIP64 support. Reopen, decompress and compare every entry against the manifest, including paths, file counts, sizes, hashes and empty directories. Publish under `Archive\{year}`, confirm readability and verify the original has not changed before automatic removal. If removal fails, retain both copies and report the conflict.

Automatic archival yields to user activity and higher-priority work at safe boundaries. Manual archival can bypass the idle wait. Neither mode bypasses verification. Keep the latest snapshot accessible even when a workstation never becomes idle.

Retention defaults to keeping all revisions. Count-based limits apply to actual snapshots, excluding skipped checks. Age-based limits use snapshot creation time. Both policies cover compressed and uncompressed history. Archival does not reset a revision's age.

A writable share remains vulnerable to accidental or malicious modification of both files and manifests. Independent NAS snapshots or protected offline copies provide additional recovery options.

## 6. Proposed tray experience

```text
syncdir
  Synchronization healthy
  Backups healthy
  Sync Now
  Backups
    Back Up All Now
    ABB SAG Mill
      Back Up Now
      Force New Snapshot
      Open Latest Backup
      Open Backup Location
      Open Archive Folder
      View Backup History
      Last backup    Dec 26, 2026
      Last check     Jan 26, 2027
      Next check     Feb 26, 2027
    GE Crusher
      (same per-job controls)
    Run Archival Now
    Verify Backups
  Open Config
  Reload Config
  View Logs
  Start on System Startup
  About
  Exit
```

**Back Up Now** respects the job's change detection setting. **Force New Snapshot** creates another verified revision even when content is identical. Separate check and backup dates show that an unchanged project is still monitored. Expose archive and history commands as those features ship.

## 7. Phased release roadmap

| Version | Scope | Release acceptance |
|---|---|---|
| **v0.2.0** | Independent backup mode, compatible configuration, scheduling, missed runs, full snapshots, fingerprints, manifests, locking, retry and recovery, naming, bandwidth management, basic tray controls and documentation | Verify creation, deduplication, interrupted operations, existing sync behavior and manual project restoration. No automated historical deletion. |
| **v0.2.1** | Opt-in idle and manual ZIP archival, calendar threshold, ZIP64, archive verification, safe original removal, latest-copy protection and archive shortcuts | Demonstrate safe recovery from corruption, disconnects, interruption and insufficient storage. Restore both vendors' projects after extraction. |
| **v0.2.2** | Retention, catalog recovery, integrity audits, history, storage reporting and advanced tray diagnostics | Prove that retention preserves unrelated files and the latest healthy uncompressed snapshot. |

Future candidates for v0.3.0 include Windows VSS, vendor-supported exports, application-aware backups, a restore wizard, multiple destinations per job, deduplication and advanced recovery auditing.

## 8. Testing and acceptance

| Coverage | Hosted Windows runner | Additional evidence |
|---|---|---|
| Configuration and scheduling | Legacy, sync-only, backup-only and combined modes, short months, clock changes, restarts and missed runs | Confirm real sign-in behavior |
| Source and destination integrity | BLAKE3, duplicate and forced revisions, changed paths, empty directories, locked files, concurrent changes, missing or corrupt snapshots | Representative ABB and GE projects |
| Recovery and concurrency | Interruptions, lock contention, stale state, retry bounds and simulated I/O failures | Real NAS and Windows SMB disconnects, permissions and reconnects |
| Archival and retention | ZIP corruption, disk exhaustion, threshold boundaries, latest-copy protection, ownership and deletion safeguards | Restore extracted projects in both engineering applications |
| Tray and CLI | Existing desktop tests plus backup actions, status, reload and shutdown | Visual review and interactive shell behavior |

Preserve the v0.1.15 baseline of 290 passing Rust tests and 20 hosted desktop checks. Keep real registry mutation isolated. Cover tray-only startup, CLI behavior, synchronization, delta updates, existing deletion archives, startup registration and configuration reload. Each release includes regression tests and updated operator documentation.

For manual acceptance, restore into an isolated folder, compare hashes with the manifest, open each project, check dependencies and perform offline validation or compilation where supported. Record the software version and outcome.

## 9. Proposed delegation and review

| Role | Requested model | Responsibility |
|---|---|---|
| Astra | GPT-6.3 Astra, extra-high reasoning | Architecture, risk assessment, acceptance criteria and independent QA/QC |
| Sol | GPT-6.2 Sol, high reasoning | Rust changes, regression tests, Windows integration, documentation and remediation |
| Codex | Coordinating session | Scope, integration, GitHub Actions, evidence and release coordination |

```mermaid
flowchart TD
    Scope[Codex defines scope] --> Criteria[Astra reviews architecture and acceptance criteria]
    Criteria --> Tests[Sol writes regression tests]
    Tests --> Code[Sol implements the feature]
    Code --> CI[Codex runs Windows checks]
    CI --> Review[Astra independently reviews results]
    Review --> Findings{Findings?}
    Findings -->|Yes| Fix[Sol addresses findings]
    Fix --> CI
    Findings -->|No| Integration[Codex verifies integration]
    Integration --> Manual[Manual acceptance]
    Manual --> Decision[Release decision]
```

For archival and retention, independent review must cover every path capable of deleting a backup.

## 10. Preliminary complexity and risks

| Area | Complexity | Risk |
|---|---|---|
| Configuration extension and scheduling | Medium | Medium |
| Folder naming | Low | Medium |
| BLAKE3 fingerprints | Medium | Low |
| Full copies and bandwidth control | Medium | Medium |
| Active project consistency | High | Critical |
| Network recovery, destination locking and metadata recovery | High | High |
| Tray integration and ZIP compression | Medium | Medium |
| Verified original removal and automated retention | High | Critical |
| Backward compatibility | Medium | High |

Decisions for subsequent planning include how to handle nonexistent calendar dates and ambiguous local times, what qualifies as a significant source reduction, how to recover stale locks, and which Windows attributes, links and streams can be restored reliably. Measure bandwidth and compression on representative projects before finalizing defaults.

The first release should establish reliable, recoverable snapshots. Its metadata must support later archival and retention without exposing historical copies to automatic deletion in v0.2.0.
