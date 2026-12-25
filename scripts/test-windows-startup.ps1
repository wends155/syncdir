#requires -Version 7.0
[CmdletBinding(DefaultParameterSetName = 'Binaries')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Binaries')]
    [string] $ReleaseExe,
    [Parameter(ParameterSetName = 'Binaries')]
    [string] $DebugExe,
    [Parameter(Mandatory, ParameterSetName = 'Package')]
    [string] $ZipPath
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) {
    throw 'The startup checker requires Windows.'
}

function Assert-PeSubsystem([string] $Path, [uint16] $Expected) {
    # The subsystem is at offset 68 in both PE32 and PE32+ optional headers.
    $bytes = [IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -lt 64 -or [BitConverter]::ToUInt16($bytes, 0) -ne 0x5a4d) {
        throw "Invalid DOS header in '$Path'."
    }
    $pe = [BitConverter]::ToInt32($bytes, 60)
    if ($pe -lt 64 -or $pe -gt ($bytes.Length - 24) -or
        [BitConverter]::ToUInt32($bytes, $pe) -ne 0x00004550) {
        throw "Invalid PE header in '$Path'."
    }
    $optional = $pe + 24
    $size = [BitConverter]::ToUInt16($bytes, $pe + 20)
    if ($size -lt 70 -or $size -gt ($bytes.Length - $optional)) {
        throw "Invalid PE optional header length in '$Path'."
    }
    $magic = [BitConverter]::ToUInt16($bytes, $optional)
    if (($magic -ne 0x010b -and $magic -ne 0x020b) -or
        ($magic -eq 0x010b -and $size -lt 96) -or
        ($magic -eq 0x020b -and $size -lt 112)) {
        throw "Invalid PE optional header format in '$Path'."
    }
    $actual = [BitConverter]::ToUInt16($bytes, $optional + 68)
    if ($actual -ne $Expected) {
        throw "W01: Expected PE subsystem $Expected, got $actual in '$Path'."
    }
}

function New-TestProfile {
    $name = "syncdir-startup-$([guid]::NewGuid())"
    [IO.Directory]::CreateDirectory((Join-Path ([IO.Path]::GetTempPath()) $name)).FullName
}

function Invoke-TestProcess(
    [string] $Exe, [string[]] $Arguments, [string] $Profile,
    [bool] $CaptureOut = $true, [bool] $CaptureErr = $true,
    [string] $PipelineExe = ''
) {
    $startInfo = [Diagnostics.ProcessStartInfo]::new($Exe)
    $startInfo.UseShellExecute = $false
    $startInfo.RedirectStandardOutput = $CaptureOut
    $startInfo.RedirectStandardError = $CaptureErr
    if ($CaptureOut) { $startInfo.StandardOutputEncoding = [Text.Encoding]::UTF8 }
    if ($CaptureErr) { $startInfo.StandardErrorEncoding = [Text.Encoding]::UTF8 }
    $startInfo.Environment['APPDATA'] = $Profile
    $startInfo.Environment['RUST_LOG'] = 'info'
    if ($PipelineExe) { $startInfo.Environment['SYNCDIR_TEST_EXE'] = $PipelineExe }
    foreach ($argument in $Arguments) { $startInfo.ArgumentList.Add($argument) }

    $child = [Diagnostics.Process]::Start($startInfo)
    try {
        $stdout = if ($CaptureOut) { $child.StandardOutput.ReadToEndAsync() }
        $stderr = if ($CaptureErr) { $child.StandardError.ReadToEndAsync() }
        if (-not $child.WaitForExit(15000)) {
            throw "Process did not exit in 15 seconds ($($Arguments -join ' '))."
        }
        $tasks = [Threading.Tasks.Task[]] @(foreach ($task in @($stdout, $stderr)) {
            if ($null -ne $task) { $task }
        })
        if (-not [Threading.Tasks.Task]::WaitAll($tasks, 5000)) {
            throw 'Timed out reading child output.'
        }
        [pscustomobject] @{
            Code = $child.ExitCode
            Out = if ($CaptureOut) { $stdout.Result }
            Err = if ($CaptureErr) { $stderr.Result }
        }
    } finally {
        if (-not $child.HasExited) {
            $child.Kill($true)
            $null = $child.WaitForExit(5000)
        }
        $child.Dispose()
    }
}

