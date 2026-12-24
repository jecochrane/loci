#requires -Version 7.0
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$repo = Split-Path -Parent $PSScriptRoot
$fixture = Join-Path ([IO.Path]::GetTempPath()) "loci-release-test-$([Guid]::NewGuid().ToString('N'))"
$output = Join-Path $fixture 'dist'
$previousVersion = $env:LOCI_VERSION
New-Item -ItemType Directory -Path $output -Force | Out-Null

function Assert-Blocked([string]$Expected) {
    try {
        & (Join-Path $repo 'build.ps1') -OutputPath $output -Targets windows/amd64 -Version '8.1.1'
    } catch {
        if ($_.Exception.Message -like "*$Expected*") { return }
        throw
    }
    throw "Expected build to fail: $Expected"
}

function Assert-VerificationBlocked([string]$Expected) {
    try {
        & (Join-Path $repo 'verify-dist.ps1') -OutputPath $output -Targets windows/amd64 -Version '8.1.1'
    } catch {
        if ($_.Exception.Message -like "*$Expected*") { return }
        throw
    }
    throw "Expected verification to fail: $Expected"
}

try {
    $foreignZip = Join-Path $output 'unrelated.zip'
    $foreignTar = Join-Path $output 'unrelated.tar.gz'
    $checksum = Join-Path $output 'SHA256SUMS'
    $archive = Join-Path $output 'loci_8.1.1_windows_amd64.zip'
    Set-Content -LiteralPath $foreignZip -Value 'other zip'
    Set-Content -LiteralPath $foreignTar -Value 'other tar'
    Set-Content -LiteralPath $checksum -Value 'foreign checksum'
    Assert-Blocked 'unowned or modified'
    if ((Get-Content -LiteralPath $checksum -Raw).Trim() -ne 'foreign checksum') { throw 'Foreign checksum changed' }
    Remove-Item -LiteralPath $checksum
    Set-Content -LiteralPath $archive -Value 'foreign archive'
    Assert-Blocked 'unowned or modified'
    if ((Get-Content -LiteralPath $archive -Raw).Trim() -ne 'foreign archive') { throw 'Foreign archive changed' }
    Remove-Item -LiteralPath $archive

    & (Join-Path $repo 'build.ps1') -OutputPath $output -Targets windows/amd64 -Version '8.1.1'
    & (Join-Path $repo 'verify-dist.ps1') -OutputPath $output -Targets windows/amd64 -Version '8.1.1' -SmokeTest
    & (Join-Path $repo 'build.ps1') -OutputPath $output -Targets windows/amd64 -Version '8.1.1'
    $backup = Join-Path $fixture 'backup.zip'
    Copy-Item -LiteralPath $archive -Destination $backup
    Set-Content -LiteralPath $archive -Value 'modified'
    Assert-Blocked 'unowned or modified'
    Assert-VerificationBlocked 'Checksum mismatch'
    Copy-Item -LiteralPath $backup -Destination $archive -Force
    $checksumBackup = Get-Content -LiteralPath $checksum -Raw
    Add-Content -LiteralPath $checksum -Value ('0' * 64 + '  unexpected.zip')
    Assert-VerificationBlocked 'Checksum entries do not match'
    Set-Content -LiteralPath $checksum -Value 'modified'
    Assert-Blocked 'unowned or modified'
    Set-Content -LiteralPath $checksum -Value $checksumBackup -NoNewline
    Remove-Item -LiteralPath $archive
    Assert-VerificationBlocked 'Missing requested archive'
    Copy-Item -LiteralPath $backup -Destination $archive
    & (Join-Path $repo 'build.ps1') -OutputPath $output -Targets windows/amd64 -Version '8.1.2'
    & (Join-Path $repo 'verify-dist.ps1') -OutputPath $output -Targets windows/amd64 -Version '8.1.2' -SmokeTest
    if ((Get-Content -LiteralPath $foreignZip -Raw).Trim() -ne 'other zip' -or
        (Get-Content -LiteralPath $foreignTar -Raw).Trim() -ne 'other tar') {
        throw 'Unrelated archives changed'
    }

    Remove-Item Env:\LOCI_VERSION
    Push-Location $repo
    try {
        & cargo build --locked --release --target x86_64-pc-windows-msvc
        if ($LASTEXITCODE -ne 0) { throw 'Cargo build without version override failed' }
        $actual = (& (Join-Path $repo 'target\x86_64-pc-windows-msvc\release\loci.exe') --version).Trim()
        $cargoVersion = (& cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json).packages[0].version
        if ($actual -ne "loci $cargoVersion") { throw "Incorrect fallback version: $actual" }
    } finally { Pop-Location }
    Write-Host 'Release packaging regression tests passed.'
} finally {
    if ($null -eq $previousVersion) {
        Remove-Item Env:\LOCI_VERSION -ErrorAction SilentlyContinue
    } else {
        $env:LOCI_VERSION = $previousVersion
    }
    Remove-Item -LiteralPath $fixture -Recurse -Force
}
