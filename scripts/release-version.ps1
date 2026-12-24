$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    $metadata = & cargo metadata --locked --no-deps --format-version 1
    if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed to read Cargo.toml (exit code $LASTEXITCODE)." }
} finally { Pop-Location }

$packages = @(($metadata | ConvertFrom-Json).packages | Where-Object name -eq 'loci')
if ($packages.Count -ne 1 -or -not $packages[0].version) {
    throw 'Expected one loci package with a version in Cargo.toml.'
}
$packages[0].version
