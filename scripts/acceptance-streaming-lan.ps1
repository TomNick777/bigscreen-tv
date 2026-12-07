#requires -Version 7.0
[CmdletBinding()]
param(
    [string]$RemoteHost = 'ramas',
    [ipaddress]$RemoteAddress,
    [string]$LocalExe,
    [string]$RemoteExe,
    [switch]$Deploy,
    [switch]$Tailscale,
    [switch]$VerifyPairingRepair,
    [switch]$VerifyIphonePairing,
    [ValidateRange(20, 300)][int]$TimeoutSeconds = 120,
    [ValidateRange(2, 30)][int]$StreamHoldSeconds = 4,
    [string]$ArtifactsDir
)

$ErrorActionPreference = 'Stop'
$report = [ordered]@{
    schema    = 1
    result    = 'FAIL'
    remote    = $RemoteHost
    transport = if ($Tailscale) { 'tailscale' } else { 'lan' }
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
$sshOptions = @()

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
    $out = & ssh @sshOptions -o BatchMode=yes -o ConnectTimeout=5 $RemoteHost "powershell -NoProfile -NonInteractive -EncodedCommand $b64" 2>&1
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

function Test-StreamFrames([string]$prefix = '', [int]$interruptedPid = 0) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    if (!$interruptedPid) {
        $null = Invoke-NodeApi -Port $portA -Token $tokA -Method 'POST' -Path '/control/v1/stream/start' -Body @{
            node_id  = $nodeIdB
            app_name = 'Desktop'
        }
    }
    $startupLimit = if ($interruptedPid) {
        $recoveryLimit = if ($Tailscale) { 70 } else { 45 }
        [Math]::Min($recoveryLimit, $TimeoutSeconds)
    } else { $TimeoutSeconds }
    $windowReady = $false
    $moonlightPid = 0
    $recoveryReason = $null
    $launchingMs = $null
    $reconnectMs = $null
    $startupRetryMs = $null
    $requiredWindows = if ($interruptedPid) { 2 } else { 1 }
    while ($sw.Elapsed.TotalSeconds -lt $startupLimit) {
        $stA = Invoke-NodeApi -Port $portA -Token $tokA -Method 'GET' -Path '/control/v1/status'
        if ($stA.last_stream_error) { throw "Stream start error: $($stA.last_stream_error)" }
        $failedEvt = $stA.stream_events | Where-Object { $_.stage -eq 'failed' } | Select-Object -First 1
        if ($failedEvt) { throw "Stream failed: $($failedEvt.message)" }
        if ($null -eq $reconnectMs -and ($stA.stream_events | Where-Object stage -EQ 'reconnect')) {
            $reconnectMs = $sw.ElapsedMilliseconds
        }
        $startupRetries = @($stA.stream_events | Where-Object stage -EQ 'retry')
        if ($startupRetries.Count -gt 1) { throw 'Expected no more than one automatic startup retry' }
        if ($null -eq $startupRetryMs -and $startupRetries.Count -and !$interruptedPid) {
            $startupRetryMs = $sw.ElapsedMilliseconds
        }
        $launchNumber = if ($interruptedPid) { 2 + $startupRetries.Count } else { 1 }
        if ($null -eq $launchingMs -and @($stA.stream_events | Where-Object stage -EQ 'launching').Count -ge $launchNumber) {
            $launchingMs = $sw.ElapsedMilliseconds
        }
        $readyEvents = @($stA.stream_events | Where-Object { $_.stage -eq 'window_ready' -and $_.window_ready })
        if ($readyEvents.Count -ge $requiredWindows -and $stA.active_app.pid -and $stA.active_app.pid -ne $interruptedPid) {
            if ($interruptedPid) {
                $recoveryEvents = @($stA.stream_events | Where-Object stage -EQ 'reconnect')
                if ($recoveryEvents.Count -ne 1) { throw 'Expected one automatic recovery attempt' }
                $recoveryReason = $recoveryEvents[0].message
            }
            if ($Tailscale -and $stA.active_app.name -notlike "*($hostIpB)") {
                throw "Moonlight did not use the expected Tailscale endpoint $hostIpB"
            }
            $windowReady = $true
            $moonlightPid = [int]$stA.active_app.pid
            break
        }
        Start-Sleep -Milliseconds 250
    }
    if (!$windowReady) {
        if ($interruptedPid) { throw 'Stream did not recover automatically after the host process stopped' }
        throw 'Moonlight stream did not reach window_ready'
    }
    $windowReadyMs = $sw.ElapsedMilliseconds

    $f1Path = if ($ArtifactsDir) { Join-Path $ArtifactsDir "${prefix}frame1.png" } else { $null }
    $f2Path = if ($ArtifactsDir) { Join-Path $ArtifactsDir "${prefix}frame2.png" } else { $null }
    $frame1 = Wait-VisibleFrame -ProcessId $moonlightPid -OutPath $f1Path -Label "${prefix}frame1"
    $firstFrameCaptureMs = $sw.ElapsedMilliseconds
    Start-Sleep -Milliseconds 1500
    $frame2 = Wait-VisibleFrame -ProcessId $moonlightPid -OutPath $f2Path -Label "${prefix}frame2"
    $tailnetRoute = if ($Tailscale) { Get-TailnetRoute }
    $appListChecks = @($stA.stream_events | Where-Object stage -EQ 'app_list').Count
    $pairingAttempts = @($stA.stream_events | Where-Object stage -EQ 'pairing').Count
    $launchAttempts = @($stA.stream_events | Where-Object stage -EQ 'launching').Count

    $remainingWaitMs = [Math]::Max(0, ($StreamHoldSeconds * 1000) - ($sw.ElapsedMilliseconds - $windowReadyMs))
    if ($remainingWaitMs -gt 0) { Start-Sleep -Milliseconds $remainingWaitMs }
    return @{ pid = $moonlightPid; launchingMs = $launchingMs; startupRetryMs = $startupRetryMs; reconnectMs = $reconnectMs; windowReadyMs = $windowReadyMs; firstFrameCaptureMs = $firstFrameCaptureMs; recoveryReason = $recoveryReason; frame1 = $frame1; frame2 = $frame2; f1Path = $f1Path; f2Path = $f2Path; tailnetRoute = $tailnetRoute; appListChecks = $appListChecks; pairingAttempts = $pairingAttempts; launchAttempts = $launchAttempts }
}

