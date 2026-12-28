# syncdir v0.2.0 remaining work and release decision

**Released 2026-12-28** · [v0.2.0](https://github.com/wends155/syncdir/releases/tag/v0.2.0) · [Release evidence](tasks_v0.2.0.md#release-evidence)

## Engineering follow-up

See the [P5 integration follow-up](tasks_v0.2.0.md#integration-follow-up) and [current acceptance checklist](tasks_v0.2.0.md#candidate-checklist) for open verification work. Some cases depend on the site checks below. Record evidence against the same case ID to avoid double-counting.

## Remaining deployment checks

Use the [site acceptance record](../docs/backup-acceptance.md) with the released ZIP, disposable accounts and synthetic files. Record each storage target separately.

- [ ] **M01 · Windows share** — Use two workstations to test competing writers, disconnects during copy and publication, and recovery after two restarts. Verify one revision per completed request and intact unrelated files.
- [ ] **M01 · NAS** — Repeat on the intended NAS. Record permissions, SMB dialect, locking and recovery. Include mapped drives, aliases or short paths if used at the site. Mark unobserved interruption windows inconclusive.
- [ ] **M04 · Windows session** — Miss a scheduled slot before sign-in and repeat across sleep and resume. Confirm a single catch-up per outage, responsive tray and mirror, clean reload and exit, and a disposable downgrade to v0.1.15 with backup history intact.
- [ ] **B24 · Site performance** — Repeat the 100 MB and 1 GB probes on comparable hardware. Measure backup duration and concurrent mirror delay on each intended share under the configured bandwidth cap. Confirm the schedule fits the site's backup window.

**Optional M02 and M03** — Engineering staff may check recovered ABB Compact Control Builder and GE PAC Machine Edition exports using existing site procedures. Keep recovered files isolated from live projects and controllers. The hosted B26 check covers file recovery only.

The [roadmap](proposal_v0.2.0.md#7-phased-release-roadmap) separates proposed ZIP archival and retention from deployment work.

## Historical pre-release plan

The sections below preserve the original sequence and candidate evidence. The release record above supersedes the earlier hold decision. Unchecked planning items below do not establish a failed or missing test.

The final code review build at `3e90cd6` passed [Windows CI](https://github.com/wends155/syncdir/actions/runs/52216241400), [desktop tests](https://github.com/wends155/syncdir/actions/runs/52216244605) and [package checks](https://github.com/wends155/syncdir/actions/runs/52216247640). Its 100 MB and 1 GB probes took 11.214 s and 19.936 s, compared with 8.189 s and 10.766 s on `04d95ed`. These were different hosted machines. Repeat the comparison on the same hardware before attributing the difference to a code change.

[Requirements](proposal_v0.2.0.md) · [Original objectives and test contracts](implementation_plan_v0.2.0.md) · [Execution checklist and evidence register](tasks_v0.2.0.md) · [Operator guide](../docs/backups.md)

## Starting point (historical)

Use `feat/scheduled-backups-v0.2.0` at [04d95ed](https://github.com/wends155/syncdir/commit/04d95edee1898654c8edaa0745ee909c88ec4a48) as the tested baseline. P0 and P1 established dependencies and configuration. P2–P5 shipped together on the branch in `d803490`. P6 added Windows automation, documentation and recovery fixes through `04d95ed`. Some planned files were consolidated. Use the implementation map in the checklist before opening a new task for an unchecked file.

| Baseline evidence | Result on 04d95ed |
| --- | --- |
| [Windows CI](https://github.com/wends155/syncdir/actions/runs/52024071631) | 320 standard tests passed, plus the separate release storage probe. Rustdoc, formatting, Clippy, builds and startup checks passed. Host registry mutation excluded. |
| [Windows desktop](https://github.com/wends155/syncdir/actions/runs/52024074999) | Tray actions, reload, interrupted backup, concurrent mirror, independent restore, rejection of five damaged copies and v0.1.15 rollback passed. |
| [Windows package](https://github.com/wends155/syncdir/actions/runs/52024078032) | Checksum, extracted executable and backup smoke passed. This preview still reports v0.1.15. |
| Recovery review | Eleven crash boundaries with two restarts each passed. Astra reviewed the stale listing and offline sibling fixes. Independent acceptance of the final candidate remains open. |

The revised ABB and GE policy and this plan are newer than the baseline. Preserve the historical evidence and record new results against the exact tested revision.

## Objective coverage

| Objective and original cases | Keep as regression controls | Close the remaining gap |
| --- | --- | --- |
| O1 · B01–B04, B21 | Three modes, shared roots, validation and rejected reload | Compare legacy fixtures and effective settings against v0.1.15. Check revised export examples and concurrent first-run creation. |
| O2 · B05–B10 | Dated full copies, BLAKE3 verification, unchanged checks, force and corruption recovery | Add path properties, source and staging mutations, warning boundaries and revision sequences. |
| O3 · B11–B14 | Crash matrix, recovery receipts, ownership, remap and missing evidence checks | Inject storage failures, exercise competing processes and validate real server behavior under M01. |
| O4 · B15–B19 | Calendar boundaries, clock changes, queue limits, throttling arithmetic and missed-run catch-up | Check retry fairness, network load, stalled I/O and real suspend and resume. |
| O5 · B19–B23 | Tray lifecycle, concurrent sync, CLI, extracted package and downgrade | Verify shutdown under blocked I/O and actual sign-in under M04. |
| O6 · B24–B26, M01, M04 | Performance probe, example parsing and independent file restoration | Recheck documentation, compare performance and collect required storage and workstation evidence. M02 and M03 are optional. |

## Execution order

### 1. Resolve the documentation and evidence baseline

- [ ] Review the pending policy edits and link this plan from the checklist. Validate examples through `tests/backup_examples.rs`, check links and diagrams and reconcile the operator instructions with tray labels. Commit and push the documentation separately on the feature branch.
- [ ] Keep the single `config.toml`. Examples should point to completed vendor-generated backups or exports. Working-folder copies require an explicit job. Preserve existing paths and explain that a current snapshot can contain an old export.
- [ ] Compare the B01–B26 register with named tests. Record covered, partial, missing or blocked for each case. Add a test only for missing behavior. Triage outstanding static-analysis warnings on changed production paths, especially filesystem access.

**Exit** — Record the documentation SHA and gap list. No automatic vendor export, source selection, import, compilation or controller interaction.

### 2. Close deterministic failure and compatibility gaps

- [ ] **First priority, O2 and O3.** Inject disk-full and access-denied failures at staging writes, flush, metadata persistence and publication. Use test-only hooks and isolated fixtures. Include a damaged or future journal schema, missing identity and lost lock. Preserve the real disk, user profile and existing security settings.
- [ ] Record the initial inventory, journal state and foreign sentinels. After each failure verify no false success, no overwrite and no lost evidence. Restart twice and require at most one verified publication per request. An ambiguous rename must stay fenced until reconciled.
- [ ] **O1 and O2.** Cover Unicode and length limits, mapped paths, junction swaps, streams, hard links, locked files, same-size edits, empty directories, warning thresholds and extra or missing stage entries. Check the A→B→A revision sequence and disabled duplicate skipping.
- [ ] **O4 and O5.** Exercise competing scheduled, manual and forced requests, cancellation during throttling, unrelated job progress while offline, exit and reload during blocked copy or rename. Verify responsive status and a single writer after restart.

**Exit** — Preserve a failing regression for each defect before fixing it. Re-run the existing crash matrix and targeted tests. Review all write, retry and cleanup paths before adding network variables.

### 3. Exercise SMB on a disposable Windows runner

- [ ] First verify that the runner permits SMB server operations, share creation and loopback UNC access. Use a unique temporary share, access restricted to the test identity and synthetic data. Never change machine-wide firewall, guest-access or authentication policy. Remove only resources created by this run in guaranteed cleanup.
- [ ] Test actual UNC writes, exclusive locks, no-replace rename, identity stability, concurrent processes and deliberate name collisions. Confirm the second writer cannot take ownership or replace the first revision.
- [ ] Interrupt only the fixture share during staging and around publication. Restore access, restart twice and compare committed counts, hashes, sentinels and operation IDs. Measure throttled payload transfer and mirror progress under load.
- [ ] Capture the server and client versions, commands, failure point, cleanup result and evidence. If a capability is unavailable, record it as blocked and transfer that case to a disposable Windows lab. Keep simulated and observed failures distinct.

**Exit** — Document demonstrated behavior and unresolved cases. A loopback pass covers one host. M01 still requires two independent workstations and the intended NAS.

### 4. Qualify a candidate before manual testing

- [ ] Run `windows.yml`, `windows-desktop-tests.yml` and `package.yml` against the same feature SHA. Verify every expected test actually ran. Explain changed counts, skips and failures. Preserve the isolated registry-test exclusion on shared runners.
- [ ] Repeat the 100 MB and 1 GB probes. Compare with 8.189 s and 10.766 s on the baseline runner, 9,097,216 bytes sampled peak working set and 1,094 ms mirror delay during retry. Investigate regressions on comparable hardware. These measurements are references, not NAS guarantees.
- [ ] Verify the downloaded ZIP checksum, extracted binary hash, README and package smoke evidence. Recheck B26 from committed metadata without the journal. Reject modified, missing, extra and renamed files and missing empty directories.
- [ ] Have Astra review the diff and evidence. Resolve data loss, false success, duplicate writer, compatibility and recovery defects before handing a candidate to the operator.

**Exit** — Provide the tested ZIP, checksum, SHA, workflow links, open findings and rollback instructions. Label any build that still reports v0.1.15 as a development preview.

### 5. Complete site acceptance

| Case | Owner and action | Passing evidence |
| --- | --- | --- |
| M01 · required | Engineering owner uses isolated Windows SMB and NAS destinations with two workstations. Repeat interruption, reconnect and collision cases and any blocked runner checks. | Stable identity, server-enforced exclusion, intact sentinels and hashes, no duplicate publication after two restarts. Record unsupported storage explicitly. |
| M04 · required | Engineering owner checks sign-in after missed runs, sleep and resume, tray responsiveness under load, reload, shutdown and disposable downgrade. | One catch-up with actual date, correct next slot, no console flash or orphan writer, legacy sync works and backup history survives. |
| M02 and M03 · optional | Authorized engineers may validate recovered ABB Compact Control Builder or GE PAC Machine Edition exports under existing site procedures in isolation. | Record separately if performed. Omission does not block release. Avoid application compatibility claims without evidence. |

Use disposable copies away from production controllers. Required file recovery ends with a verified inventory in a clean folder. Never restore over an existing engineering project.

### 6. Make the release decision separately

- [ ] Codex reconciles every B case, M01 and M04 with the evidence register. Astra gives an independent verdict. Keep release blocked for missing required evidence or unresolved safety defects.
- [ ] After release authorization, align Cargo.toml and Cargo.lock with 0.2.0, finalize README and date the changelog. Repeat all three workflows on the exact release candidate. Reassess manual evidence for any changed behavior and repeat affected checks.
- [ ] Merge only after approval. Verify the intended release revision and checks before tagging. Verify the tag-built ZIP, SHA-256, executable version and extracted smoke results before publication. Confirm published downloads and rollback instructions afterward.

ZIP archival stays in v0.2.1. Retention and catalog reconstruction stay in v0.2.2. The subsequent release authorization covered v0.2.0 only.

## Ownership and evidence

Codex coordinates, integrates, verifies and records decisions. Use GPT-6.3 Astra with extra-high reasoning for independent read-only QA/QC and GPT-6.2 Sol with high reasoning for test-first implementation, subject to model availability as specified in the original plan. Record actual assignments and any substitution. The engineering owner controls site testing.

For each checkpoint, add the case ID, exact SHA, environment, expected and observed result, evidence link, owner, remaining risk and retest SHA to the existing register. Keep sensitive project paths, credentials and customer data out of artifacts. Preserve prior results and never count skipped cases as passes.
