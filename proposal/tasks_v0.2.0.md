# syncdir v0.2.0 execution checklist

[Implementation plan](implementation_plan_v0.2.0.md) · [Proposal](proposal_v0.2.0.md) · [Remaining work and release decision](next_steps_v0.2.0.md)

## Release evidence

[Published v0.2.0](https://github.com/wends155/syncdir/releases/tag/v0.2.0) · [a69b351510b88d28fb3f4e9fde84a06375502a46](https://github.com/wends155/syncdir/commit/a69b351510b88d28fb3f4e9fde84a06375502a46) · [Remaining deployment checks](next_steps_v0.2.0.md#remaining-deployment-checks)

| Check | Result on the release commit |
| --- | --- |
| [Windows CI](https://github.com/wends155/syncdir/actions/runs/52218097528) | 350 standard tests passed. Formatting, Clippy and Rustdoc passed. The SMB loopback fixture and storage probe ran separately and passed. The registry mutation test remained skipped. |
| [Windows desktop](https://github.com/wends155/syncdir/actions/runs/52218097523) | Passed backup-only and combined operation, reload, recovery, downgrade and B26 independent file restore with five damaged copies rejected. |
| [Windows package](https://github.com/wends155/syncdir/actions/runs/52218098413) and [staging](https://github.com/wends155/syncdir/actions/runs/52218766046) | Tag-built ZIP and checksum verified. The README matched the repository and the executable matched the packaged smoke test. |
| B24 hosted storage | 1,000 files totaling 100 MB took 8.537 s. One 1 GB file took 14.132 s. Different hosted runners limit comparisons with earlier revisions. |
| B25 documentation | TOML syntax, 85 local links and nine rendered diagrams checked before release. |

ZIP SHA-256 `c62f6a6149a5e1e33c46fbb0bb597a058c606b32da015376278352e8e8c3f1c2`

Executable SHA-256 `abc22e1d75076c444e10119e826c5adf648c30b6c68f80a701e9e0eadcae66cc`

## Historical implementation checklist

The entries below record planned tasks and earlier coverage. Some modules were consolidated. Passing a workflow establishes its automated assertions only. See the deployment checklist above for open site work.

The first integrated baseline at `ac7377f` passed [Windows CI](https://github.com/wends155/syncdir/actions/runs/52023082359), [desktop](https://github.com/wends155/syncdir/actions/runs/52023085259) and [package checks](https://github.com/wends155/syncdir/actions/runs/52023088235).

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
- [ ] O6 — Prove recovery and document operational limits — B24–B26, M01 and M04 (M02 and M03 optional)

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

- [ ] Astra reviews risks and controls for B01–B26, M01 and M04 (M02 and M03 optional).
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
- [x] Codex records green gate results, commit SHA and evidence links.

## Evidence register

### Coverage at 04d95ed

[CI](https://github.com/wends155/syncdir/actions/runs/52024071631) · [Desktop](https://github.com/wends155/syncdir/actions/runs/52024074999) · [Package](https://github.com/wends155/syncdir/actions/runs/52024078032)

Use the [remaining work plan](next_steps_v0.2.0.md) to close the gaps. Covered means the specified baseline behavior was exercised. Repeat controls on the final candidate. Sol owns missing automation, Codex collects workflow evidence and Astra reviews it. The engineering owner handles M01 and M04.

| Case | Baseline | Existing evidence and gap |
| --- | --- | --- |
| B01 | Partial | Legacy config tests. Compare loader projections and archived examples. |
| B02 | Partial | all_three_modes_and_shared_roots. Recheck revised export examples. |
| B03 | Partial | reject_ambiguous_incomplete_or_unsafe_jobs. Check field diagnostics. |
| B04 | Partial | template_reports_full_path_and_never_overwrites_config and rejected reload. Race first creation. |
| B05 | Partial | strict_names_reject_reserved_devices_and_escapes. Extend Unicode and length checks. |
| B06 | Partial | Mapped alias and metadata overlap tests. Exercise links and reconnects. |
| B07 | Partial | Full inventory and digest checks. Exercise fixed timestamps and changed paths. |
| B08 | Partial | Empty input and mutation tests. Check warning boundaries. |
| B09 | Partial | Real staged copies and large probe. Inject stage damage. |
| B10 | Partial | Forced, healed and unchanged revisions. Check rollback and disabled skipping. |
| B11 | Partial | Foreign owner and name checks. Exercise concurrent processes and M01. |
| B12 | Covered | journal_and_publication_crash_matrix, torn receipt, stale listing and lost acknowledgement tests. |
| B13 | Partial | Destination remap and lost acknowledgement. Inject write failures and lock loss. |
| B14 | Partial | Corruption and competing opener tests. Check schema and identity failures. |
| B15 | Partial | Month clamp, gap, fold and timezone tests. Check weekly and backward-clock slots. |
| B16 | Partial | 30-day catch-up and parked jobs. Verify physical resume under M04. |
| B17 | Partial | Durable queue and force tests. Check competition and isolation. |
| B18 | Partial | Limiter arithmetic and mirror progress. Measure UNC load and cancellation. |
| B19 | Partial | Reload and interruption checks. Block copy and publication during shutdown. |
| B20 | Partial | Desktop menu routing. Verify unavailable actions and status states. |
| B21 | Covered | Backup-only and concurrent mirror desktop checks. |
| B22 | Covered | Duplicate launch, reload, force, interruption and clean exit desktop checks. |
| B23 | Covered | Startup and package smoke, desktop downgrade and checksum checks. |
| B24 | Covered | Release storage probe and desktop mirror latency. Compare candidate measurements. |
| B25 | Partial | Operator guide loader, links and diagrams. Recheck new examples and tray wording. |
| B26 | Covered | Independent suffixed restore and five damaged-copy rejections in desktop workflow. |

### Follow-up verification

The export policy and earlier evidence register are in `bd9bfe4`. The first hardening pass in `a357cb4` and Windows automation in `9386f7e` passed [CI](https://github.com/wends155/syncdir/actions/runs/52187341825), [desktop](https://github.com/wends155/syncdir/actions/runs/52187344835) and [packaging](https://github.com/wends155/syncdir/actions/runs/52187347816). These are intermediate results. Repeat on any newer revision.

| Cases | Additional evidence on 9386f7e |
| --- | --- |
| B01–B04 | Archived v0.1.15 template comparison, multiple targets, revised export examples and eight concurrent startup attempts. |
| B05–B10 | UTF-16 limits, source junction swap, hard links, locked files and streams, inventory mutations, warning thresholds, identical timestamps and A→B→A. |
| B11–B14 | Disk-full and access-denied injection, lock loss, stale receipts, no-replace collision, damaged journal and ambiguous identity. Loopback SMB lost access during writing, before rename and after rename. Each operation recovered twice with one committed revision. |
| B15–B19 | Weekly rollback, offline fairness, blocked shutdown and throttling checks. The 16 Mbps loopback fixture verified mirror content in 1,032 ms. |
| B20–B23 | Live tray, reload, downgrade and extracted package checks. Actual sign-in remains open. |
| B24–B26 | 100 MB in 8.493 s and 1 GB in 12.001 s. Independent restore rejected five damaged copies. |

The release includes the v2 journal migration and tests for lost receipts, parked jobs and overlapping share paths. See the [release results](#release-evidence). Use the [site acceptance record](../docs/backup-acceptance.md) for mandatory M01 and M04. M02 and M03 remain optional.

### Candidate checklist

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
- [x] B12 — Terminate before and after journal intent, stage creation, mid-copy, flush, pending sidecar, rename, final verification, committed sidecar and local success. Inject torn sidecars. Restart twice at each boundary. At most one committed revision per request.
- [ ] B13 — Inject disk full, permission loss, stale lock, lost rename acknowledgment, remapping and reconnection. Assert no stale lock theft, guessed cleanup or double publication.
- [ ] B14 — Test SQLite migrations, future schema, corruption, identity loss, duplicate slot and conflicting sidecar. Preserve records and surface recovery state.
- [ ] B15 — Fake daily, weekly, leap year, day 31, DST gap/fold, timezone change and backward clock. Exactly one attempt chain per occurrence.
- [ ] B16 — Test first enable, long outage, December catch-up, sleep/resume, restart during retry and schedule edits. No historical date fabrication or repeated catch-up.
- [ ] B17 — Race manual, scheduled, forced and all-job requests. Check queue overflow, fairness, immutable force intent and job isolation when one target is offline.
- [ ] B18 — Fake clock verifies rate in bytes over elapsed time plus one permitted burst, unlimited mode, cancellation during throttling and mirror progress during contention.
- [ ] B19 — Block I/O at copy and rename during exit or reload. Verify responsive status, durable retry, no second writer and exactly one restart after quiescence.
- [ ] B20 — Drive tray actions with mocks. Verify job routing, missing latest, offline diagnostics, distinct last-check and last-copy dates and no interactive prompts at sign-in.
- [x] B21 — Hosted backup-only launch creates no mirror artifacts. Combined mode mirrors a changed file while a backup runs. Verify both through real tray handlers and independent file hashes.
- [x] B22 — Exercise valid and rejected reload, duplicate process, graceful exit, forced snapshot after an unchanged check, restart and recovery using a disposable profile.
- [x] B23 — Keep existing Rust, startup, shell, desktop and extracted-package assertions. Run a backup smoke test on the extracted binary and validate downgrade with a saved sync-only file.
- [ ] B24 — Benchmark 100 MB and 1 GB representative synthetic projects, many small files and one large file. Record memory, CPU, read/write volume, wall time and mirror delay. No whole-project buffering.
- [ ] B25 — Parse every shipped TOML fixture with the actual loader. Render diagrams, resolve links and verify commands, log examples and documented status labels.
- [x] B26 — Locate a suffixed snapshot using committed metadata alone without the local database. Verify a copied restore against an independent inventory. Reject altered bytes, missing files and unexpected entries. Record optional engineering checks separately.
- [ ] M01 — Disposable Windows SMB share and representative NAS. Interrupt staging, publication and post-rename acknowledgment. Reconnect and restart twice. Run two authorized workstations against isolated jobs with a shared root and test a deliberate name collision. — OS and storage versions, lock behavior, directory identity, no replacement, old and foreign sentinels, final counts and hashes. Block unsupported targets.
- [ ] M02 — Optional engineering validation of a recovered ABB Compact Control Builder backup using the existing site procedure.
- [ ] M03 — Optional engineering validation of a recovered GE PAC Machine Edition backup using the existing site procedure.
- [ ] M04 — Real Windows user session. Sign in after a missed run, resume after sleep, observe tray responsiveness under load, reload and exit. Downgrade in a disposable profile. — One catch-up, correct dates, no console flash, clear status, no orphan worker and successful legacy sync with preserved backup data.

- [x] Codex reports workflow links, residual risks and readiness. Keep release actions separate.
