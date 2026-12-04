$ErrorActionPreference = 'Stop'

function Get-FileSha256([string]$path) {
    $file = [IO.File]::OpenRead($path)
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        return [BitConverter]::ToString($sha.ComputeHash($file)).Replace('-', '')
    } finally {
        $sha.Dispose()
        $file.Dispose()
    }
}

function Ensure-VerifiedAsset([string]$cacheDir, [string]$fileName, [string]$url, [string]$expectedHash) {
    $target = Join-Path $cacheDir $fileName
    if ((Test-Path -LiteralPath $target -PathType Leaf) -and (Get-FileSha256 $target) -eq $expectedHash) {
        return $target
    }
    Write-Host "Downloading $fileName..."
    if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Force }
    curl.exe --fail --silent --show-error --location --retry 2 --retry-all-errors --max-time 180 --output $target $url
    if ($LASTEXITCODE -ne 0) {
        throw "Could not download $fileName from $url"
    }
    $actual = Get-FileSha256 $target
    if ($actual -ne $expectedHash) {
        Remove-Item -LiteralPath $target -Force
        throw "SHA-256 mismatch for $fileName (expected $expectedHash, got $actual)"
    }
    return $target
}

$repo = Split-Path -Parent $PSScriptRoot
$cache = Join-Path $repo 'src-tauri/target/streaming-dist'
$null = New-Item -ItemType Directory -Path $cache -Force

# Pinned official upstream releases (verified by SHA-256)
$moonlightZipName = 'MoonlightPortable-x64-6.2.0.zip'
$moonlightUrl = 'https://github.com/moonlight-stream/moonlight-qt/releases/download/v6.2.0/MoonlightPortable-x64-6.2.0.zip'
$moonlightHash = '6F91D268B41ED5CA8066D9D7578DC403B8DB190991FF48F00B1700465F8F7EBF'

$apolloExeName = 'Apollo-0.4.6.exe'
$apolloUrl = 'https://github.com/ClassicOldSong/Apollo/releases/download/v0.4.6/Apollo-0.4.6.exe'
$apolloHash = '42B2AEFAACB3474511517A56B96EE9F0517F30AC38B5DD2FDA9FD5B478F5021A'

$vigemExeName = 'ViGEmBus_1.22.0_x64_x86_arm64.exe'
$vigemUrl = 'https://github.com/nefarius/ViGEmBus/releases/download/v1.22.0/ViGEmBus_1.22.0_x64_x86_arm64.exe'
$vigemHash = '89220A7865076B342892F98865F3499FB7C4CFD673159E89D352C360FD014C6A'

$streamingRoot = Join-Path $repo 'src-tauri/resources/streaming'
$moonlightDir = Join-Path $streamingRoot 'moonlight'
$moonlightMarker = Join-Path $moonlightDir 'source.sha256'
if (!(Test-Path -LiteralPath $moonlightMarker) -or (Get-Content -LiteralPath $moonlightMarker -Raw).Trim() -ne $moonlightHash -or
    !(Test-Path -LiteralPath (Join-Path $moonlightDir 'Moonlight.exe') -PathType Leaf)) {
    $zipPath = Ensure-VerifiedAsset $cache $moonlightZipName $moonlightUrl $moonlightHash
    if (Test-Path -LiteralPath $moonlightDir) { Remove-Item -LiteralPath $moonlightDir -Recurse -Force }
    $null = New-Item -ItemType Directory -Path $moonlightDir -Force
    tar.exe -xf $zipPath -C $moonlightDir
    if ($LASTEXITCODE -ne 0) {
        throw "Could not extract $moonlightZipName"
    }
    if (!(Test-Path -LiteralPath (Join-Path $moonlightDir 'Moonlight.exe') -PathType Leaf)) {
        throw "Moonlight.exe not found after extracting $moonlightZipName"
    }
    Set-Content -LiteralPath $moonlightMarker -Value $moonlightHash -Encoding ascii
}

$installersDir = Join-Path $streamingRoot 'installers'
$null = New-Item -ItemType Directory -Path $installersDir -Force

$apolloDest = Join-Path $installersDir $apolloExeName
if (!(Test-Path -LiteralPath $apolloDest -PathType Leaf) -or (Get-FileSha256 $apolloDest) -ne $apolloHash) {
    $apolloSrc = Ensure-VerifiedAsset $cache $apolloExeName $apolloUrl $apolloHash
    Copy-Item -LiteralPath $apolloSrc -Destination $apolloDest -Force
}

$vigemDest = Join-Path $installersDir $vigemExeName
if (!(Test-Path -LiteralPath $vigemDest -PathType Leaf) -or (Get-FileSha256 $vigemDest) -ne $vigemHash) {
    $vigemSrc = Ensure-VerifiedAsset $cache $vigemExeName $vigemUrl $vigemHash
    Copy-Item -LiteralPath $vigemSrc -Destination $vigemDest -Force
}
