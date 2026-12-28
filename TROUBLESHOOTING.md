# Recovering a syncdir mirror

Start with **View Logs** in the tray or `%APPDATA%\syncdir\logs`. Match the target path, filename and time of the last failure. Check each destination separately. Logs can include machine names, account names and full paths. Redact those before sharing.

**Protect the good copy first.** If the source might be damaged, exit syncdir and copy any good version outside all managed roots. A scan can replace target edits and propagate deletions. Keep the cache and archive intact.

## Choose the check

| Symptom | Likely cause and action | Confirm recovery |
|---|---|---|
| No tray icon after first launch | The app created its template and exited. Edit `%APPDATA%\syncdir\config.toml` using the [configuration reference](README.md#configuration-reference) and launch again. | Check for the icon and successful configuration load in the log. |
| A second launch exits immediately | Check for the existing icon, including the notification area overflow. One daemon can run per Windows session. | Use **Sync Now** or **Exit** from the existing icon. |
| No tray icon or dialog after sign-in | Read the latest log for `Trigger: Windows Auto-Start` and any setup or configuration directions. Try a manual launch to get interactive guidance. | After correcting the problem, confirm that one icon appears at the next sign-in. |
| CLI text is missing or the prompt returns early | Use the [explicit-wait PowerShell example](README.md#cli-options) to capture stdout and stderr and read the process exit code. | Help and version should be on stdout. Registration errors go to stderr. |
| The log directory is missing or unwritable | Check that `APPDATA` points to your current profile and that `%APPDATA%\syncdir\logs` is writable. A normal launch can show the failed location or setting. If a login launch has neither a log file nor stderr, it may leave no durable diagnostic. | Launch again and confirm that a dated log file appears. |
| Reload fails | If validation rejected the file, correct it and choose **Reload Config** again. The current daemon continues. If the old daemon shut down but a replacement failed to start, launch `syncdir.exe` manually from its installed folder. | Check for one icon and confirm that sync resumes. |
| Target offline or mapped drive missing | Open the destination in Explorer under the same Windows account and session. Restore connectivity or use a valid UNC path. Check the folder exists. | Wait for the reachability check and reconnect scan. Verify a test file at that target. |
| Permission errors or missing subfolders | Check source read and traversal rights and target create, rename and delete rights. Ask the folder owner to restore intended access. | Run **Sync Now** and check for skipped entries. Verify the previously inaccessible files individually. |
| Short or partial large file after a disconnect | In-place writes can be interrupted. Confirm the source is stable, reconnect, then run **Sync Now**. | Wait for completion and compare lengths and hashes. |
| Same length, wrong contents | An edit inside the timestamp tolerance may pass ordinary checks. After protecting needed copies, [enable content verification](README.md#detecting-and-repairing-destination-drift) and restart. | Look for “Content verification completed” for that target. Compare the affected bytes independently. |
| Write verification repeatedly fails | Check free space, file locks, network stability and concurrent source writes. Stop conflicting writers before retrying. | Check the log for the affected path after **Sync Now**. A worker can stop retrying a failed event after ten retries. |
| Archive remains over capacity | Unknown or future timestamps are protected. Inspect the archive and system clock before moving any entries. | Confirm you have an independent copy and check subsequent pruning logs. |

## Compare a stable file

Replace these sample paths. A matching hash covers this file at the time of the reads. It cannot establish that a directory scan was complete.

```powershell
$source = Get-FileHash -LiteralPath 'C:\Data\example.txt' -Algorithm SHA256
$target = Get-FileHash -LiteralPath '\\server\share\mirror\example.txt' -Algorithm SHA256
if ($source.Hash -ne $target.Hash) { throw 'Copies differ' }
```

## Restore a deleted file

1. Exit syncdir. In the affected destination, open `.syncdir_archive`. The first component contains the deletion time in epoch milliseconds and a four-digit nonce, followed by the original name. For a nested file, follow the remaining subfolders.
2. Copy the candidate outside the mirror. Inspect its contents and preserve any conflicting source version separately.
3. To restore the file across mirrors, copy the chosen version to its original **source** path. A target-only recovery may be overwritten during reconciliation.
4. Restart, choose **Sync Now**, and compare the recovered file on each target. Use verification if an existing copy still differs.

If no entry exists, check independent backups. Ordinary overwrites are not archived. The 10 GiB limit can evict files before 30 days. See [retention rules](README.md#archive-retention).

## Scheduled backups

See the [backup guide](docs/backups.md) for the v0.2.0 configuration and restore procedure.

| Symptom | Check and recover |
|---|---|
| Disabled backup shortcut on a hardening build | Allow time for the probe. Check the share, account, local receipts and folder identity. A remap or replacement can disable the action. Preserve evidence and review the [run metrics](docs/backups.md#checking-a-run-in-a-hardening-build). |
| Combined job rejected on reload | Check the exact table names. Correct misspellings such as `[[backup]]` and reload. The previous settings stay active after a rejected reload. |
| No backup menu | Confirm this is a backup-capable build, jobs are enabled and the whole file was reloaded. Keep mirror keys above the first table. |
| Last check is newer than last snapshot | Unchanged content can skip a revision after verification. Use **Force New Snapshot** for a separate copy. |
| Locked file, changed source or incomplete scan | Confirm the vendor export finished and the complete source set is stable before retrying. Investigate empty sources and unexpected reductions before trusting the next revision. |
| Offline, access denied or low space | Check the signed-in account, share availability, free space for a full copy and the destination root. Reconnect the same share. Do not repoint the drive while a job is pending. |
| Pending or blocked recovery | Keep the journal, lock files, staging data, manifests and final folders intact. Stop competing writers. Record job and operation IDs from **View Logs** and confirm ownership and destination identity before recovery. Never manually promote a partial copy. |
| Missing publication record or journal identity | Stop backup writers. Preserve the entire local state and destination metadata. Check the original share, its visibility and the workstation profile. Restore consistent evidence from a trusted copy with operator review. Deleting a lock or recreating an empty journal can break ownership. |
| Exit or reload takes time | Let the current Windows I/O call return. Restore network availability. Do not launch a second writer against that share. |
| Changed or disabled job | Old requests may be parked under the earlier configuration. Check job status and logs before requesting work under changed paths. |

To downgrade, exit and wait for writers to stop. Preserve all backup state and folders. Restore the prior executable and saved sync-only config together. For backup-only use, leave the old executable stopped until you have a valid sync configuration. Earlier versions cannot run these schedules.
