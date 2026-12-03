#requires -Version 7.0
[CmdletBinding()]
param([string]$Exe, [string]$ExpectedVersion, [string]$ExpectedSha256,
      [string]$ExpectedCommit, [ValidateRange(1,300)][int]$TimeoutSeconds = 45)

$ErrorActionPreference = 'Stop'
$report = [ordered]@{ schema = 1; result = 'FAIL'; phases = [ordered]@{}; identity = $null }
$phase = 'resolve'
$code = 1
$child = $null
$dir = $null
$lock = $null
$mutex = $null
$owned = $false
function Skip-Run($reason) {
    throw [OperationCanceledException]::new($reason)
}
try {
    if (!$IsWindows) { Skip-Run 'Windows desktop required' }
    if (!$Exe) {
        $shell = New-Object -ComObject WScript.Shell
        $targets = @(foreach ($scope in 'DesktopDirectory','CommonDesktopDirectory') {
            $link = Join-Path ([Environment]::GetFolderPath($scope)) 'BigScreen TV.lnk'
            if (Test-Path -LiteralPath $link) { $shell.CreateShortcut($link).TargetPath }
        })
        $targets = @($targets | Sort-Object -Unique)
        if ($targets.Count -ne 1) { throw 'Specify -Exe to resolve missing or ambiguous shortcuts' }
        $Exe = $targets[0]
    }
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
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class AcceptanceDesktop {
    [DllImport("user32.dll")] static extern IntPtr OpenInputDesktop(uint f,bool i,uint access);
    [DllImport("user32.dll")] static extern bool CloseDesktop(IntPtr desk);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern bool GetUserObjectInformation(IntPtr d,int i,StringBuilder b,int n,out int used);
    [DllImport("wtsapi32.dll")] static extern bool WTSQuerySessionInformation(IntPtr server,int id,int info,out IntPtr data,out int bytes);
    [DllImport("wtsapi32.dll")] static extern void WTSFreeMemory(IntPtr data);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr hwnd);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd,out uint pid);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr hwnd,StringBuilder name,int length);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hwnd,uint msg,IntPtr w,IntPtr l);
    public static bool Interactive(int session) {
        IntPtr state; int size;
        if (session==0 || !WTSQuerySessionInformation(IntPtr.Zero,session,8,out state,out size)) return false;
        try { if(size<4 || Marshal.ReadInt32(state)!=0) return false; } finally { WTSFreeMemory(state); }
        IntPtr desk=OpenInputDesktop(0,false,1);
        if(desk==IntPtr.Zero) return false;
        try { var name=new StringBuilder(128); int used;
            return GetUserObjectInformation(desk,2,name,256,out used) && name.ToString()=="Default";
        } finally { CloseDesktop(desk); }
    }
    public static bool VisibleMain(IntPtr hwnd,uint owner) {
        uint pid; GetWindowThreadProcessId(hwnd,out pid);
        var title=new StringBuilder(128); GetWindowText(hwnd,title,128);
        return pid==owner && title.ToString()=="BigScreen TV" && IsWindowVisible(hwnd)
            && !IsIconic(hwnd) && GetForegroundWindow()==hwnd;
    }
}
"@
    $session = [Diagnostics.Process]::GetCurrentProcess().SessionId
    if (![AcceptanceDesktop]::Interactive($session)) { Skip-Run 'No unlocked active input desktop' }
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
    $start = [Diagnostics.ProcessStartInfo]::new($file.FullName)
    $start.UseShellExecute = $false
    $start.WorkingDirectory = $file.DirectoryName
    $start.Environment['BIGSCREEN_ACCEPTANCE_ISOLATED_V1'] = $id
    $start.Environment['WEBVIEW2_USER_DATA_FOLDER'] = Join-Path $dir 'webview'
    $child = [Diagnostics.Process]::Start($start)
    $report.pid = $child.Id
    $report.phases[$phase] = 'PASS'
    $phase = 'mainUi'
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $signal = Join-Path $dir 'ready.json'
    while ($true) {
        if ($child.HasExited) { throw "Exited before readiness ($($child.ExitCode))" }
        if (![AcceptanceDesktop]::Interactive($session)) { Skip-Run 'Interactive desktop lost' }
        if (Test-Path -LiteralPath $signal) {
            $ready = Get-Content -LiteralPath $signal -Raw | ConvertFrom-Json
            $hwnd = [IntPtr]([long]$ready.hwnd)
            if ($ready.pid -eq $child.Id -and [AcceptanceDesktop]::VisibleMain($hwnd,$child.Id)) { break }
        }
        if ($watch.Elapsed.TotalSeconds -ge $TimeoutSeconds) { throw 'Visible foreground main UI did not become ready' }
        Start-Sleep -Milliseconds 100
    }
    $report.identity.commit = $ready.commit
    if ($ExpectedCommit -and $ExpectedCommit -ne $ready.commit) { throw 'Embedded commit missing or mismatched' }
    $report.phases[$phase] = 'PASS'
    $phase = 'exit'
    if (![AcceptanceDesktop]::PostMessage($hwnd,0x10,[IntPtr]::Zero,[IntPtr]::Zero)) { throw 'Main window close request failed' }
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
        if ($dir -and [IO.Directory]::Exists($dir)) {
            for ($attempt=0; $attempt -lt 20; $attempt++) {
                try { [IO.Directory]::Delete($dir,$true); break } catch [IO.IOException] {
                    if ($attempt -eq 19) { throw }
                    Start-Sleep -Milliseconds 200
                }
            }
        }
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
