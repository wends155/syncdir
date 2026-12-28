#requires -Version 7.0
# Run on a disposable interactive Windows desktop. Only the fixture's tray receives commands.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Exe,
    [Parameter(Mandatory)] [string] $TestRoot,
    [Parameter(Mandatory)] [string] $EvidenceDir,
    [Parameter(Mandatory, ParameterSetName = 'Full')] [string] $PreviousExe,
    [Parameter(Mandatory, ParameterSetName = 'Package')] [switch] $Smoke,
    [Parameter(ParameterSetName = 'Package')] [string] $LoopbackShare
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'The backup checks require Windows.' }

# tray-icon creates a hidden top-level window. Use the IDs reported by each
# specific process, since a guessed command could toggle startup registration.
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class BackupTray {
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint processId);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern bool PostMessage(IntPtr hwnd, uint message, UIntPtr arg, IntPtr data);

    public static bool HasDesktop() =>
        FindWindowEx(IntPtr.Zero, IntPtr.Zero, "Shell_TrayWnd", null) != IntPtr.Zero;

    private static IntPtr FindOne(uint pid, string cls, string title) {
        IntPtr result = IntPtr.Zero, next = IntPtr.Zero;
        while ((next = FindWindowEx(IntPtr.Zero, next, cls, title)) != IntPtr.Zero) {
            GetWindowThreadProcessId(next, out uint owner);
            if (owner != pid) continue;
            if (result != IntPtr.Zero) throw new InvalidOperationException("Duplicate fixture windows");
            result = next;
        }
        return result;
    }

    public static bool HasTray(uint pid) => FindOne(pid, "tray_icon_app", null) != IntPtr.Zero;
    public static bool HasDialog(uint pid) => FindOne(pid, "#32770", null) != IntPtr.Zero;

    public static bool Command(uint pid, ushort id) {
        IntPtr window = FindOne(pid, "tray_icon_app", null);
        GetWindowThreadProcessId(window, out uint owner);
        return window != IntPtr.Zero && owner == pid && id > 0
            && PostMessage(window, 0x0111, (UIntPtr)(uint)id, IntPtr.Zero);
    }

    public static bool CloseReloadError(uint pid) {
        IntPtr window = FindOne(pid, "#32770", "Config Reload Error");
        GetWindowThreadProcessId(window, out uint owner);
        return window != IntPtr.Zero && owner == pid
            && PostMessage(window, 0x0010, UIntPtr.Zero, IntPtr.Zero);
    }
}
'@

$release = (Get-Item -LiteralPath $Exe).FullName
$evidence = [IO.Directory]::CreateDirectory($EvidenceDir).FullName
$checks = [Collections.Generic.List[object]]::new()
$report = [ordered] @{
    Outcome = 'Failed'
    Revision = $env:GITHUB_SHA
    Windows = [Environment]::OSVersion.Version.ToString()
    ReleaseSHA256 = (Get-FileHash -LiteralPath $release).Hash
    Suite = $PSCmdlet.ParameterSetName
    Checks = $checks
}

function Add-Pass([string] $Case, [string] $Description) {
    $checks.Add([pscustomobject] @{ Case = $Case; Result = 'Passed'; Description = $Description })
    Write-Host "PASS $Case $Description"
}

function Wait-Until([string] $For, [scriptblock] $Condition, [int] $Seconds = 20) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        $result = & $Condition
        if ($result) { return $result }
        Start-Sleep -Milliseconds 100
    } while ($timer.Elapsed.TotalSeconds -lt $Seconds)
    throw "Timed out waiting for $For."
}

function Get-LogText {
    $logs = Join-Path $appDir 'logs'
    if (![IO.Directory]::Exists($logs)) { return '' }
    (Get-ChildItem -LiteralPath $logs -Filter 'syncdir.log*' -File |
        Sort-Object Name | Get-Content -Raw) -join "`n"
}

function Start-Fixture {
    $info = [Diagnostics.ProcessStartInfo]::new($stagedExe)
    $info.UseShellExecute = $false
    $info.WorkingDirectory = $root
    $info.Environment['APPDATA'] = $roaming
    $info.Environment['LOCALAPPDATA'] = $local
    $info.Environment['RUST_LOG'] = 'info,syncdir::tray=debug'
    $info.ArgumentList.Add('--autostart')
    $child = [Diagnostics.Process]::Start($info)
    $children.Add($child)
    $child
}

