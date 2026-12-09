#requires -Version 7.0
[CmdletBinding()]
param(
    [string]$Exe,
    [ValidateNotNullOrEmpty()][string]$AppName = 'Desktop',
    [switch]$MeasureInput,
    [ValidateRange(15, 300)][int]$TimeoutSeconds = 120,
    [ValidateRange(2, 30)][int]$StreamHoldSeconds = 4,
    [string]$ArtifactsDir
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'AcceptanceCommon.ps1')
$report = [ordered]@{
    schema    = 1
    result    = 'FAIL'
    app       = $AppName
    phases    = [ordered]@{}
    evidence  = [ordered]@{}
    artifacts = $null
}
$phase = 'resolve'
$code = 1
$childA = $null
$childB = $null
$dirA = $null
$dirB = $null
$mutex = $null
$owned = $false

function Test-StreamFrames([string]$prefix = '', [int]$interruptedPid = 0, [int]$hostEnginePid = 0) {
    $f1Path = if ($ArtifactsDir) { Join-Path $ArtifactsDir "${prefix}frame1.png" } else { $null }
    $f2Path = if ($ArtifactsDir) { Join-Path $ArtifactsDir "${prefix}frame2.png" } else { $null }
    $markerColor = [Drawing.Color]::FromArgb(26, 176, 206)
    $pollMs = 100
    $markers = @()
    try {
        foreach ($display in [Windows.Forms.Screen]::AllScreens) {
            $r = $display.Bounds
            $form = [Windows.Forms.Form]::new()
            $markers += $form
            $form.FormBorderStyle = 'None'
            $form.StartPosition = 'Manual'
            $form.TopMost = $true
            $form.ShowInTaskbar = $false
            $form.Bounds = [Drawing.Rectangle]::new($r.X + [int]($r.Width * 0.08), $r.Y + [int]($r.Height * 0.08), [int]($r.Width * 0.32), [int]($r.Height * 0.32))
            $form.BackColor = $markerColor
            $form.Show()
            $form.Refresh()
        }
        [Windows.Forms.Application]::DoEvents()

        $startupLimit = if ($interruptedPid) { [Math]::Min(45, $TimeoutSeconds) } else { $TimeoutSeconds }
        $requiredWindows = if ($interruptedPid) { 2 } else { 1 }
        $moonlightPid = 0
        $moonlightHwnd = [IntPtr]::Zero
        $windowReadyMs = $null
        $recoveryReason = $null
        $sw = [Diagnostics.Stopwatch]::StartNew()
        if ($interruptedPid) {
            Stop-Process -Id $hostEnginePid -Force -ErrorAction Stop
        } else {
            $null = Invoke-NodeApi -Port $portA -Token $tokA -Method 'POST' -Path '/control/v1/stream/start' -Body @{
                node_id = $nodeIdB
                app_name = $AppName
            }
        }
        while ($sw.Elapsed.TotalSeconds -lt $startupLimit) {
            $stA = Invoke-NodeApi -Port $portA -Token $tokA -Method 'GET' -Path '/control/v1/status'
            if ($stA.last_stream_error) { throw "Stream start error: $($stA.last_stream_error)" }
            $failedEvt = $stA.stream_events | Where-Object { $_.stage -eq 'failed' } | Select-Object -First 1
            if ($failedEvt) { throw "Stream failed: $($failedEvt.message)" }
            $readyEvents = @($stA.stream_events | Where-Object { $_.stage -eq 'window_ready' -and $_.window_ready })
            if ($readyEvents.Count -ge $requiredWindows -and $stA.active_app.pid -and $stA.active_app.pid -ne $interruptedPid) {
                if ($null -eq $windowReadyMs) { $windowReadyMs = $sw.ElapsedMilliseconds }
                $moonlightPid = [int]$stA.active_app.pid
                $moonlightHwnd = [AcceptanceWin32]::FindVisibleStreamWindow([uint32]$moonlightPid)
                if ($moonlightHwnd -ne [IntPtr]::Zero) { break }
            }
            [Windows.Forms.Application]::DoEvents()
            Start-Sleep -Milliseconds $pollMs
        }
        if ($moonlightHwnd -eq [IntPtr]::Zero) {
            if ($interruptedPid) { throw 'Stream did not recover automatically after the host process stopped' }
            throw 'Moonlight stream did not open a visible video window'
        }
        if ($interruptedPid) {
            $recoveryEvents = @($stA.stream_events | Where-Object stage -EQ 'reconnect')
            if ($recoveryEvents.Count -ne 1) { throw 'Expected one automatic recovery attempt' }
            $recoveryReason = $recoveryEvents[0].message
        }

        # Keep the source patches outside the receiver's screen rectangle so
        # the marker must travel over video to appear in the captured window.
        $screen = [Windows.Forms.Screen]::FromHandle($moonlightHwnd).Bounds
        $w = [int]($screen.Width / 2)
        $h = [int]($screen.Height / 2)
        $topmost = [IntPtr](-1)
        $noActivate = 0x10
        if (![AcceptanceWin32]::SetWindowPos($moonlightHwnd, $topmost, $screen.Right-$w, $screen.Bottom-$h, $w, $h, $noActivate)) {
            throw 'Unable to position the Moonlight receiver for loopback verification'
        }
        $frames = foreach ($index in 1,2) {
            if ($index -eq 2) {
                $markerColor = [Drawing.Color]::FromArgb(210, 71, 142)
                foreach ($form in $markers) { $form.BackColor = $markerColor; $form.Refresh() }
            }
            $timer = [Diagnostics.Stopwatch]::StartNew()
            $frame = $null
            $overlaps = $false
            $alternateColor = [Drawing.Color]::FromArgb($markerColor.R + 16, $markerColor.G, $markerColor.B)
            $paintColor = $markerColor
            do {
                [Windows.Forms.Application]::DoEvents()
                $rect = New-Object AcceptanceWin32+RECT
                if (![AcceptanceWin32]::GetWindowRect($moonlightHwnd, [ref]$rect)) { throw 'Moonlight window disappeared' }
                $receiver = [Drawing.Rectangle]::FromLTRB($rect.Left,$rect.Top,$rect.Right,$rect.Bottom)
                $overlaps = $false
                foreach ($form in $markers) {
                    if ($receiver.IntersectsWith($form.Bounds)) { $overlaps = $true; break }
                }
                if ($overlaps) {
                    # Moonlight can apply its fullscreen geometry after window_ready.
                    if (![AcceptanceWin32]::SetWindowPos($moonlightHwnd, $topmost, $screen.Right-$w, $screen.Bottom-$h, $w, $h, $noActivate)) {
                        throw 'Unable to reposition the Moonlight receiver'
                    }
                } else {
                    # A fullscreen transition can cover the markers after the
                    # window moves. Restore their topmost position before sampling.
                    foreach ($form in $markers) {
                        if (![AcceptanceWin32]::SetWindowPos($form.Handle, [IntPtr](-1), 0, 0, 0, 0, 0x13)) {
                            throw 'Unable to position the loopback source marker'
                        }
                        $form.BackColor = $paintColor
                        $form.Refresh()
                    }
                    $out = if ($index -eq 1) { $f1Path } else { $f2Path }
                    $frame = Capture-WindowFrame -Hwnd $moonlightHwnd -Region $receiver -OutPath $out -MarkerColor $markerColor -Clock $sw
                    if ($frame.markerSamples -ge 12) { break }
                    # Desktop duplication can wait for changed pixels when the
                    # same session resumes. Vary the paint within the color match.
                    $paintColor = if ($paintColor -eq $markerColor) { $alternateColor } else { $markerColor }
                }
                Start-Sleep -Milliseconds $pollMs
            } while ($timer.Elapsed.TotalSeconds -lt 15)
            if ($overlaps) { throw 'Source marker overlaps the receiver window' }
            if (!$frame -or $frame.markerSamples -lt 12) { throw "Source marker missing from Moonlight frame $index" }
            $frame
        }
        $frame1, $frame2 = $frames
    } finally {
        foreach ($form in $markers) { $form.Dispose() }
    }
    $visibleMs = $sw.ElapsedMilliseconds - $windowReadyMs
    $remainingWaitMs = [Math]::Max(0, ($StreamHoldSeconds * 1000) - $visibleMs)
    if ($remainingWaitMs -gt 0) { Start-Sleep -Milliseconds $remainingWaitMs }

    return @{
        pid = $moonlightPid
        windowReadyMs = $windowReadyMs
        recoveryReason = $recoveryReason
        firstVerifiedFrameMs = $frame1.captured_at_ms
        frame1 = $frame1
        frame2 = $frame2
        f1Path = $f1Path
        f2Path = $f2Path
    }
}

