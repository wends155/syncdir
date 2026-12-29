# Scheduled project backups

Starting with v0.2.0, you can schedule full-folder backups independently of real-time mirrors. Existing v0.1.15 mirror configurations work unchanged. A mirror updates its destination in place. A backup creates a separate dated folder you can open in Explorer. No scheduled backup removes a completed folder. Allow space for every revision plus an in-progress copy and metadata.

## Choose a source

For ABB Compact Control Builder and GE PAC Machine Edition, keep using your established built-in backup or export procedure. By default, point each job at a dedicated folder containing the **completed output** for one project. Keep all companion files together. Finish exporting outside the monitored folder and place the complete set there before the scheduled copy.

Syncdir copies the entire configured folder. It never starts either application, generates exports, checks their age or imports projects. A successful check can reflect an old export. Confirm the export date separately. The dated folder records the snapshot date.

For an optional working-folder copy, configure a separate job with its own ID and destination. Use a stable source and keep the vendor backup procedure in place. Existing jobs keep their configured paths.

## First backup

Create a dedicated, empty destination folder on a local disk before starting. Test with disposable projects. For shared storage, verify your Windows account can read, create, rename and lock files on the share. Use a UNC path such as `\\NAS\Backups\ABB`. Validate your NAS before relying on it. No credentials belong in the file.

1. Choose **Open Config** in the tray. Save a copy of your existing `%APPDATA%\syncdir\config.toml` outside all monitored folders.
2. For **backup only**, replace the mirror settings with the first example. For **both**, append it after all existing mirror keys. For **sync only**, leave the existing file unchanged. Replace paths before starting. Keep sources, output folders, app settings and state trees separate.
3. Choose **Reload Config**. A rejected configuration leaves the running instance in place. Open **Backups** and choose the project's **Back Up Now** to get an immediate first snapshot. The scheduler begins with the next future slot.
4. Check **View Logs**, then **Open Latest Backup**. Verify a separate restored copy against its manifest.

### Backup tables

```toml
[backup_settings]
max_concurrent_jobs = 1
bandwidth_limit_mbps = 0
retry_interval_minutes = 15

[[backups]]
id = "abb-sagmill"
name = "ABB SAG Mill"
enabled = true
source_dir = 'C:\ABB\Exports\SAGMill'
destination_dir = 'D:\Backups\ABB'
skip_unchanged = true
folder_pattern = "{year}/{month_name}/{source_name}_{MM}_{DD}_{YYYY}"

[backups.schedule]
frequency = "monthly"
day_of_month = 26
time = "22:00"

[[backups]]
id = "ge-crusher"
name = "GE Crusher"
source_dir = 'C:\GE\Exports\Crusher'
destination_dir = 'D:\Backups\GE'

[backups.schedule]
frequency = "weekly"
day_of_week = "Sunday"
time = "21:00"
```

### Optional root settings for a combined file

Put the following block **above** the backup tables when setting up a new mirror. Existing mirror users can retain their current settings. A mirror can overwrite destination edits.

```toml
source_dir = 'C:\MirrorSource'
dest_dir = 'D:\MirrorTarget'
debounce_seconds = 3
propagate_deletions = false
block_sync_threshold_bytes = 10485760
block_size_bytes = 1048576
verify_writes = true
retry_interval_seconds = 10
```

## How jobs run

- Each job needs a stable unique ID, a display name, one source folder, one destination and a schedule. Use letters, digits, underscores or hyphens for IDs. Changing a name leaves the job identity intact. Keep separate IDs per workstation and assign each a separate project folder. One worker runs at a time.
- Jobs are enabled by default. For daily runs use `frequency = "daily"` with only `time = "HH:MM"` in local 24-hour time. Weekly jobs add an English weekday, monthly jobs a day from 1 to 31. A missing month day moves to the last day of the month. The next month returns to the configured day. A daylight-saving gap moves to the first valid minute. A repeated time runs once.
- Windows must have a signed-in user running syncdir. After an outage the scheduler coalesces missed runs into one catch-up. A December 26 run started December 28 uses the December 28 date. The next regular date stays January 26.
- **Back Up Now** and **Back Up All Now** honor `skip_unchanged` (default true). An unchanged check verifies the previous copy before skipping. The last check can be newer than the last actual snapshot. **Force New Snapshot** requests a distinct verified copy even for identical content.
- The default pattern gives `2026\December\SAGMill_12_26_2026`. Additional revisions have numeric suffixes. Templates accept `{year}`, `{YYYY}`, `{YY}`, `{MM}`, `{month_name}`, `{month_short}`, `{DD}`, `{weekday}`, `{HH}`, `{mm}`, `{ss}`, `{source_name}`, `{job_name}` and `{computer_name}`. Use safe relative names. Keep `.syncdir` and `Archive` reserved.
- The global bandwidth cap is in decimal megabits per second. Zero means unlimited. Verification and copying transfer data multiple times and share the cap. The real-time mirror runs independently. The limiter allows a 250 ms burst. At 8 Mbps that is 250,000 bytes above the elapsed budget. Reads and writes are charged after each chunk, so very short measurements can include an in-flight chunk.
- The local journal at `%LOCALAPPDATA%\syncdir\backup_state.db` tracks requests, scheduling and ownership. Keep its directory on a fixed local disk. Before publication, syncdir also saves the intended folder and manifest digest under `%LOCALAPPDATA%\syncdir\backup-intents`. The destination's `.syncdir` directory holds manifests, pending work and coordination files. Keep these records together with the backups. Missing or conflicting publication records can block recovery. Interrupted staging folders may remain and consume space. Never clear them to bypass an ownership or recovery warning.
- If Windows cannot resolve the other configured roots, a backup may pause until syncdir can rule out overlapping paths. Check connectivity to all configured shares.
- ZIP archival and retention policies are future features. Omit those tables. There is no automatic pruning of completed snapshots.