function Get-FixtureProcesses {
    foreach ($candidate in [Diagnostics.Process]::GetProcessesByName('syncdir')) {
        $keep = $false
        try {
            $module = if (!$candidate.HasExited) { $candidate.MainModule }
            if ($module -and $module.FileName -ieq $stagedExe) {
                # Keep an OS handle to read the exit status of a replacement.
                $null = $candidate.Handle
                $keep = $true
                $candidate
            }
        } catch [ComponentModel.Win32Exception], [InvalidOperationException] {
            # This process exited during enumeration or belongs to a different user.
        } finally {
            if (!$keep) { $candidate.Dispose() }
        }
    }
}

function Assert-Live {
    if ($instance.HasExited) { throw "Fixture exited unexpectedly with code $($instance.ExitCode)." }
    if ([BackupTray]::HasDialog($instance.Id)) { throw 'Unexpected modal dialog in backup fixture.' }
    if ((Get-LogText) -match '(Backup attempt deferred|Backup controller stopped)[^\r\n]*') {
        $failure = $Matches[0].Replace($fixture, '<fixture>', [StringComparison]::OrdinalIgnoreCase)
        throw "Unexpected backup failure. $failure"
    }
}

function Wait-CleanExit([Diagnostics.Process] $Child) {
    if (!$Child.WaitForExit(20000) -or $Child.ExitCode -ne 0) { throw 'Expected a clean, bounded exit.' }
}

function Get-TrayActions([switch] $Legacy) {
    Wait-Until 'process-specific menu commands' {
        Assert-Live
        if (![BackupTray]::HasTray($instance.Id)) { return }
        $log = Get-LogText
        $tray = [regex]::Match($log, "Tray menu ready.*?\bpid=$($instance.Id)\s+reload_id=(\d+)\s+exit_id=(\d+)\b")
        $job = [regex]::Match($log, "Backup menu ready.*?\bpid=$($instance.Id)\s+job=abb-test\s+backup_id=(\d+)\s+force_id=(\d+)\b")
        if (!$tray.Success -or (!$Legacy -and !$job.Success)) { return }
        $actions = @{ Reload = [uint16] $tray.Groups[1].Value; Exit = [uint16] $tray.Groups[2].Value }
        if (!$Legacy) {
            $actions.Now = [uint16] $job.Groups[1].Value
            $actions.Force = [uint16] $job.Groups[2].Value
        }
        if ($actions.Values -contains 0 -or @($actions.Values | Sort-Object -Unique).Count -ne $actions.Count) {
            throw 'Invalid or colliding fixture menu IDs.'
        }
        $actions
    }
}

function Invoke-Action([ValidateSet('Reload', 'Exit', 'Now', 'Force')] [string] $Action) {
    Assert-Live
    if (![BackupTray]::Command($instance.Id, $actions[$Action])) {
        throw "Could not dispatch $Action to the tested tray."
    }
}

function Wait-Results([int] $Snapshots, [int] $Unchanged) {
    # Waiting for positive evidence of an unchanged check excludes ignored clicks.
    $expected = @{
        'Backup snapshot verified and committed' = $Snapshots
        'Backup verified unchanged' = $Unchanged
        'Backup journal recorded completion' = $Snapshots + $Unchanged
    }
    $null = Wait-Until "$Snapshots copies and $Unchanged unchanged checks" {
        Assert-Live
        $log = Get-LogText
        foreach ($eventName in $expected.Keys) {
            $count = [regex]::Matches($log, [regex]::Escape($eventName)).Count
            if ($count -gt $expected[$eventName]) { throw "Too many events for '$eventName'." }
            if ($count -lt $expected[$eventName]) { return $false }
        }
        $metrics = @($log -split '\r?\n' | Where-Object { $_ -match 'Backup attempt metrics' })
        if ($metrics.Count -lt ($Snapshots + $Unchanged)) { return $false }
        foreach ($line in $metrics) {
            foreach ($key in 'scan_us','read_bytes','written_bytes','queue_depth','retry_count','outcome') {
                if (!$line.Contains($key)) { throw "Missing metric $key" }
            }
            if ($line.Contains($project) -or $line.Contains($destination) -or $line.Contains('large.bin')) {
                throw 'Backup metrics disclosed fixture names.'
            }
        }
        $true
    } 90
}