function Stop-VerifiedStream([int]$expectedPid) {
    $reply = Invoke-NodeApi -Port $portA -Token $tokA -Method POST -Path '/control/v1/stream/stop'
    if ($reply.pid -ne $expectedPid -or (Get-Process -Id $expectedPid -ErrorAction SilentlyContinue)) {
        throw "Moonlight process $expectedPid did not stop"
    }
}

function Assert-StreamDenied([string]$reason) {
    $body = @{ node_id = $nodeIdB }
    $request = @{
        Uri = "http://127.0.0.1:$portA/control/v1/stream/apps"
        Headers = @{ Authorization = "Bearer $tokA" }
        Method = 'POST'
        ContentType = 'application/json'
        Body = ($body | ConvertTo-Json)
        SkipHttpErrorCheck = $true
        StatusCodeVariable = 'statusCode'
        TimeoutSec = 30
    }
    $apps = Invoke-RestMethod @request
    if ($statusCode -ne 502 -or $apps.error -ne $reason) {
        throw "Expected apps denial '$reason', got HTTP $statusCode ($($apps.error))"
    }
    $null = Invoke-NodeApi -Port $portA -Token $tokA -Method POST -Path '/control/v1/stream/start' -Body $body
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        $st = Invoke-NodeApi -Port $portA -Token $tokA -Method GET -Path '/control/v1/status'
        if ($st.active_app -or $st.stream_events.Count) { throw 'Denied start reached the Moonlight launcher' }
        if ($st.last_stream_error) { break }
        Start-Sleep -Milliseconds 100
    } while ($timer.Elapsed.TotalSeconds -lt 15)
    if ($st.last_stream_error -ne $reason) { throw "Unexpected stream denial: $($st.last_stream_error)" }
}

