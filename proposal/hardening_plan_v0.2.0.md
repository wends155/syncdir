# Hardening scheduled backups after v0.2.0

**Execution record.** See the [candidate evidence](tasks_v0.2.0.md#h5-hosted-verification) for the tested revision and [open checks](tasks_v0.2.0.md#site-acceptance) for deployment. The following plan preserves the original gates.

**Scope.** Start from [v0.2.0 at a69b351](https://github.com/wends155/syncdir/tree/a69b351510b88d28fb3f4e9fde84a06375502a46) for comparison. Implement against the current integration branch after recording its SHA. Preserve existing public APIs, mirror-only settings, combined and backup-only configurations, committed snapshots and v2 journal recovery. Keep automatic ZIP creation, pruning, vendor imports and release publication outside this work.

The earlier assessment counted passing workflows as evidence for scenarios they did not exercise. It also treated planned filenames as outstanding features and missed differences between the design and implementation. The [task register](tasks_v0.2.0.md) now owns status. Use this plan for execution order. A case can be partially covered, blocked by equipment, or affected by an actual defect. Establish which applies before changing behavior.

## Responsibilities and evidence

Use the [delegation and handoff protocol](implementation_plan_v0.2.0.md#2-delegation-and-handoffs). Proposed assignments are GPT-6.3 Astra at extra-high reasoning for independent read-only QA/QC and GPT-6.2 Sol at high reasoning for tests and implementation. Codex coordinates, verifies and commits each phase. Record actual assignments and substitutions. The site owner runs physical tests.

For each phase, Astra identifies counterexamples. Sol adds the smallest reproducer first, records the failing assertion and fixes the cause. If existing behavior passes a new characterization test, retain the test and leave working code alone. Astra reviews the exact diff and retest evidence. Codex checks the full result against the register. Use the repository's [Rust and testing guidance](../CONTRIBUTING.md).

Record one entry per assertion in the register using the following fields. Reference the same evidence from related cases.

| ID and requirement | Baseline SHA and observed behavior | Test or procedure and expected result | Candidate SHA and evidence | Verdict, reviewer and next action |
| --- | --- | --- | --- | --- |
| Case or decision ID | Include environment and fixture | Name the assertion and failure boundary | Link the run or sanitized record | Pass, fail, partial, blocked or accepted deviation |

Only check an acceptance case after every required assertion passes. A design deviation needs an explicit decision, risk assessment and reviewer. Keep any unmet original assertion visible. Reopen affected cases when evidence changes. Never infer a pass from a skipped test, missing artifact or count alone.

## H0 · Rebuild the evidence baseline

Compare the [requirements](proposal_v0.2.0.md), [implementation contracts](implementation_plan_v0.2.0.md), code, tests and operator instructions in both directions. For O1–O6 and P0–P6, map each promised behavior to its implementation and a named assertion. Include all B01–B26, P5 teardown, D01–D06 and M01–M04. Check the 13 previously checked B cases as well as the open ones. Record every unmapped promise, changed default and missing manual observation. Preserve the original release results.

**Exit** — An independent reviewer can locate evidence for every closed assertion. Each unresolved assertion has an owner and phase. Reproduce the baseline on Windows with disposable profiles and isolated roots. Investigate differences from the 350 standard release tests and the separately run SMB and storage checks.

## H1 · Prevent unsafe publication and duplicate writers

Address the highest consequence failures first. Use the existing inventory, storage, manager and launch fixtures with deterministic fault injection. Keep hooks out of release binaries.

| Cases | Test first | Required outcome |
| --- | --- | --- |
| B05, B06 | Generate token, date, UTF-16, case and suffix combinations. Swap a junction or remap a share after validation. Make an ancestor unreadable. | Every write stays inside the verified destination. Ambiguous identity stops publication. |
| B08, B09 | Deny nested enumeration after several successful reads. Truncate a listing, mutate a file and include a real Windows hidden file, a zero-byte file and an empty directory. | Detected enumeration errors and incomplete scans cannot produce success. A valid copy matches an independent inventory. Document limits if storage silently omits entries. |
| B10, B11 | Deny access to the latest revision and race two writers at the same path. Interrupt before and after rename. Restart twice. | Unknown access cannot count as unchanged. Assert exact check and revision totals, stable ownership and at most one commit per request. Keep M01 open for physical targets. |
| P5 | Fail initialization after the first worker starts in combined mode. Attempt immediate restart after teardown. | Workers stop, locks release after quiescence, no orphan can publish and exactly one replacement starts. |

**Exit** — Repeat B07 and B12–B14 plus B19. Compare hashes of sources, prior snapshots and unrelated sentinels before and after each fault. Preserve journal, receipts and destination evidence on any uncertain outcome. Stop integration on data loss, false success or overlapping writers.

## H2 · Protect configuration, scheduling and request delivery

- **B01–B03** — Compare builder results with the v0.1.15 baseline. Exercise quoted UNC paths, mixed enabled and disabled jobs, defaults, table boundaries and byte-for-byte config preservation. Reject conflicting selectors, unknown keys and unsupported policies. Assert field-specific diagnostics without exposing raw configuration. Repeat B04 on rejected reload.
- **B16 and D03** — With an injected clock, miss December 26, resume December 28 and expect one correctly dated catch-up and January 26 next due for an unchanged monthly schedule. Separately edit the schedule during retry. Verify old work cannot silently switch generations. Exercise restart, DST gaps and folds, backward steps and zones sharing today's offset but differing later. Repeat B15.
- **B17** — Use barriers to race Back Up All Now, forced, manual and due requests against a full queue and one offline target. Match each accepted request to durable intent and one outcome. Report rejections explicitly, preserve force and scheduled slots, and demonstrate forward progress for healthy jobs.

**Exit** — Record whether the civil time, UTC and offset representation satisfies local scheduling. If a named zone is necessary, specify the Windows identifier, unknown-zone fallback and transactional migration before changing storage. Test interrupted migration and existing v2 pending work on copies. Never infer an old zone from its offset. Document rollback limits. If current storage suffices, record the rationale and update the design contract.

## H3 · Make tray actions reflect actual availability

**B20, D01 and D02.** Start with a recorded latest folder. Remove it, deny access, disconnect the share, replace the path and reconnect. Race a delayed response against a newer snapshot, reload and exit. Check missing history and an unchanged check whose date differs from the last copy.

Probe off the tray thread with bounded concurrency. Associate results with the job, generation and revision. Ignore stale responses and revalidate the selected destination before opening Explorer. Disable unavailable actions and keep the UI responsive during slow SMB calls. A failed availability probe must never clear history, change retry intent or authorize a write. Distinguish confirmed disconnection from denial, missing folders and unknown errors. Preserve recovery-required status over ordinary offline messages.

**Exit** — Mock tests and the hosted desktop harness demonstrate correct job routing, disabled actions, recovery after reconnection, separate dates and no stale launch. Repeat B19 and B21–B23. Real sign-in remains part of M04.

## H4 · Measure behavior and reconcile operator guidance

- **D04** — Capture structured attempt logs for success, unchanged, cancellation, retry and failure. Define elapsed scan time, payload reads and writes, queue depth and retry count. Verify against a known fixture. Exclude credentials, raw TOML and file inventories. Avoid per-file logging overhead.
- **D05 and B24** — Repeat the 100 MB multi-file and 1 GB single-file probes on comparable hardware. Compare elapsed time, CPU, peak working set, logical I/O and mirror latency with the baseline. Record variation and the site's acceptable backup window. Keep the existing probe if it answers the question. Add a Criterion target only for an identified measurement gap and document its command once runnable.
- **D06 and B18** — Test unlimited mode, repeated bursts, cancellation and contention. At 8 decimal Mbps the 250 ms allowance represents 250,000 bytes. Check elapsed time against the aggregate read and write budget using controlled instants. Document burst behavior and verification traffic in the [backup guide](../docs/backups.md).
- **B25** — Load every supported example with the application loader in isolated roots. Exclude future-only tables. Compare commands, tray labels and logs with the built executable. Check internal links, anchors and rendered diagrams. Update README, troubleshooting, specification and architecture where affected. Record shipped behavior changes in the changelog.

**Exit** — Reviewers can reproduce the measurements, find the supported settings and distinguish the release behavior from proposed work. Each D decision has a test or documented disposition.

## H5 · Independent verification and deployment

Run formatting, locked all-feature tests, Clippy with warnings denied, Rustdoc and debug and release builds using the [verification commands](implementation_plan_v0.2.0.md#9-verification-and-release-evidence). Run [Windows CI](../.github/workflows/windows.yml), [desktop tests](../.github/workflows/windows-desktop-tests.yml) and [packaging](../.github/workflows/package.yml) on the same candidate SHA. Inspect SMB outcome and cleanup, storage probe output, CLI, reload, extracted executable and ZIP checksum. Keep registry mutation isolated. Repeat B26 without the local journal, including damaged-copy rejection and an independent inventory.

Use the [site record](../docs/backup-acceptance.md) for M01 on two workstations against both a Windows share and NAS, M04 sign-in, sleep, resume and downgrade, and B24 site throughput. Link B06, B11, B16 and B20 to the applicable observations. Record unobserved timing windows as inconclusive. M02 and M03 are optional. Use disposable copies of completed exports, established engineering procedures and no controller interaction.

**Exit** — Report tested SHA, workflow links, archived evidence, unresolved risks and rollback results. Separate hosted engineering readiness from site acceptance. If a fix regresses recovery, stop rollout, preserve all state and restore the known-good executable and compatible configuration on the disposable profile. Follow the [downgrade guidance](../TROUBLESHOOTING.md#scheduled-backups). Re-run affected cases on the replacement SHA. Review open safety risks before any later work that removes original folders.
