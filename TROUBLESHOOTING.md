# Recovering a syncdir mirror

Start with **View Logs** in the tray or `%APPDATA%\syncdir\logs`. Match the target path, filename and time of the last failure. Check each destination separately. Logs can include machine names, account names and full paths. Redact those before sharing.

**Protect the good copy first.** If the source might be damaged, exit syncdir and copy any good version outside all managed roots. A scan can replace target edits and propagate deletions. Keep the cache and archive intact.

## Choose the check

| Symptom | Likely cause and action | Confirm recovery |
|---|---|---|
| No tray icon after first launch | The app created its template and exited. Edit `%APPDATA%\syncdir\config.toml` using the [configuration reference](README.md#configuration-reference) and launch again. | Check for the icon and successful configuration load in the log. |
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