function Get-Inventory([string] $Path) {
    # Independent file hashes, directory entries and case-sensitive relative names.
    $entries = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
    foreach ($item in Get-ChildItem -Force -LiteralPath $Path -Recurse) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected reparse point.' }
        $name = [IO.Path]::GetRelativePath($Path, $item.FullName).Replace('\', '/')
        $entries[$name] = if ($item.PSIsContainer) { 'directory' } else { (Get-FileHash -LiteralPath $item.FullName).Hash }
    }
    $entries
}

function Assert-Inventory([string] $Path, $Expected) {
    $actual = Get-Inventory $Path
    if ($actual.Count -ne $Expected.Count) {
        throw [IO.InvalidDataException]::new('An inventory has missing or extra entries.')
    }
    foreach ($name in $Expected.Keys) {
        if (!$actual.ContainsKey($name) -or $actual[$name] -cne $Expected[$name]) {
            throw [IO.InvalidDataException]::new("Incorrect file bytes or directory structure for fixture entry '$name'.")
        }
    }
}

function Test-OfflineRestore($Expected) {
    # The tray is stopped. Resolve the revision from committed metadata alone.
    $history = Get-Inventory $destination
    $offline = Join-Path $root 'offline.db'
    [IO.File]::Move($journal, $offline)
    try {
        $metadata = Join-Path $destination '.syncdir/manifests/abb-test'
        $revisions = @(foreach ($file in Get-ChildItem -LiteralPath $metadata -File -Filter '*.json') {
            $record = Get-Content -LiteralPath $file.FullName -Raw | ConvertFrom-Json
            if ($record.status -ceq 'committed' -and $record.job_id -ceq 'abb-test' -and
                $record.operation_id -ceq $file.BaseName -and $record.final_path -cmatch '^Project_[0-9]{2}\z') {
                $record.final_path
            }
        })
        if ($revisions.Count -ne 1) { throw 'Expected one recoverable suffixed revision.' }
        $snapshot = Join-Path $destination $revisions[0]
        foreach ($scenario in 'clean', 'changed', 'missing', 'extra', 'renamed', 'missing-empty-directory') {
            $restore = Join-Path $root "restore-$scenario"
            Copy-Item -LiteralPath $snapshot -Destination $restore -Recurse -Force
            Assert-Inventory $restore $Expected
            switch ($scenario) {
                'clean' { $report.RestoreInventorySHA256 = Get-Inventory $restore }
                'changed' { [IO.File]::WriteAllText("$restore/nested/abc.bin", 'abd') }
                'missing' { [IO.File]::Delete("$restore/vide.txt") }
                'extra' { [IO.File]::WriteAllText("$restore/extra.txt", 'extra') }
                'renamed' { [IO.File]::Move("$restore/vide.txt", "$restore/other.txt") }
                'missing-empty-directory' { [IO.Directory]::Delete("$restore/nested/empty") }
            }
            if ($scenario -eq 'clean') { continue }
            try { Assert-Inventory $restore $Expected }
            catch [IO.InvalidDataException] { continue }
            throw "Restore verification accepted the damaged fixture '$scenario'."
        }
    } finally {
        [IO.File]::Move($offline, $journal)
    }
    Assert-Inventory $destination $history
    Add-Pass 'B26' 'Restored the suffixed revision without the journal. Rejected changed bytes, missing, extra and renamed files, and a missing empty directory.'
}

