#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Exe,
    [Parameter(Mandatory)] [string] $EvidenceDir,
    [string] $PreviousExe
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'The desktop checker requires Windows.' }

Add-Type -TypeDefinition @'
using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Threading.Tasks;

public static class SyncdirDesktop {
    private delegate bool EnumProc(IntPtr hwnd, IntPtr data);

    [StructLayout(LayoutKind.Sequential)]
    public struct Rect { public int Left, Top, Right, Bottom; }

    [StructLayout(LayoutKind.Sequential)]
    private struct BitmapInfo {
        public uint Size;
        public int Width, Height;
        public ushort Planes, BitCount;
        public uint Compression, SizeImage;
        public int XPelsPerMeter, YPelsPerMeter;
        public uint ColorsUsed, ColorsImportant;
    }

    public sealed class Window {
        public IntPtr Handle { get; set; }
        public uint ProcessId { get; set; }
        public string ClassName { get; set; }
        public string Title { get; set; }
        public bool Visible { get; set; }
    }

    [DllImport("user32.dll")] private static extern bool EnumWindows(EnumProc callback, IntPtr data);
    [DllImport("user32.dll")] private static extern bool EnumChildWindows(IntPtr hwnd, EnumProc callback, IntPtr data);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint processId);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetClassName(IntPtr hwnd, StringBuilder name, int capacity);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int capacity);
    [DllImport("user32.dll")] private static extern IntPtr GetDlgItem(IntPtr hwnd, int id);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out Rect rect);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern bool PostMessage(IntPtr hwnd, uint message, UIntPtr wparam, IntPtr lparam);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr SendMessageTimeout(IntPtr hwnd, uint msg, UIntPtr wparam, IntPtr lparam, uint flags, uint timeout, out UIntPtr result);
    [DllImport("user32.dll", EntryPoint = "SendMessageTimeoutW", CharSet = CharSet.Unicode)] private static extern IntPtr SendTextMessage(IntPtr hwnd, uint msg, UIntPtr wparam, StringBuilder text, uint flags, uint timeout, out UIntPtr result);
    [DllImport("user32.dll")] private static extern int GetMenuItemCount(IntPtr menu);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetMenuString(IntPtr menu, uint item, StringBuilder text, int max, uint flags);
    [DllImport("user32.dll")] private static extern uint GetMenuItemID(IntPtr menu, int pos);
    [DllImport("user32.dll")] private static extern bool PrintWindow(IntPtr hwnd, IntPtr dc, uint flags);
    [DllImport("gdi32.dll")] private static extern IntPtr CreateCompatibleDC(IntPtr dc);
    [DllImport("gdi32.dll")] private static extern IntPtr CreateDIBSection(IntPtr dc, ref BitmapInfo info, uint usage, out IntPtr bits, IntPtr section, uint offset);
    [DllImport("gdi32.dll")] private static extern IntPtr SelectObject(IntPtr dc, IntPtr obj);
    [DllImport("gdi32.dll")] private static extern bool DeleteObject(IntPtr obj);
    [DllImport("gdi32.dll")] private static extern bool DeleteDC(IntPtr dc);
    [DllImport("gdi32.dll")] private static extern bool GdiFlush();

    private static string ClassOf(IntPtr hwnd) {
        var name = new StringBuilder(256);
        GetClassName(hwnd, name, name.Capacity);
        return name.ToString();
    }

    public static Window[] Windows() {
        var windows = new List<Window>();
        EnumWindows((hwnd, unused) => {
            GetWindowThreadProcessId(hwnd, out uint processId);
            var text = new StringBuilder(256);
            GetWindowText(hwnd, text, text.Capacity);
            windows.Add(new Window {
                Handle = hwnd, ProcessId = processId, ClassName = ClassOf(hwnd),
                Title = text.ToString(), Visible = IsWindowVisible(hwnd)
            });
            return true;
        }, IntPtr.Zero);
        return windows.ToArray();
    }

    public static string DialogText(IntPtr hwnd) {
        var messages = new List<string>();
        EnumChildWindows(hwnd, (control, unused) => {
            if (ClassOf(control) == "Static") {
                var text = new StringBuilder(4096);
                const uint WM_GETTEXT = 0x000D, SMTO_ABORTIFHUNG = 0x0002;
                if (SendTextMessage(control, WM_GETTEXT, (UIntPtr)(uint)text.Capacity, text, SMTO_ABORTIFHUNG, 500, out _) != IntPtr.Zero && text.Length != 0) {
                    messages.Add(text.ToString());
                }
            }
            return true;
        }, IntPtr.Zero);
        return string.Join("\n", messages);
    }

    public static byte[] CaptureDialog(Window window) {
        // PrintWindow is synchronous. Its worker owns the DC and bitmap even if
        // the caller has moved on after a target process stops responding.
        var task = Task.Run(() => RenderDialog(window));
        return task.Wait(3000) ? task.Result : null;
    }

    private static byte[] RenderDialog(Window window) {
        GetWindowThreadProcessId(window.Handle, out uint processId);
        if (processId != window.ProcessId || ClassOf(window.Handle) != "#32770"
            || !GetWindowRect(window.Handle, out Rect rect)) return null;
        int width = rect.Right - rect.Left, height = rect.Bottom - rect.Top;
        if (width <= 0 || height <= 0 || width > 1920 || height > 1080) return null;
        var info = new BitmapInfo {
            Size = 40, Width = width, Height = height, Planes = 1, BitCount = 32,
            SizeImage = (uint)(4 * width * height)
        };
        IntPtr dc = CreateCompatibleDC(IntPtr.Zero);
        if (dc == IntPtr.Zero) return null;
        IntPtr bitmap = IntPtr.Zero, previous = IntPtr.Zero;
        try {
            bitmap = CreateDIBSection(dc, ref info, 0, out IntPtr bits, IntPtr.Zero, 0);
            if (bitmap == IntPtr.Zero || bits == IntPtr.Zero) return null;
            previous = SelectObject(dc, bitmap);
            if (previous == IntPtr.Zero || previous == (IntPtr)(-1)) return null;
            if (!PrintWindow(window.Handle, dc, 2) && !PrintWindow(window.Handle, dc, 0)) return null;
            GdiFlush();

            var image = new byte[54 + info.SizeImage];
            Marshal.Copy(bits, image, 54, (int)info.SizeImage);
            bool varied = false;
            for (int i = 58; i < image.Length && !varied; i += 4) {
                varied = image[i] != image[54] || image[i + 1] != image[55] || image[i + 2] != image[56];
            }
            if (!varied) return null;
            using (var header = new BinaryWriter(new MemoryStream(image))) {
                header.Write((ushort)0x4d42); // BM
                header.Write(image.Length);
                header.Write(0);
                header.Write(54);
                header.Write(info.Size);
                header.Write(width);
                header.Write(height);
                header.Write(info.Planes);
                header.Write(info.BitCount);
                header.Write(info.Compression);
                header.Write(info.SizeImage);
            }
            return image;
        } finally {
            if (previous != IntPtr.Zero && previous != (IntPtr)(-1)) SelectObject(dc, previous);
            if (bitmap != IntPtr.Zero) DeleteObject(bitmap);
            DeleteDC(dc);
        }
    }

    private static bool IsSameDialog(Window window) {
        GetWindowThreadProcessId(window.Handle, out uint processId);
        var title = new StringBuilder(256);
        GetWindowText(window.Handle, title, title.Capacity);
        return processId == window.ProcessId && ClassOf(window.Handle) == "#32770"
            && title.ToString() == window.Title;
    }

    public static bool SendDialogOk(Window window) {
        if (!IsSameDialog(window)) return false;
        IntPtr button = GetDlgItem(window.Handle, 1); // IDOK
        if (button == IntPtr.Zero || ClassOf(button) != "Button") return false;
        GetWindowThreadProcessId(button, out uint processId);
        return processId == window.ProcessId && PostMessage(button, 0x00F5, UIntPtr.Zero, IntPtr.Zero); // BM_CLICK
    }

    public static bool CloseDialog(Window window) {
        return IsSameDialog(window) && PostMessage(window.Handle, 0x0010, UIntPtr.Zero, IntPtr.Zero); // WM_CLOSE
    }

    public static bool SendMenuCommand(Window window, uint command) {
        GetWindowThreadProcessId(window.Handle, out uint processId);
        return processId == window.ProcessId && ClassOf(window.Handle) == "tray_icon_app"
            && command > 0 && command <= ushort.MaxValue
            && PostMessage(window.Handle, 0x0111, (UIntPtr)command, IntPtr.Zero);
    }

    public static bool ShowTrayMenu(Window window) {
        GetWindowThreadProcessId(window.Handle, out uint processId);
        // tray-icon 0.14.x's notification callback and WM_RBUTTONDOWN.
        return processId == window.ProcessId && ClassOf(window.Handle) == "tray_icon_app"
            && PostMessage(window.Handle, 6002, UIntPtr.Zero, (IntPtr)0x0204);
    }

    public static uint FindPopupCommand(Window window, string label) {
        GetWindowThreadProcessId(window.Handle, out uint processId);
        if (processId != window.ProcessId || ClassOf(window.Handle) != "#32768") return 0;
        // Win32 menu windows return their HMENU in response to MN_GETHMENU.
        const uint MN_GETHMENU = 0x01E1, SMTO_ABORTIFHUNG = 0x0002, MF_BYPOSITION = 0x0400;
        if (SendMessageTimeout(window.Handle, MN_GETHMENU, UIntPtr.Zero, IntPtr.Zero, SMTO_ABORTIFHUNG, 500, out UIntPtr value) == IntPtr.Zero) return 0;
        var menu = (IntPtr)unchecked((long)value.ToUInt64());
        for (int i = 0; i < GetMenuItemCount(menu); i++) {
            var text = new StringBuilder(256);
            GetMenuString(menu, (uint)i, text, text.Capacity, MF_BYPOSITION);
            if (text.ToString() == label) {
                uint id = GetMenuItemID(menu, i);
                return id <= ushort.MaxValue ? id : 0;
            }
        }
        return 0;
    }

    public static void DismissPopup(Window window) {
        GetWindowThreadProcessId(window.Handle, out uint processId);
        if (processId == window.ProcessId && ClassOf(window.Handle) == "#32768") {
            PostMessage(window.Handle, 0x0100, (UIntPtr)0x1B, IntPtr.Zero); // Escape
        }
    }

    public sealed class ConsoleEvent {
        public DateTime Utc { get; set; }
        public uint OwnerProcessId { get; set; }
        public string ClassName { get; set; }
        public string Event { get; set; }
    }

    public sealed class ConsoleMonitor : IDisposable {
        private delegate void WinEventProc(IntPtr hook, uint kind, IntPtr hwnd, int objectId, int childId, uint threadId, uint elapsed);
        [StructLayout(LayoutKind.Sequential)]
        private struct Msg {
            public IntPtr hwnd;
            public uint message;
            public UIntPtr wparam;
            public IntPtr lparam;
            public uint time;
            public int x, y;
            public uint reserved;
        }

        [DllImport("user32.dll")] private static extern IntPtr SetWinEventHook(uint first, uint last, IntPtr module, WinEventProc callback, uint process, uint thread, uint flags);
        [DllImport("user32.dll")] private static extern bool UnhookWinEvent(IntPtr hook);
        [DllImport("user32.dll")] private static extern int GetMessage(out Msg msg, IntPtr hwnd, uint first, uint last);
        [DllImport("user32.dll")] private static extern bool PeekMessage(out Msg msg, IntPtr hwnd, uint first, uint last, uint mode);
        [DllImport("user32.dll")] private static extern bool PostThreadMessage(uint threadId, uint msg, UIntPtr wparam, IntPtr lparam);
        [DllImport("kernel32.dll")] private static extern uint GetCurrentThreadId();

        private readonly ConcurrentQueue<ConsoleEvent> events = new ConcurrentQueue<ConsoleEvent>();
        private readonly ManualResetEventSlim ready = new ManualResetEventSlim(false);
        private readonly Thread thread;
        private readonly WinEventProc callback;
        private uint threadId;
        private bool installed;

        public ConsoleMonitor() {
            callback = OnWindowEvent;
            thread = new Thread(Run) { IsBackground = true };
            thread.Start();
            if (!ready.Wait(5000) || !installed) {
                Dispose();
                throw new InvalidOperationException("Could not install the desktop console event hook.");
            }
        }

        private void Run() {
            threadId = GetCurrentThreadId();
            PeekMessage(out _, IntPtr.Zero, 0, 0, 0); // Create the thread's queue.
            IntPtr hook = SetWinEventHook(0x8000, 0x8002, IntPtr.Zero, callback, 0, 0, 2);
            installed = hook != IntPtr.Zero;
            ready.Set();
            if (!installed) return;
            try {
                while (GetMessage(out _, IntPtr.Zero, 0, 0) > 0) { }
            } finally {
                UnhookWinEvent(hook);
            }
        }

        private void OnWindowEvent(IntPtr hook, uint kind, IntPtr hwnd, int objectId, int childId, uint threadId, uint elapsed) {
            if (objectId != 0 || childId != 0 || kind == 0x8001) return;
            string name = ClassOf(hwnd);
            if (name != "ConsoleWindowClass" && name != "CASCADIA_HOSTING_WINDOW_CLASS") return;
            GetWindowThreadProcessId(hwnd, out uint owner);
            events.Enqueue(new ConsoleEvent {
                Utc = DateTime.UtcNow, OwnerProcessId = owner, ClassName = name,
                Event = kind == 0x8000 ? "created" : "shown"
            });
        }

        public ConsoleEvent[] Snapshot() { return events.ToArray(); }

        public void Dispose() {
            if (thread.IsAlive && threadId != 0) {
                PostThreadMessage(threadId, 0x0012, UIntPtr.Zero, IntPtr.Zero);
                thread.Join(5000);
            }
            if (!thread.IsAlive) ready.Dispose();
        }
    }
}
'@

