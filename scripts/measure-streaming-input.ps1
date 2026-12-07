#requires -Version 7.0
[CmdletBinding(DefaultParameterSetName = 'Receiver')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Target')][switch]$Target,
    [Parameter(Mandatory, ParameterSetName = 'Receiver')]
    [Parameter(Mandatory, ParameterSetName = 'Loopback')][long]$WindowHandle,
    [Parameter(Mandatory, ParameterSetName = 'Loopback')][switch]$Loopback,
    [ValidateRange(2, 200)][int]$Samples = 30,
    [ValidateRange(250, 15000)][int]$SampleTimeoutMs = 4000,
    [ValidateRange(10, 1800)][int]$TargetSeconds = 300
)

$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'The input probe requires an unlocked Windows desktop' }
if (-not ('StreamingInputProbe' -as [type])) {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing.Common
    $drawingDirectory = Split-Path -Parent ([Drawing.Bitmap].Assembly.Location)
    $references = @((Get-ChildItem -LiteralPath (Join-Path $PSHOME 'ref') -Filter '*.dll' -File).FullName) +
        @((Get-ChildItem -LiteralPath $drawingDirectory -Filter 'System.Private.Windows*.dll' -File).FullName) + @(
        [Windows.Forms.Application].Assembly.Location,
        [Windows.Forms.Message].Assembly.Location,
        [Drawing.Bitmap].Assembly.Location
    )
    Add-Type -Path (Join-Path $PSScriptRoot 'StreamingInputProbe.cs') -ReferencedAssemblies ($references | Select-Object -Unique)
}

$probe = $null
try {
    if ($Target -or $Loopback) {
        if ($Loopback) { [StreamingInputProbe]::PositionLoopbackReceiver([IntPtr]$WindowHandle) }
        $probe = [StreamingInputProbe]::new()
    }
    if ($Target) {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        while ($clock.Elapsed.TotalSeconds -lt $TargetSeconds) {
            [Windows.Forms.Application]::DoEvents()
            Start-Sleep -Milliseconds 8
        }
        return
    }
    if (!$Loopback) {
        Write-Host 'Focus the streaming receiver now. Measurement starts in 4 seconds.'
        Start-Sleep -Seconds 4
    }
    $observations = [StreamingInputProbe]::Measure([IntPtr]$WindowHandle, $Samples, $SampleTimeoutMs, $probe)
    $completed = @($observations | Where-Object { $null -ne $_ } | Sort-Object)
    $median = $null
    $p95 = $null
    if ($completed.Count) {
        $mid = [int][Math]::Floor($completed.Count / 2)
        $median = if ($completed.Count % 2) { $completed[$mid] } else {
            [Math]::Round(($completed[$mid - 1] + $completed[$mid]) / 2, 1)
        }
        $p95 = $completed[[int][Math]::Ceiling(0.95 * $completed.Count) - 1]
    }
    [ordered]@{
        input_mode      = if ($Loopback) { 'window_message' } else { 'foreground_keyboard' }
        samples         = $Samples
        attempted       = $observations.Length
        completed       = $completed.Count
        timeouts        = $observations.Length - $completed.Count
        timeout_ms      = $SampleTimeoutMs
        median_ms       = $median
        p95_ms          = $p95
        max_ms          = if ($completed.Count) { $completed[-1] }
        observations_ms = $observations
    } | ConvertTo-Json -Compress
} finally {
    if ($probe) { $probe.Dispose() }
}
