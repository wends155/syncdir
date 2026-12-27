# Run on a disposable Windows host with the debug library test binary.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $TestBinary,
    [Parameter(Mandatory)][string] $Exe,
    [Parameter(Mandatory)][string] $EvidenceDir
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$binary = (Get-Item -LiteralPath $TestBinary).FullName
$identity = [Security.Principal.WindowsIdentity]::GetCurrent().Name
$name = "syncdir-$([guid]::NewGuid())"
$root = Join-Path ([IO.Path]::GetTempPath()) $name
$backing = Join-Path $root 'Backing'
$destination = Join-Path $backing 'Snapshots'
$unc = "\\localhost\$name\Snapshots"
$evidence = [IO.Directory]::CreateDirectory($EvidenceDir).FullName
$report = [ordered]@{
    Revision = $env:GITHUB_SHA
    Windows = [Environment]::OSVersion.VersionString
    PowerShell = $PSVersionTable.PSVersion.ToString()
    Outcome = 'Failed'
    Cleaned = $false
    Checks = [Collections.Generic.List[string]]::new()
}
$children = [Collections.Generic.List[Diagnostics.Process]]::new()
$owned = $false
$ready = $false
function Mount-Fixture {
    $null = New-SmbShare -Name $name -Path $backing -Temporary -FullAccess $identity -ErrorAction Stop
    $script:owned = $true
    $access = @(Get-SmbShareAccess -Name $name)
    if ($access.Count -ne 1 -or $access[0].AccountName -ne $identity -or $access[0].AccessRight -ne 'Full') {
        throw 'Unexpected fixture share ACL'
    }
    $deadline = [DateTime]::UtcNow.AddSeconds(30)
    while (![IO.File]::Exists("$unc\sentinel")) {
        if ([DateTime]::UtcNow -gt $deadline) { throw 'Loopback share unavailable' }
        Start-Sleep -Milliseconds 250
    }
}
function Dismount-Fixture {
    if (!$script:owned) { return }
    $share = Get-SmbShare -Name $name
    if ($share.Path -ne $backing -or $share.Name -ne $name) { throw 'Fixture ownership changed' }
    Remove-SmbShare -InputObject $share -Force -Confirm:$false
    if (Get-SmbShare | Where-Object Name -eq $name) { throw 'Fixture share survived removal' }
    $script:owned = $false
}
function Start-Case([string]$Mode) {
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $binary
    $info.WorkingDirectory = $root
    $info.UseShellExecute = $false
    $info.Arguments = '--ignored --exact backup::snapshot::smb::loopback_publication --nocapture'
    $info.Environment['SYNCDIR_SMB_MODE'] = $Mode
    $info.Environment['SYNCDIR_SMB_OPERATION'] = $operation
    $child = [Diagnostics.Process]::Start($info)
    $children.Add($child)
    return $child
}
function Confirm-Case([Diagnostics.Process]$Child, [string]$Mode) {
    if (!$Child.WaitForExit(90000) -or $Child.ExitCode -ne 0) { throw "SMB $Mode failed" }
    $proof = Join-Path $root "$Mode.ok"
    if (![IO.File]::Exists($proof) -or [IO.File]::ReadAllText($proof) -ne $operation) {
        throw "Missing test completion proof for $Mode"
    }
    [IO.File]::Delete($proof)
    $report.Checks.Add("$operation $Mode")
}
try {
    foreach ($dir in $destination, "$root\Export", "$root\state") {
        $null = [IO.Directory]::CreateDirectory($dir)
    }
    [IO.File]::WriteAllText("$root\share",$name)
    [IO.File]::WriteAllText("$destination\sentinel",'foreign')
    [IO.File]::WriteAllBytes("$root\Export\payload.bin",[byte[]]::new(2MB))
    $expected = (Get-FileHash -LiteralPath "$root\Export\payload.bin").Hash
    try {
        Mount-Fixture
        $report.Dialect = @(Get-SmbConnection -ErrorAction SilentlyContinue | Where-Object ShareName -eq $name | ForEach-Object { $_.Dialect.ToString() })
        $ready = $true
    } catch {
        if ($_.Exception.Message -eq 'Unexpected fixture share ACL') { throw }
        $report.Outcome = 'Blocked'
        $report.Reason = $_.Exception.Message
        Write-Warning "SMB fixture unavailable. Transfer to lab. $($report.Reason)"
    }
    if ($ready) {
        $operation = [guid]::NewGuid().ToString()
        Confirm-Case (Start-Case 'aliases') 'aliases'
        $count = 0
        $hashes = @{}
        foreach ($phase in 'write','receipt','rename') {
            $operation = [guid]::NewGuid().ToString()
            foreach ($file in 'reached','release') { [IO.File]::Delete("$root\$file") }
            $child = Start-Case $phase
            $deadline = [DateTime]::UtcNow.AddSeconds(60)
            while (![IO.File]::Exists("$root\reached")) {
                if ($child.HasExited -or [DateTime]::UtcNow -gt $deadline) { throw "Missed $phase barrier" }
                Start-Sleep -Milliseconds 100
            }
            Confirm-Case (Start-Case 'busy') 'busy'
            Dismount-Fixture
            if ([IO.File]::Exists("$unc\sentinel")) { throw 'SMB disconnect was not observable' }
            [IO.File]::WriteAllText("$root\release",'go')
            Confirm-Case $child $phase
            if ([IO.File]::Exists("$destination\.syncdir\manifests\loopback\$operation.json")) {
                throw 'Unexpected commit before recovery'
            }
            Mount-Fixture
            $count++
            foreach ($restart in 1..2) {
                Confirm-Case (Start-Case 'resume') 'resume'
                $copies = @(Get-ChildItem -LiteralPath $destination -Directory -Filter 'Project*')
                $records = @(Get-ChildItem -LiteralPath "$destination\.syncdir\manifests\loopback" -Filter '*.json')
                if ($copies.Count -ne $count -or $records.Count -ne $count) { throw "Duplicate or lost revision at $phase restart $restart" }
                foreach ($copy in $copies) {
                    if ((Get-FileHash -LiteralPath "$($copy.FullName)\payload.bin").Hash -ne $expected) { throw 'Damaged snapshot' }
                }
                foreach ($record in $records) {
                    $hash = (Get-FileHash -LiteralPath $record.FullName).Hash
                    if ($hashes.ContainsKey($record.Name) -and $hashes[$record.Name] -ne $hash) { throw 'Replaced committed metadata' }
                    $hashes[$record.Name] = $hash
                }
                if ([IO.File]::ReadAllText("$unc\sentinel") -ne 'foreign') { throw 'Foreign file changed' }
            }
            Write-Host "SMB passed $phase, two restarts, $count revisions"
        }
        Confirm-Case (Start-Case 'ownership') 'ownership'
        & "$PSScriptRoot/test-windows-backups.ps1" -Exe $Exe -Smoke -TestRoot $root -LoopbackShare $name -EvidenceDir $evidence
        $report.Outcome = 'Passed'
    }
} finally {
    try {
        foreach ($child in $children) {
            if (!$child.HasExited) { $child.Kill(); $child.WaitForExit() }
            $child.Dispose()
        }
        Dismount-Fixture
        if ([IO.Directory]::Exists($root)) { Remove-Item -LiteralPath $root -Recurse -Force }
        $report.Cleaned = ![IO.Directory]::Exists($root)
        if (!$report.Cleaned) { throw 'SMB fixture cleanup incomplete' }
    } finally {
        $report | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath "$evidence\smb.json"
        if ($env:GITHUB_STEP_SUMMARY) {
            "SMB loopback **$($report.Outcome)**. Fixture cleaned **$($report.Cleaned)**. M01 still requires site testing." | Add-Content $env:GITHUB_STEP_SUMMARY
        }
        Write-Host "SMB outcome $($report.Outcome), cleaned $($report.Cleaned)"
    }
}
