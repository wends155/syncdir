# syncdir v0.2.0 execution checklist

[Implementation plan](implementation_plan_v0.2.0.md) · [Proposal](proposal_v0.2.0.md) · [Hardening plan](hardening_plan_v0.2.0.md)

## Current status

The hardened Windows x64 download supplements the original v0.2.0 ZIP. The [hardening candidate](#h5-hosted-verification) has evidence for **21 of 26** cases. B06 and B11 need physical storage tests, B16 and B20 need a real user session, and B24 needs comparable performance measurements. The hosted checks cover only part of those five cases.

- **Engineering** — Review the unchecked [B cases](#candidate-checklist). Each lists what the existing tests exercise and what still needs proof.
- **Site owner** — Complete M01 and M04 and measure transfer times on the intended shares. Record each result in the [site acceptance record](../docs/backup-acceptance.md).
- **Optional engineering checks** — M02 and M03 follow existing ABB and GE procedures. They do not block file-level recovery.
- **Later releases** — ZIP archival and retention are tracked in the [roadmap](proposal_v0.2.0.md#7-phased-release-roadmap).

## Hardening evidence

### H0 baseline

The baseline is [5a20ba7](https://github.com/wends155/syncdir/commit/5a20ba78205154478c16fd5260c2260bfb349f71). Its diff from the release is confined to this proposal folder. The fresh [CI](https://github.com/wends155/syncdir/actions/runs/52259051300), [desktop](https://github.com/wends155/syncdir/actions/runs/52259051251) and [package](https://github.com/wends155/syncdir/actions/runs/52259050699) runs are separate from release evidence. Codex integrates and verifies, GPT-6.3 Astra (extra high) reviews independently, and GPT-6.2 Sol (high) handles test-first changes in separate files. The site owner retains M01–M04 and local performance measurements.

The index below supplements the objective and phase maps. Each row identifies an observable check to inspect in the baseline source. A name identifies where to start reviewing the assertion. The checklist records its limits. The desktop and package checks use the scripts named in the phase map.

| Case | Production behavior | Baseline assertion or fixture | Follow-up |
| --- | --- | --- | --- |
| B01 | ApplicationConfig::load | archived_template_and_multiple_destinations_preserve_mirror_settings | H2 |
| B02 | Settings and Job defaults | all_three_modes_and_shared_roots, documented_jobs_load_in_both_modes | H2 |
| B03 | Job::validate and decode | reject_ambiguous_incomplete_or_unsafe_jobs | H2 |
| B04 | Launch and reload | concurrent_first_launch_installs_exactly_one_complete_template, desktop B04/B10 | H2 control |
| B05 | paths::expand and suffix | path_lengths_and_tokens_use_windows_components_and_utf16_units | H1 |
| B06 | validate_runtime and Store::open | mapped_share_and_writer_aliases_cannot_cross_backup_roots, journaled_destination_identity_rejects_an_empty_remapped_root | H1, M01 |
| B07 | Manifest::scan | manifest_is_deterministic_and_sensitive_to_tree_and_payload_changes | H1 control |
| B08 | walk and source_manifest | locked_files_and_named_streams_fence_publication_until_source_is_readable, source_reduction_warning_includes_the_exact_fifty_percent_boundary | H1 |
| B09 | Manifest::materialize | source_rescan_and_stage_inventory_reject_mutations_before_publication | H1 |
| B10 | latest_health and final source scan | full_inventory_deduplication_force_and_healing, same_size_same_timestamp_a_b_a_and_disabled_skip_publish_distinct_revisions | H1 |
| B11 | lock_destination and claim | loopback_publication, late_collision_selects_next_suffix_only_with_staging_intact | H1, M01 |
| B12 | recover and commit_final | journal_and_publication_crash_matrix | H1 control |
| B13 | Store::validate_lock | storage_failures_preserve_evidence_and_restart_at_most_once, lost_destination_lock_after_receipt_fences_rename | H1 control |
| B14 | Journal::open and initialize | version_one_migrates_without_losing_requests_or_owner, future_or_ambiguous_journal_leaves_evidence_untouched | H1 control |
| B15 | Calendar resolution | daily_slot_handles_dst_gap_fold_and_timezone_change, weekly_slot_skips_consumed_occurrence_after_backward_clock_step, monthly_clamps_without_drifting_and_never_replays_consumed_days | H2, D03 |
| B16 | Controller::reconcile | overdue_slots_drive_one_real_snapshot_and_do_not_replay_on_restart, disabled_period_is_not_replayed | H2, M04 |
| B17 | Controller::accept and BackupMenu::dispatch | queue_capacity_and_force_requests_are_durable, offline_attempts_yield_to_scheduled_manual_and_forced_work | H2 |
| B18 | Limiter::charge | retry_and_bandwidth_are_bounded_and_monotonic, desktop B12/B21 | H4, D06 |
| B19 | Manager and Worker shutdown | shutdown_waits_for_blocked_copy_or_rename_and_restarts_once | H1, H3 |
| B20 | BackupMenu::refresh and Handle::status | desktop B10/B22 covers commands only | H3, D01–D02, M04 |
| B21 | ApplicationConfig::run | desktop B09/B21 and B12/B21 | H3, P5 |
| B22 | Tray handoff | desktop B22 and B10/B22 | H3 control |
| B23 | CLI, startup and rollback | test-windows-shells.ps1, test-windows-startup.ps1 and desktop B23 | H5 |
| B24 | Payload transfers | snapshot_storage_probe and ConcurrentMirrorDelayMs | H4, D04–D05, site |
| B25 | Configuration examples | documented_jobs_load_in_both_modes | H4 |
| B26 | Committed metadata | Test-OfflineRestore and five damaged copies | H5 |

Astra flagged early worker creation before ownership transfer in SyncDaemon startup (P5), destination initialization before remap checks (B06), and latest-folder changes during the final rescan (B10). The candidate adds focused regressions for all three. The [pre-fix Windows run](https://github.com/wends155/syncdir/actions/runs/52259599199) reproduced two failures in startup cleanup and mirror isolation. The original baseline passed 350 standard tests plus the separate SMB and storage probes.

### Implementation and review

| Phase | Changes and review evidence |
| --- | --- |
| H1 | Sol implemented inventory and startup fixes. Codex integrated publication and mirror safeguards. The regressions in [storage tests](../src/backup/snapshot/storage_tests.rs) reject remaps before metadata creation, stage substitution, replaced grouping folders and changed latest content. Astra identified the disconnected local export case. Combined mirrors now pause on unresolved protected shares, even if the target is fixed-local. |
| H2 | Sol and Codex covered legacy settings and rejection diagnostics. Codex added scheduler and queue tests. Astra identified the quoted-key escape regression. `quoted_path_keys_keep_valid_unicode_escapes` reproduced the changed path on both mirror and backup keys before the fixes. |
| H3 | Sol and Codex split tray handling and storage identity checks. Astra reviewed alias history, replacement detection and recovery priority. The [tray tests](../src/tray/backups/tests.rs) cover stale results, cancellation and per-job acknowledgments. Two stalled jobs can occupy both probe workers, delaying other checks. |
| H4 | Codex added measurements, example coverage and operator guidance. Astra identified outcome classification and log line-ending issues. A captured-log test showed an ordinary failure misreported during shutdown. The controller now uses the same decision for metrics and persistence. The [earlier desktop run](https://github.com/wends155/syncdir/actions/runs/52407133990) timed out counting unchanged checks. The [rerun](https://github.com/wends155/syncdir/actions/runs/52407732528) passed after the reader accepted both LF and CRLF. |
| H5 | Astra reviewed the two high-priority fixes, then checked changes through `30d6ea9`. Codex pinned the queue test clock and added tests for enumeration order and aged locks in `496f57e`. Codex verified the candidate and reconciled the register. |

### H5 hosted verification

The three Windows workflows tested [496f57e](https://github.com/wends155/syncdir/commit/496f57e934ff28c34bb545a2e20fe607019fa10b) on `hardening/scheduled-backups`. The preview still reports 0.2.0. Identify it by commit and digest. The published release is recorded [separately](#release-evidence).

| Check | Candidate evidence |
| --- | --- |
| [Windows CI](https://github.com/wends155/syncdir/actions/runs/52408715312) | 389 standard tests passed, up from 350 at H0. Formatting, Clippy, Rustdoc, debug and release builds, startup and CLI passed. The [SMB 3.1.1 loopback fixture](https://github.com/wends155/syncdir/actions/runs/52408715312/artifacts/18098246852) passed with cleanup confirmed. The storage probe ran separately. Registry mutation remained skipped. |
| [Desktop](https://github.com/wends155/syncdir/actions/runs/52408718450) | All ten backup checks passed on Windows 10.0.26100.0. The test interrupted staging, recovered the same operation, verified mirror content in 1,097 ms and checked P5 teardown. B26 recovered a suffixed revision without the local journal and rejected five damaged copies. The saved v0.1.15 sync-only configuration worked after downgrade and preserved the journal and history. |
| [Package](https://github.com/wends155/syncdir/actions/runs/52408721768) | Downloaded and checked both artifact digests and the ZIP checksum. The ZIP contains only the GUI executable, README and license. The text matched the checkout after newline normalization. The executable matched the extracted-package smoke report. The desktop job built its executable independently. |
| B25 | Checked 162 local Markdown links and anchors, TOML block syntax and nine rendered Mermaid diagrams. Verified 17 operator strings in the packaged binary and CLI output from cmd.exe, Windows PowerShell and PowerShell 7. Presence of a menu string does not establish interactive behavior. |
| Supplemental tests | The isolated portable harness passed 71 backup tests serially and in parallel and 49 configuration tests in a separate run. A prior parallel run saw a transient lock on reopening the journal. An overlapping rebuild also interrupted a child-process test. Neither repeated on the final standalone runs. Native Windows results govern platform behavior. |

| Measurement | H0 baseline | Candidate |
| --- | ---: | ---: |
| 1,000 files totaling 100 MB, 600 MB logical I/O | 9.332 s | 31.563 s |
| One 1 GB file, 6 GB logical I/O | 10.460 s | 20.167 s |
| Aggregate sampled CPU | 4.6875 s | 7.125 s |
| Sampled peak working set | 9,146,368 bytes | 9,166,848 bytes |
| Desktop 8 MiB retry fixture, concurrent mirror delay | 1,100 ms | 1,097 ms |

The separate 16 Mbps SMB loopback retry took 21,697 ms from staging to verification, with 1,110 ms concurrent mirror delay. H0 took 23,218 ms and 1,115 ms respectively.

The candidate’s local storage times were substantially higher. The [preceding run on 30d6ea9](https://github.com/wends155/syncdir/actions/runs/52408407805) measured 9.858 s and 11.305 s with identical production code. Only tests changed between these commits. These are individual runs on different hosted machines. They do not establish a speedup, a regression or the time required on a production share.

- [Package ZIP](https://github.com/wends155/syncdir/actions/runs/52408721768/artifacts/18097941042) SHA-256 `49bad4b157b6063976002ed703ac7b58740171fe8fb66797bf369834bf46b852`
- [Packaged executable smoke report](https://github.com/wends155/syncdir/actions/runs/52408721768/artifacts/18098315938) · executable SHA-256 `5a919b9b3a8ebb4838c0921e76d1396e0a15b7c4c2f4b3fd6cde907cd47c5517`
- [Desktop evidence](https://github.com/wends155/syncdir/actions/runs/52408718450/artifacts/18097072194) · desktop executable SHA-256 `b2c908c37dec6da29e7d42754e59b2315efa0dc785621308aa1ddf0851f6dae7`

**Deployment limits.** A path can still change between the last identity check and rename. Keep destination writers trusted and separate. Repeated scans cannot detect a server silently omitting the same entries on every pass. Compare a restored copy to an independent inventory. Stop on conflicting receipts or unexpected folder identities and preserve the journal, receipts and prior snapshots. See the [rollback procedure](../TROUBLESHOOTING.md#scheduled-backups).

## Objectives

| Objective | Delivered in v0.2.0 | Acceptance cases |
| --- | --- | --- |
| O1 | Sync only, backup only and combined configuration | B01–B04, B21 |
| O2 | Dated full copies with independent BLAKE3 verification | B05–B10 |
| O3 | Single-writer publication, recovery and duplicate protection | B11–B14, M01 |
| O4 | Scheduling, manual requests, retries and throttling | B15–B19, M04 |
| O5 | Tray controls, reload and shutdown | B19–B23, M04 |
| O6 | File recovery, storage probes and operator instructions | B24–B26, M01, M04 |

## Phase and file reconciliation

The [original checklist at 32d884c](https://github.com/wends155/syncdir/blob/32d884c7a9bbca813311e40a5f33c96822679feb/proposal/tasks_v0.2.0.md) preserves every proposed file, review step and historical result. Several modules shipped together in `d803490`. The paths below identify where to maintain them. The release runs establish the final build results. There is no separate record here proving test-first ordering, individual reviewer sign-off or a passing build for every intermediate phase.

| Phase | Implementation and verification |
| --- | --- |
| P0 · Baseline | Dependencies in `47a944d`. The [v0.1.15 fixture](../tests/fixtures/v0.1.15.toml), [test hooks](../src/backup/snapshot/test_hooks.rs) and storage probe replace separate baseline and support files. Site performance limits still need measurements. |
| P1 · Configuration | `d364407` introduced [application loading](../src/backup/mod.rs). [Configuration tests](../tests/backup_config.rs) and [launch tests](../src/launch_tests.rs) exercise validation and first-run behavior. The temporary startup restriction expired when the worker shipped. |
| P2 · Inventory | [Manifest](../src/backup/snapshot/manifest.rs), [paths and naming](../src/backup/snapshot/paths.rs), [inventory tests](../src/backup/snapshot/inventory_tests.rs) and [snapshot tests](../src/backup/snapshot/tests.rs) live under the snapshot module. |
| P3 · Publication | [Journal](../src/backup/manager/journal.rs), [publication and locking](../src/backup/snapshot.rs), [storage fault tests](../src/backup/snapshot/storage_tests.rs) and [SMB tests](../src/backup/snapshot/smb.rs) cover storage and recovery. |
| P4 · Scheduling | [Calendar](../src/backup/manager/calendar.rs), [manager and limiter](../src/backup/manager.rs), [manager tests](../src/backup/manager/tests.rs) and [mirror worker](../src/sync/worker.rs). The release storage probe runs in Windows CI. |
| P5 · Integration | [Startup](../src/main.rs), [daemon](../src/daemon.rs) and [tray actions](../src/tray/backups.rs) are exercised by the [Windows backup harness](../scripts/test-windows-backups.ps1). |
| P6 · Verification | [Windows CI](../.github/workflows/windows.yml), [desktop](../.github/workflows/windows-desktop-tests.yml) and [packaging](../.github/workflows/package.yml) run the regression suites, including existing startup and shell scripts. [Examples](../tests/backup_examples.rs) exercise the [operator guide](../docs/backups.md). |

### Integration follow-up

- [x] P5 — `failed_second_target_start_joins_first_worker_before_returning` verifies teardown. The desktop harness locks the existing journal, observes mirror shutdown before the startup error, checks the original journal and inventories, then starts exactly one replacement and verifies a mirror update and forced snapshot.

## Design differences

Codex owns the following decisions. Astra independently reviewed the implementation risks described above. A design decision can be settled while its physical acceptance case is still open.

- [x] D01 · B20 — [Folder probes](../src/tray/backups/folders.rs) run off the tray thread. `opening_requires_a_current_revision_and_a_live_tray_after_the_probe` rejects late responses. The manager checks identity and matching local evidence before opening. Disabled shortcuts do not erase history.
- [x] D02 · B20 — `disconnected_access_denied_and_unknown_errors_remain_distinct` separates network loss, access denial and unknown failures. `status_preserves_history_and_recovery_priority` keeps the recovery warning visible.
- [x] D03 · B15/B16 — Keep the v2 civil time, UTC instant and offset. The schedule follows the machine’s current local rules. A named zone would pin future events to a location the user never selected. `civil_slot_survives_changed_zone_restart_and_calendar_edits` covers two zones with equal winter offsets, later divergence, retry, restart and parked work. No migration is needed.
- [x] D04 · B24 — [Attempt fields](../docs/backups.md#checking-a-run-in-a-hardening-build) distinguish worker traffic from durable success. The 3-byte fixture measures 15 bytes read and 3 written on creation, then 12 and 0 on an unchanged check. `captured_attempt_metrics_match_controller_outcomes_without_sensitive_paths` checks six outcomes, retry count, queue depth and redaction. Ordinary diagnostic logs can still contain paths.
- [x] D05 · B24 — Keep the hosted probe for end-to-end local elapsed time, aggregate CPU, sampled working set and logical I/O. These figures do not isolate an algorithm or predict share performance. Add Criterion only if a reproducible bottleneck needs a separate measurement.
- [x] D06 · B18/B25 — `repeating_bursts_never_exceed_elapsed_budget_plus_one_allowance` tests the [guide](../docs/backups.md) calculation. At 8 decimal Mbps, a 250 ms allowance equals 250,000 bytes. Short observations can include an in-flight chunk.

## Candidate checklist

Checked cases have supporting evidence for the listed scope. Open cases identify the remaining work.

### Configuration

- [x] B01 — Parse existing template, archived legacy fixtures, single and multiple destinations and quoted UNC paths. Compare effective sync settings and builders with v0.1.15.
  - `legacy_builder_defaults_and_target_projection_match_v0_1_15` compares builder projections against the historical values at `5f29a87`. The archived template and multiple-destination tests cover the loader.

- [x] B02 — Parse the combined example, backup-only subset, two jobs and disabled jobs. Verify exact path strings, defaults, table ownership and no automatic file rewrite.
  - `combined_and_backup_only_preserve_paths_defaults_and_table_ownership` compares exact values for enabled and disabled jobs and verifies byte-for-byte preservation.

- [x] B03 — Reject partial sync, invalid job IDs, unknown backup fields, conflicting schedule selectors, zero active modes, unsupported limits and future policies. Return field-specific errors without dumping TOML.
  - `rejected_configuration_names_fields_without_echoing_values` checks fields and a redaction sentinel. The typo matrix rejects unknown backup-prefixed tables in combined mode.

- [x] B04 — Reject invalid reload without worker restart. Missing config creates a template exactly once. Concurrent first-run creation cannot overwrite another writer.
  - The concurrent first-launch and template tests cover exclusive creation. The desktop harness checks rejected reloads.

### Inventory and paths

- [x] B05 — Property-test templates, Unicode, reserved names, separators, case aliases, bad tokens, maximum lengths, date boundaries and suffix allocation. No expansion escapes its root.
  - `generated_templates_and_suffixes_stay_below_the_destination` checks containment, dates, case collisions and suffixes. UTF-16 sweeps and reserved-name tests cover component limits.

- [ ] B06 — Exercise mapped drive and UNC equivalence, nested paths, aliases after reconnect, inaccessible ancestors, swapped junctions, hard links and streams. Prove no unsafe write.
  - Remap, inaccessible ancestor, same-computer unavailable UNC, junction, hard-link and stream fixtures exercise local fences.
  - **Remaining** — Verify redirected and inaccessible aliases on both intended storage types after reconnect under M01.

- [x] B07 — Shuffle enumeration, change timestamps only, rename files and directories, add empty folders, edit bytes at fixed length and time. Verify deterministic manifest round-trip and content sensitivity.
  - `manifest_is_deterministic_and_sensitive_to_tree_and_payload_changes` checks all six permutations of three entries through manifest normalization, round-trips the digest and distinguishes payload changes from timestamp changes.

- [x] B08 — Missing, locked, changing, empty, truncated and unreadable trees fail safely. Verify warning threshold just below, at and above the boundary.
  - `nested_inventory_error_and_truncated_scan_cannot_publish` injects nested denial and truncation. The warning boundary, locked-file and mutation tests cover the remaining cases.

- [x] B09 — Copy nested trees including hidden, zero-byte and large files. Inject extra, missing and corrupt stage entries or mutate the source mid-copy. Only equal inventories publish.
  - `independent_inventory_matches_nested_hidden_and_empty_payloads` includes the Windows hidden attribute. Stage mutation tests cover missing, extra and changed entries. The storage probe supplies the large file.

- [x] B10 — Verify unchanged skip, disabled skip, forced repeat, same-day changed revision, A→B→A, missing or corrupt latest and unknown accessibility. Check exact snapshot and check counts.
  - `locked_latest_retries_without_recording_a_check_or_an_extra_copy` holds a Windows file lock, checks one completion and one copy with a pending retry, then two completions and one copy after restart. Snapshot tests cover force, healing, A→B→A and disabled skip.

### Publication and recovery

- [ ] B11 — Two jobs and competing processes target the same name and root. Verify one owner per job, no replacement, no nesting and suffix only after a confirmed collision.
  - `simultaneous_writers_keep_one_owner_and_publish_distinct_folders` exercises writers locally. Loopback SMB checks process exclusion and late collision tests guard suffix allocation.
  - **Remaining** — Repeat the same-name race from two physical workstations and verify both inventories under M01.

- [x] B12 — Terminate before and after journal intent, stage creation, mid-copy, flush, pending sidecar, rename, final verification, committed sidecar and local success. Inject torn sidecars. Restart twice at each boundary. At most one committed revision per request.
  - `journal_and_publication_crash_matrix` exercises interrupted publication and two restarts. Receipt damage has separate tests.

- [x] B13 — Inject disk full, permission loss, stale lock, lost rename acknowledgment, remapping and reconnection. Assert no stale lock theft, guessed cleanup or double publication.
  - Storage faults include permission and write failures, remaps and lost acknowledgments. `an_old_lock_file_cannot_be_stolen_and_is_reused_after_release` verifies live exclusion despite an old timestamp and preserves owner evidence after release.

- [x] B14 — Test SQLite migrations, future schema, corruption, identity loss, duplicate slot and conflicting sidecar. Preserve records and surface recovery state.
  - Journal tests cover v1 migration, future schemas, damaged state, lost identity and repeated slot insertion. Storage tests fence conflicting ownership evidence.

### Scheduling and shutdown

- [x] B15 — Fake daily, weekly, leap year, day 31, DST gap/fold, timezone change and backward clock. Exactly one attempt chain per occurrence.
  - Calendar tests cover leap February and March 31, weekly rollback, DST gaps and folds and timezone changes.

- [ ] B16 — Test first enable, long outage, December catch-up, sleep/resume, restart during retry and schedule edits. No historical date fabrication or repeated catch-up.
  - `december_outage_publishes_once_on_resume_date_and_preserves_january_slot` runs the controller with a fixed clock. It checks a December 28 directory for December 26, one slot and completion after restart, and January 26 next due. The schedule-edit fixture separately parks a retry.
  - **Remaining** — Observe actual sign-in and sleep/resume under M04.

- [x] B17 — Race manual, scheduled, forced and all-job requests. Check queue overflow, fairness, immutable force intent and job isolation when one target is offline.
  - `bulk_and_force_compete_for_last_manual_slot_without_losing_due_work` races individual, forced and batch submissions with due work, verifies rejections, restarts, compares every healthy operation ID to completions and leaves only the offline retry. The tray feedback tests check per-job rejection visibility.

- [x] B18 — Fake clock verifies rate in bytes over elapsed time plus one permitted burst, unlimited mode, cancellation during throttling and mirror progress during contention.
  - Limiter tests use controlled instants and verify burst and unlimited behavior. Blocked shutdown covers throttling. The desktop harness checks mirror progress.

- [x] B19 — Block I/O at copy and rename during exit or reload. Verify responsive status, durable retry, no second writer and exactly one restart after quiescence.
  - `shutdown_waits_for_blocked_copy_or_rename_and_restarts_once` checks status, durable intent, replacement refusal and recovery. Desktop tests cover reload and exit.

### Windows integration

- [ ] B20 — Drive tray actions with mocks. Verify job routing, missing latest, offline diagnostics, distinct last-check and last-copy dates and no interactive prompts at sign-in.
  - The [tray tests](../src/tray/backups/tests.rs) check job routing, disabled actions and stale acknowledgments. Manager tests cover missing, remapped and legacy folders and distinct last-check and copy dates. Desktop automation drives requests, reload and exit.
  - **Remaining** — Under M04, verify prompt-free sign-in, responsive menus during a stalled share, disabled and re-enabled actions and the actual Explorer target after reconnect.

- [x] B21 — Hosted backup-only launch creates no mirror artifacts. Combined mode mirrors a changed file while a backup runs. Verify both through real tray handlers and independent file hashes.
  - The Windows harness checks backup-only and concurrent mirror behavior through real tray commands.

- [x] B22 — Exercise valid and rejected reload, duplicate process, graceful exit, forced snapshot after an unchanged check, restart and recovery using a disposable profile.
  - The desktop suites exercise duplicate launch, reload, force, interruption, restart and exit.

- [x] B23 — Keep existing Rust, startup, shell, desktop and extracted-package assertions. Run a backup smoke test on the extracted binary and validate downgrade with a saved sync-only file.
  - Startup, shell, desktop, package smoke and disposable v0.1.15 downgrade checks passed.

### Performance, documentation and restore

- [ ] B24 — Benchmark 100 MB and 1 GB representative synthetic projects, many small files and one large file. Record memory, CPU, read/write volume, wall time and mirror delay. No whole-project buffering.
  - The hosted probe and the concurrent mirror fixture use different payloads. See [candidate measurements](#h5-hosted-verification).
  - **Remaining** — Record simultaneous mirror latency for both benchmark sizes on the same workstation and intended shares at the configured cap. Compare with the site backup window.

- [x] B25 — Parse every shipped TOML fixture with the actual loader. Render diagrams, resolve links and verify commands, log examples and documented status labels.
  - `published_examples_load_without_contacting_example_shares`, the guide tests and the archived template exercise supported TOML through the loader. The future-policy block is deliberately excluded. The candidate checks below cover links, diagrams, labels, commands and metrics.

- [x] B26 — Locate a suffixed snapshot using committed metadata alone without the local database. Verify a copied restore against an independent inventory. Reject altered bytes, missing files and unexpected entries. Record optional engineering checks separately.
  - The desktop restore fixture recovered a suffixed revision without the journal and rejected five damaged copies.

## Site acceptance

- [ ] M01 — Disposable Windows SMB share and representative NAS. Interrupt staging, publication and post-rename acknowledgment. Reconnect and restart twice. Run two authorized workstations against isolated jobs with a shared root and test a deliberate name collision. — OS and storage versions, lock behavior, directory identity, no replacement, old and foreign sentinels, final counts and hashes. Block unsupported targets.
- [ ] M04 — Real Windows user session. Sign in after a missed run, resume after sleep, observe tray responsiveness under load, reload and exit. Downgrade in a disposable profile. — One catch-up, correct dates, no console flash, clear status, no orphan worker and successful legacy sync with preserved backup data.
- [ ] B24 site follow-up — Measure throughput and concurrent mirror latency on each intended share using the configured bandwidth limit. Record whether the backup fits the available window.

### Optional vendor checks

- [ ] M02 — Optional engineering validation of a recovered ABB Compact Control Builder backup using the existing site procedure.
- [ ] M03 — Optional engineering validation of a recovered GE PAC Machine Edition backup using the existing site procedure.

## Release evidence

The original release evidence below applies to the first ZIP. The hardened build uses the same code as [3ddd6d2](https://github.com/wends155/syncdir/commit/3ddd6d269cbf852d05e83a9d2052628f7e215b79). Its [Windows CI retry](https://github.com/wends155/syncdir/actions/runs/52630399780) passed 389 standard tests plus SMB and storage checks. Local storage took 7.072 s for 100 MB and 13.242 s for 1 GB. The [desktop](https://github.com/wends155/syncdir/actions/runs/52630406199) and [package](https://github.com/wends155/syncdir/actions/runs/52630411726) retries also passed. Use the release page for the final hardened ZIP checksum and source revision.

### Original Windows x64 build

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

## Evidence register

The final code review build at `3e90cd6` passed [Windows CI](https://github.com/wends155/syncdir/actions/runs/52216241400), [desktop tests](https://github.com/wends155/syncdir/actions/runs/52216244605) and [package checks](https://github.com/wends155/syncdir/actions/runs/52216247640). Its 100 MB and 1 GB probes took 11.214 s and 19.936 s, compared with 8.189 s and 10.766 s on `04d95ed`. These were different hosted machines. Repeat the comparison on the same hardware before attributing the difference to a code change.

### Coverage at 04d95ed

[CI](https://github.com/wends155/syncdir/actions/runs/52024071631) · [Desktop](https://github.com/wends155/syncdir/actions/runs/52024074999) · [Package](https://github.com/wends155/syncdir/actions/runs/52024078032)

These results describe the earlier baseline. Use the candidate checklist above for current gaps. Sol owns missing automation, Codex collects workflow evidence and Astra reviews it. The engineering owner handles M01 and M04.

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
