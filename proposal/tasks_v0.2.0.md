# syncdir v0.2.0 execution checklist

[Implementation plan](implementation_plan_v0.2.0.md) · [Proposal](proposal_v0.2.0.md)

Implementation is on `feat/scheduled-backups-v0.2.0`. Checked file entries indicate work present on the branch. Unchecked entries include partial coverage and proposed file splits that were consolidated. Release approval remains pending.

The first integrated baseline at `ac7377f` passed [Windows CI](https://github.com/wends155/syncdir/actions/runs/52023082359), [desktop](https://github.com/wends155/syncdir/actions/runs/52023085259) and [package checks](https://github.com/wends155/syncdir/actions/runs/52023088235). Recheck the branch head after recovery changes.

| Planned phase | Implementation |
| --- | --- |
| P0 and P1 | Dependencies in `47a944d` and combined configuration in `d364407`. Application loading lives in `src/backup/mod.rs`. |
| P2 through P5 | Integrated together in `d803490`. Inventory and paths live under `snapshot/`, publication and recovery in `snapshot.rs`, SQLite and calendar under `manager/`, throttling in `manager.rs` and tray actions in `src/tray/backups.rs`. |
| P6 | Windows automation in `d9d81e7`, documentation in `92451dc`, additional recovery controls and test evidence from `ac7377f` onward. See [backup acceptance](../CONTRIBUTING.md#backup-acceptance). |

Sol owns implementation, Astra independently reviews evidence and Codex controls integration. Attach results to the exact revision. Recheck after changes.

## Objectives

- [ ] O1 — One config supports sync only, backup only and both — B01–B04, B21
- [ ] O2 — Publish complete, dated folders with deterministic BLAKE3 evidence — B05–B10
- [ ] O3 — Recover interrupted work without overwrites, duplicate commits or deletion — B11–B14
- [ ] O4 — Honor schedules, manual requests, retries and bandwidth limits — B15–B19
- [ ] O5 — Remain responsive and preserve existing Windows behavior — B19–B23
- [ ] O6 — Prove recovery and document operational limits — B24–B26, M01–M04

### P0 — Baseline and feasibility

- [ ] Astra reviews risks and controls for B01, B06, B11, B23, B24.
- [ ] Sol records a failing regression or baseline control before implementation.
- [ ] [TEST] `tests/backup_baseline.rs`
- [ ] [TEST] `tests/support/backup.rs`
- [x] [MODIFY] `Cargo.toml`
- [x] [MODIFY] `Cargo.lock`
- [ ] Record commit, OS, shell, toolchain, registry test exclusion and baseline workflow URLs. Characterize public consumers and run disposable filesystem probes for stable identity, no-replace rename, locks, timestamps, streams and resource use. Define deterministic clock, fault hooks and protected sentinel fixtures. Agree defaults, supported storage capabilities and performance budget before coding.
- [ ] Astra rechecks after remediation. Baseline reproducible, unsupported targets explicitly classified and no real profile touched.
- [ ] Codex records green gate results, commit SHA and evidence links.

### P1 — Single configuration and typed validation

- [ ] Astra reviews risks and controls for B01–B04.
- [ ] Sol records a failing regression or baseline control before implementation.
- [x] [TEST] `tests/backup_config.rs`
- [x] [TEST] `src/config.rs`
- [x] [TEST] `src/launch_tests.rs`
- [ ] [NEW] `src/config/application.rs`
- [x] [MODIFY] `src/config.rs`
- [x] [MODIFY] `src/main.rs`
- [x] [MODIFY] `src/daemon.rs`
- [ ] Build typed settings and a pure app loader. Extract shared validation without changing legacy behavior. Exercise combined input via fixtures and validate at the handler boundary. Reject activation of configured jobs with a clear unsupported message until P5 wires the worker.
- [ ] Astra rechecks after remediation. All three modes parse and legacy controls remain green. Unsupported input fails before writes.
- [ ] Codex records green gate results, commit SHA and evidence links.

### P2 — Strict inventory, paths and naming

- [ ] Astra reviews risks and controls for B05–B09.
- [ ] Sol records a failing regression or baseline control before implementation.
- [ ] [TEST] `tests/property_tests.rs`
- [ ] [TEST] `src/backup/manifest.rs`
- [ ] [TEST] `src/backup/paths.rs`
- [x] [TEST] `src/backup/snapshot.rs`
- [x] [NEW] `src/backup/mod.rs`
- [ ] [NEW] `src/backup/manifest.rs`
- [ ] [NEW] `src/backup/paths.rs`
- [ ] [NEW] `src/backup/naming.rs`
- [x] [NEW] `src/backup/snapshot.rs`
- [x] [MODIFY] `src/lib.rs`
- [ ] [MODIFY] `src/error.rs`
- [ ] Create validated identities, path graph and template types, strict cancellable inventory, versioned manifest and independently verified staging primitives. Introduce internal directory and clock seams. Exercise in isolated roots only. Defer publication until P3.
- [ ] Astra rechecks after remediation. No partial inventory can succeed and no test writes outside staging.
- [ ] Codex records green gate results, commit SHA and evidence links.

### P3 — Journal, ownership and safe publication

- [ ] Astra reviews risks and controls for B09–B14.
- [ ] Sol records a failing regression or baseline control before implementation.
- [ ] [TEST] `src/backup/catalog.rs`
- [ ] [TEST] `src/backup/recovery.rs`
- [ ] [TEST] `tests/backup_recovery.rs`
- [ ] [NEW] `src/backup/catalog.rs`
- [ ] [NEW] `src/backup/locking.rs`
- [ ] [NEW] `src/backup/recovery.rs`
- [ ] [NEW] `src/backup/publish.rs`
- [x] [MODIFY] `src/backup/snapshot.rs`
- [ ] Build local migrations, operation state transitions, lock guards and immutable destination records. Wire duplicate checks, exclusive publication and idempotent reconciliation. Run fault injection in a subprocess using test-only hooks. No release test switch.
- [ ] Astra rechecks after remediation. Every failpoint recovers to one verified success or an explicit unresolved operation. Previous and foreign data remain intact.
- [ ] Codex records green gate results, commit SHA and evidence links.

### P4 — Scheduler and background execution

- [ ] Astra reviews risks and controls for B15–B19, B24.
- [ ] Sol records a failing regression or baseline control before implementation.
- [ ] [TEST] `src/backup/scheduler.rs`
- [x] [TEST] `src/backup/manager.rs`
- [ ] [TEST] `src/backup/bandwidth.rs`
- [ ] [TEST] `benches/backup.rs`
- [ ] [NEW] `src/backup/scheduler.rs`
- [x] [NEW] `src/backup/manager.rs`
- [ ] [NEW] `src/backup/bandwidth.rs`
- [x] [MODIFY] `src/backup/mod.rs`
- [x] [MODIFY] `src/sync/worker.rs`
- [ ] [MODIFY] `src/sync/mod.rs`
- [x] [MODIFY] `src/daemon.rs`
- [ ] Implement injected civil and monotonic clocks, persisted slot reconciliation, bounded queue, cancellable single worker, backoff and shared limiter. Signal mirror activity at worker boundaries. Benchmark chunking and rate limits. Keep SQLite access serialized and independent of UI work.
- [ ] Astra rechecks after remediation. Prove bounded queue behavior, no lost force request, correct catch-up, aggregate rate control and foreground progress.
- [ ] Codex records green gate results, commit SHA and evidence links.

### P5 — Application integration, tray and shutdown

- [ ] Astra reviews risks and controls for B02–B04, B17, B19–B22.
- [ ] Sol records a failing regression or baseline control before implementation.
- [x] [TEST] `src/launch_tests.rs`
- [x] [TEST] `src/tray.rs`
- [ ] [TEST] `tests/integration_tests.rs`
- [x] [TEST] `scripts/test-windows-backups.ps1`
- [ ] [NEW] `src/application.rs`
- [x] [NEW] `src/tray/backups.rs`
- [x] [MODIFY] `src/main.rs`
- [x] [MODIFY] `src/lib.rs`
- [x] [MODIFY] `src/daemon.rs`
- [x] [MODIFY] `src/tray.rs`
- [x] [MODIFY] `.github/workflows/windows-desktop-tests.yml`
- [ ] Wire the coordinator into startup and reload. Keep the winit loop on the main thread. Pass optional engine handles and typed backup commands to the tray. Connect first-run template, statuses, Explorer actions and shutdown fencing. Test construction errors and partial startup teardown.
- [ ] Astra rechecks after remediation. Real backup-only and combined desktop runs pass. Invalid reload is nondisruptive. No orphan writer, extra console or stale UI state.
- [ ] Codex records green gate results, commit SHA and evidence links.

### P6 — Release evidence and documentation

- [ ] Astra reviews risks and controls for B01–B26, M01–M04.
- [ ] Sol records a failing regression or baseline control before implementation.
- [x] [TEST] `tests/backup_examples.rs`
- [ ] [TEST] `scripts/test-windows-desktop.ps1`
- [ ] [TEST] `scripts/test-windows-startup.ps1`
- [ ] [TEST] `scripts/test-windows-shells.ps1`
- [x] [TEST] `scripts/test-windows-backups.ps1`
- [x] [NEW] `docs/backups.md`
- [x] [MODIFY] `.github/workflows/windows.yml`
- [x] [MODIFY] `.github/workflows/package.yml`
- [x] [MODIFY] `CONTRIBUTING.md`
- [x] [MODIFY] `README.md`
- [x] [MODIFY] `TROUBLESHOOTING.md`
- [x] [MODIFY] `architecture.md`
- [x] [MODIFY] `spec.md`
- [x] [MODIFY] `context.md`
- [x] [MODIFY] `CHANGELOG.md`
- [x] [MODIFY] `src/lib.rs`
- [ ] Run full regression and restore drills, package smoke tests and docs validation. Deliver operator guides, examples, compatibility evidence, risk register and downgrade evidence. Run on an exact candidate SHA. Keep publishing a separate decision.
- [ ] Astra rechecks after remediation. Astra records findings and independent verdict. Codex attaches results, confirms manual gates or marks release blocked and lists outstanding work.
- [ ] Codex records green gate results, commit SHA and evidence links.

## Evidence register

Record the SHA, result and evidence link for every case. Mark blocked cases explicitly.

- [ ] B01 — Parse existing template, archived legacy fixtures, single and multiple destinations and quoted UNC paths. Compare effective sync settings and builders with v0.1.15.
- [ ] B02 — Parse the combined example, backup-only subset, two jobs and disabled jobs. Verify exact path strings, defaults, table ownership and no automatic file rewrite.
- [ ] B03 — Reject partial sync, invalid job IDs, unknown backup fields, conflicting schedule selectors, zero active modes, unsupported limits and future policies. Return field-specific errors without dumping TOML.
- [ ] B04 — Reject invalid reload without worker restart. Missing config creates a template exactly once. Concurrent first-run creation cannot overwrite another writer.
- [ ] B05 — Property-test templates, Unicode, reserved names, separators, case aliases, bad tokens, maximum lengths, date boundaries and suffix allocation. No expansion escapes its root.
- [ ] B06 — Exercise mapped drive and UNC equivalence, nested paths, aliases after reconnect, inaccessible ancestors, swapped junctions, hard links and streams. Prove no unsafe write.
- [ ] B07 — Shuffle enumeration, change timestamps only, rename files and directories, add empty folders, edit bytes at fixed length and time. Verify deterministic manifest round-trip and content sensitivity.
- [ ] B08 — Missing, locked, changing, empty, truncated and unreadable trees fail safely. Verify warning threshold just below, at and above the boundary.
- [ ] B09 — Copy nested trees including hidden, zero-byte and large files. Inject extra, missing and corrupt stage entries or mutate the source mid-copy. Only equal inventories publish.
- [ ] B10 — Verify unchanged skip, disabled skip, forced repeat, same-day changed revision, A→B→A, missing or corrupt latest and unknown accessibility. Check exact snapshot and check counts.
- [ ] B11 — Two jobs and competing processes target the same name and root. Verify one owner per job, no replacement, no nesting and suffix only after a confirmed collision.
- [ ] B12 — Terminate before and after journal intent, stage creation, mid-copy, flush, pending sidecar, rename, final verification, committed sidecar and local success. Inject torn sidecars. Restart twice at each boundary. At most one committed revision per request.
- [ ] B13 — Inject disk full, permission loss, stale lock, lost rename acknowledgment, remapping and reconnection. Assert no stale lock theft, guessed cleanup or double publication.
- [ ] B14 — Test SQLite migrations, future schema, corruption, identity loss, duplicate slot and conflicting sidecar. Preserve records and surface recovery state.
- [ ] B15 — Fake daily, weekly, leap year, day 31, DST gap/fold, timezone change and backward clock. Exactly one attempt chain per occurrence.
- [ ] B16 — Test first enable, long outage, December catch-up, sleep/resume, restart during retry and schedule edits. No historical date fabrication or repeated catch-up.
- [ ] B17 — Race manual, scheduled, forced and all-job requests. Check queue overflow, fairness, immutable force intent and job isolation when one target is offline.
- [ ] B18 — Fake clock verifies rate in bytes over elapsed time plus one permitted burst, unlimited mode, cancellation during throttling and mirror progress during contention.
- [ ] B19 — Block I/O at copy and rename during exit or reload. Verify responsive status, durable retry, no second writer and exactly one restart after quiescence.
- [ ] B20 — Drive tray actions with mocks. Verify job routing, missing latest, offline diagnostics, distinct last-check and last-copy dates and no interactive prompts at sign-in.
- [ ] B21 — Hosted backup-only launch creates no mirror artifacts. Combined mode mirrors a changed file while a backup runs. Verify both through real tray handlers and independent file hashes.
- [ ] B22 — Exercise valid and rejected reload, duplicate process, graceful exit, forced snapshot after an unchanged check, restart and recovery using a disposable profile.
- [ ] B23 — Keep existing Rust, startup, shell, desktop and extracted-package assertions. Run a backup smoke test on the extracted binary and validate downgrade with a saved sync-only file.
- [ ] B24 — Benchmark 100 MB and 1 GB representative synthetic projects, many small files and one large file. Record memory, CPU, read/write volume, wall time and mirror delay. No whole-project buffering.
- [ ] B25 — Parse every shipped TOML fixture with the actual loader. Render diagrams, resolve links and verify commands, log examples and documented status labels.
- [ ] B26 — Locate a suffixed snapshot using committed metadata alone without the local database. Verify a copied restore against an independent inventory. Reject altered bytes, missing files and unexpected entries. Record manual application acceptance separately.
- [ ] M01 — Disposable Windows SMB share and representative NAS. Interrupt staging, publication and post-rename acknowledgment. Reconnect and restart twice. Run two authorized workstations against isolated jobs with a shared root and test a deliberate name collision. — OS and storage versions, lock behavior, directory identity, no replacement, old and foreign sentinels, final counts and hashes. Block unsupported targets.
- [ ] M02 — Isolated ABB Compact Control Builder working project. Exercise save or compilation during copy, then a stable retry. Restore the verified folder to a clean path. — Source and restored inventory comparison, engineering software version, library resolution, offline open and validation or compilation result.
- [ ] M03 — Repeat M02 with GE PAC Machine Edition, including an inaccessible or locked project file. — Confirm no partial success, then verify the stable restore and record version, dependencies and offline validation.
- [ ] M04 — Real Windows user session. Sign in after a missed run, resume after sleep, observe tray responsiveness under load, reload and exit. Downgrade in a disposable profile. — One catch-up, correct dates, no console flash, clear status, no orphan worker and successful legacy sync with preserved backup data.

- [ ] Codex reports workflow links, residual risks and readiness. Keep release actions separate.