$exePath = (Get-Item -LiteralPath $Exe).FullName
$previousPath = if ($PreviousExe) { (Get-Item -LiteralPath $PreviousExe).FullName }
$evidencePath = [IO.Directory]::CreateDirectory([IO.Path]::GetFullPath($EvidenceDir)).FullName
$fixture = Join-Path ([IO.Path]::GetTempPath()) "syncdir-desktop-$([guid]::NewGuid())"
$runDir = Join-Path $fixture 'Bureau données'
$profile = Join-Path $fixture 'profile'
$loginProfile = Join-Path $fixture 'login-profile'
$appDir = Join-Path $profile 'syncdir'
$config = Join-Path $appDir 'config.toml'
$stagedExe = Join-Path $runDir 'syncdir.exe'
$processes = [Collections.Generic.List[Diagnostics.Process]]::new()
$records = [Collections.Generic.List[object]]::new()
$summary = [ordered] @{
    Windows = [Environment]::OSVersion.Version.ToString()
    PowerShell = $PSVersionTable.PSVersion.ToString()
    SessionId = [Diagnostics.Process]::GetCurrentProcess().SessionId
    Invocation = 'Direct Win32 subprocess. Sign-in uses the real --autostart launch mode.'
    ReleaseSHA256 = (Get-FileHash -LiteralPath $exePath -Algorithm SHA256).Hash
    TaskbarPresent = $false
    Limits = @(
        'The Windows desktop host does not exercise Explorer launch, sign-out or sign-in.',
        'No registry registration is changed. Tray commands target the tested process window.',
        'WinEvent monitoring observes console window events on the runner desktop. Event ownership belongs to the console host.'
    )
}

