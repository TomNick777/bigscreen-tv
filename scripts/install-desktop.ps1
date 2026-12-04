$ErrorActionPreference = 'Stop'

function Get-ExecutableHash([string]$path, [switch]$AsNsisPayload) {
    $bytes = [IO.File]::ReadAllBytes($path)
    if ($AsNsisPayload) {
        # Tauri marks the executable as NSIS while bundling, then restores the build output.
        $binary = [Text.Encoding]::GetEncoding(28591).GetString($bytes)
        $marker = $binary.IndexOf('__TAURI_BUNDLE_TYPE_VAR_UNK', [StringComparison]::Ordinal)
        if ($marker -ge 0) {
            [Text.Encoding]::ASCII.GetBytes('__TAURI_BUNDLE_TYPE_VAR_NSS').CopyTo($bytes, $marker)
        }
    }
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        return [Convert]::ToBase64String($sha.ComputeHash($bytes))
    } finally {
        $sha.Dispose()
    }
}

$repo = Split-Path -Parent $PSScriptRoot
$config = Get-Content -LiteralPath (Join-Path $repo 'src-tauri/tauri.conf.json') -Raw | ConvertFrom-Json
$shortcutName = "$($config.productName).lnk"
$desktopFolders = @(
    [Environment]::GetFolderPath('Desktop'),
    [Environment]::GetFolderPath('CommonDesktopDirectory')
)
$shortcutPath = $desktopFolders |
    ForEach-Object { Join-Path $_ $shortcutName } |
    Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
    Select-Object -First 1

if (-not $shortcutPath) {
    throw "Could not find the desktop shortcut: $shortcutName"
}

$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($shortcutPath)
$target = $shortcut.TargetPath
$installDirectory = Split-Path -Parent $target
if ((Split-Path -Leaf $target) -ne 'bigscreen-tv.exe' -or -not (Test-Path -LiteralPath $target -PathType Leaf)) {
    throw "The shortcut target is not an installed BigScreen TV executable: $target"
}
if (-not (Test-Path -LiteralPath (Join-Path $installDirectory 'uninstall.exe') -PathType Leaf)) {
    throw "Could not find an NSIS installation at $installDirectory"
}

Push-Location $repo
try {
    pnpm exec tauri build --bundles nsis
    if ($LASTEXITCODE -ne 0) { throw "Tauri build failed ($LASTEXITCODE)." }
} finally {
    Pop-Location
}

$release = Join-Path $repo 'src-tauri/target/release'
$installer = Join-Path $release "bundle/nsis/$($config.productName)_$($config.version)_x64-setup.exe"
if (-not (Test-Path -LiteralPath $installer -PathType Leaf)) {
    throw "Could not find the built installer: $installer"
}
$built = Join-Path $release 'bigscreen-tv.exe'
$expectedHash = Get-ExecutableHash $built -AsNsisPayload

$running = @(Get-Process -Name 'bigscreen-tv' -ErrorAction SilentlyContinue | Where-Object Path -EQ $target)
foreach ($appProcess in $running) {
    if ($appProcess.CloseMainWindow()) { $null = $appProcess.WaitForExit(5000) }
    if (-not $appProcess.HasExited) {
        Stop-Process -InputObject $appProcess
        $null = $appProcess.WaitForExit(5000)
    }
}

try {
    $install = Start-Process -FilePath $installer -ArgumentList "/S /D=$installDirectory" -WindowStyle Hidden -Wait -PassThru
    if ($install.ExitCode -ne 0) { throw "Installer failed ($($install.ExitCode))." }
    if ((Get-ExecutableHash $target) -ne $expectedHash) {
        throw "The shortcut executable does not match the new build: $target"
    }
    foreach ($runtimeFile in @('libvlc.dll', 'libvlccore.dll', 'plugins/codec/libavcodec_plugin.dll')) {
        $newRuntime = Join-Path $repo "src-tauri/resources/libvlc/$runtimeFile"
        $installedRuntime = Join-Path $installDirectory "resources/libvlc/$runtimeFile"
        if ((Get-ExecutableHash $installedRuntime) -ne (Get-ExecutableHash $newRuntime)) {
            throw "The installed player runtime does not match the new build: $installedRuntime"
        }
    }
    if ($shell.CreateShortcut($shortcutPath).TargetPath -ne $target) {
        $shortcut.Save()
    }
    if ($shell.CreateShortcut($shortcutPath).TargetPath -ne $target) {
        throw "Could not verify the desktop shortcut: $shortcutPath"
    }
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class ShellIconNotify {
    [DllImport("shell32.dll")]
    public static extern void SHChangeNotify(int wEventId, int uFlags, IntPtr dwItem1, IntPtr dwItem2);
}
"@ -ErrorAction SilentlyContinue
    [ShellIconNotify]::SHChangeNotify(0x08000000, 0x0000, [IntPtr]::Zero, [IntPtr]::Zero)
    $ie4 = Join-Path $env:SystemRoot 'System32\ie4uinit.exe'
    if (Test-Path -LiteralPath $ie4 -PathType Leaf) {
        Start-Process -FilePath $ie4 -ArgumentList '-show' -WindowStyle Hidden -ErrorAction SilentlyContinue | Out-Null
    }
    Write-Host "Installed $($config.version): $target"
    Write-Host "Verified desktop shortcut: $shortcutPath"
} finally {
    if ($running.Count -gt 0 -and (Test-Path -LiteralPath $target -PathType Leaf)) {
        Invoke-Item -LiteralPath $shortcutPath
    }
}