function Wait-VisibleFrame([int]$ProcessId, [string]$OutPath, [string]$Label) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $frame = $null
    do {
        $window = [AcceptanceLanStreaming]::FindVisibleStreamWindow([uint32]$ProcessId)
        if ($window -ne [IntPtr]::Zero) {
            $frame = Capture-WindowFrame -Hwnd $window -OutPath $OutPath
            if ($frame.nonBlackRatio -gt 0.01 -and $frame.meanLuma -gt 2.0) { return $frame }
        }
        Start-Sleep -Milliseconds 100
    } while ($timer.Elapsed.TotalSeconds -lt 8)
    if (!$frame) { throw "Could not locate a visible Moonlight video window for PID $ProcessId" }
    throw "Captured Moonlight $Label stayed black/blank (nonBlackRatio=$($frame.nonBlackRatio), meanLuma=$($frame.meanLuma))"
}

function Get-TailnetRoute {
    $net = & $tailscaleExe status --json | ConvertFrom-Json -AsHashtable
    $peer = $net.Peer.Values | Where-Object { $_.TailscaleIPs -contains $hostIpB } | Select-Object -First 1
    if (!$peer.Active) { return @{ type = 'unknown' } }
    if ($peer.PeerRelay) { return @{ type = 'peer_relay'; endpoint = $peer.PeerRelay } }
    if ($peer.CurAddr) {
        $endpoint = $null
        $sameLan = [Net.IPEndPoint]::TryParse($peer.CurAddr, [ref]$endpoint) -and ($endpoint.Address.ToString() -eq $renamedB.ip)
        return @{ type = 'direct'; endpoint = $peer.CurAddr; same_lan_endpoint = $sameLan }
    }
    if ($peer.Relay) { return @{ type = 'derp'; region = $peer.Relay } }
    return @{ type = 'unknown' }
}