function Assert-Snapshots([int] $Count, $Expected) {
    $metadata = Join-Path $destination '.syncdir/manifests/abb-test'
    $sidecars = @(Get-ChildItem -LiteralPath $metadata -File -Filter '*.json')
    $folders = @(Get-ChildItem -LiteralPath $destination -Force -Directory | Where-Object Name -ne '.syncdir')
    if ($folders.Count -ne $Count -or $sidecars.Count -ne $Count) { throw 'Wrong folder or manifest count.' }
    $names = @()
    $fingerprints = @()
    foreach ($file in $sidecars) {
        $record = Get-Content -LiteralPath $file.FullName -Raw | ConvertFrom-Json
        if ($record.status -cne 'committed' -or $record.job_id -cne 'abb-test' -or
            $record.operation_id -cne $file.BaseName -or $record.final_path -cnotmatch '^Project(_0[23])?$') {
            throw 'Manifest did not identify an exclusively committed fixture snapshot.'
        }
        $names += $record.final_path
        $fingerprints += $record.manifest.fingerprint
        $rows = @($record.manifest.entries)
        $vector = @($rows | Where-Object path -ceq 'nested/abc.bin')
        # BLAKE3("abc"), independent of the application's encoder.
        if ($record.manifest.fingerprint -cnotmatch '^[a-f0-9]{64}$' -or $rows.Count -ne $Expected.Count -or
            $vector.Count -ne 1 -or $vector[0].hash -cne '6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85') {
            throw 'Invalid manifest inventory, content fingerprint or BLAKE3 test vector.'
        }
        $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
        foreach ($row in $rows) {
            if (!$seen.Add($row.path) -or !$Expected.ContainsKey($row.path) -or
                ($Expected[$row.path] -eq 'directory' -and $row.kind -cne 'directory') -or
                ($Expected[$row.path] -ne 'directory' -and ($row.kind -cne 'file' -or $row.hash -cnotmatch '^[a-f0-9]{64}$'))) {
                throw 'Unexpected manifest entry.'
            }
        }
        Assert-Inventory (Join-Path $destination $record.final_path) $Expected
    }
    foreach ($i in 1..$Count) {
        $name = if ($i -eq 1) { 'Project' } else { 'Project_{0:d2}' -f $i }
        if ($names -cnotcontains $name) { throw "Missing snapshot '$name'." }
    }
    if (@($fingerprints | Sort-Object -Unique).Count -ne 1) { throw 'Identical content yielded distinct fingerprints.' }
    Assert-Inventory $project $Expected
    if ([IO.File]::ReadAllText($sentinel) -cne 'unrelated') { throw 'The backup changed an unrelated file.' }
    if (![IO.File]::Exists($journal)) { throw 'No local backup journal was created.' }
}

function Test-Mirror([string] $Label) {
    $sourceFile = Join-Path $mirrorSource "$Label.txt"
    $targetFile = Join-Path $mirrorTarget "$Label.txt"
    $latency = [Diagnostics.Stopwatch]::StartNew()
    [IO.File]::WriteAllText($sourceFile, [guid]::NewGuid().ToString())
    $hash = (Get-FileHash -LiteralPath $sourceFile).Hash
    $null = Wait-Until "mirror content for $Label" {
        Assert-Live
        if ([IO.File]::Exists($targetFile)) {
            try { (Get-FileHash -LiteralPath $targetFile).Hash -eq $hash } catch [IO.IOException] { $false }
        }
    } 30
    $latency.Stop()
    if ($Label -eq 'concurrent') { $report.ConcurrentMirrorDelayMs = $latency.ElapsedMilliseconds }
}

function Test-PartialStartup($Expected) {
    $journalHash = (Get-FileHash -LiteralPath $journal).Hash
    $history = Get-Inventory $destination
    $before = Get-LogText
    $journalLock = Join-Path (Split-Path $journal) 'backup_state.lock'
    $lease = [IO.File]::Open($journalLock, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite, [IO.FileShare]::ReadWrite)
    try {
        # Leave the file openable and conflict with the manager's exclusive byte-range lock.
        $lease.Lock(0, 1)
        $failed = Start-Fixture
        if (!$failed.WaitForExit(20000) -or $failed.ExitCode -ne 1) {
            throw 'Expected a bounded startup error when the backup journal is locked.'
        }
        $failureLog = (Get-LogText).Substring($before.Length)
        if ($failureLog -notmatch '(?s)Starting sync worker thread for target.*?SyncDaemon shutdown complete.*?Could not start or run syncdir.*?Lock backup journal' -or
            $failureLog -match 'Tray menu ready|Staging backup snapshot|Backup journal recorded completion') {
            throw 'Expected the mirror to start and drain before the journal lock failure was reported.'
        }
        if (Get-FixtureProcesses) { throw 'The failed initialization left a fixture process running.' }
        Assert-Inventory $destination $history
        Assert-Inventory $project $Expected
        if ((Get-FileHash -LiteralPath $journal).Hash -ne $journalHash) {
            throw 'The failed initialization modified the existing journal.'
        }
    } finally {
        $lease.Dispose()
    }

    $instance = Start-Fixture
    $actions = Get-TrayActions
    Wait-CleanExit (Start-Fixture)
    $running = @(Get-FixtureProcesses)
    try {
        if ($running.Count -ne 1 -or $running[0].Id -ne $instance.Id) {
            throw 'Expected exactly one live replacement after the failed startup.'
        }
    } finally {
        foreach ($process in $running) { $process.Dispose() }
    }
    Test-Mirror 'partial-start-replacement'
    Invoke-Action Force
    Wait-Results 2 0
    Assert-Snapshots 2 $Expected
    Invoke-Action Exit
    Wait-CleanExit $instance
    if (Get-FixtureProcesses) { throw 'The replacement left a fixture process running.' }
    Add-Pass 'P5' 'A locked journal failed combined startup after the mirror started. Mirror shutdown preceded the error, backup history was preserved, and one immediate replacement mirrored content and committed one new snapshot.'
}

