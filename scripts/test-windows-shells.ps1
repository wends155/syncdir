#requires -Version 7.0
param(
    [Parameter(Mandatory)] [string] $Exe,
    [Parameter(Mandatory)] [string] $EvidenceDir
)

$ErrorActionPreference = 'Stop'
$exePath = (Get-Item -LiteralPath $Exe).FullName
$root = [IO.Directory]::CreateTempSubdirectory('syncdir shells ').FullName
$results = [IO.Directory]::CreateDirectory($EvidenceDir).FullName
$manifest = Get-Content -Raw -LiteralPath "$PSScriptRoot/../Cargo.toml"
if ($manifest -notmatch '(?m)^version\s*=\s*"([^"]+)"') { throw 'Missing version' }
$version = $Matches[1]

try {
    $appDataPath = [IO.Directory]::CreateDirectory("$root/profile").FullName
    # A batch file waits for GUI programs even when interactive cmd returns early.
    Set-Content "$root/check.cmd" -Encoding ascii -Value @'
@echo off
"%CHECK_EXE%" %CHECK_ARG% 1>"%CHECK_OUT%" 2>"%CHECK_ERR%"
exit /b %errorlevel%
'@
    Set-Content "$root/check.ps1" -Encoding ascii -Value @'
$ErrorActionPreference = 'Stop'
$p = Start-Process -FilePath $env:CHECK_EXE -ArgumentList $env:CHECK_ARG -Wait -PassThru `
    -RedirectStandardOutput $env:CHECK_OUT -RedirectStandardError $env:CHECK_ERR
exit $p.ExitCode
'@
    $reference = @{}
    foreach ($shell in 'cmd.exe', 'powershell.exe', 'pwsh.exe') {
        foreach ($flag in '--version', '--help') {
            $label = "$shell$flag"
            $info = [Diagnostics.ProcessStartInfo]::new($shell)
            $info.WorkingDirectory = $root
            $info.UseShellExecute = $false
            $arguments = if ($shell -eq 'cmd.exe') {
                '/d', '/c', 'check.cmd'
            } else {
                '-NoProfile', '-NonInteractive', '-File', 'check.ps1'
            }
            foreach ($arg in $arguments) { $info.ArgumentList.Add($arg) }
            $info.Environment['APPDATA'] = $appDataPath
            $info.Environment['CHECK_EXE'] = $exePath
            $info.Environment['CHECK_ARG'] = $flag
            $info.Environment['CHECK_OUT'] = "$results/$label.stdout.txt"
            $info.Environment['CHECK_ERR'] = "$results/$label.stderr.txt"
            $child = [Diagnostics.Process]::Start($info)
            try {
                if (!$child.WaitForExit(30000)) {
                    $child.Kill($true)
                    throw "$label timed out"
                }
                $output = [IO.File]::ReadAllText($info.Environment['CHECK_OUT'])
                $errorText = [IO.File]::ReadAllText($info.Environment['CHECK_ERR'])
                $pattern = if ($flag -eq '--help') { '^syncdir v' } else { '^syncdir ' }
                $pattern += [regex]::Escape($version) + '\s'
                if ($child.ExitCode -ne 0 -or $errorText -or $output -cnotmatch $pattern -or
                    ($flag -eq '--help' -and $output -notmatch '--unregister-startup') -or
                    (Get-ChildItem -Force -LiteralPath $appDataPath)) {
                    throw "$label unexpected status ($($child.ExitCode)), streams or profile change"
                }
                $digest = (Get-FileHash -LiteralPath $info.Environment['CHECK_OUT']).Hash
                if ($shell -eq 'cmd.exe') {
                    $reference[$flag] = $digest
                } elseif ($reference[$flag] -ne $digest) {
                    throw "$label output differs from CMD byte for byte"
                }
                Write-Host "PASS $label (exit 0, redirected output, empty stderr)"
            } finally { $child.Dispose() }
        }
    }
} finally { Remove-Item -LiteralPath $root -Recurse -Force }
