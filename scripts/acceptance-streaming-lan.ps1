#requires -Version 7.0
[CmdletBinding()]
param(
    [string]$RemoteHost = 'ramas',
    [string]$LocalExe,
    [string]$RemoteExe,
    [switch]$Deploy,
    [ValidateRange(20, 300)][int]$TimeoutSeconds = 120,
    [ValidateRange(2, 30)][int]$StreamHoldSeconds = 4,
    [string]$ArtifactsDir
)

$ErrorActionPreference = 'Stop'
$report = [ordered]@{
    schema    = 1
    result    = 'FAIL'
    remote    = $RemoteHost
    phases    = [ordered]@{}
    evidence  = [ordered]@{}
    artifacts = $null
}
$phase = 'resolve'
$code = 1
$childA = $null
$tunnelProc = $null
$dirA = $null
$dirB = $null
$remotePid = 0
$remoteTaskName = 'BigScreenLanAcceptanceHost'
$remoteTaskCreated = $false
$mutex = $null
$owned = $false
$sshReachable = $false

function Skip-Run($reason) {
    throw [OperationCanceledException]::new($reason)
}

function Invoke-RemotePwsh {
    param(
        [string]$Script,
        [int]$TimeoutSec = 30
    )
    $bytes = [Text.Encoding]::Unicode.GetBytes("`$ProgressPreference = 'SilentlyContinue'`n$Script")
    $b64 = [Convert]::ToBase64String($bytes)
    $out = & ssh -o BatchMode=yes -o ConnectTimeout=5 $RemoteHost "powershell -NoProfile -NonInteractive -EncodedCommand $b64" 2>&1
    if ($LASTEXITCODE -ne 0) {
        $msg = ($out | Out-String).Trim()
        throw "Remote SSH command failed ($LASTEXITCODE): $msg"
    }
    return ($out | Out-String).Trim()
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
    $uri = "http://127.0.0.1:$Port$Path"
    $headers = @{ Authorization = "Bearer $Token" }
    $params = @{
        Uri             = $uri
        Method          = $Method
        Headers         = $headers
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

function Get-FreeTcpPort {
    $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    $listener.Start()
    $p = $listener.LocalEndpoint.Port
    $listener.Stop()
    return $p
}

function Capture-WindowFrame {
    param(
        [IntPtr]$Hwnd,
        [string]$OutPath
    )
    $rect = New-Object AcceptanceLanStreaming+RECT
    if (![AcceptanceLanStreaming]::GetWindowRect($Hwnd, [ref]$rect)) {
        throw 'GetWindowRect failed for Moonlight window'
    }
    $vs = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $left = [Math]::Max($vs.Left, $rect.Left)
    $top = [Math]::Max($vs.Top, $rect.Top)
    $right = [Math]::Min($vs.Right, $rect.Right)
    $bottom = [Math]::Min($vs.Bottom, $rect.Bottom)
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
            try {
                $copied = [AcceptanceLanStreaming]::PrintWindow($Hwnd, $hdc, 2)
            } finally {
                $gfx.ReleaseHdc($hdc)
            }
        }
        if (!$copied) {
            if ($lastErr) { throw $lastErr }
            throw 'Failed to capture Moonlight window frame'
        }
        $stepX = [Math]::Max(1, [int]($w / 64))
        $stepY = [Math]::Max(1, [int]($h / 36))
        $total = 0
        $nonBlack = 0
        $lumaSum = 0.0
        for ($y = 0; $y -lt $h; $y += $stepY) {
            for ($x = 0; $x -lt $w; $x += $stepX) {
                $px = $bmp.GetPixel($x, $y)
                $total++
                $maxCh = [Math]::Max($px.R, [Math]::Max($px.G, $px.B))
                if ($maxCh -gt 12) { $nonBlack++ }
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
        return [ordered]@{
            width         = $w
            height        = $h
            samples       = $total
            nonBlackRatio = [Math]::Round(($nonBlack / [Math]::Max(1, $total)), 4)
            meanLuma      = [Math]::Round(($lumaSum / [Math]::Max(1, $total)), 2)
        }
    } finally {
        $gfx.Dispose()
        $bmp.Dispose()
    }
}

function Test-StreamFrames([string]$prefix = '') {
    $null = Invoke-NodeApi -Port $portA -Token $tokA -Method 'POST' -Path '/control/v1/stream/start' -Body @{
        node_id  = $nodeIdB
        app_name = 'Desktop'
    }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $windowReady = $false
    $moonlightPid = 0
    while ($sw.Elapsed.TotalSeconds -lt $TimeoutSeconds) {
        $stA = Invoke-NodeApi -Port $portA -Token $tokA -Method 'GET' -Path '/control/v1/status'
        if ($stA.last_stream_error) { throw "Stream start error: $($stA.last_stream_error)" }
        $failedEvt = $stA.stream_events | Where-Object { $_.stage -eq 'failed' } | Select-Object -First 1
        if ($failedEvt) { throw "Stream failed: $($failedEvt.message)" }
        $readyEvt = $stA.stream_events | Where-Object { $_.stage -eq 'window_ready' -and $_.window_ready } | Select-Object -First 1
        if ($readyEvt -and $stA.active_app -and $stA.active_app.pid) {
            $windowReady = $true
            $moonlightPid = [int]$stA.active_app.pid
            break
        }
        Start-Sleep -Milliseconds 250
    }
    if (!$windowReady) { throw 'Moonlight stream did not reach window_ready' }

    Start-Sleep -Milliseconds 1500
    $moonlightHwnd = [AcceptanceLanStreaming]::FindVisibleWindowByPid([uint32]$moonlightPid)
    if ($moonlightHwnd -eq [IntPtr]::Zero) { throw "Could not locate visible Moonlight window for PID $moonlightPid" }

    $f1Path = if ($ArtifactsDir) { Join-Path $ArtifactsDir "${prefix}frame1.png" } else { $null }
    $f2Path = if ($ArtifactsDir) { Join-Path $ArtifactsDir "${prefix}frame2.png" } else { $null }
    $frame1 = Capture-WindowFrame -Hwnd $moonlightHwnd -OutPath $f1Path
    Start-Sleep -Milliseconds 1500
    $frame2 = Capture-WindowFrame -Hwnd $moonlightHwnd -OutPath $f2Path

    if ($frame1.nonBlackRatio -le 0.01 -or $frame1.meanLuma -le 2.0) {
        throw "Captured Moonlight ${prefix}frame1 appears black/blank (nonBlackRatio=$($frame1.nonBlackRatio), meanLuma=$($frame1.meanLuma))"
    }
    if ($frame2.nonBlackRatio -le 0.01 -or $frame2.meanLuma -le 2.0) {
        throw "Captured Moonlight ${prefix}frame2 appears black/blank (nonBlackRatio=$($frame2.nonBlackRatio), meanLuma=$($frame2.meanLuma))"
    }
    $remainingWaitMs = [Math]::Max(0, ($StreamHoldSeconds * 1000) - 3000)
    if ($remainingWaitMs -gt 0) { Start-Sleep -Milliseconds $remainingWaitMs }
    return @{ pid = $moonlightPid; frame1 = $frame1; frame2 = $frame2; f1Path = $f1Path; f2Path = $f2Path }
}

function Stop-VerifiedStream([int]$moonlightPid) {
    $null = Invoke-NodeApi -Port $portA -Token $tokA -Method 'POST' -Path '/control/v1/stream/stop'
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.Elapsed.TotalSeconds -lt 15) {
        if (!(Get-Process -Id $moonlightPid -ErrorAction SilentlyContinue)) { break }
        Start-Sleep -Milliseconds 200
    }
    if (Get-Process -Id $moonlightPid -ErrorAction SilentlyContinue) {
        throw "Moonlight PID $moonlightPid failed to stop"
    }
    $stA = Invoke-NodeApi -Port $portA -Token $tokA -Method 'GET' -Path '/control/v1/status'
    if ($stA.active_app) { throw 'active_app remained populated after stream stop' }
}

function Assert-StreamDenied([string]$expectedSubstring) {
    $rejected = $false
    try {
        $null = Invoke-NodeApi -Port $portA -Token $tokA -Method 'POST' -Path '/control/v1/stream/apps' -Body @{ node_id = $nodeIdB } -TimeoutSec 20
    } catch {
        if ($expectedSubstring -and $_.Exception.Message -notmatch [Regex]::Escape($expectedSubstring)) {
            throw "Unexpected denial reason: $($_.Exception.Message)"
        }
        $rejected = $true
    }
    if (!$rejected) { throw 'Expected streaming access to be denied' }
    $stA = Invoke-NodeApi -Port $portA -Token $tokA -Method 'GET' -Path '/control/v1/status'
    $peerB = $stA.peers | Where-Object { $_.node_id -eq $nodeIdB } | Select-Object -First 1
    if ($peerB -and $peerB.stream_authorized) {
        throw "Expected stream_authorized=false after denial, but it remained true"
    }
}

try {
    if (!$IsWindows) { Skip-Run 'Windows desktop required' }

    if (!$LocalExe) {
        $shell = New-Object -ComObject WScript.Shell
        $targets = @(foreach ($scope in 'DesktopDirectory', 'CommonDesktopDirectory') {
            $link = Join-Path ([Environment]::GetFolderPath($scope)) 'BigScreen TV.lnk'
            if (Test-Path -LiteralPath $link) { $shell.CreateShortcut($link).TargetPath }
        })
        $targets = @($targets | Sort-Object -Unique)
        if ($targets.Count -eq 1 -and (Test-Path -LiteralPath $targets[0])) {
            $LocalExe = $targets[0]
        } else {
            $repoExe = Join-Path $PSScriptRoot '..\src-tauri\target\release\bigscreen-tv.exe'
            if (Test-Path -LiteralPath $repoExe) { $LocalExe = (Resolve-Path -LiteralPath $repoExe).Path }
        }
    }
    if (!$LocalExe -or !(Test-Path -LiteralPath $LocalExe)) {
        throw 'Specify -LocalExe to resolve missing BigScreen TV binary'
    }
    $localFile = Get-Item -LiteralPath $LocalExe
    $localBinText = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($localFile.FullName))
    if (!$localBinText.Contains('BIGSCREEN_ACCEPTANCE_ISOLATED_V1') -or !$localBinText.Contains('BIGSCREEN_ACCEPTANCE_STREAMING_V1')) {
        Skip-Run 'Local binary predates isolated streaming acceptance'
    }

    $sshProbe = & ssh -o BatchMode=yes -o ConnectTimeout=5 $RemoteHost 'echo OK' 2>&1
    if ($LASTEXITCODE -ne 0 -or ($sshProbe | Out-String).Trim() -ne 'OK') {
        Skip-Run "Remote host '$RemoteHost' is unreachable over SSH"
    }
    $sshReachable = $true

    if ($Deploy) {
        $cfg = Get-Content -LiteralPath (Join-Path $PSScriptRoot '..\src-tauri\tauri.conf.json') -Raw | ConvertFrom-Json
        $installer = Join-Path $PSScriptRoot "..\src-tauri\target\release\bundle\nsis\$($cfg.productName)_$($cfg.version)_x64-setup.exe"
        if (!(Test-Path -LiteralPath $installer)) {
            throw "Installer not found for -Deploy: $installer (run pnpm install:desktop first)"
        }
        $remoteSetup = "bigscreen-setup-$([Guid]::NewGuid().ToString('N').Substring(0,8)).exe"
        $remoteTemp = Invoke-RemotePwsh '[IO.Path]::GetTempPath().TrimEnd("\")'
        $remoteSetupPath = "$remoteTemp\$remoteSetup"
        & scp -o BatchMode=yes -o ConnectTimeout=10 $installer "${RemoteHost}:$remoteSetupPath" | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "scp installer to $RemoteHost failed" }
        $deployRes = Invoke-RemotePwsh @"
`$p = Start-Process -FilePath '$remoteSetupPath' -ArgumentList '/S' -Wait -PassThru -WindowStyle Hidden
Remove-Item -LiteralPath '$remoteSetupPath' -Force -ErrorAction SilentlyContinue
if (`$p.ExitCode -ne 0) { throw "Remote installer failed with code `$(`$p.ExitCode)" }
'DEPLOYED'
"@ -TimeoutSec 120
        if ($deployRes -notmatch 'DEPLOYED') { throw "Unexpected deploy result: $deployRes" }
    }

    if (!$RemoteExe) {
        $RemoteExe = Invoke-RemotePwsh @'
$shell = New-Object -ComObject WScript.Shell
$targets = @(foreach ($scope in 'DesktopDirectory','CommonDesktopDirectory') {
    $link = Join-Path ([Environment]::GetFolderPath($scope)) 'BigScreen TV.lnk'
    if (Test-Path -LiteralPath $link) { $shell.CreateShortcut($link).TargetPath }
})
$targets = @($targets | Sort-Object -Unique)
if ($targets.Count -ge 1) { $targets[0] }
'@
    }
    if (!$RemoteExe) {
        Skip-Run "Could not resolve BigScreen TV on '$RemoteHost' (pass -RemoteExe or -Deploy)"
    }
    $remoteBinCheck = Invoke-RemotePwsh @"