## Checking a run in a hardening build

The following behavior applies to the hardened Windows x64 download on the [v0.2.0 release page](https://github.com/wends155/syncdir/releases/tag/v0.2.0). The [original guide](https://github.com/wends155/syncdir/blob/v0.2.0/docs/backups.md) covers the first build.

- In combined mode, a mirror pauses if it cannot confirm that its target is separate from every protected backup root. This includes disconnected shares that might refer to a folder on the same computer. Reconnect the share and verify permissions before retrying.
- Keep the exact table names `[backup_settings]` and `[[backups]]`. The application rejects unknown backup-prefixed tables even when a valid mirror is present. Check the tray after a reload. Each rejected bulk request appears against its job.
- The tray checks folder availability in the background. **Open Latest Backup** requires the recorded snapshot folder and matching local evidence. **Open Backup Location** checks the destination. A disabled shortcut may indicate an outstanding probe, missing folder, disconnected share, access denial, changed identity or missing receipt. An enabled shortcut confirms folder identity only. Verify the files separately.
- After a schedule change, an unchanged check can refer to a previous generation's copy. The next slot follows Windows local time. The journal stores civil time, UTC and offset. A pending slot retains its original due time if the machine changes time zone. The scheduler resolves future unclaimed slots using the current local rules.
- Look for `Backup attempt metrics` in **View Logs**. Match `operation_id` across retries. Each completed worker attempt has its own `attempt_id`. The event precedes journal completion. Confirm `Backup journal recorded completion` for the same operation before treating it as successful. An interrupted process may have no final metrics.

| Metric | Interpretation |
| --- | --- |
| `read_bytes`, `written_bytes` | Payload bytes read and complete chunks written, including verification passes. Excludes metadata, protocol overhead and mirror traffic. |
| `scan_us` | Total elapsed microseconds in inventory scans, including waits and throttling. Excludes staging copy time. |
| `queue_depth` | Other pending active-generation requests at dispatch, including deferred requests. |
| `retry_count`, `outcome` | Previous failures and the controller’s decision for this attempt. Investigate `recovery` and `blocked` outcomes. A stop request alone does not turn a failed attempt into `stopping`. |

## Restore and limitations

1. Choose **Open Backup Location**. Match the desired revision with its completed record under `.syncdir\manifests\<job-id>`. Never recover from a staging directory. A folder alone is insufficient proof of completion after a crash.
2. Copy the complete folder to a new, clean location outside all sync and backup roots. Leave the original backup intact. Compare every relative path, file size, empty directory and file BLAKE3 digest with the manifest. A BLAKE3 utility such as `b3sum` can check individual files. Investigate extra or missing entries.
3. Filesystem recovery ends after the inventory matches. Any application restore is optional and belongs to authorized engineers following the existing vendor procedure in an isolated environment. Never overwrite a live project or connect to a production controller for this check.

Two source scans and independent destination reads detect many concurrent edits. A server that silently omits the same files from both scans can evade detection. Compare a test restore with an independent source inventory or storage snapshot. They cannot guarantee a consistent application database. A project may require a vendor export or dependencies outside the folder. Avoid saving or building during the copy. Do not rely on preservation of ACLs, alternate streams, link relationships or other NTFS-specific attributes. Unsupported or locked files can prevent publication. Protect writable shares with independent NAS snapshots or offline copies.

For interrupted operations and downgrade guidance, see [Troubleshooting](../TROUBLESHOOTING.md#scheduled-backups).

## Upgrading a development build

Exit the previous build and save the config and complete local state together before upgrading. Version 0.2.0 upgrades an existing v1 backup journal to v2. Finish pending work in the original preview before upgrading. For interrupted v1 attempts, the new build can verify an existing publication but will stop for review if the outcome cannot be proved. Older backup previews cannot read that journal. Keep the upgraded state intact. For a return to the official v0.1.15 mirror, follow the [downgrade procedure](../TROUBLESHOOTING.md#scheduled-backups).

Use a single consistent spelling for each destination. Keep local working directories outside the backing folders of network shares used by syncdir. Windows can expose the same storage under different server aliases or mapped drives. Some devices hide parent paths or report different identities. Verify path isolation and storage behavior with the [site acceptance record](backup-acceptance.md) before deployment.
