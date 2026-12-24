#requires -Version 7.0
[CmdletBinding()]
param(
    [string]$Root = (Join-Path $HOME '.local')
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$rootPath = [IO.Path]::GetFullPath($Root)
New-Item -ItemType Directory -Path $rootPath -Force | Out-Null

Push-Location $PSScriptRoot
try {
    & cargo install --path . --root $rootPath --force --locked
    if ($LASTEXITCODE -ne 0) {
        throw "cargo install failed."
    }
} finally {
    Pop-Location
}

$binaryName = if ($IsWindows) { 'loci.exe' } else { 'loci' }
$binary = [IO.Path]::Combine($rootPath, 'bin', $binaryName)
if (-not (Test-Path -LiteralPath $binary -PathType Leaf)) {
    throw "Cargo install completed but did not produce $binary."
}

Write-Host "Installed loci to $binary" -ForegroundColor Green