function Add-Record([string] $Test, [string] $Result, [string] $Details = '') {
    $records.Add([pscustomobject] @{
        TimeUtc = [DateTime]::UtcNow
        Test = $Test
        Result = $Result
        Details = $Details.Replace($fixture, '<temporary-profile>')
    })
    if ($Details) { Write-Host "$Test — $Result ($($Details.Replace($fixture, '<temporary-profile>')))" }
    else { Write-Host "$Test — $Result" }
}

function Wait-For([string] $Description, [scriptblock] $Check, [int] $Seconds = 15) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        $value = & $Check
        if ($value) { return $value }
        Start-Sleep -Milliseconds 100
    } while ($timer.Elapsed.TotalSeconds -lt $Seconds)
    throw "Timed out waiting for $Description."
}

function Start-TestApp([string] $AppData, [string[]] $Options = @(), [switch] $Capture) {
    $start = [Diagnostics.ProcessStartInfo]::new($stagedExe)
    $start.UseShellExecute = $false
    $start.Environment['APPDATA'] = $AppData
    $start.Environment['RUST_LOG'] = 'info,syncdir::tray=debug'
    foreach ($option in $Options) { $start.ArgumentList.Add($option) }
    $start.RedirectStandardOutput = [bool] $Capture
    $start.RedirectStandardError = [bool] $Capture
    $child = [Diagnostics.Process]::Start($start)
    $processes.Add($child)
    if ($Capture) {
        $null = $child.StandardOutput.ReadToEndAsync()
        $null = $child.StandardError.ReadToEndAsync()
    }
    $child
}