function Test-ManualMoonlightPairing {
    $moonlight = Get-ChildItem -LiteralPath (Join-Path $localFile.DirectoryName 'resources\streaming\moonlight') -Filter 'Moonlight.exe' -File -Recurse | Select-Object -First 1
    if (!$moonlight) { throw 'Bundled Moonlight executable was not found' }
    $profile = Join-Path $dirA 'manual-moonlight'
    $settings = Join-Path $profile 'Moonlight Game Streaming Project'
    $null = New-Item -ItemType Directory -Path $settings
    $ini = Join-Path $settings 'Moonlight.ini'
    [IO.File]::WriteAllText((Join-Path $profile 'portable.dat'), '')
    [IO.File]::WriteAllText($ini, "[General]`nmdns=false`ndetectnetblocking=false`n")

    $pin = '{0:D4}' -f (Get-Random -Minimum 0 -Maximum 10000)
    $launch = [Diagnostics.ProcessStartInfo]::new($moonlight.FullName)
    $launch.WorkingDirectory = $profile
    $launch.UseShellExecute = $false
    $launch.RedirectStandardError = $true
    foreach ($argument in @('pair', '--pin', $pin, '--', $hostIpB)) { $launch.ArgumentList.Add($argument) }
    $pair = [Diagnostics.Process]::Start($launch)
    $stderr = $pair.StandardError.ReadToEndAsync()
    try {
        $deadline = [Diagnostics.Stopwatch]::StartNew()
        $submitted = $false
        do {
            Start-Sleep -Milliseconds 600
            try {
                $null = Invoke-NodeApi -Port $portB -Token $tokB -Method 'POST' -Path '/control/v1/stream/manual-pin' -Body @{ pin = $pin }
                $submitted = $true
            } catch {
                if ($pair.HasExited -or $_.Exception.Message -notmatch '配对请求|配对握手') { throw }
            }
        } while (!$submitted -and $deadline.Elapsed.TotalSeconds -lt 15)
        if (!$submitted) { throw 'The host did not accept a PIN for the independent Moonlight profile' }
        while ($deadline.Elapsed.TotalSeconds -lt 35) {
            if (Select-String -LiteralPath $ini -Pattern 'srvcert=.*BEGIN CERTIFICATE' -Quiet) { break }
            if ($pair.HasExited) { break }
            Start-Sleep -Milliseconds 250
        }
        if (!(Select-String -LiteralPath $ini -Pattern 'srvcert=.*BEGIN CERTIFICATE' -Quiet)) {
            throw 'Moonlight did not save the PIN pairing in the independent profile'
        }
    } finally {
        if (!$pair.HasExited -and $pair.CloseMainWindow()) { $null = $pair.WaitForExit(2000) }
        if (!$pair.HasExited) { $pair.Kill(); $null = $pair.WaitForExit(3000) }
        $null = $stderr.GetAwaiter().GetResult()
        $pair.Dispose()
    }
    $null = Invoke-RemotePwsh @"
`$state = Get-Content -LiteralPath '$dirB\host-engine\sunshine_state.json' -Raw | ConvertFrom-Json
`$devices = @(`$state.root.named_devices)
`$phone = @(`$devices | Where-Object name -eq 'iPhone')
if (`$devices.Count -lt 2 -or `$phone.Count -ne 1 -or [uint32]`$phone[0].perm -ne 0x07001F00) {
    throw 'The newly paired iPhone cannot launch and control streams on an already paired Apollo host'
}
"@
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
    if ($Tailscale -and !$localBinText.Contains('BIGSCREEN_ACCEPTANCE_TAILSCALE_ONLY_V1')) {
        Skip-Run 'Local binary predates isolated Tailscale acceptance'
    }

    if ($RemoteAddress) {
        $sshConfig = & ssh -G $RemoteHost
        if ($LASTEXITCODE -ne 0) { Skip-Run "Could not read SSH settings for '$RemoteHost'" }
        $hostKeyName = ($sshConfig -match '^hostkeyalias ' | Select-Object -First 1) -replace '^hostkeyalias ', ''
        if (!$hostKeyName -or $hostKeyName -eq 'none') {
            $hostKeyName = ($sshConfig -match '^hostname ' | Select-Object -First 1) -replace '^hostname ', ''
        }
        if (!$hostKeyName) { Skip-Run "Could not determine the host key name for '$RemoteHost'" }
        $sshOptions = @('-o', "HostName=$RemoteAddress", '-o', "HostKeyAlias=$hostKeyName", '-o', 'StrictHostKeyChecking=yes')
    }
    $sshProbe = & ssh @sshOptions -o BatchMode=yes -o ConnectTimeout=5 $RemoteHost 'echo OK' 2>&1
    if ($LASTEXITCODE -ne 0 -or ($sshProbe | Out-String).Trim() -ne 'OK') {
        Skip-Run "Remote host '$RemoteHost' is unreachable over SSH"
    }
    $sshReachable = $true

    if ($Tailscale) {
        $phase = 'tailscalePreflight'
        $tailscaleExe = Join-Path $env:ProgramFiles 'Tailscale\tailscale.exe'
        if (!(Test-Path -LiteralPath $tailscaleExe)) { Skip-Run 'Tailscale is not installed on this computer' }
        $remoteIp = Invoke-RemotePwsh @'
$cli = Join-Path $env:ProgramFiles 'Tailscale\tailscale.exe'
if (Test-Path -LiteralPath $cli) { & $cli ip -4 2>$null }
else { 'NOT_INSTALLED' }
'@
        if ($remoteIp -eq 'NOT_INSTALLED') { Skip-Run "Tailscale is not installed on '$RemoteHost'" }
        $parsed = [Net.IPAddress]::None
        if (![Net.IPAddress]::TryParse($remoteIp, [ref]$parsed) -or $parsed.AddressFamily -ne 'InterNetwork') {
            Skip-Run "No active Tailscale IPv4 address on '$RemoteHost'"
        }
        $tailnet = & $tailscaleExe status --json | ConvertFrom-Json -AsHashtable
        if ($LASTEXITCODE -ne 0 -or $tailnet.BackendState -ne 'Running' -or !$tailnet.TUN) {
            Skip-Run 'Tailscale is disconnected on this computer'
        }
        if (!($tailnet.Peer.Values | Where-Object { $_.OS -eq 'windows' -and $_.TailscaleIPs -contains $remoteIp })) {
            Skip-Run "'$RemoteHost' is not reachable as a device on this Tailscale network"
        }
        $report.phases[$phase] = 'PASS'
    }

    if ($Deploy) {
        if ((Invoke-RemotePwsh "[bool](Get-Process -Name 'bigscreen-tv' -ErrorAction SilentlyContinue)") -eq 'True') {
            Skip-Run "Close BigScreen TV on '$RemoteHost' before deploying the test build"
        }
        $cfg = Get-Content -LiteralPath (Join-Path $PSScriptRoot '..\src-tauri\tauri.conf.json') -Raw | ConvertFrom-Json
        $installer = Join-Path $PSScriptRoot "..\src-tauri\target\release\bundle\nsis\$($cfg.productName)_$($cfg.version)_x64-setup.exe"
        if (!(Test-Path -LiteralPath $installer)) {
            throw "Installer not found for -Deploy: $installer (run pnpm install:desktop first)"
        }
        $remoteSetup = "bigscreen-setup-$([Guid]::NewGuid().ToString('N').Substring(0,8)).exe"
        $remoteTemp = Invoke-RemotePwsh '[IO.Path]::GetTempPath().TrimEnd("\")'
        $remoteSetupPath = "$remoteTemp\$remoteSetup"
        & scp @sshOptions -o BatchMode=yes -o ConnectTimeout=10 $installer "${RemoteHost}:$remoteSetupPath" | Out-Null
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
    if (!`$t.Contains('BIGSCREEN_ACCEPTANCE_ISOLATED_V1') -or !`$t.Contains('BIGSCREEN_ACCEPTANCE_STREAMING_V1')) { 'OLD' }
    elseif ($([int][bool]$Tailscale) -and !`$t.Contains('get_tailscale_status')) { 'OLD_TAILNET' }
    else { 'OK' }
}
"@
    if ($remoteBinCheck -eq 'MISSING') { Skip-Run "Remote binary not found at $RemoteExe (re-run with -Deploy)" }
    if ($remoteBinCheck -eq 'OLD_TAILNET') { Skip-Run "Remote binary on '$RemoteHost' predates Tailscale streaming (re-run with -Deploy)" }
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
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd, StringBuilder name, int size);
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
        tailscale_streaming = [bool]$Tailscale
        streaming_quality = @{
            resolution   = '1080p'
            fps          = 60
            bitrate_kbps = 20000
        }
    } | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $dirA 'config.json') -Encoding utf8

    $remoteTemp = Invoke-RemotePwsh '[IO.Path]::GetTempPath().TrimEnd("\")'
    $dirB = "$remoteTemp\bigscreen-acceptance-$idB"
    $remoteWorkDir = Split-Path -Parent $RemoteExe
    $tailscaleJson = ([bool]$Tailscale | ConvertTo-Json -Compress)
    $null = Invoke-RemotePwsh @"
New-Item -ItemType Directory -Path '$dirB' -Force | Out-Null
Set-Content -LiteralPath '$dirB\config.json' -Value '{"tailscale_streaming":$tailscaleJson}' -Encoding ascii
`$launchScript = @'
`$env:BIGSCREEN_ACCEPTANCE_ISOLATED_V1 = '$idB'
`$env:BIGSCREEN_ACCEPTANCE_STREAMING_V1 = '1'
`$env:BIGSCREEN_ACCEPTANCE_TAILSCALE_ONLY_V1 = '$([int][bool]$Tailscale)'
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
    foreach ($option in $sshOptions) { $tunnelPsi.ArgumentList.Add($option) }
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
            if ($candidate.local_peer.port -gt 0 -and ($Tailscale -or $candidate.local_peer.ip)) {
                $stB = $candidate
                break
            }
        } catch {
            Start-Sleep -Milliseconds 250
        }
    }
    if (!$stB) { throw 'Node B control server via SSH tunnel did not report its endpoint' }

    $psiA = [Diagnostics.ProcessStartInfo]::new($localFile.FullName)
    $psiA.UseShellExecute = $false
    [IO.File]::WriteAllText((Join-Path $dirA 'portable.dat'), '')
    $psiA.WorkingDirectory = $dirA
    $psiA.Environment['BIGSCREEN_ACCEPTANCE_ISOLATED_V1'] = $idA
    $psiA.Environment['BIGSCREEN_ACCEPTANCE_STREAMING_V1'] = '1'
    if ($Tailscale) { $psiA.Environment['BIGSCREEN_ACCEPTANCE_TAILSCALE_ONLY_V1'] = '1' }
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
    $hostIpB = if ($Tailscale) { $remoteIp } else { [string]$renamedB.ip }
    if (!$hostIpB) { throw "Node B on '$RemoteHost' has no LAN IP" }

    $discoveredPeer = $null
    $discoveryTimeout = if ($Tailscale) { 40 } else { 8 }
    $discoveryTimer = [Diagnostics.Stopwatch]::StartNew()
    while ($discoveryTimer.Elapsed.TotalSeconds -lt $discoveryTimeout) {
        $stA = Invoke-NodeApi -Port $portA -Token $tokA -Method 'GET' -Path '/control/v1/status'
        $discoveredPeer = $stA.peers | Where-Object { $_.node_id -eq $nodeIdB } | Select-Object -First 1
        if ($discoveredPeer) { break }
        Start-Sleep -Milliseconds 250
    }
    if ($Tailscale) {
        if ($discoveredPeer.connection -notlike 'tailscale*' -or $discoveredPeer.ip -ne $hostIpB) {
            throw "Tailscale discovery failed (client status: $($stA.tailscale.state), expected host: $hostIpB)"
        }
        $report.evidence.peer_connection = $discoveredPeer.connection
    } else {
        $report.evidence.mdns_discovered = [bool]$discoveredPeer
    }
    $report.evidence.host_ip = $hostIpB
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
    $pairTimer = [Diagnostics.Stopwatch]::StartNew()
    $appsResp = Invoke-NodeApi -Port $portA -Token $tokA -Method 'POST' -Path '/control/v1/stream/apps' -Body @{ node_id = $nodeIdB } -TimeoutSec 45
    $report.evidence.pair_and_apps_ms = $pairTimer.ElapsedMilliseconds
    if (!($appsResp.apps -contains 'Desktop')) {
        throw "Expected 'Desktop' in paired apps list, got: $($appsResp.apps -join ', ')"
    }
    $profileDir = Join-Path $dirA "moonlight\$nodeIdB"
    $profileFile = Join-Path $profileDir 'Moonlight Game Streaming Project\Moonlight.ini'
    if (!(Select-String -LiteralPath $profileFile -SimpleMatch '[hosts]' -Quiet)) {
        throw 'Managed peer pairing was not saved in its device profile'
    }
    $report.evidence.device_profile = $true
    $report.evidence.apps = @($appsResp.apps)
    $report.phases[$phase] = 'PASS'

    $phase = 'streamAndFrames'
    $first = Test-StreamFrames
    $remoteLog = "$dirB\host-engine\sunshine.log"
    if ($ArtifactsDir) {
        New-Item -ItemType Directory -Path $ArtifactsDir -Force | Out-Null
        $savedLog = Join-Path $ArtifactsDir 'sunshine.log'
        & scp @sshOptions -o BatchMode=yes -o ConnectTimeout=10 "${RemoteHost}:$remoteLog" $savedLog | Out-Null
        $report.artifacts = [ordered]@{
            frame1      = $first.f1Path
            frame2      = $first.f2Path
            sunshineLog = $savedLog
        }
    }
    $logTailText = Invoke-RemotePwsh "if (Test-Path -LiteralPath '$remoteLog') { Get-Content -LiteralPath '$remoteLog' -Tail 25 | Out-String }"
    $report.evidence.window_ready = $true
    $report.evidence.launching_ms = $first.launchingMs
    $report.evidence.app_list_checks = $first.appListChecks
    $report.evidence.startup_retry_ms = $first.startupRetryMs
    $report.evidence.window_ready_ms = $first.windowReadyMs
    $report.evidence.first_frame_capture_ms = $first.firstFrameCaptureMs
    $report.evidence.frame1 = $first.frame1
    $report.evidence.frame2 = $first.frame2
    if ($Tailscale) { $report.evidence.tailscale_route = $first.tailnetRoute }
    $report.evidence.sunshine_log_tail = @($logTailText -split "`r?`n" | Where-Object { $_ })
    $report.phases[$phase] = 'PASS'

    $phase = 'automaticRecovery'
    $null = Invoke-RemotePwsh @"
`$listenerPids = @(Get-NetTCPConnection -LocalPort 47990 -State Listen | Select-Object -ExpandProperty OwningProcess -Unique)
if (`$listenerPids.Count -ne 1) { throw 'Could not identify the isolated host engine' }
`$engine = Get-CimInstance Win32_Process -Filter "ProcessId = `$(`$listenerPids[0])"
if (`$engine.ParentProcessId -ne $remotePid -or !`$engine.CommandLine.Contains('$dirB\host-engine\sunshine.conf')) {
    throw 'Port 47990 is not owned by this acceptance host'
}
Stop-Process -Id `$engine.ProcessId -Force -ErrorAction Stop
"@
    $resumed = Test-StreamFrames -prefix 'recovered-' -interruptedPid $first.pid
    $report.evidence.automatic_recovery = @{
        reconnect_detected_ms = $resumed.reconnectMs
        launching_ms = $resumed.launchingMs
        window_ready_ms = $resumed.windowReadyMs
        first_frame_capture_ms = $resumed.firstFrameCaptureMs
        trigger = $resumed.recoveryReason
        frame1 = $resumed.frame1
        frame2 = $resumed.frame2
    }
    if ($Tailscale) { $report.evidence.automatic_recovery.tailscale_route = $resumed.tailnetRoute }
    $report.phases[$phase] = 'PASS'

    $phase = 'reconnect'
    Stop-VerifiedStream $resumed.pid
    $second = Test-StreamFrames 'reconnect-'
    Stop-VerifiedStream $second.pid
    $sessionStarts = @(Invoke-RemotePwsh @"
Get-Content -LiteralPath '$remoteLog' | Select-String -SimpleMatch 'New streaming session started' | ForEach-Object { `$_.Line }
"@)
    if ($sessionStarts -match 'active sessions: (?:[2-9]|[1-9][0-9]+)\]') {
        throw 'The host opened a new stream before closing the previous session'
    }
    $report.evidence.reconnect = @{ launching_ms = $second.launchingMs; app_list_checks = $second.appListChecks; startup_retry_ms = $second.startupRetryMs; window_ready_ms = $second.windowReadyMs; first_frame_capture_ms = $second.firstFrameCaptureMs; frame1 = $second.frame1; frame2 = $second.frame2 }
    $report.phases[$phase] = 'PASS'

    if ($VerifyPairingRepair) {
        $phase = 'pairingRepair'
        if ($first.appListChecks -or $second.appListChecks) {
            throw 'An already paired stream fetched the app list before launching Moonlight'
        }
        $he = Invoke-NodeApi -Port $portB -Token $tokB -Method 'POST' -Path '/control/v1/host-enable' -Body @{ enabled = $false }
        if ($he.enabled -or $he.running) { throw 'The isolated host engine did not stop for the pairing repair test' }
        $null = Invoke-RemotePwsh @"
if (Get-NetTCPConnection -LocalPort 47990 -State Listen -ErrorAction SilentlyContinue) { throw 'An engine is still running' }
`$directory = Get-Item -LiteralPath '$dirB\host-engine'
if (`$directory.FullName -ne '$dirB\host-engine' -or (`$directory.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Unexpected pairing test directory'
}
`$state = Join-Path `$directory.FullName 'sunshine_state.json'
`$original = Get-Content -LiteralPath `$state -Raw | ConvertFrom-Json
if (!`$original.root.uniqueid -or !`$original.root.named_devices -or `$original.root.devices) {
    throw 'Unexpected pairing test state'
}
`$original.root.named_devices = @()
[IO.File]::WriteAllText(`$state, (`$original | ConvertTo-Json -Depth 20), [Text.UTF8Encoding]::new(`$false))
"@
        $he = Invoke-NodeApi -Port $portB -Token $tokB -Method 'POST' -Path '/control/v1/host-enable' -Body @{ enabled = $true } -TimeoutSec 45
        if (!$he.running -or !$he.managed_by_us) { throw 'The isolated host engine did not restart for the pairing repair test' }
        $repaired = Test-StreamFrames -prefix 'repaired-'
        Stop-VerifiedStream $repaired.pid
        if (!$repaired.pairingAttempts -or $repaired.launchAttempts -lt 2 -or $repaired.appListChecks) {
            throw 'Expected an explicit pairing repair followed by stream startup'
        }
        $report.evidence.pairing_repair = @{ pairing_attempts = $repaired.pairingAttempts; launches = $repaired.launchAttempts; first_frame_capture_ms = $repaired.firstFrameCaptureMs }
        $report.phases[$phase] = 'PASS'
    }

    if ($VerifyIphonePairing) {
        $phase = 'manualMoonlightPairing'
        Test-ManualMoonlightPairing
        $report.phases[$phase] = 'PASS'
    }

    $phase = 'hostDisabledAfterPairing'
    $he = Invoke-NodeApi -Port $portB -Token $tokB -Method 'POST' -Path '/control/v1/host-enable' -Body @{ enabled = $false }
    if ($he.enabled -or $he.running) { throw 'Host engine remained active after disable' }
    Assert-StreamDenied '对方尚未开启“允许被串流”'
    if ($VerifyIphonePairing) {
        try {
            $null = Invoke-NodeApi -Port $portB -Token $tokB -Method 'POST' -Path '/control/v1/stream/manual-pin' -Body @{ pin = '0000' }
            throw 'Manual PIN unexpectedly accepted while host streaming was disabled'
        } catch {
            if ($_.Exception.Message -notlike '*请先开启本机的「允许被串流」*') { throw }
        }
    }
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
