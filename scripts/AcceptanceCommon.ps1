#requires -Version 7.0

function Skip-Run([string]$Reason) {
    throw [OperationCanceledException]::new($Reason)
}

function Resolve-BigScreenExe {
    param(
        [string]$Exe,
        [switch]$PreferRepo,
        [switch]$ShortcutOnly
    )
    if ($Exe) { return $Exe }
    $repoExe = Join-Path $PSScriptRoot '..\src-tauri\target\release\bigscreen-tv.exe'
    if ($PreferRepo -and (Test-Path -LiteralPath $repoExe)) {
        return (Resolve-Path -LiteralPath $repoExe).Path
    }
    $shell = New-Object -ComObject WScript.Shell
    $targets = @(@(foreach ($scope in 'DesktopDirectory', 'CommonDesktopDirectory') {
        $link = Join-Path ([Environment]::GetFolderPath($scope)) 'BigScreen TV.lnk'
        if (Test-Path -LiteralPath $link) { $shell.CreateShortcut($link).TargetPath }
    }) | Sort-Object -Unique)
    if ($targets.Count -eq 1 -and ($ShortcutOnly -or (Test-Path -LiteralPath $targets[0]))) {
        return $targets[0]
    }
    if (!$ShortcutOnly -and (Test-Path -LiteralPath $repoExe)) {
        return (Resolve-Path -LiteralPath $repoExe).Path
    }
    throw 'Specify -Exe to resolve missing or ambiguous BigScreen binary'
}