try {
    if (!$IsWindows) { Skip-Run 'Windows desktop required' }

    $Exe = Resolve-BigScreenExe -Exe $Exe -PreferRepo
    $file = Get-Item -LiteralPath $Exe
    $report.phases[$phase] = 'PASS'

    $phase = 'preflight'
    $binText = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($file.FullName))
    if (!$binText.Contains('BIGSCREEN_ACCEPTANCE_ISOLATED_V1') -or !$binText.Contains('BIGSCREEN_ACCEPTANCE_STREAMING_V1')) {
        Skip-Run 'Binary predates isolated streaming acceptance'
    }

    Ensure-AcceptanceWin32 -WithForms

    $session = [Diagnostics.Process]::GetCurrentProcess().SessionId
    if (![AcceptanceWin32]::Interactive($session)) { Skip-Run 'No unlocked active input desktop' }

    $mutex = [Threading.Mutex]::new($false, 'Local\BigScreenStreamingAcceptance')
    try { $owned = $mutex.WaitOne(0) } catch [Threading.AbandonedMutexException] { $owned = $true }
    if (!$owned -or (Get-Process -Name 'bigscreen-tv', $file.BaseName -ErrorAction SilentlyContinue)) {
        Skip-Run 'Another BigScreen instance or acceptance run exists'
    }
    if (Get-NetTCPConnection -LocalPort 47990 -State Listen -ErrorAction SilentlyContinue) {
        Skip-Run 'Port 47990 is already in use by an external Apollo/Sunshine instance'
    }
    $report.phases[$phase] = 'PASS'

    $phase = 'launch'
    $idA = [Guid]::NewGuid().ToString()
    $idB = [Guid]::NewGuid().ToString()
    $dirA = (New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) "bigscreen-acceptance-$idA")).FullName
    $dirB = (New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) "bigscreen-acceptance-$idB")).FullName

    @{
        streaming_quality = @{
            resolution   = '720p'
            fps          = 30
            bitrate_kbps = 5000
        }
    } | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $dirA 'config.json') -Encoding utf8

    $childB = Start-IsolatedNode -ExeFile $file -RunId $idB -Dir $dirB -Streaming
    $nodeB = Wait-LocalNodeReady -Child $childB -Dir $dirB -Label 'Node B (Host)' -TimeoutSeconds $TimeoutSeconds
    $childA = Start-IsolatedNode -ExeFile $file -RunId $idA -Dir $dirA -Streaming
    $nodeA = Wait-LocalNodeReady -Child $childA -Dir $dirA -Label 'Node A (Client)' -TimeoutSeconds $TimeoutSeconds
    $portA = [int]$nodeA.ctrl.port; $tokA = [string]$nodeA.ctrl.token
    $portB = [int]$nodeB.ctrl.port; $tokB = [string]$nodeB.ctrl.token
    $hostNameB = "BigScreen-Loopback-$($idB.Substring(0, 6))"
    $renamedB = Invoke-NodeApi -Port $portB -Token $tokB -Method 'POST' -Path '/control/v1/device-name' -Body @{ name = $hostNameB }
    $nodeIdB = [string]$renamedB.node_id
    $peerPortB = [int]$renamedB.port
    $report.phases[$phase] = 'PASS'

    $phase = 'trust'
    Complete-MutualTrust -PortA $portA -TokA $tokA -PortB $portB -TokB $tokB -NodeIdB $nodeIdB -HostNameB $hostNameB -HostIpB '127.0.0.1' -PeerPortB $peerPortB
    $report.phases[$phase] = 'PASS'

    $phase = 'directionalGuard'
    $stA = Invoke-NodeApi -Port $portA -Token $tokA -Method 'GET' -Path '/control/v1/status'
    $peerB = $stA.peers | Where-Object { $_.node_id -eq $nodeIdB } | Select-Object -First 1
    if ($peerB.stream_authorized) { throw 'stream_authorized should be false while host_enabled is false' }
    $blocked = $false
    try {
        $null = Invoke-NodeApi -Port $portA -Token $tokA -Method 'POST' -Path '/control/v1/stream/apps' -Body @{ node_id = $nodeIdB }
    } catch {
        $blocked = $true
    }
    if (!$blocked) { throw 'Streaming apps fetch should be rejected while host_enabled is false' }
    $report.phases[$phase] = 'PASS'

    $phase = 'configSync'
    Assert-ConfigSyncTheme -PortA $portA -TokA $tokA -PortB $portB -TokB $tokB -NodeIdB $nodeIdB
    $report.phases[$phase] = 'PASS'

    $phase = 'hostEngine'
    $he = Invoke-NodeApi -Port $portB -Token $tokB -Method 'POST' -Path '/control/v1/host-enable' -Body @{ enabled = $true } -TimeoutSec 45
    if (!$he.running -or !$he.managed_by_us) {
        throw "Node B Apollo host engine failed to start (running=$($he.running), managed=$($he.managed_by_us))"
    }
    $sunshineLog = Join-Path $dirB 'host-engine\sunshine.log'
    if (!(Test-Path -LiteralPath $sunshineLog)) { throw 'Missing Node B sunshine.log' }
    $report.phases[$phase] = 'PASS'

    $phase = 'streamOnlyApproval'
    $streamRequest = Invoke-NodeApi -Port $portA -Token $tokA -Method POST -Path '/control/v1/trust/request' -Body @{
        node_id = $nodeIdB
        device_name = $hostNameB
        ip = '127.0.0.1'
        port = $peerPortB
        stream_only = $true
    }
    $stB = Invoke-NodeApi -Port $portB -Token $tokB -Method GET -Path '/control/v1/status'
    if (!($stB.pending_trust | Where-Object { $_.request_id -eq $streamRequest.request_id -and $_.stream_only })) {
        throw 'Node B did not receive a stream-only request'
    }
    $null = Invoke-NodeApi -Port $portB -Token $tokB -Method POST -Path '/control/v1/trust/respond' -Body @{
        request_id = $streamRequest.request_id
        accept = $true
    }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    do {
        $stA = Invoke-NodeApi -Port $portA -Token $tokA -Method GET -Path '/control/v1/status'
        $peerB = $stA.peers | Where-Object { $_.node_id -eq $nodeIdB }
        if ($peerB.stream_only) { break }
        Start-Sleep -Milliseconds 250
    } while ($sw.Elapsed.TotalSeconds -lt 15)
    if (!$peerB.stream_only) { throw 'Node A did not persist the stream-only approval' }
    foreach ($pair in @(
        @{ port = $portA; token = $tokA; node = $nodeIdB },
        @{ port = $portB; token = $tokB; node = $stA.local_peer.node_id }
    )) {
        $blocked = $false
        try {
            $null = Invoke-NodeApi -Port $pair.port -Token $pair.token -Method POST -Path '/control/v1/config/sync' -Body @{ node_id = $pair.node }
        } catch {
            if ($_.Exception.Message -notlike '*尚未允许共享配置*') { throw }
            $blocked = $true
        }
        if (!$blocked) { throw 'Streaming-only approval allowed shared config sync' }
    }
    $report.phases[$phase] = 'PASS'

    $phase = 'pairAndApps'
    $moonlightProfile = Join-Path $dirA "moonlight\$nodeIdB\Moonlight Game Streaming Project"
    $null = New-Item -ItemType Directory -Path $moonlightProfile -Force
    # The simulated host and receiver share a monitor. Moonlight must start in
    # a window so a fullscreen surface cannot obscure their separate regions.
    [IO.File]::WriteAllLines((Join-Path $moonlightProfile 'Moonlight.ini'), @(
        '[General]',
        'mdns=false',
        'detectnetblocking=false',
        'windowmode=2'
    ))
    $appsResp = Invoke-NodeApi -Port $portA -Token $tokA -Method 'POST' -Path '/control/v1/stream/apps' -Body @{ node_id = $nodeIdB } -TimeoutSec 45
    if (!($appsResp.apps -contains $AppName)) {
        throw "Expected '$AppName' in paired apps list, got: $($appsResp.apps -join ', ')"
    }
    $report.evidence.apps = @($appsResp.apps)
    $report.phases[$phase] = 'PASS'

    $phase = 'streamAndFrames'
    $first = Test-StreamFrames
    $frame1 = $first.frame1
    $frame2 = $first.frame2
    $f1Path = $first.f1Path
    $f2Path = $first.f2Path
    if ($ArtifactsDir) {
        New-Item -ItemType Directory -Path $ArtifactsDir -Force | Out-Null
        $savedLog = Join-Path $ArtifactsDir 'sunshine.log'
        Copy-Item -LiteralPath $sunshineLog -Destination $savedLog -Force
        $report.artifacts = [ordered]@{
            frame1      = $f1Path
            frame2      = $f2Path
            sunshineLog = $savedLog
        }
    }
    $logTail = @(Get-Content -LiteralPath $sunshineLog -Tail 25 -ErrorAction SilentlyContinue)
    $report.evidence.window_ready = $true
    $report.evidence.window_ready_ms = $first.windowReadyMs
    $report.evidence.first_verified_frame_ms = $first.firstVerifiedFrameMs
    $report.evidence.frame1 = $frame1
    $report.evidence.frame2 = $frame2
    $report.evidence.sunshine_log_tail = $logTail
    $report.phases[$phase] = 'PASS'

    if ($MeasureInput) {
        $phase = 'inputToVideo'
        $receiver = [AcceptanceWin32]::FindVisibleStreamWindow([uint32]$first.pid)
        $inputProbe = Join-Path $PSScriptRoot 'measure-streaming-input.ps1'
        $inputResult = & $inputProbe -Loopback -WindowHandle $receiver.ToInt64() -Samples 16 | ConvertFrom-Json
        $report.evidence.input_to_video = $inputResult
        if ($inputResult.completed -ne $inputResult.samples) { throw 'The input marker did not return for every sample' }
        $report.phases[$phase] = 'PASS'
    }

    $phase = 'automaticRecovery'
    $listenerPids = @(Get-NetTCPConnection -LocalPort 47990 -State Listen | Select-Object -ExpandProperty OwningProcess -Unique)
    if ($listenerPids.Count -ne 1) { throw 'Could not identify the isolated host engine' }
    $engineProcess = Get-CimInstance Win32_Process -Filter "ProcessId = $($listenerPids[0])"
    $engineConfig = Join-Path $dirB 'host-engine\sunshine.conf'
    if ($engineProcess.ParentProcessId -ne $childB.Id -or !$engineProcess.CommandLine.Contains($engineConfig)) {
        throw 'Port 47990 is not owned by this acceptance host'
    }
    $resumed = Test-StreamFrames -prefix 'recovered-' -interruptedPid $first.pid -hostEnginePid $engineProcess.ProcessId
    $report.evidence.automatic_recovery = @{
        window_ready_ms = $resumed.windowReadyMs
        first_verified_frame_ms = $resumed.firstVerifiedFrameMs
        trigger = $resumed.recoveryReason
        frame1 = $resumed.frame1
        frame2 = $resumed.frame2
    }
    $report.phases[$phase] = 'PASS'

    $phase = 'reconnect'
    Stop-VerifiedStream $resumed.pid
    $second = Test-StreamFrames 'reconnect-'
    Stop-VerifiedStream $second.pid
    $report.evidence.reconnect = @{
        window_ready_ms = $second.windowReadyMs
        first_verified_frame_ms = $second.firstVerifiedFrameMs
        frame1 = $second.frame1
        frame2 = $second.frame2
    }
    $report.phases[$phase] = 'PASS'

    $phase = 'hostDisabledAfterPairing'
    $he = Invoke-NodeApi -Port $portB -Token $tokB -Method POST -Path '/control/v1/host-enable' -Body @{ enabled = $false }
    if ($he.enabled -or $he.running) { throw 'Host engine remained active after disable' }
    Assert-StreamDenied '对方尚未开启“允许被串流”'
    $report.phases[$phase] = 'PASS'

    $phase = 'remoteTrustRevoked'
    $he = Invoke-NodeApi -Port $portB -Token $tokB -Method POST -Path '/control/v1/host-enable' -Body @{ enabled = $true } -TimeoutSec 45
    if (!$he.running -or !$he.managed_by_us) { throw 'Host failed to restart before trust revocation' }
    $apps = Invoke-NodeApi -Port $portA -Token $tokA -Method POST -Path '/control/v1/stream/apps' -Body @{ node_id = $nodeIdB } -TimeoutSec 45
    if ($apps.apps -notcontains $AppName) { throw 'Missing positive control before revocation' }
    $null = Invoke-NodeApi -Port $portB -Token $tokB -Method POST -Path '/control/v1/trust/remove' -Body @{ node_id = $stA.local_peer.node_id }
    Assert-StreamDenied '对方已拒绝互信访问'
    $report.phases[$phase] = 'PASS'

    $phase = 'teardown'
    $null = [AcceptanceWin32]::PostMessage([IntPtr]([long]$nodeA.ready.hwnd), 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
    $null = [AcceptanceWin32]::PostMessage([IntPtr]([long]$nodeB.ready.hwnd), 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
    if (!$childA.WaitForExit($TimeoutSeconds * 1000) -or $childA.ExitCode -ne 0) {
        throw "Node A failed to exit cleanly ($($childA.ExitCode))"
    }
    if (!$childB.WaitForExit($TimeoutSeconds * 1000) -or $childB.ExitCode -ne 0) {
        throw "Node B failed to exit cleanly ($($childB.ExitCode))"
    }
    Start-Sleep -Milliseconds 500
    if (Get-NetTCPConnection -LocalPort 47990 -State Listen -ErrorAction SilentlyContinue) {
        throw 'Port 47990 remained open after teardown'
    }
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
        if ($ArtifactsDir -and $dirB) {
            $fallbackLog = Join-Path $dirB 'host-engine\sunshine.log'
            if (Test-Path -LiteralPath $fallbackLog) {
                New-Item -ItemType Directory -Path $ArtifactsDir -Force | Out-Null
                Copy-Item -LiteralPath $fallbackLog -Destination (Join-Path $ArtifactsDir 'sunshine.log') -Force -ErrorAction SilentlyContinue
            }
        }
        foreach ($c in @($childA, $childB)) {
            if ($c -and !$c.HasExited) {
                $c.Kill($true)
                $null = $c.WaitForExit(5000)
                $report.forcedCleanup = $true
            }
        }
        foreach ($d in @($dirA, $dirB)) { Remove-AcceptanceDir -Path $d }
    } catch {
        $report.result = 'FAIL'
        $report.cleanupError = $_.Exception.Message
        $code = 1
    }
    if ($childA) { $childA.Dispose() }
    if ($childB) { $childB.Dispose() }
    if ($owned) { $mutex.ReleaseMutex() }
    if ($mutex) { $mutex.Dispose() }
}
$report | ConvertTo-Json -Depth 6 -Compress
exit $code