function Get-TestApps {
    foreach ($candidate in [Diagnostics.Process]::GetProcessesByName('syncdir')) {
        $keep = $false
        try {
            $module = if (-not $candidate.HasExited) { $candidate.MainModule }
            if ($module -and $module.FileName -ieq $stagedExe) {
                # Retain a process handle so the exit code survives its shutdown.
                $null = $candidate.Handle
                $keep = $true
                $candidate
            }
        } catch [System.ComponentModel.Win32Exception], [InvalidOperationException] {
            # The process can disappear during the snapshot, or belong to another user.
        } finally {
            if (-not $keep) { $candidate.Dispose() }
        }
    }
}

function Wait-Exit([Diagnostics.Process] $Process, [int] $Code, [switch] $NoDialog) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while (-not $Process.WaitForExit(100)) {
        if ($NoDialog -and ([SyncdirDesktop]::Windows() | Where-Object {
            $_.ProcessId -eq $Process.Id -and $_.ClassName -eq '#32770'
        })) {
            throw "Process $($Process.Id) created an unexpected dialog."
        }
        if ($timer.Elapsed.TotalSeconds -ge 15) { throw "Process $($Process.Id) did not exit." }
    }
    if ($Process.ExitCode -ne $Code) {
        throw "Process $($Process.Id) exited $($Process.ExitCode), expected $Code."
    }
}