function Test-Mode([switch] $Combined) {
    $mode = if ($Combined) { 'Combined' } else { 'BackupOnly' }
    $root = Join-Path $fixture $mode
    $roaming = Join-Path $root 'roaming'
    $local = Join-Path $root 'local'
    $journal = Join-Path $local 'syncdir/backup_state.db'
    $appDir = Join-Path $roaming 'syncdir'
    $config = Join-Path $appDir 'config.toml'
    $stagedExe = Join-Path $root 'Données de test/syncdir.exe'
    $project = Join-Path $root 'Project'
    $destination = Join-Path $root 'Snapshots'
    if ($LoopbackShare) {
        if ($LoopbackShare -notmatch '^syncdir-[0-9a-f-]{36}$') { throw 'Invalid loopback fixture' }
        $destination = "\\localhost\$LoopbackShare\Traffic-$([guid]::NewGuid())"
    }
    $sentinel = Join-Path $destination 'keep.txt'
    $mirrorSource = Join-Path $root 'Mirror source'
    $mirrorTarget = Join-Path $root 'Mirror target'
    $children = [Collections.Generic.List[Diagnostics.Process]]::new()
    foreach ($dir in $appDir, $local, $destination, "$project/nested/empty", (Split-Path $stagedExe)) {
        $null = [IO.Directory]::CreateDirectory($dir)
    }
    [IO.File]::WriteAllText($sentinel, 'unrelated')
    [IO.File]::WriteAllBytes("$project/nested/abc.bin", [Text.Encoding]::ASCII.GetBytes('abc'))
    [IO.File]::WriteAllText("$project/vide.txt", '')
    $mirrorConfig = ''
    $mbps = 0
    if ($Combined) {
        $null = [IO.Directory]::CreateDirectory($mirrorSource)
        $null = [IO.Directory]::CreateDirectory($mirrorTarget)
        # Keep staging open long enough to interrupt and to observe mirror progress.
        $mbps = 16
        [IO.File]::WriteAllBytes("$project/large.bin", [byte[]]::new(8MB))
        $mirrorConfig = @"
source_dir = "$($mirrorSource.Replace('\', '/'))"
dest_dir = "$($mirrorTarget.Replace('\', '/'))"
debounce_seconds = 1
retry_interval_seconds = 2
propagate_deletions = false
block_sync_threshold_bytes = 10485760
block_size_bytes = 1048576
verify_writes = true
"@
    }
    $expected = Get-Inventory $project
    $checkTime = [DateTime]::Now.AddHours(6).ToString('HH:mm', [Globalization.CultureInfo]::InvariantCulture)
    $settings = @"
$mirrorConfig

[backup_settings]
max_concurrent_jobs = 1
bandwidth_limit_mbps = $mbps
retry_interval_minutes = 15

[[backups]]
id = "abb-test"
name = "Fixture ABB"
source_dir = "$($project.Replace('\', '/'))"
destination_dir = "$($destination.Replace('\', '/'))"
folder_pattern = "{source_name}"
skip_unchanged = true

[backups.schedule]
frequency = "daily"
time = "$checkTime"
"@
    [IO.File]::WriteAllText($config, $settings)
    [IO.File]::Copy($release, $stagedExe)
    try {
        $instance = Start-Fixture
        $actions = Get-TrayActions
        if (!$Combined -and !$Smoke) {
            Wait-CleanExit (Start-Fixture)
            Assert-Live
            Add-Pass 'B22' 'Duplicate launch returned zero with the original backup-only tray still running.'
        }

        Invoke-Action Now
        if ($Combined) {
            $staging = Join-Path $destination '.syncdir/staging'
            $firstOperation = Wait-Until 'an active staging attempt' {
                Assert-Live
                if ([IO.Directory]::Exists($staging) -and (Get-LogText) -match 'Staging backup snapshot') {
                    Get-ChildItem -LiteralPath $staging -Directory | Where-Object {
                        Get-ChildItem -LiteralPath $_.FullName -File -Recurse -Force
                    } | Select-Object -First 1
                }
            }
            if ([IO.Directory]::Exists("$destination/Project")) { throw 'The staging interruption missed its window.' }
            $instance.Kill()
            if (!$instance.WaitForExit(10000)) { throw 'Interrupted process did not exit.' }
            if ([IO.Directory]::Exists("$destination/Project")) { throw 'An incomplete project became visible.' }
            $instance = Start-Fixture
            $actions = Get-TrayActions
            # No second menu command. The journal must recover this operation.
            $null = Wait-Until 'the retried staging attempt' {
                Assert-Live
                [regex]::Matches((Get-LogText), 'Staging backup snapshot').Count -ge 2
            } 45
            $retry = [Diagnostics.Stopwatch]::StartNew()
            Test-Mirror 'concurrent'
            if ((Get-LogText) -match 'Backup snapshot verified and committed') {
                throw 'Mirror progress was not observed before the backup completed.'
            }
        }
        Wait-Results 1 0
        Assert-Snapshots 1 $expected
        if ($Combined) {
            $report.RetryStageToVerificationMs = $retry.ElapsedMilliseconds
            if ($LoopbackShare) {
                Write-Host "SMB 16 Mbps, 8 MiB, retry stage to verification $($report.RetryStageToVerificationMs) ms, mirror $($report.ConcurrentMirrorDelayMs) ms"
            }
            if (![IO.File]::Exists("$destination/.syncdir/manifests/abb-test/$($firstOperation.Name).json")) {
                throw 'Interrupted snapshot did not resume with the original operation identity.'
            }
            Add-Pass 'B12/B21' "Mirror content verified in $($report.ConcurrentMirrorDelayMs) ms during retry. Restart recovered one verified revision under the original operation ID."
        } else {
            if (Get-ChildItem -LiteralPath $root -Recurse -Force -Filter 'sigcache_*') {
                throw 'Backup-only launch started the mirror cache.'
            }
            Add-Pass 'B09/B21' 'Backup-only tray produced an exact inventory, empty directory and known BLAKE3 digest without a mirror cache.'
        }

        if (!$Combined -and !$Smoke) {
            [IO.File]::WriteAllText($config, $settings.Replace('max_concurrent_jobs = 1', 'max_concurrent_jobs = 0'))
            Invoke-Action Reload
            $null = Wait-Until 'a rejected backup configuration' { [BackupTray]::CloseReloadError($instance.Id) }
            $null = Wait-Until 'dismissal of the scoped reload dialog' { ![BackupTray]::HasDialog($instance.Id) }
            Invoke-Action Now
            Wait-Results 1 1
            Assert-Snapshots 1 $expected
            Add-Pass 'B04/B10' 'Invalid reload kept the original job active and identical content produced a verified unchanged check.'

            $settings = $settings.Replace('Fixture ABB', 'Renamed fixture')
            [IO.File]::WriteAllText($config, $settings)
            Invoke-Action Reload
            Wait-CleanExit $instance
            $instance = Wait-Until 'one replacement tray after valid reload' {
                $matchesByPath = @(Get-FixtureProcesses)
                if ($matchesByPath.Count -gt 1) { throw 'More than one replacement process started.' }
                if ($matchesByPath.Count -eq 1) { $matchesByPath[0] }
            }
            $children.Add($instance)
            $actions = Get-TrayActions
            Invoke-Action Force
            Wait-Results 2 1
            Assert-Snapshots 2 $expected
            Add-Pass 'B10/B22' 'Valid reload and renamed job kept the first snapshot. Force created one identical, suffixed revision.'
        }
        Invoke-Action Exit
        Wait-CleanExit $instance
        if ([IO.File]::ReadAllText($config) -cne $settings) { throw 'The candidate rewrote its configuration.' }
        if ((Get-LogText) -notmatch 'syncdir daemon shut down cleanly') { throw 'Missing clean shutdown evidence.' }
        if (Get-FixtureProcesses) { throw 'An orphan backup fixture is still running.' }
        Add-Pass 'B22' "$mode tray exited cleanly with no remaining writer."

        if (!$Combined -and !$Smoke) { Test-OfflineRestore $expected }
        if ($Combined -and !$Smoke) {
            Test-PartialStartup $expected
            # Downgrade only with the saved legacy projection and the same disposable profile.
            $dbHash = (Get-FileHash -LiteralPath $journal).Hash
            $history = Get-Inventory $destination
            [IO.File]::WriteAllText($config, $mirrorConfig)
            [IO.File]::Copy($baseline, $stagedExe, $true)
            $instance = Start-Fixture
            $actions = Get-TrayActions -Legacy
            Test-Mirror 'downgrade'
            Invoke-Action Exit
            Wait-CleanExit $instance
            if ((Get-FileHash -LiteralPath $journal).Hash -ne $dbHash) { throw 'Downgrade modified the backup journal.' }
            Assert-Inventory $destination $history
            Add-Pass 'B23' 'v0.1.15 synchronized with the saved sync-only config and preserved backup history and the journal.'
        }
    } finally {
        # A replacement can appear as the parent exits. Never kill by process name.
        foreach ($child in $children) {
            try {
                if (!$child.HasExited) { $child.Kill(); $null = $child.WaitForExit(5000) }
            } finally { $child.Dispose() }
        }
        foreach ($attempt in 1..3) {
            Start-Sleep -Milliseconds 100
            foreach ($child in Get-FixtureProcesses) {
                try { $child.Kill(); $null = $child.WaitForExit(5000) }
                catch [InvalidOperationException] { } finally { $child.Dispose() }
            }
        }
        # Export just diagnostic event names and counts, excluding all user paths.
        $log = Get-LogText
        $events = foreach ($name in 'Backup menu ready', 'Staging backup snapshot', 'Backup verified unchanged',
            'Backup snapshot verified and committed', 'Backup journal recorded completion',
            'Backup attempt deferred', 'Backup controller stopped', 'Configuration reload failed',
            'SyncDaemon shutdown complete', 'Lock backup journal', 'syncdir daemon shut down cleanly') {
            [pscustomobject] @{ Event = $name; Count = [regex]::Matches($log, $name).Count }
        }
        $report[$mode] = $events
    }
}

$fixture = Join-Path $TestRoot "syncdir-backup-$([guid]::NewGuid())"
try {
    if (![BackupTray]::HasDesktop()) { throw 'A live Windows taskbar is required for backup checks.' }
    try {
        $other = [Threading.Mutex]::OpenExisting('Local\syncdir_single_instance')
        $other.Dispose()
        throw 'Use a disposable Windows session without an active syncdir instance.'
    } catch [Threading.WaitHandleCannotBeOpenedException] { }
    if (!$Smoke) {
        $baseline = (Get-Item -LiteralPath $PreviousExe).FullName
        $report.PreviousSHA256 = (Get-FileHash -LiteralPath $baseline).Hash
    }
    Test-Mode -Combined:([bool]$LoopbackShare)
    if (!$Smoke) { Test-Mode -Combined }
    $report.Outcome = 'Passed'
} catch {
    $checks.Add([pscustomobject] @{ Case = 'Suite'; Result = 'Failed'; Line = $_.InvocationInfo.ScriptLineNumber })
    throw
} finally {
    $report | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $evidence 'backup-results.json') -Encoding utf8
    if ([IO.Directory]::Exists($fixture)) { Remove-Item -LiteralPath $fixture -Recurse -Force }
}
