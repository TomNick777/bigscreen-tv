$ErrorActionPreference = 'Stop'

function Get-ArchiveHash([string]$path) {
    $file = [IO.File]::OpenRead($path)
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        return [BitConverter]::ToString($sha.ComputeHash($file)).Replace('-', '')
    } finally {
        $sha.Dispose()
        $file.Dispose()
    }
}

$repo = Split-Path -Parent $PSScriptRoot
$release = 'vlc-3.0.23'
$archiveName = "$release-win64.7z"
$expectedHash = 'EB4FD8A28291DA73608C733786A09610FEA865FBE94113BCB60B91C1EBB8404A'
$destination = Join-Path $repo 'src-tauri/resources/libvlc'
$marker = Join-Path $destination 'source.sha256'
if ((Test-Path -LiteralPath $marker) -and (Get-Content -LiteralPath $marker -Raw).Trim() -eq $expectedHash -and
    (Test-Path -LiteralPath (Join-Path $destination 'libvlc.dll') -PathType Leaf) -and
    (Test-Path -LiteralPath (Join-Path $destination 'libvlccore.dll') -PathType Leaf) -and
    (Test-Path -LiteralPath (Join-Path $destination 'plugins') -PathType Container)) {
    return
}

$cache = Join-Path $repo 'src-tauri/target/libvlc-dist'
$null = New-Item -ItemType Directory -Path $cache -Force
$archive = Join-Path $cache $archiveName
if (!(Test-Path -LiteralPath $archive) -or (Get-ArchiveHash $archive) -ne $expectedHash) {
    $downloaded = $false
    foreach ($url in @(
        "https://download.videolan.org/pub/videolan/vlc/3.0.23/win64/$archiveName",
        "https://get.videolan.org/vlc/3.0.23/win64/$archiveName"
    )) {
        Write-Host "Downloading $archiveName from VideoLAN"
        if (Test-Path -LiteralPath $archive) { Remove-Item -LiteralPath $archive }
        curl.exe --fail --silent --show-error --location --retry 2 --retry-all-errors --max-time 90 --output $archive $url
        if ($LASTEXITCODE -eq 0 -and (Get-ArchiveHash $archive) -eq $expectedHash) {
            $downloaded = $true
            break
        }
    }
    if (!$downloaded) { throw "Could not download and verify $archiveName." }
}

$null = New-Item -ItemType Directory -Path $destination -Force
$entries = @('libvlc.dll', 'libvlccore.dll', 'plugins', 'COPYING.txt', 'README.txt', 'THANKS.txt') |
    ForEach-Object { "$release/$_" }
tar.exe -xf $archive -C $destination --strip-components 1 @entries
if ($LASTEXITCODE -ne 0) { throw "Could not extract $archiveName." }
Set-Content -LiteralPath $marker -Value $expectedHash -Encoding ascii
