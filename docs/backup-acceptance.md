# Scheduled backup acceptance record

Use this record with the [operator guide](backups.md) and [candidate checklist](../proposal/tasks_v0.2.0.md). Keep the release decision separate from the result of an individual test.

## Before starting

- Use disposable workstations and a dedicated test share. Keep production controllers, projects, shares and startup settings out of the test. Use synthetic files or authorized copies of completed exports.
- Record the Git commit, ZIP SHA-256, executable SHA-256, workflow links, Windows builds and device firmware. A preview can have the same embedded version as an older release. Identify it by hash.
- Save the prior executable and exact sync-only config outside all tested roots. Use separate disposable profiles with no existing syncdir process. Keep each machine's own journal and receipts.
- Make an independent list of file paths, sizes and hashes and include an empty directory. Create unrelated sentinel files. Record their hashes before testing. Allow enough space for multiple copies and interrupted staging folders.

## M01 · Windows SMB and NAS

Repeat on each storage type. Use the signed-in test accounts, normal permissions and a UNC path. Never disconnect other users or change production network settings.

1. On workstation A, create and verify one snapshot. Use workstation B with a separate job ID, the same test destination and an identical folder pattern. Trigger both. Confirm no replacement or nesting, distinct revisions and preserved sentinels. A conflicting writer must wait or report a failure. A second owner using A's job ID must be rejected.
2. On the isolated fixture, interrupt access during an active copy. Repeat near the final rename and after publication before acknowledgement where the lab permits observation. Record how each boundary was confirmed. Mark an unobserved timing window inconclusive.
3. Restore access to the same share. Restart twice without asking for a new backup. Match the operation ID to the committed record. Expect one verified revision per completed request. An ambiguous operation must stay fenced with a visible diagnostic. Investigate any unresolved operation before accepting that storage target.
4. Check every previous revision and foreign sentinel. Copy the recovered revision to a clean folder and compare it with the independent inventory and manifest. Record the server identity, SMB dialect, lock behavior, operation IDs, hashes, times, failures and cleanup outcome.
5. On an isolated combined-mode fixture, make the protected share unavailable or deny access to a parent. Include a share served by the same Windows computer under its host name. Confirm that a mirror unable to prove separation pauses and leaves every sentinel intact. Reconnect through the original mapping and verify that a remapped or substituted destination cannot receive a publication.
6. Preserve all evidence if any check fails. Do not clear locks, journals or receipts to obtain a passing result.

## M04 · Windows user session

1. In the disposable user session, enable the normal sign-in launch and set a near-future schedule. Exit before it falls due and sign in after the missed slot. Confirm one tray, no terminal flash, a single catch-up using the actual run date and the next regular due time.
2. Repeat across sleep and resume with changed input so duplicate suppression cannot hide a missed copy. Test the tray while a rate-limited backup runs and confirm a separate mirror change arrives. Measure response and transfer times.
3. With an existing snapshot, disconnect only the test share. Check that the tray remains responsive and the folder actions become unavailable without a credential prompt. Repeat with access denied. Record the distinct status messages. Reconnect, create a new revision and confirm **Open Latest Backup** opens only the current verified folder. Run an unchanged check and verify that the last check advances while the last snapshot stays fixed.
4. Reject an invalid reload, restore the valid config, reload and exit while work is active. Verify one replacement writer only after shutdown, no orphan process, and recovery on restart.
5. Follow the [downgrade procedure](../TROUBLESHOOTING.md#scheduled-backups) and verify a disposable mirror update. Check the backup inventory and state against the pre-downgrade evidence. Restore the disposable account's original startup setting.

## B24 · Deployment performance

Use identical authorized fixtures and a fixed bandwidth setting for each comparison. Time 1,000 files totaling 100 MB and one 1 GB file. Repeat each run on the same workstation and share. Use a forced revision for repeated payloads. Measure concurrent mirror delay, available capacity, CPU, peak working set and verification time. Match the attempt counters to each journal completion and distinguish logical payload bytes from network traffic. Record the range, the site's allowed backup window and whether each run fits. Keep local hosted probes separate from these measurements.

## Record one row per scenario

| Case and target | Revision and hashes | Operator and date | Expected and observed | Evidence link | Result and retest |
| --- | --- | --- | --- | --- | --- |
| M01 Windows share | | | | | Pending |
| M01 NAS | | | | | Pending |
| M04 workstation | | | | | Pending |
| B24 Windows share | | | | | Pending |
| B24 NAS | | | | | Pending |

Only record a pass with direct evidence. Record failed, blocked and inconclusive cases separately. Remove sensitive paths and account information before sharing evidence. M02 and M03 are optional checks under the engineering team's established ABB and GE procedures. File-level acceptance requires no vendor software or controller interaction.
