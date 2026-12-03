#requires -Version 7.0
param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = 'Stop'
$file = Get-Item -LiteralPath $Exe
$runner = Join-Path $PSScriptRoot 'acceptance-desktop.ps1'
function Invoke-Case([string[]]$Options, [int]$ExpectedCode) {
    $stdout = & pwsh -NoProfile -File $runner -Exe $file.FullName @Options
    $actual = $LASTEXITCODE
    $report = $stdout | ConvertFrom-Json
    if ($actual -ne $ExpectedCode) { throw "Exit $actual instead of $ExpectedCode. $stdout" }
    return $report
}
$mismatch = Invoke-Case @('-ExpectedVersion','not-the-product-version') 1
if ($mismatch.phases.identity -ne 'FAIL' -or $mismatch.pid) { throw 'Identity mismatch launched a process' }
$hash = (Get-FileHash -LiteralPath $file.FullName).Hash
$success = Invoke-Case @('-ExpectedVersion',$file.VersionInfo.ProductVersion,'-ExpectedSha256',$hash) 0
if ($success.phases.mainUi -ne 'PASS' -or $success.phases.exit -ne 'PASS' -or $success.forcedCleanup) {
    throw 'Visible main window and normal exit required'
}
@($mismatch,$success) | ConvertTo-Json -Depth 5