function Stop-TestProcess([Diagnostics.Process] $Process) {
    try {
        if (-not $Process.HasExited) {
            $Process.Kill()
            if (-not $Process.WaitForExit(5000)) {
                Add-Record 'Fixture process cleanup' 'Unavailable' "Process $($Process.Id) did not exit after termination."
            }
        }
    } catch [InvalidOperationException] {
        # A replacement or teardown may race this cleanup.
    } catch {
        Add-Record 'Fixture process cleanup' 'Unavailable' $_.Exception.Message
    } finally { $Process.Dispose() }
}

function Get-TestLog([string] $AppData = $profile) {
    $logDir = Join-Path $AppData 'syncdir/logs'
    if (Test-Path -LiteralPath $logDir -PathType Container) {
        (Get-ChildItem -LiteralPath $logDir -Filter 'syncdir.log*' -File |
            Sort-Object Name | Get-Content -Raw) -join "`n"
    } else { '' }
}

function Export-TestLog([string] $AppData, [string] $Name) {
    $markers = 'Trigger: |Tray menu ready|Created a configuration file at:|' +
        'Could not read or parse the configuration file at:|Configuration reload failed|' +
        'Configuration validated successfully|Restarting syncdir daemon|daemon shut down cleanly'
    $lines = @(foreach ($line in ((Get-TestLog $AppData) -split '\r?\n')) {
        if ($line -match $markers) {
            $line.Replace($fixture, '<temporary-profile>') -replace '\s+error=.*$', ''
        }
    })
    if ($lines.Count -gt 0) {
        [IO.File]::WriteAllLines((Join-Path $evidencePath "$Name.log"), [string[]] $lines)
    }
}

function Save-Dialog([SyncdirDesktop+Window] $Window, [string] $Name) {
    try {
        $image = [SyncdirDesktop]::CaptureDialog($Window)
        if ($null -eq $image) { throw 'PrintWindow did not return a usable capture for this dialog.' }
        [IO.File]::WriteAllBytes((Join-Path $evidencePath "$Name.bmp"), $image)
    } catch {
        Add-Record "$Name screenshot" 'Unavailable' $_.Exception.Message
    }
}

function Test-Dialog([Diagnostics.Process] $Process, [string] $Title, [string] $Name, [string[]] $Expected) {
    $window = Wait-For "$Name dialog" {
        if ($Process.HasExited) { throw "Process exited before the $Name dialog appeared." }
        $dialogs = @([SyncdirDesktop]::Windows() | Where-Object {
            $_.ProcessId -eq $Process.Id -and $_.ClassName -eq '#32770' -and $_.Visible
        })
        if ($dialogs.Count -gt 1) { throw "More than one visible dialog appeared for $Name." }
        if ($dialogs.Count -eq 1 -and $dialogs[0].Title -ceq $Title) { $dialogs[0] }
    }
    $body = Wait-For "$Name dialog text" {
        $text = [SyncdirDesktop]::DialogText($window.Handle)
        if ($text) { $text }
    }
    foreach ($fragment in $Expected) {
        if (-not $body.Contains($fragment, [StringComparison]::OrdinalIgnoreCase)) {
            throw "$Name dialog did not include its expected instruction."
        }
    }
    if ($body.Contains('private-fixture-value')) { throw "$Name dialog disclosed raw configuration." }
    [IO.File]::WriteAllText((Join-Path $evidencePath "$Name.txt"), $body.Replace($fixture, '<temporary-profile>'))
    Save-Dialog $window $Name
    $dialogClosed = {
        -not ([SyncdirDesktop]::Windows() | Where-Object {
            $_.ProcessId -eq $Process.Id -and $_.Handle -eq $window.Handle
        })
    }
    $dismissed = $false
    if ([SyncdirDesktop]::SendDialogOk($window)) {
        try {
            $dismissed = Wait-For "$Name button click" $dialogClosed 1
        } catch {
            # BM_CLICK can be ignored on a desktop without an active dialog.
        }
    }
    if (-not $dismissed -and -not (& $dialogClosed)) {
        if (-not [SyncdirDesktop]::CloseDialog($window) -and -not (& $dialogClosed)) {
            throw "Could not close the $Name dialog."
        }
        $null = Wait-For "$Name dialog dismissal" $dialogClosed 5
    }
    Add-Record $Name 'Passed' "Native dialog verified and dismissed for process $($Process.Id)."
}