function Assert-EmptyProfile([string] $Profile, [string] $Test) {
    if (Get-ChildItem -LiteralPath $Profile -Force) {
        throw "${Test}: CLI touched the test profile."
    }
}

function Test-Cli([string] $Exe, [string] $Version, [switch] $CaptureOnly) {
    $expectedHelp = $null
    foreach ($arg in @('--help', '-h', '--version', '-v')) {
        $profile = New-TestProfile
        try {
            $result = Invoke-TestProcess $Exe @($arg) $profile
            if ($result.Code -ne 0 -or $result.Err) {
                throw "W02: Bad exit status or nonempty stderr for $arg."
            }
            if ($arg -in '--help', '-h') {
                if ($result.Out -cnotmatch ('^syncdir v' + [regex]::Escape($Version) + ' .+synchronization daemon\r?\n') -or
                    $result.Out -cnotmatch '(?m)^USAGE:\r?$' -or
                    $result.Out -cnotmatch '(?m)^    --unregister-startup ' -or
                    ($null -ne $expectedHelp -and $result.Out -cne $expectedHelp)) {
                    throw "W02: Unexpected help output for $arg."
                }
                $expectedHelp = $result.Out
            } elseif ($result.Out -cnotmatch ('^syncdir ' + [regex]::Escape($Version) + ' ' +
                    [regex]::Escape('(c) 2026 Wendell Saligan') + '\r?\n\z')) {
                throw "W02: Unexpected version output for $arg."
            }
            Assert-EmptyProfile $profile 'W02'
        } finally {
            Remove-Item -LiteralPath $profile -Recurse -Force
        }
    }

    if ($CaptureOnly) { return }

    foreach ($mode in @('stdout', 'stderr', 'pipeline')) {
        $profile = New-TestProfile
        try {
            if ($mode -eq 'stdout') {
                $result = Invoke-TestProcess $Exe @('--help') $profile $true $false
                if ($result.Out -cne $expectedHelp) { throw 'W03: stdout-only help changed.' }
            } elseif ($mode -eq 'stderr') {
                $result = Invoke-TestProcess $Exe @('--help') $profile $false $true
                if ($result.Err) { throw 'W03: help leaked to captured stderr.' }
                $blockedAppData = Join-Path $profile 'blocked-appdata'
                Set-Content -LiteralPath $blockedAppData -Value 'a regular file occupies the APPDATA path'
                try {
                    $failure = Invoke-TestProcess $Exe @('--autostart') $blockedAppData $false $true
                    if ($failure.Code -ne 1 -or $failure.Err -notmatch 'Could not create the syncdir application directory') {
                        throw 'W03: Expected failure in redirected stderr.'
                    }
                } finally {
                    Remove-Item -LiteralPath $blockedAppData -Force
                }
            } else {
                $pipeline = '[Console]::OutputEncoding = [Text.Encoding]::UTF8; ' +
                    '& $env:SYNCDIR_TEST_EXE --help | ForEach-Object { $_ }; exit $LASTEXITCODE'
                $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($pipeline))
                $shell = Join-Path $PSHOME 'pwsh.exe'
                $result = Invoke-TestProcess $shell @('-NoProfile', '-NonInteractive', '-EncodedCommand', $encoded) `
                    $profile $true $true $Exe
                if ($result.Err -or
                    ($result.Out -replace '\r\n', "`n") -cne ($expectedHelp -replace '\r\n', "`n")) {
                    throw 'W03: Pipelined help changed.'
                }
            }
            if ($result.Code -ne 0) { throw "W03: Unexpected exit status for $mode." }
            Assert-EmptyProfile $profile 'W03'
        } finally {
            Remove-Item -LiteralPath $profile -Recurse -Force
        }
    }
}

function Test-InstanceRouting([string] $Exe, [string] $Version) {
    $created = $false
    $existing = [Threading.Mutex]::new($false, 'Local\syncdir_single_instance', [ref] $created)
    try {
        if (-not $created) { throw 'W04: Run startup checks in a session without a running syncdir.' }
        Test-Cli $Exe $Version -CaptureOnly
        $profile = New-TestProfile
        try {
            $result = Invoke-TestProcess $Exe @() $profile
            if ($result.Code -ne 0 -or $result.Out -or $result.Err -notmatch 'already running') {
                throw 'W04: Duplicate daemon launch did not exit cleanly.'
            }
            Assert-EmptyProfile $profile 'W04'
        } finally {
            Remove-Item -LiteralPath $profile -Recurse -Force
        }
    } finally {
        $existing.Dispose()
    }
}

function Test-Autostart([string] $Exe) {
    foreach ($invalid in @($false, $true)) {
        $profile = New-TestProfile
        try {
            $appDir = Join-Path $profile 'syncdir'
            $config = Join-Path $appDir 'config.toml'
            if ($invalid) {
                $null = [IO.Directory]::CreateDirectory($appDir)
                Set-Content -LiteralPath $config -Value 'source_dir = ['
            }
            $result = Invoke-TestProcess $Exe @('--autostart') $profile
            $expectedCode = [int] $invalid
            if ($result.Code -ne $expectedCode -or $result.Out -or $result.Err -or
                -not (Test-Path -LiteralPath $config -PathType Leaf)) {
                throw "W06: Unexpected exit, output or config state (invalid=$invalid)."
            }
            $log = Get-ChildItem -LiteralPath (Join-Path $appDir 'logs') -Filter 'syncdir.log*' |
                Get-Content -Raw
            if ($log -notmatch 'Trigger: Windows Auto-Start' -or
                ($invalid -and $log -notmatch 'configuration file') -or
                (-not $invalid -and ($log -notmatch 'edit .*configuration file' -or
                    (Get-Content -Raw -LiteralPath $config) -notmatch 'syncdir Configuration File'))) {
                throw "W06: Expected autostart diagnostic missing (invalid=$invalid)."
            }
        } finally {
            Remove-Item -LiteralPath $profile -Recurse -Force
        }
    }
}

$manifest = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '../Cargo.toml')
if ($manifest -notmatch '(?m)^version\s*=\s*"([^"]+)"') {
    throw 'Unable to read the syncdir package version.'
}
$version = $Matches[1]

if ($PSCmdlet.ParameterSetName -eq 'Package') {
    $archive = (Get-Item -LiteralPath $ZipPath).FullName
    $checksum = (Get-Content -Raw -LiteralPath "$archive.sha256").Trim()
    $hash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($checksum -cne "$hash  $([IO.Path]::GetFileName($archive))") {
        throw 'W10: ZIP checksum or filename does not match.'
    }
    $extracted = New-TestProfile
    try {
        Expand-Archive -LiteralPath $archive -DestinationPath $extracted
        $exe = Join-Path $extracted 'syncdir.exe'
        Assert-PeSubsystem $exe 2
        Test-Cli $exe $version -CaptureOnly
    } finally {
        Remove-Item -LiteralPath $extracted -Recurse -Force
    }
    Write-Output 'W10 packaged executable and checksum passed.'
} else {
    $exe = (Get-Item -LiteralPath $ReleaseExe).FullName
    Assert-PeSubsystem $exe 2
    if ($DebugExe) {
        $debug = (Get-Item -LiteralPath $DebugExe).FullName
        Assert-PeSubsystem $debug 3
        Test-Cli $debug $version -CaptureOnly
    }
    Test-Cli $exe $version
    Test-InstanceRouting $exe $version
    Test-Autostart $exe
    Write-Output 'W01, W02, W03, W04 and W06 Windows startup checks passed.'
}