function Ensure-AcceptanceWin32 {
    param([switch]$WithForms)
    if ($WithForms) {
        Add-Type -AssemblyName System.Drawing
        Add-Type -AssemblyName System.Windows.Forms
    }
    if ('AcceptanceWin32' -as [type]) { return }
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
using System.Text;

public static class AcceptanceWin32 {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }

    public delegate bool EnumWindowsProc(IntPtr hwnd, IntPtr lParam);

    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] static extern IntPtr GetThreadDesktop(uint tid);
    [DllImport("user32.dll")] static extern IntPtr OpenInputDesktop(uint f, bool i, uint access);
    [DllImport("user32.dll")] static extern bool CloseDesktop(IntPtr desk);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool GetUserObjectInformation(IntPtr d, int i, StringBuilder b, int n, out int used);
    [DllImport("wtsapi32.dll")] static extern bool WTSQuerySessionInformation(IntPtr server, int id, int info, out IntPtr data, out int bytes);
    [DllImport("wtsapi32.dll")] static extern void WTSFreeMemory(IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr hwnd);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr hwnd, StringBuilder name, int length);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd, StringBuilder name, int capacity);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int w, int h, uint flags);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdcBlt, uint nFlags);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);

    static bool IsDefaultDesktop(IntPtr desk) {
        if (desk == IntPtr.Zero) return false;
        var name = new StringBuilder(128); int used;
        return GetUserObjectInformation(desk, 2, name, 256, out used) && name.ToString() == "Default";
    }

    public static bool Interactive(int session) {
        IntPtr state; int size;
        if (session == 0 || !WTSQuerySessionInformation(IntPtr.Zero, session, 8, out state, out size)) return false;
        try { if (size < 4 || Marshal.ReadInt32(state) != 0) return false; } finally { WTSFreeMemory(state); }
        if (!IsDefaultDesktop(GetThreadDesktop(GetCurrentThreadId()))) return false;
        IntPtr desk = OpenInputDesktop(0, false, 1);
        if (desk == IntPtr.Zero) return false;
        try { return IsDefaultDesktop(desk); } finally { CloseDesktop(desk); }
    }

    public static bool VisibleMain(IntPtr hwnd, uint owner) {
        uint pid; GetWindowThreadProcessId(hwnd, out pid);
        var title = new StringBuilder(128); GetWindowText(hwnd, title, 128);
        return pid == owner && title.ToString() == "BigScreen TV" && IsWindowVisible(hwnd)
            && !IsIconic(hwnd) && GetForegroundWindow() == hwnd;
    }

    public static IntPtr FindVisibleStreamWindow(uint targetPid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((hwnd, lParam) => {
            uint pid;
            GetWindowThreadProcessId(hwnd, out pid);
            if (pid == targetPid && IsWindowVisible(hwnd) && !IsIconic(hwnd)) {
                var windowClass = new StringBuilder(64);
                GetClassName(hwnd, windowClass, windowClass.Capacity);
                RECT r;
                // Exclude the Qt progress dialog and its black loading screen.
                if (windowClass.ToString() == "SDL_app" && GetWindowRect(hwnd, out r)
                    && (r.Right - r.Left) >= 160 && (r.Bottom - r.Top) >= 90) {
                    found = hwnd;
                    return false;
                }
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }
}
"@
}

function Invoke-NodeApi {
    param(
        [int]$Port,
        [string]$Token,
        [string]$Method,
        [string]$Path,
        $Body = $null,
        [int]$TimeoutSec = 30
    )
    $params = @{
        Uri             = "http://127.0.0.1:$Port$Path"
        Method          = $Method
        Headers         = @{ Authorization = "Bearer $Token" }
        TimeoutSec      = $TimeoutSec
        UseBasicParsing = $true
    }
    if ($null -ne $Body) {
        $params.ContentType = 'application/json; charset=utf-8'
        $params.Body = ($Body | ConvertTo-Json -Depth 6 -Compress)
    }
    try {
        return Invoke-RestMethod @params
    } catch {
        $detail = $_.ErrorDetails.Message
        if ($detail) {
            try {
                $parsed = $detail | ConvertFrom-Json
                if ($parsed.error) { $detail = [string]$parsed.error }
            } catch { }
            throw "$Method $Path failed: $detail"
        }
        throw
    }
}

function Capture-WindowFrame {
    param(
        [IntPtr]$Hwnd,
        [object]$Region = $null,
        [string]$OutPath,
        [object]$MarkerColor = $null,
        [Diagnostics.Stopwatch]$Clock = $null
    )
    if ($null -eq $Region) {
        $rect = New-Object AcceptanceWin32+RECT
        if (![AcceptanceWin32]::GetWindowRect($Hwnd, [ref]$rect)) {
            throw 'GetWindowRect failed for Moonlight window'
        }
        $Region = [Drawing.Rectangle]::FromLTRB($rect.Left, $rect.Top, $rect.Right, $rect.Bottom)
    }
    $vs = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $left = [Math]::Max($vs.Left, $Region.Left)
    $top = [Math]::Max($vs.Top, $Region.Top)
    $right = [Math]::Min($vs.Right, $Region.Right)
    $bottom = [Math]::Min($vs.Bottom, $Region.Bottom)
    $w = $right - $left
    $h = $bottom - $top
    if ($w -lt 160 -or $h -lt 90) {
        throw "Moonlight window bounds too small or offscreen: ${w}x${h}"
    }
    $bmp = New-Object System.Drawing.Bitmap($w, $h)
    $gfx = [System.Drawing.Graphics]::FromImage($bmp)
    try {
        $copied = $false
        $lastErr = $null
        for ($attempt = 0; $attempt -lt 4; $attempt++) {
            try {
                $gfx.CopyFromScreen($left, $top, 0, 0, (New-Object System.Drawing.Size($w, $h)))
                $copied = $true
                break
            } catch {
                $lastErr = $_
                Start-Sleep -Milliseconds 500
            }
        }
        if (!$copied) {
            $hdc = $gfx.GetHdc()
            try { $copied = [AcceptanceWin32]::PrintWindow($Hwnd, $hdc, 2) } finally { $gfx.ReleaseHdc($hdc) }
        }
        if (!$copied) {
            if ($lastErr) { throw $lastErr }
            throw 'Failed to capture Moonlight window frame'
        }
        $capturedAtMs = if ($Clock) { $Clock.ElapsedMilliseconds } else { $null }
        $stepX = [Math]::Max(1, [int]($w / 64))
        $stepY = [Math]::Max(1, [int]($h / 36))
        $total = 0; $markerSamples = 0; $nonBlack = 0; $lumaSum = 0.0
        for ($y = 0; $y -lt $h; $y += $stepY) {
            for ($x = 0; $x -lt $w; $x += $stepX) {
                $px = $bmp.GetPixel($x, $y)
                $total++
                if ($null -ne $MarkerColor -and $x -lt $w / 2 -and $y -lt $h / 2 -and
                    [Math]::Abs($px.R - $MarkerColor.R) -lt 32 -and
                    [Math]::Abs($px.G - $MarkerColor.G) -lt 32 -and
                    [Math]::Abs($px.B - $MarkerColor.B) -lt 32) { $markerSamples++ }
                if ([Math]::Max($px.R, [Math]::Max($px.G, $px.B)) -gt 12) { $nonBlack++ }
                $lumaSum += (0.2126 * $px.R + 0.7152 * $px.G + 0.0722 * $px.B)
            }
        }
        if ($OutPath) {
            $parent = Split-Path -Parent $OutPath
            if ($parent -and !(Test-Path -LiteralPath $parent)) {
                New-Item -ItemType Directory -Path $parent -Force | Out-Null
            }
            $bmp.Save($OutPath, [System.Drawing.Imaging.ImageFormat]::Png)
        }
        $result = [ordered]@{}
        if ($null -ne $MarkerColor) { $result.markerSamples = $markerSamples }
        $result.width = $w
        $result.height = $h
        $result.samples = $total
        $result.nonBlackRatio = [Math]::Round(($nonBlack / [Math]::Max(1, $total)), 4)
        $result.meanLuma = [Math]::Round(($lumaSum / [Math]::Max(1, $total)), 2)
        if ($null -ne $capturedAtMs) { $result.captured_at_ms = $capturedAtMs }
        return $result
    } finally {
        $gfx.Dispose()
        $bmp.Dispose()
    }
}

function Start-IsolatedNode {
    param(
        [IO.FileInfo]$ExeFile,
        [string]$RunId,
        [string]$Dir,
        [switch]$Streaming,
        [switch]$TailscaleOnly
    )
    $psi = [Diagnostics.ProcessStartInfo]::new($ExeFile.FullName)
    $psi.UseShellExecute = $false
    if ($Streaming) {
        # Moonlight uses portable settings when portable.dat exists in its working directory.
        [IO.File]::WriteAllText((Join-Path $Dir 'portable.dat'), '')
        $psi.WorkingDirectory = $Dir
        $psi.Environment['BIGSCREEN_ACCEPTANCE_STREAMING_V1'] = '1'
        if ($TailscaleOnly) { $psi.Environment['BIGSCREEN_ACCEPTANCE_TAILSCALE_ONLY_V1'] = '1' }
    } else {
        $psi.WorkingDirectory = $ExeFile.DirectoryName
    }
    $psi.Environment['BIGSCREEN_ACCEPTANCE_ISOLATED_V1'] = $RunId
    $psi.Environment['WEBVIEW2_USER_DATA_FOLDER'] = Join-Path $Dir 'webview'
    return [Diagnostics.Process]::Start($psi)
}

function Wait-LocalNodeReady {
    param(
        [Diagnostics.Process]$Child,
        [string]$Dir,
        [string]$Label,
        [int]$TimeoutSeconds,
        [Diagnostics.Stopwatch]$Timer = $null
    )
    $sw = if ($Timer) { $Timer } else { [Diagnostics.Stopwatch]::StartNew() }
    $readyPath = Join-Path $Dir 'ready.json'
    $ctrlPath = Join-Path $Dir 'control.json'
    while ($true) {
        if ($Child.HasExited) { throw "$Label exited prematurely ($($Child.ExitCode))" }
        $hasReady = Test-Path -LiteralPath $readyPath
        $hasCtrl = Test-Path -LiteralPath $ctrlPath
        $peerPort = 0
        if ($hasReady -and $hasCtrl) {
            $ready = Get-Content -LiteralPath $readyPath -Raw | ConvertFrom-Json
            $ctrl = Get-Content -LiteralPath $ctrlPath -Raw | ConvertFrom-Json
            $status = Invoke-NodeApi -Port $ctrl.port -Token $ctrl.token -Method 'GET' -Path '/control/v1/status'
            $peerPort = [int]$status.local_peer.port
            if ($peerPort -gt 0) {
                return [ordered]@{ ready = $ready; ctrl = $ctrl; status = $status }
            }
        }
        if ($sw.Elapsed.TotalSeconds -ge $TimeoutSeconds) {
            throw "$Label did not become ready in time (ready=$hasReady, ctrl=$hasCtrl, peerPort=$peerPort)"
        }
        Start-Sleep -Milliseconds 150
    }
}

function Complete-MutualTrust {
    param(
        [int]$PortA, [string]$TokA,
        [int]$PortB, [string]$TokB,
        [string]$NodeIdB, [string]$HostNameB, [string]$HostIpB, [int]$PeerPortB
    )
    $trustReq = Invoke-NodeApi -Port $PortA -Token $TokA -Method 'POST' -Path '/control/v1/trust/request' -Body @{
        node_id     = $NodeIdB
        device_name = $HostNameB
        ip          = $HostIpB
        port        = $PeerPortB
    }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $reqId = [string]$trustReq.request_id
    $foundReq = $false
    while ($sw.Elapsed.TotalSeconds -lt 15) {
        $stB = Invoke-NodeApi -Port $PortB -Token $TokB -Method 'GET' -Path '/control/v1/status'
        if ($stB.pending_trust | Where-Object { $_.request_id -eq $reqId }) {
            $foundReq = $true
            break
        }
        Start-Sleep -Milliseconds 150
    }
    if (!$foundReq) { throw 'Node B did not receive trust request' }

    $null = Invoke-NodeApi -Port $PortB -Token $TokB -Method 'POST' -Path '/control/v1/trust/respond' -Body @{
        request_id = $reqId
        accept     = $true
    }
    $sw.Restart()
    while ($sw.Elapsed.TotalSeconds -lt 15) {
        $stA = Invoke-NodeApi -Port $PortA -Token $TokA -Method 'GET' -Path '/control/v1/status'
        $peerB = $stA.peers | Where-Object { $_.node_id -eq $NodeIdB } | Select-Object -First 1
        if ($peerB -and $peerB.trusted) { return }
        Start-Sleep -Milliseconds 250
    }
    throw 'Node A did not finalize mutual trust with Node B'
}

function Assert-ConfigSyncTheme {
    param([int]$PortA, [string]$TokA, [int]$PortB, [string]$TokB, [string]$NodeIdB)
    $null = Invoke-NodeApi -Port $PortB -Token $TokB -Method 'POST' -Path '/control/v1/config/theme' -Body @{ theme = 'liquid-glass' }
    $null = Invoke-NodeApi -Port $PortA -Token $TokA -Method 'POST' -Path '/control/v1/config/sync' -Body @{ node_id = $NodeIdB }
    $stA = Invoke-NodeApi -Port $PortA -Token $TokA -Method 'GET' -Path '/control/v1/status'
    if ($stA.theme -ne 'liquid-glass') { throw "Expected synced theme 'liquid-glass', got '$($stA.theme)'" }
}

function Remove-AcceptanceDir {
    param([string]$Path, [switch]$ThrowOnError)
    if (!$Path -or ![IO.Directory]::Exists($Path)) { return }
    for ($attempt = 0; $attempt -lt 20; $attempt++) {
        try { [IO.Directory]::Delete($Path, $true); return } catch [IO.IOException] {
            if ($attempt -eq 19) {
                if ($ThrowOnError) { throw }
                return
            }
            Start-Sleep -Milliseconds 200
        }
    }
}