function Wait-Tray([Diagnostics.Process] $Process) {
    Wait-For "the registered tray window for process $($Process.Id)" {
        if ($Process.HasExited) {
            throw "Process $($Process.Id) exited before creating the tray (code $($Process.ExitCode))."
        }
        $windows = @([SyncdirDesktop]::Windows() | Where-Object {
            $_.ProcessId -eq $Process.Id -and $_.ClassName -eq 'tray_icon_app'
        })
        if ($windows.Count -gt 1) { throw "Process $($Process.Id) has more than one tray window." }
        $windows
    }
}

function Invoke-TrayCommand([Diagnostics.Process] $Process, [ValidateSet('reload', 'exit')] [string] $Action) {
    $tray = Wait-Tray $Process
    $pattern = "\bpid=$($Process.Id)\s+reload_id=(\d+)\s+exit_id=(\d+)\b"
    $match = Wait-For 'the tray menu command IDs' {
        $found = [regex]::Match((Get-TestLog), $pattern)
        if ($found.Success) { $found }
    }
    $reload = [uint32] $match.Groups[1].Value
    $exit = [uint32] $match.Groups[2].Value
    if ($reload -eq 0 -or $exit -eq 0 -or $reload -gt 65535 -or $exit -gt 65535 -or $reload -eq $exit) {
        throw 'The tested process reported invalid tray command IDs.'
    }
    $command = if ($Action -eq 'reload') { $reload } else { $exit }
    if (-not [SyncdirDesktop]::SendMenuCommand($tray, $command)) {
        throw "Could not send tray command '$Action' to process $($Process.Id)."
    }
}

function Stop-TestTray([Diagnostics.Process] $Process) {
    $before = ([regex]::Matches((Get-TestLog), 'syncdir daemon shut down cleanly\.')).Count
    Invoke-TrayCommand $Process 'exit'
    Wait-Exit $Process 0 -NoDialog
    $after = ([regex]::Matches((Get-TestLog), 'syncdir daemon shut down cleanly\.')).Count
    if ($after -ne ($before + 1)) { throw 'Expected the final clean-shutdown log to survive exit.' }
}