if (!(Test-Path -LiteralPath '$RemoteExe')) { 'MISSING' }
else {
    `$t = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes('$RemoteExe'))
    if (`$t.Contains('BIGSCREEN_ACCEPTANCE_ISOLATED_V1') -and `$t.Contains('BIGSCREEN_ACCEPTANCE_STREAMING_V1')) { 'OK' } else { 'OLD' }
}
"@
    if ($remoteBinCheck -eq 'MISSING') { Skip-Run "Remote binary not found at $RemoteExe (re-run with -Deploy)" }
    if ($remoteBinCheck -ne 'OK') { Skip-Run "Remote binary on '$RemoteHost' predates streaming acceptance (re-run with -Deploy)" }
    $report.phases[$phase] = 'PASS'

    $phase = 'preflight'
    Add-Type -AssemblyName System.Drawing
    Add-Type -AssemblyName System.Windows.Forms
    Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class AcceptanceLanStreaming {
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
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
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
        try {
            return IsDefaultDesktop(desk);
        } finally { CloseDesktop(desk); }
    }

    public static IntPtr FindVisibleWindowByPid(uint targetPid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((hwnd, lParam) => {
            uint pid;
            GetWindowThreadProcessId(hwnd, out pid);
            if (pid == targetPid && IsWindowVisible(hwnd) && !IsIconic(hwnd)) {
                RECT r;
                if (GetWindowRect(hwnd, out r) && (r.Right - r.Left) >= 160 && (r.Bottom - r.Top) >= 90) {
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

    $session = [Diagnostics.Process]::GetCurrentProcess().SessionId
    if (![AcceptanceLanStreaming]::Interactive($session)) { Skip-Run 'No unlocked active input desktop locally' }
    $mutex = [Threading.Mutex]::new($false, 'Local\BigScreenLanStreamingAcceptance')
    try { $owned = $mutex.WaitOne(0) } catch [Threading.AbandonedMutexException] { $owned = $true }
    if (!$owned -or (Get-Process -Name 'bigscreen-tv', $localFile.BaseName -ErrorAction SilentlyContinue)) {
        Skip-Run 'Another local BigScreen instance or acceptance run exists'
    }

    $remotePreflight = Invoke-RemotePwsh @'
if (Get-Process -Name 'bigscreen-tv' -ErrorAction SilentlyContinue) { 'BIGSCREEN_RUNNING' }
elseif (Get-NetTCPConnection -LocalPort 47990 -State Listen -ErrorAction SilentlyContinue) { 'PORT_47990_BUSY' }
elseif (!(Get-Process -Name 'explorer' -ErrorAction SilentlyContinue)) { 'NO_INTERACTIVE_DESKTOP' }
elseif (Get-Process -Name 'LogonUI' -ErrorAction SilentlyContinue) { 'LOCKED' }
else { 'OK' }
'@
    switch ($remotePreflight) {
        'BIGSCREEN_RUNNING'     { Skip-Run "BigScreen TV is already running on '$RemoteHost'" }
        'PORT_47990_BUSY'       { Skip-Run "Port 47990 is occupied on '$RemoteHost'" }
        'NO_INTERACTIVE_DESKTOP'{ Skip-Run "No logged-in interactive desktop on '$RemoteHost'" }
        'LOCKED'                { Skip-Run "Desktop is locked on '$RemoteHost'" }
        'OK'                    { }
        default                 { throw "Unexpected remote preflight state: $remotePreflight" }
    }
    $report.phases[$phase] = 'PASS'

    $phase = 'launch'
    $idA = [Guid]::NewGuid().ToString()
    $idB = [Guid]::NewGuid().ToString()
    $dirA = (New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) "bigscreen-acceptance-$idA")).FullName
    @{
        streaming_quality = @{
            resolution   = '1080p'
            fps          = 60
            bitrate_kbps = 20000
        }
    } | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $dirA 'config.json') -Encoding utf8

    $remoteTemp = Invoke-RemotePwsh '[IO.Path]::GetTempPath().TrimEnd("\")'
    $dirB = "$remoteTemp\bigscreen-acceptance-$idB"
    $remoteWorkDir = Split-Path -Parent $RemoteExe
    $null = Invoke-RemotePwsh @"
New-Item -ItemType Directory -Path '$dirB' -Force | Out-Null
`$launchScript = @'
`$env:BIGSCREEN_ACCEPTANCE_ISOLATED_V1 = '$idB'
`$env:BIGSCREEN_ACCEPTANCE_STREAMING_V1 = '1'
`$env:WEBVIEW2_USER_DATA_FOLDER = '$dirB\webview'
Set-Location -LiteralPath '$remoteWorkDir'
Start-Process -FilePath '$RemoteExe' -WorkingDirectory '$remoteWorkDir'
'@
Set-Content -LiteralPath '$dirB\launch.ps1' -Value `$launchScript -Encoding utf8
`$action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument '-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "$dirB\launch.ps1"'
`$principal = New-ScheduledTaskPrincipal -UserId ([Security.Principal.WindowsIdentity]::GetCurrent().Name) -LogonType Interactive -RunLevel Limited
Register-ScheduledTask -TaskName '$remoteTaskName' -Action `$action -Principal `$principal -Force | Out-Null
Start-ScheduledTask -TaskName '$remoteTaskName'
"@
    $remoteTaskCreated = $true

    $sw = [Diagnostics.Stopwatch]::StartNew()
    $remoteCtrl = $null
    while ($sw.Elapsed.TotalSeconds -lt $TimeoutSeconds) {
        $json = Invoke-RemotePwsh @"
if ((Test-Path -LiteralPath '$dirB\control.json') -and (Test-Path -LiteralPath '$dirB\ready.json')) {
    Get-Content -LiteralPath '$dirB\control.json' -Raw
}
"@
        if ($json) {
            $remoteCtrl = $json | ConvertFrom-Json
            $remotePid = [int]$remoteCtrl.pid
            break
        }
        Start-Sleep -Milliseconds 300
    }
    if (!$remoteCtrl) { throw "Node B on '$RemoteHost' did not become ready in time" }

    $portB = Get-FreeTcpPort
    $tokB = [string]$remoteCtrl.token
    $tunnelPsi = [Diagnostics.ProcessStartInfo]::new('ssh')
    $tunnelPsi.UseShellExecute = $false
    $tunnelPsi.RedirectStandardOutput = $true
    $tunnelPsi.RedirectStandardError = $true
    $tunnelPsi.ArgumentList.Add('-N')
    $tunnelPsi.ArgumentList.Add('-o')
    $tunnelPsi.ArgumentList.Add('BatchMode=yes')
    $tunnelPsi.ArgumentList.Add('-o')
    $tunnelPsi.ArgumentList.Add('ExitOnForwardFailure=yes')
    $tunnelPsi.ArgumentList.Add('-L')
    $tunnelPsi.ArgumentList.Add("127.0.0.1:${portB}:127.0.0.1:$($remoteCtrl.port)")
    $tunnelPsi.ArgumentList.Add($RemoteHost)
    $tunnelProc = [Diagnostics.Process]::Start($tunnelPsi)

    $stB = $null
    while ($sw.Elapsed.TotalSeconds -lt $TimeoutSeconds) {
        if ($tunnelProc.HasExited) { throw "SSH tunnel exited prematurely ($($tunnelProc.ExitCode))" }
        try {
            $candidate = Invoke-NodeApi -Port $portB -Token $tokB -Method 'GET' -Path '/control/v1/status' -TimeoutSec 5
            if ($candidate.local_peer.port -gt 0 -and $candidate.local_peer.ip) {
                $stB = $candidate
                break
            }
        } catch {
            Start-Sleep -Milliseconds 250
        }
    }
    if (!$stB) { throw "Node B control server via SSH tunnel did not report LAN IP/port" }

    $psiA = [Diagnostics.ProcessStartInfo]::new($localFile.FullName)
    $psiA.UseShellExecute = $false
    $psiA.WorkingDirectory = $localFile.DirectoryName
    $psiA.Environment['BIGSCREEN_ACCEPTANCE_ISOLATED_V1'] = $idA
    $psiA.Environment['BIGSCREEN_ACCEPTANCE_STREAMING_V1'] = '1'
    $psiA.Environment['WEBVIEW2_USER_DATA_FOLDER'] = Join-Path $dirA 'webview'
    $childA = [Diagnostics.Process]::Start($psiA)

    $readyPathA = Join-Path $dirA 'ready.json'
    $ctrlPathA = Join-Path $dirA 'control.json'
    $nodeA = $null
    while ($sw.Elapsed.TotalSeconds -lt $TimeoutSeconds) {
        if ($childA.HasExited) { throw "Node A exited prematurely ($($childA.ExitCode))" }
        if ((Test-Path -LiteralPath $readyPathA) -and (Test-Path -LiteralPath $ctrlPathA)) {
            $readyA = Get-Content -LiteralPath $readyPathA -Raw | ConvertFrom-Json
            $ctrlA = Get-Content -LiteralPath $ctrlPathA -Raw | ConvertFrom-Json
            $stA = Invoke-NodeApi -Port $ctrlA.port -Token $ctrlA.token -Method 'GET' -Path '/control/v1/status'
            if ([int]$stA.local_peer.port -gt 0) {
                $nodeA = [ordered]@{ ready = $readyA; ctrl = $ctrlA; status = $stA }
                break
            }
        }
        Start-Sleep -Milliseconds 150
    }
    if (!$nodeA) { throw 'Node A (Client) did not become ready in time' }
    $portA = [int]$nodeA.ctrl.port; $tokA = [string]$nodeA.ctrl.token

    $hostNameB = "BigScreen-LAN-$($idB.Substring(0, 6))"
    $renamedB = Invoke-NodeApi -Port $portB -Token $tokB -Method 'POST' -Path '/control/v1/device-name' -Body @{ name = $hostNameB }
    $nodeIdB = [string]$renamedB.node_id
    $peerPortB = [int]$renamedB.port
    $hostIpB = [string]$renamedB.ip
    if (!$hostIpB) { throw "Node B on '$RemoteHost' has no LAN IP" }

    $mdnsDiscovered = $false
    $mdnsSw = [Diagnostics.Stopwatch]::StartNew()
    while ($mdnsSw.Elapsed.TotalSeconds -lt 8) {
        $stA = Invoke-NodeApi -Port $portA -Token $tokA -Method 'GET' -Path '/control/v1/status'
        if ($stA.peers | Where-Object { $_.node_id -eq $nodeIdB }) {
            $mdnsDiscovered = $true
            break
        }
        Start-Sleep -Milliseconds 250
    }
    $report.evidence.host_ip = $hostIpB
    $report.evidence.mdns_discovered = $mdnsDiscovered
    $report.phases[$phase] = 'PASS'

    $phase = 'trust'
    $trustReq = Invoke-NodeApi -Port $portA -Token $tokA -Method 'POST' -Path '/control/v1/trust/request' -Body @{
        node_id     = $nodeIdB
        device_name = $hostNameB
        ip          = $hostIpB
        port        = $peerPortB
    }
    $sw.Restart()
    $reqId = [string]$trustReq.request_id
    $foundReq = $false
    while ($sw.Elapsed.TotalSeconds -lt 15) {
        $stB = Invoke-NodeApi -Port $portB -Token $tokB -Method 'GET' -Path '/control/v1/status'
        if ($stB.pending_trust | Where-Object { $_.request_id -eq $reqId }) {
            $foundReq = $true
            break
        }
        Start-Sleep -Milliseconds 150
    }
    if (!$foundReq) { throw 'Node B did not receive trust request' }

    $null = Invoke-NodeApi -Port $portB -Token $tokB -Method 'POST' -Path '/control/v1/trust/respond' -Body @{
        request_id = $reqId
        accept     = $true
    }
    $sw.Restart()
    $trusted = $false
    while ($sw.Elapsed.TotalSeconds -lt 15) {
        $stA = Invoke-NodeApi -Port $portA -Token $tokA -Method 'GET' -Path '/control/v1/status'
        $peerB = $stA.peers | Where-Object { $_.node_id -eq $nodeIdB } | Select-Object -First 1
        if ($peerB -and $peerB.trusted) {
            $trusted = $true
            break
        }
        Start-Sleep -Milliseconds 250
    }
    if (!$trusted) { throw 'Node A did not finalize mutual trust with Node B' }
    $report.phases[$phase] = 'PASS'

    $phase = 'directionalGuard'
    Assert-StreamDenied '尚未开启'
    $report.phases[$phase] = 'PASS'

    $phase = 'configSync'
    $null = Invoke-NodeApi -Port $portB -Token $tokB -Method 'POST' -Path '/control/v1/config/theme' -Body @{ theme = 'liquid-glass' }
    $null = Invoke-NodeApi -Port $portA -Token $tokA -Method 'POST' -Path '/control/v1/config/sync' -Body @{ node_id = $nodeIdB }
    $stA = Invoke-NodeApi -Port $portA -Token $tokA -Method 'GET' -Path '/control/v1/status'
    if ($stA.theme -ne 'liquid-glass') { throw "Expected synced theme 'liquid-glass', got '$($stA.theme)'" }
    $report.phases[$phase] = 'PASS'

    $phase = 'hostEngine'
    $he = Invoke-NodeApi -Port $portB -Token $tokB -Method 'POST' -Path '/control/v1/host-enable' -Body @{ enabled = $true } -TimeoutSec 45
    if (!$he.running -or !$he.managed_by_us) {
        throw "Node B Apollo host engine failed to start on $RemoteHost (running=$($he.running), managed=$($he.managed_by_us))"
    }
    $report.phases[$phase] = 'PASS'

    $phase = 'pairAndApps'
    $appsResp = Invoke-NodeApi -Port $portA -Token $tokA -Method 'POST' -Path '/control/v1/stream/apps' -Body @{ node_id = $nodeIdB } -TimeoutSec 45
    if (!($appsResp.apps -contains 'Desktop')) {
        throw "Expected 'Desktop' in paired apps list, got: $($appsResp.apps -join ', ')"
    }
    $report.evidence.apps = @($appsResp.apps)
    $report.phases[$phase] = 'PASS'

    $phase = 'streamAndFrames'
    $first = Test-StreamFrames
    $remoteLog = "$dirB\host-engine\sunshine.log"
    if ($ArtifactsDir) {
        New-Item -ItemType Directory -Path $ArtifactsDir -Force | Out-Null
        $savedLog = Join-Path $ArtifactsDir 'sunshine.log'
        & scp -o BatchMode=yes -o ConnectTimeout=10 "${RemoteHost}:$remoteLog" $savedLog | Out-Null
        $report.artifacts = [ordered]@{
            frame1      = $first.f1Path
            frame2      = $first.f2Path
            sunshineLog = $savedLog
        }
    }
    $logTailText = Invoke-RemotePwsh "if (Test-Path -LiteralPath '$remoteLog') { Get-Content -LiteralPath '$remoteLog' -Tail 25 | Out-String }"
    $report.evidence.window_ready = $true
    $report.evidence.frame1 = $first.frame1
    $report.evidence.frame2 = $first.frame2
    $report.evidence.sunshine_log_tail = @($logTailText -split "`r?`n" | Where-Object { $_ })
    $report.phases[$phase] = 'PASS'

    $phase = 'reconnect'
    Stop-VerifiedStream $first.pid
    $second = Test-StreamFrames 'reconnect-'
    Stop-VerifiedStream $second.pid
    $report.evidence.reconnect = @{ frame1 = $second.frame1; frame2 = $second.frame2 }
    $report.phases[$phase] = 'PASS'

    $phase = 'hostDisabledAfterPairing'
    $he = Invoke-NodeApi -Port $portB -Token $tokB -Method 'POST' -Path '/control/v1/host-enable' -Body @{ enabled = $false }
    if ($he.enabled -or $he.running) { throw 'Host engine remained active after disable' }
    Assert-StreamDenied '对方尚未开启“允许被串流”'
    $report.phases[$phase] = 'PASS'

    $phase = 'remoteTrustRevoked'
    $he = Invoke-NodeApi -Port $portB -Token $tokB -Method 'POST' -Path '/control/v1/host-enable' -Body @{ enabled = $true } -TimeoutSec 45
    if (!$he.running -or !$he.managed_by_us) { throw 'Host failed to restart before trust revocation' }
    $apps = Invoke-NodeApi -Port $portA -Token $tokA -Method 'POST' -Path '/control/v1/stream/apps' -Body @{ node_id = $nodeIdB } -TimeoutSec 45
    if ($apps.apps -notcontains 'Desktop') { throw 'Missing positive control before revocation' }
    $null = Invoke-NodeApi -Port $portB -Token $tokB -Method 'POST' -Path '/control/v1/trust/remove' -Body @{ node_id = $stA.local_peer.node_id }
    Assert-StreamDenied '对方已拒绝互信访问'
    $report.phases[$phase] = 'PASS'

    $phase = 'teardown'
    try { $null = Invoke-NodeApi -Port $portB -Token $tokB -Method 'POST' -Path '/control/v1/shutdown' -TimeoutSec 10 } catch { }
    try { $null = Invoke-NodeApi -Port $portA -Token $tokA -Method 'POST' -Path '/control/v1/shutdown' -TimeoutSec 10 } catch { }
    if (!$childA.WaitForExit($TimeoutSeconds * 1000) -or $childA.ExitCode -ne 0) {
        throw "Node A failed to exit cleanly ($($childA.ExitCode))"
    }
    $remoteExitState = Invoke-RemotePwsh @"
`$sw = [Diagnostics.Stopwatch]::StartNew()
while (`$sw.Elapsed.TotalSeconds -lt 20) {
    `$alive = Get-Process -Id $remotePid -ErrorAction SilentlyContinue
    `$portBusy = Get-NetTCPConnection -LocalPort 47990 -State Listen -ErrorAction SilentlyContinue
    if (!`$alive -and !`$portBusy) { 'CLEAN'; exit 0 }
    Start-Sleep -Milliseconds 300
}
'DIRTY'
"@
    if ($remoteExitState -ne 'CLEAN') { throw "Remote host '$RemoteHost' did not tear down cleanly ($remoteExitState)" }
    $report.phases[$phase] = 'PASS'
    $report.result = 'PASS'
    $code = 0
} catch [OperationCanceledException] {
    $report.result = 'NOT_RUN'
    $report.phases[$phase] = 'NOT_RUN'
    $report.reason = $_.Exception.Message
    $code = 2
} catch {
    $report.phases[$phase] = 'FAIL'
    $report.reason = $_.Exception.Message
} finally {
    try {
        if ($tunnelProc -and !$tunnelProc.HasExited) {
            $tunnelProc.Kill($true)
            $null = $tunnelProc.WaitForExit(3000)
        }
        if ($childA -and !$childA.HasExited) {
            $childA.Kill($true)
            $null = $childA.WaitForExit(5000)
            $report.forcedCleanup = $true
        }
        if ($sshReachable -and $dirB) {
            $killPart = if ($remotePid -gt 0) { "Stop-Process -Id $remotePid -Force -ErrorAction SilentlyContinue;" } else { '' }
            $taskPart = if ($remoteTaskCreated) { "Unregister-ScheduledTask -TaskName '$remoteTaskName' -Confirm:`$false -ErrorAction SilentlyContinue;" } else { '' }
            $null = Invoke-RemotePwsh @"
$killPart
$taskPart
Get-Process -Name 'sunshine' -ErrorAction SilentlyContinue | Where-Object { `$_.Path -like '*Apollo*' } | Stop-Process -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath '$dirB' -Recurse -Force -ErrorAction SilentlyContinue
"@ -TimeoutSec 20
        }
        $regPath = 'HKCU:\Software\Moonlight Game Streaming Project\Moonlight\hosts'
        Get-ChildItem $regPath -ErrorAction SilentlyContinue | ForEach-Object {
            $hn = (Get-ItemProperty $_.PSPath -ErrorAction SilentlyContinue).hostname
            if ($hn -like 'BigScreen-LAN-*') {
                Remove-Item $_.PSPath -Recurse -Force -ErrorAction SilentlyContinue
            }
        }
        if ($dirA -and [IO.Directory]::Exists($dirA)) {
            for ($attempt = 0; $attempt -lt 20; $attempt++) {
                try { [IO.Directory]::Delete($dirA, $true); break } catch [IO.IOException] {
                    if ($attempt -eq 19) { break }
                    Start-Sleep -Milliseconds 200
                }
            }
        }
    } catch {
        if ($code -ne 2) {
            $report.result = 'FAIL'
            $report.cleanupError = $_.Exception.Message
            $code = 1
        }
    }
    if ($tunnelProc) { $tunnelProc.Dispose() }
    if ($childA) { $childA.Dispose() }
    if ($owned) { $mutex.ReleaseMutex() }
    if ($mutex) { $mutex.Dispose() }
}
$report | ConvertTo-Json -Depth 6 -Compress
exit $code
