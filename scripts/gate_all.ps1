param(
    [ValidateSet("diag", "release")]
    [string]$BuildProfile = "diag",
    [string]$Label = "gate",
    [string]$GoldenDir = "",
    [double]$BenchSecs = 20,
    [int]$Warmup = 5,
    [switch]$SkipBuild,
    [switch]$RunG2,
    [switch]$SkipGameplay,
    [hashtable]$ExtraEnv = @{}
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vcvars = $null
if (Test-Path $vswhere) {
    $vsInstall = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (-not [string]::IsNullOrWhiteSpace($vsInstall)) {
        $cand = Join-Path $vsInstall "VC\Auxiliary\Build\vcvars64.bat"
        if (Test-Path $cand) { $vcvars = $cand }
    }
}

function Invoke-VcvarsCargo([string]$CargoCmd) {
    Write-Host "[gate] $CargoCmd"
    if ($vcvars) {
        cmd /c "call `"$vcvars`" >nul && $CargoCmd"
    } else {
        cmd /c $CargoCmd
    }
    if ($LASTEXITCODE -ne 0) { throw "Command failed: $CargoCmd (exit $LASTEXITCODE)" }
}

Push-Location $RepoRoot
try {
    Write-Host "=== G0: Build, Clippy & Policy ==="
    Invoke-VcvarsCargo "cargo check --workspace"
    Invoke-VcvarsCargo "cargo clippy --workspace --all-targets -- -D warnings"
    Invoke-VcvarsCargo "cargo xtask policy"

    Write-Host "=== G1: Unit & Synthetic Tests ==="
    Invoke-VcvarsCargo "cargo test --workspace --locked -- --test-threads=1"

    if ($RunG2) {
        Write-Host "=== G2: Offline Shader Translation & Pipeline Validation ==="
        if (-not $SkipBuild) {
            if ($BuildProfile -eq 'diag') {
                Invoke-VcvarsCargo "cargo build --profile diag -p victory --features diagnostics"
            } else {
                Invoke-VcvarsCargo "cargo build --release -p victory"
            }
        }
        $exe = Join-Path $RepoRoot "target\$BuildProfile\victory.exe"
        $env:VICTORY_HOST_MAX_WAVE = "32"
        & $exe translate --validate --pipelines --jobs 8
        if ($LASTEXITCODE -ne 0) { throw "G2 shader validation failed" }
    }

    if (-not $SkipGameplay) {
        Write-Host "=== G4: Gameplay Benchmark ==="
        $benchArgs = @{
            Preset       = "current"
            BuildProfile = $BuildProfile
            BenchSecs    = $BenchSecs
            Warmup       = $Warmup
            Label        = $Label
            ExtraEnv     = $ExtraEnv
        }
        if (-not $SkipBuild) { $benchArgs["Build"] = $true }
        $benchOut = & (Join-Path $PSScriptRoot "bench.ps1") @benchArgs
        $jsonLine = ($benchOut | Where-Object { $_ -match '^\{' } | Select-Object -Last 1)
        Write-Host $jsonLine

        $dataRoot = $env:VICTORY_DATA_ROOT
        if ([string]::IsNullOrWhiteSpace($dataRoot)) {
            $cfgPath = Join-Path $RepoRoot "victory.toml"
            if (Test-Path $cfgPath) {
                foreach ($line in Get-Content $cfgPath) {
                    if ($line -match '^\s*data_dir\s*=\s*[''"](.+?)[''"]') {
                        $dataRoot = Split-Path -Parent $Matches[1]
                        break
                    }
                }
            }
        }
        $shotsBase = if ([string]::IsNullOrWhiteSpace($dataRoot)) { $null } else { Join-Path $dataRoot "shots" }
        $latestShotDir = if ($shotsBase -and (Test-Path $shotsBase)) {
            Get-ChildItem $shotsBase -Directory | Sort-Object LastWriteTime -Descending | Select-Object -First 1
        } else { $null }
        if ($null -ne $latestShotDir) {
            Write-Host "=== G5: Objective Visual Verification ($($latestShotDir.FullName)) ==="
            $pyArgs = @("scripts\verify_render.py", "--cand", $latestShotDir.FullName)
            if (-not [string]::IsNullOrWhiteSpace($GoldenDir)) {
                $pyArgs += @("--golden", $GoldenDir)
            }
            python @pyArgs
        }
    }
} finally {
    Pop-Location
}
