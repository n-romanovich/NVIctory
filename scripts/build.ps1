param(
    [ValidateSet("release", "diag")]
    [string]$BuildProfile = "release",
    [switch]$SkipSelftest
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$cargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
if ($null -eq $cargoCmd -and (Test-Path "D:\Tools\Cargo\bin\cargo.exe")) {
    $env:PATH = "D:\Tools\Cargo\bin;$env:PATH"
}

$prevRustFlags = $env:RUSTFLAGS
try {
    if ($BuildProfile -eq "diag") {
        Write-Host "[build] Building diag profile (diagnostics enabled)..."
        cargo build --manifest-path "$RepoRoot\Cargo.toml" --profile diag --locked -p victory --features diagnostics
    } else {
        Write-Host "[build] Building release profile (Fat LTO + x86-64-v3)..."
        if ([string]::IsNullOrWhiteSpace($env:RUSTFLAGS)) {
            $env:RUSTFLAGS = "-C target-cpu=x86-64-v3"
        }
        cargo build --manifest-path "$RepoRoot\Cargo.toml" --release --locked -p victory
    }
    if ($LASTEXITCODE -ne 0) {
        throw "Build failed with exit code $LASTEXITCODE"
    }
} finally {
    $env:RUSTFLAGS = $prevRustFlags
}

$exe = Join-Path $RepoRoot "target\$BuildProfile\victory.exe"
if (-not (Test-Path $exe)) {
    throw "Expected output binary not found: $exe"
}
Write-Host "[build] Built: $exe"

if (-not $SkipSelftest) {
    Write-Host "[build] Running hardware self-test..."
    & $exe selftest
    if ($LASTEXITCODE -ne 0) {
        throw "Hardware self-test failed with exit code $LASTEXITCODE"
    }
}
