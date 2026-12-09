#requires -Version 7.0
[CmdletBinding()]
param([string]$Exe, [string]$ExpectedVersion, [string]$ExpectedSha256,
      [string]$ExpectedCommit, [ValidateRange(1,300)][int]$TimeoutSeconds = 45)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'AcceptanceCommon.ps1')
$report = [ordered]@{ schema = 1; result = 'FAIL'; phases = [ordered]@{}; identity = $null }
$phase = 'resolve'
$code = 1
$child = $null
$dir = $null
$lock = $null
$mutex = $null
$owned = $false
try {
    if (!$IsWindows) { Skip-Run 'Windows desktop required' }
    $Exe = Resolve-BigScreenExe -Exe $Exe -ShortcutOnly
    $file = Get-Item -LiteralPath $Exe
    $report.phases[$phase] = 'PASS'
    $phase = 'identity'
    $lock = [IO.File]::Open($file.FullName,'Open','Read','Read')
    $hash = (Get-FileHash -InputStream $lock -Algorithm SHA256).Hash
    $version = $file.VersionInfo.ProductVersion
    $report.identity = [ordered]@{ path=$file.FullName; version=$version; sha256=$hash; commit=$null }
    if ($file.VersionInfo.ProductName -ne 'BigScreen TV' -or !$version) { throw 'Unexpected product identity' }
    if ($ExpectedVersion -and $ExpectedVersion -ne $version) { throw 'ProductVersion mismatch' }
    if ($ExpectedSha256 -and $ExpectedSha256 -ne $hash) { throw 'SHA256 mismatch' }
    $report.phases[$phase] = 'PASS'
    $phase = 'preflight'
    if (![Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($file.FullName)).Contains('BIGSCREEN_ACCEPTANCE_ISOLATED_V1')) {
        Skip-Run 'Binary predates isolated desktop acceptance'
    }
    Ensure-AcceptanceWin32
    $session = [Diagnostics.Process]::GetCurrentProcess().SessionId
    if (![AcceptanceWin32]::Interactive($session)) { Skip-Run 'No unlocked active input desktop' }
    $mutex = [Threading.Mutex]::new($false,'Local\BigScreenDesktopAcceptance')
    try { $owned = $mutex.WaitOne(0) } catch [Threading.AbandonedMutexException] { $owned = $true }
    if (!$owned -or (Get-Process -Name 'bigscreen-tv',$file.BaseName -ErrorAction SilentlyContinue)) {
        Skip-Run 'Another BigScreen instance or acceptance run exists'
    }
    $report.phases[$phase] = 'PASS'
    $phase = 'launch'
    $id = [Guid]::NewGuid().ToString()
    $newDir = Join-Path ([IO.Path]::GetTempPath()) "bigscreen-acceptance-$id"
    $dir = (New-Item -ItemType Directory -Path $newDir).FullName
    $child = Start-IsolatedNode -ExeFile $file -RunId $id -Dir $dir
    $report.pid = $child.Id
    $report.phases[$phase] = 'PASS'
    $phase = 'mainUi'
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $signal = Join-Path $dir 'ready.json'
    while ($true) {
        if ($child.HasExited) { throw "Exited before readiness ($($child.ExitCode))" }
        if (![AcceptanceWin32]::Interactive($session)) { Skip-Run 'Interactive desktop lost' }
        if (Test-Path -LiteralPath $signal) {
            $ready = Get-Content -LiteralPath $signal -Raw | ConvertFrom-Json
            $hwnd = [IntPtr]([long]$ready.hwnd)
            if ($ready.pid -eq $child.Id -and [AcceptanceWin32]::VisibleMain($hwnd,$child.Id)) { break }
        }
        if ($watch.Elapsed.TotalSeconds -ge $TimeoutSeconds) { throw 'Visible foreground main UI did not become ready' }
        Start-Sleep -Milliseconds 100
    }
    $report.identity.commit = $ready.commit
    if ($ExpectedCommit -and $ExpectedCommit -ne $ready.commit) { throw 'Embedded commit missing or mismatched' }
    $report.phases[$phase] = 'PASS'
    $phase = 'exit'
    if (![AcceptanceWin32]::PostMessage($hwnd,0x10,[IntPtr]::Zero,[IntPtr]::Zero)) { throw 'Main window close request failed' }
    if (!$child.WaitForExit($TimeoutSeconds * 1000)) { throw 'Normal exit timed out' }
    if ($child.ExitCode -ne 0) { throw "Unexpected application exit code $($child.ExitCode)" }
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
        if ($child -and !$child.HasExited) {
            $child.Kill($true)
            if (!$child.WaitForExit(5000)) { throw 'Owned process tree did not exit' }
            $report.forcedCleanup = $true
        }
        Remove-AcceptanceDir -Path $dir -ThrowOnError
    } catch {
        $report.result='FAIL'; $report.cleanupError=$_.Exception.Message; $code=1
    }
    if ($child) { $child.Dispose() }
    if ($owned) { $mutex.ReleaseMutex() }
    if ($mutex) { $mutex.Dispose() }
    if ($lock) { $lock.Dispose() }
}
$report | ConvertTo-Json -Depth 5 -Compress
exit $code