function Write-TestConfig([string] $Source, [string] $Destination) {
    $srcToml = $Source.Replace('\', '/')
    $destToml = $Destination.Replace('\', '/')
    [IO.File]::WriteAllText($config, @"
source_dir = "$srcToml"
dest_dir = "$destToml"
debounce_seconds = 1
retry_interval_seconds = 2
propagate_deletions = false
block_sync_threshold_bytes = 10485760
block_size_bytes = 1048576
verify_writes = true
"@)
}

function Test-Sync([string] $Source, [string] $Destination, [string] $Name) {
    $sourceFile = Join-Path $Source "$Name.txt"
    $targetFile = Join-Path $Destination "$Name.txt"
    [IO.File]::WriteAllText($sourceFile, "$Name $([guid]::NewGuid())")
    $hash = (Get-FileHash -LiteralPath $sourceFile -Algorithm SHA256).Hash
    $null = Wait-For "matching fixture '$Name'" {
        if (Test-Path -LiteralPath $targetFile -PathType Leaf) {
            try {
                (Get-FileHash -LiteralPath $targetFile -Algorithm SHA256).Hash -eq $hash
            } catch [IO.IOException] { $false }
        }
    } 30
    # PostMessage returns before the message loop has destroyed the dialog.
    $null = Wait-For "$Name dialog dismissal" {
        -not ([SyncdirDesktop]::Windows() | Where-Object {
            $_.ProcessId -eq $Process.Id -and $_.Handle -eq $window.Handle
        })
    } 5
    Add-Record $Name 'Passed' "Target SHA-256 matched the source ($hash)."
}

$monitor = $null
$releaseEvents = @()
$previousEvents = @()
$fixtureReady = $false
$failure = $null
try {
    try {
        $existing = [Threading.Mutex]::OpenExisting('Local\syncdir_single_instance')
        $existing.Dispose()
        throw 'Run the desktop checker in a session without a running syncdir.'
    } catch [Threading.WaitHandleCannotBeOpenedException] { }

    $null = [IO.Directory]::CreateDirectory($runDir)
    $fixtureReady = $true
    $null = [IO.Directory]::CreateDirectory($profile)
    $null = [IO.Directory]::CreateDirectory($loginProfile)
    [IO.File]::Copy($exePath, $stagedExe)
    $hasTaskbar = [bool] ([SyncdirDesktop]::Windows() | Where-Object ClassName -eq 'Shell_TrayWnd')
    $summary.TaskbarPresent = $hasTaskbar
    $monitor = [SyncdirDesktop+ConsoleMonitor]::new()

    $first = Start-TestApp $profile
    Test-Dialog $first 'syncdir' 'first-run' @($config, 'edit the configuration file', 'start syncdir again')
    Wait-Exit $first 0 -NoDialog
    if (-not (Select-String -LiteralPath $config -SimpleMatch 'syncdir Configuration File' -Quiet)) {
        throw 'First run did not create the configuration template.'
    }
    if ((Get-TestLog) -notmatch 'edit the configuration file') { throw 'Missing first-run log.' }

    [IO.File]::WriteAllText($config, 'source_dir = [private-fixture-value')
    $invalid = Start-TestApp $profile
    Test-Dialog $invalid 'syncdir' 'invalid-config' @($config, 'Check the TOML syntax')
    Wait-Exit $invalid 1 -NoDialog
    if ((Get-TestLog) -notmatch 'Could not read or parse the configuration file') {
        throw 'Missing fatal configuration diagnostic after exit.'
    }

    $loginFirst = Start-TestApp $loginProfile @('--autostart')
    Wait-Exit $loginFirst 0 -NoDialog
    $loginConfig = Join-Path $loginProfile 'syncdir/config.toml'
    if (-not (Test-Path -LiteralPath $loginConfig -PathType Leaf) -or
        (Get-TestLog $loginProfile) -notmatch 'edit the configuration file') {
        throw 'Unattended first run did not create a template and log instructions.'
    }
    [IO.File]::WriteAllText($loginConfig, 'source_dir = [private-fixture-value')
    $loginInvalid = Start-TestApp $loginProfile @('--autostart')
    Wait-Exit $loginInvalid 1 -NoDialog
    if ((Get-TestLog $loginProfile) -notmatch 'Could not read or parse the configuration file' -or
        ([regex]::Matches((Get-TestLog $loginProfile), 'Trigger: Windows Auto-Start')).Count -ne 2) {
        throw 'Unattended diagnostics or trigger are missing.'
    }
    Add-Record 'Unattended setup and invalid config' 'Passed' 'Isolated processes exited with the expected status and log, with no observed dialog.'

    if ($hasTaskbar) {
        $source = [IO.Directory]::CreateDirectory((Join-Path $fixture 'source')).FullName
        $target = [IO.Directory]::CreateDirectory((Join-Path $fixture 'target')).FullName
        Write-TestConfig $source $target
        $daemon = Start-TestApp $profile
        $null = Wait-Tray $daemon
        $duplicate = Start-TestApp $profile
        Wait-Exit $duplicate 0 -NoDialog
        $null = Wait-Tray $daemon
        $running = @(Get-TestApps)
        try {
            if ($running.Count -ne 1 -or $running[0].Id -ne $daemon.Id) {
                throw 'Expected one original daemon after duplicate launch.'
            }
        } finally { foreach ($item in $running) { $item.Dispose() } }
        Add-Record 'Duplicate launch' 'Passed' "One tray window and the original process $($daemon.Id) remained."
        Test-Sync $source $target 'initial-sync'

        [IO.File]::WriteAllText($config, 'source_dir = [private-fixture-value')
        Invoke-TrayCommand $daemon 'reload'
        Test-Dialog $daemon 'Config Reload Error' 'rejected-reload' @('Syncdir is still running', 'Reload Config again')
        if ((Get-TestLog) -notmatch 'Configuration reload failed') { throw 'Missing rejected reload log.' }
        $null = Wait-Tray $daemon
        Test-Sync $source $target 'sync-after-rejected-reload'

        foreach ($index in 1..3) {
            $target = [IO.Directory]::CreateDirectory((Join-Path $fixture "target-$index")).FullName
            Write-TestConfig $source $target
            $oldId = $daemon.Id
            Invoke-TrayCommand $daemon 'reload'
            Wait-Exit $daemon 0 -NoDialog
            $daemon = Wait-For 'one replacement daemon' {
                $replacements = @(Get-TestApps)
                if ($replacements.Count -eq 1 -and $replacements[0].Id -ne $oldId) {
                    $replacements[0]
                } else {
                    foreach ($item in $replacements) { $item.Dispose() }
                }
            }
            $processes.Add($daemon)
            $null = Wait-Tray $daemon
            Add-Record "Reload $index" 'Passed' "Process $oldId exited and process $($daemon.Id) opened one tray window."
            Test-Sync $source $target "sync-after-reload-$index"
        }

        Stop-TestTray $daemon
        Add-Record 'Tray exit after reloads' 'Passed' 'Process returned 0 and flushed the clean-shutdown log.'

        $login = Start-TestApp $profile @('--autostart')
        $null = Wait-Tray $login
        Test-Sync $source $target 'unattended-live-sync'
        Stop-TestTray $login
        if ((Get-TestLog) -notmatch 'Trigger: Windows Auto-Start') { throw 'Missing live sign-in trigger.' }
        Add-Record 'Unattended valid profile' 'Passed' 'Live sync and graceful tray shutdown both succeeded.'
    } else {
        Add-Record 'Live tray, reload, shutdown and rollback' 'Unsupported' 'The hosted session has no Shell_TrayWnd taskbar window.'
    }

    Start-Sleep -Milliseconds 450
    $releaseEvents = @($monitor.Snapshot())
    $monitor.Dispose()
    $monitor = $null
    if ($releaseEvents.Count -gt 0) {
        throw 'Console creation/show events were observed during release testing. Review event timestamps and owners.'
    }
    Add-Record 'Release console events' 'Passed' 'The desktop hook observed no console creation or show events during the test launches.'

    if ($previousPath -and $hasTaskbar) {
        $summary.PreviousSHA256 = (Get-FileHash -LiteralPath $previousPath -Algorithm SHA256).Hash
        $configHash = (Get-FileHash -LiteralPath $config -Algorithm SHA256).Hash
        $caches = @(Get-ChildItem -LiteralPath $appDir -Filter 'sigcache_*.db' -File)
        if ($caches.Count -eq 0) { throw 'No release cache is available for the rollback check.' }
        [IO.File]::Copy($previousPath, $stagedExe, $true)
        $monitor = [SyncdirDesktop+ConsoleMonitor]::new()
        $previous = Start-TestApp $profile -Capture
        $tray = Wait-Tray $previous
        Test-Sync $source $target 'rollback-sync'
        if ((Get-FileHash -LiteralPath $config -Algorithm SHA256).Hash -ne $configHash) {
            throw 'The previous executable modified the configuration during rollback.'
        }
        foreach ($cache in $caches) {
            if (-not (Test-Path -LiteralPath $cache.FullName -PathType Leaf)) {
                throw 'A release cache was missing after rollback.'
            }
        }
        $exitId = 0
        try {
            if ([SyncdirDesktop]::ShowTrayMenu($tray)) {
                $popup = Wait-For 'the previous executable tray menu' {
                    [SyncdirDesktop]::Windows() | Where-Object {
                        $_.ProcessId -eq $previous.Id -and $_.ClassName -eq '#32768' -and $_.Visible
                    } | Select-Object -First 1
                } 4
                $exitId = [SyncdirDesktop]::FindPopupCommand($popup, 'Exit')
                [SyncdirDesktop]::DismissPopup($popup)
            }
        } catch {
            Add-Record 'Previous menu inspection' 'Unavailable' $_.Exception.Message
        }
        if ($exitId -eq 0) {
            Add-Record 'Previous executable tray exit' 'Unavailable' 'The previous menu did not expose a verifiable Exit command. The checker cleaned up its process.'
        } else {
            if (-not [SyncdirDesktop]::SendMenuCommand($tray, $exitId)) {
                throw 'Could not send the previous executable Exit command.'
            }
            Wait-Exit $previous 0 -NoDialog
            Add-Record 'Previous executable tray exit' 'Passed'
        }
        $previousEvents = @($monitor.Snapshot())
        Add-Record 'Previous executable rollback' 'Passed' 'The same path, configuration and cache files supported live sync.'
    } elseif (-not $previousPath) {
        Add-Record 'Previous executable rollback' 'Not run' 'No previous executable was supplied.'
    }
} catch {
    $failure = $_
    Add-Record 'Desktop checker' 'Failed' $_.Exception.Message
} finally {
    if ($null -ne $monitor) {
        if ($summary.Contains('PreviousSHA256')) { $previousEvents = @($monitor.Snapshot()) }
        else { $releaseEvents = @($monitor.Snapshot()) }
        $monitor.Dispose()
    }
    if ($fixtureReady) {
        foreach ($child in $processes) { Stop-TestProcess $child }
        # A reload can race an earlier failure. Rescan only the unique staged path
        # after stopping the original process handles.
        foreach ($attempt in 1..3) {
            Start-Sleep -Milliseconds 100
            foreach ($child in @(Get-TestApps)) { Stop-TestProcess $child }
        }
        try {
            Export-TestLog $profile 'desktop-events'
            Export-TestLog $loginProfile 'unattended-events'
        } catch {
            Add-Record 'Test log evidence' 'Unavailable' $_.Exception.Message
        }
        Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction SilentlyContinue
    }
    $summary.Outcome = if ($failure) { 'Failed' } elseif ($summary.TaskbarPresent) { 'Passed' } else { 'Partial' }
    $summary.Checks = $records.ToArray()
    $summary.ReleaseConsoleEvents = $releaseEvents
    $summary.PreviousConsoleEvents = $previousEvents
    $summary | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $evidencePath 'desktop-results.json') -Encoding utf8
}
if ($failure) { throw $failure }
