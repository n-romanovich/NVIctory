param(
    [ValidateSet("baseline0", "baseline1", "current", "highfps", "highfps1080", "custom")]
    [string]$Preset = "current",
    [ValidateSet("diag", "release")]
    [string]$BuildProfile = "diag",
    [ValidateSet("series-x", "series-s")]
    [string]$Console = "series-x",
    [switch]$Build,
    [double]$BenchSecs = 20,
    [double]$MaxSecs = 300,
    [int]$Warmup = 5,
    [double]$WaitWorldSecs = 0,
    [string]$Label = "",
    [string]$DataRoot = "",
    [string]$TitleExe = "",
    [string]$ExeName = "nvictory.exe",
    [switch]$NoAutoEnter,
    [switch]$NoShots,
    [hashtable]$ExtraEnv = @{}
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($Label)) { $Label = $Preset }

$configPath = Join-Path $RepoRoot "victory.toml"
$gameDir = $env:VICTORY_GAME_DIR
$cfgDataDir = ""
if (Test-Path $configPath) {
    foreach ($line in Get-Content $configPath) {
        if ([string]::IsNullOrWhiteSpace($gameDir) -and $line -match '^\s*game_dir\s*=\s*[''"](.+?)[''"]') {
            $gameDir = $Matches[1]
        }
        if ([string]::IsNullOrWhiteSpace($cfgDataDir) -and $line -match '^\s*data_dir\s*=\s*[''"](.+?)[''"]') {
            $cfgDataDir = $Matches[1]
        }
    }
}

if ([string]::IsNullOrWhiteSpace($DataRoot)) {
    if (-not [string]::IsNullOrWhiteSpace($env:VICTORY_DATA_ROOT)) {
        $DataRoot = $env:VICTORY_DATA_ROOT
    } elseif (-not [string]::IsNullOrWhiteSpace($cfgDataDir)) {
        $DataRoot = Split-Path -Parent $cfgDataDir
    } else {
        $DataRoot = Join-Path $RepoRoot ".victory_data"
    }
}

foreach ($sub in @("cache", "data", "tmp", "localappdata", "logs", "shots")) {
    New-Item -ItemType Directory -Force -Path (Join-Path $DataRoot $sub) | Out-Null
}

if ([string]::IsNullOrWhiteSpace($TitleExe)) {
    $TitleExe = $env:VICTORY_TITLE_EXE
}
if ([string]::IsNullOrWhiteSpace($TitleExe) -and -not [string]::IsNullOrWhiteSpace($gameDir) -and (Test-Path $gameDir)) {
    $foundExe = Get-ChildItem -Path $gameDir -Filter "*.exe" -File | Select-Object -First 1
    if ($null -ne $foundExe) { $TitleExe = $foundExe.FullName }
}
if ([string]::IsNullOrWhiteSpace($TitleExe) -or -not (Test-Path $TitleExe)) {
    throw "Could not resolve title executable; configure game_dir in victory.toml or pass -TitleExe"
}

if ($Build) {
    Write-Host "[bench] Building ($BuildProfile)..."
    $prevRustFlags = $env:RUSTFLAGS
    try {
        if ($BuildProfile -eq "diag") {
            cargo build --manifest-path "$RepoRoot\Cargo.toml" --profile diag -p victory --features diagnostics
        } else {
            if ([string]::IsNullOrWhiteSpace($env:RUSTFLAGS)) {
                $env:RUSTFLAGS = "-C target-cpu=x86-64-v3"
            }
            cargo build --manifest-path "$RepoRoot\Cargo.toml" --release -p victory
        }
        if ($LASTEXITCODE -ne 0) { throw "Build failed with exit code $LASTEXITCODE" }
    } finally {
        $env:RUSTFLAGS = $prevRustFlags
    }
}

$baseExe = Join-Path $RepoRoot "target\$BuildProfile\victory.exe"
if (-not (Test-Path $baseExe)) {
    throw "Missing binary $baseExe (pass -Build first)"
}
$exe = $baseExe
if (-not [string]::IsNullOrWhiteSpace($ExeName) -and $ExeName -ne "victory.exe") {
    $aliasExe = Join-Path $RepoRoot "target\$BuildProfile\$ExeName"
    $srcItem = Get-Item $baseExe
    $dstItem = Get-Item $aliasExe -ErrorAction SilentlyContinue
    if ($null -eq $dstItem -or $dstItem.Length -ne $srcItem.Length -or $dstItem.LastWriteTimeUtc -lt $srcItem.LastWriteTimeUtc) {
        Copy-Item -Path $baseExe -Destination $aliasExe -Force
    }
    $exe = $aliasExe
}

$stamp = Get-Date -Format "yyyyMMdd_HHmmss"
$safeLabel = ($Label -replace '[^a-zA-Z0-9._-]', '_')
$jsonOut = Join-Path $DataRoot "logs\bench_${safeLabel}_${stamp}.json"
$logOut = Join-Path $DataRoot "logs\victory_${safeLabel}_${stamp}.log"
$shotDir = Join-Path $DataRoot "shots\${safeLabel}_${stamp}"

$envMap = @{
    "TEMP"                     = (Join-Path $DataRoot "tmp")
    "TMP"                      = (Join-Path $DataRoot "tmp")
    "LOCALAPPDATA"             = (Join-Path $DataRoot "localappdata")
    "VICTORY_CACHE_DIR"        = (Join-Path $DataRoot "cache")
    "VICTORY_DATA_DIR"         = (Join-Path $DataRoot "data")
    "VICTORY_LOG"              = "info"
    "VICTORY_FRAME_LOG"        = "1"
    "VICTORY_CARD_METER"       = "1"
    "VICTORY_FPS_COUNTER"      = "0"
    "VICTORY_BENCH_LABEL"      = $Label
    "VICTORY_BENCH_SECS"       = "$BenchSecs"
    "VICTORY_BENCH_MAX_SECS"   = "$MaxSecs"
    "VICTORY_BENCH_WARMUP"     = "$Warmup"
    "VICTORY_BENCH_WAIT_WORLD_SECS" = "$WaitWorldSecs"
    "VICTORY_BENCH_OUT"        = $jsonOut
    "VICTORY_BENCH_AUTO_ENTER" = $(if ($NoAutoEnter) { "0" } else { "1" })
}
if (-not $NoShots) {
    $envMap["VICTORY_BENCH_SHOT_DIR"] = $shotDir
}
if (-not [string]::IsNullOrWhiteSpace($gameDir)) {
    $envMap["VICTORY_GAME_DIR"] = $gameDir
}
if (Test-Path $configPath) {
    $envMap["VICTORY_CONFIG"] = $configPath
}

$baseline0Env = @{
    "VICTORY_HEAP_WORKER"         = "1"
    "VICTORY_SETTLE_ROOM"         = "1"
    "VICTORY_LOOKUP_CACHE"        = "1"
    "VICTORY_LEVELS_ON_DEMAND"    = "1"
    "VICTORY_ASYNC_SUBMIT"        = "1"
    "VICTORY_QUEUE2"              = "1"
    "VICTORY_INDIRECT_WINDOW"     = "1"
    "VICTORY_TEXTURE_NO_WAIT"     = "1"
    "VICTORY_MERGE_GAP"           = "64"
    "VICTORY_MERGE_RUNS"          = "4096"
    "VICTORY_STAGING_POOL"        = "1"
    "VICTORY_COPY_PLAIN"          = "1"
    "VICTORY_JOIN_PARTS"          = "1"
    "VICTORY_BACK_OWN_VIEW"       = "1"
    "VICTORY_INDIRECT_GATHER"     = "1"
    "VICTORY_CARD_REHASH_RUNS"    = "1"
    "VICTORY_CARD_WINDOWS_MB"     = "2048"
    "VICTORY_CARD_BUFFERS_MIN_KB" = "64"
    "VICTORY_CARD_BUFFERS_MB"     = "1280"
    "VICTORY_TEXTURE_BACK"        = "1"
    "VICTORY_CARD_HASH_LEN"       = "1"
    "VICTORY_FILLS_PLAIN"         = "1"
    "VICTORY_STEP_INDEX"          = "1"
    "VICTORY_JOIN_COPIES"         = "1"
    "VICTORY_CARD_SYNC_BATCH"     = "1"
}

$baseline1Env = $baseline0Env.Clone()
$baseline1Env["VICTORY_PARALLEL_REFRESH"] = "1"
$baseline1Env["VICTORY_HEAP_PASS_MARKED"] = "1"
$baseline1Env["VICTORY_LIST_REUSE"]       = "1"
$baseline1Env["VICTORY_REAPER"]           = "1"

$currentEnv = @{
    "VICTORY_THIN"                     = "1"
    "VICTORY_JOIN_PARTS"               = "8"
    "VICTORY_RELAY"                    = "2"
    "VICTORY_RELAY_COPY"               = "1"
    "VICTORY_WIDE_BACK"                = "1"
    "VICTORY_CARD_REHASH_RUNS"         = "1"
    "VICTORY_JOIN_COPIES"              = "1"
    "VICTORY_CARD_STEPS"               = "2"
    "VICTORY_CARD_BUFFERS_MIN_KB"      = "64"
    "VICTORY_INDIRECT_WINDOW"          = "1"
    "VICTORY_INDIRECT_BATCH"           = "2"
    "VICTORY_UPLOAD_AHEAD"             = "1"
    "VICTORY_SHOW_AFTER"               = "1"
    "VICTORY_MAP_THREADS"              = "1"
    "VICTORY_TEXSPK_PASS_MS"           = "4"
    "VICTORY_PASSES_HOT"               = "1"
    "VICTORY_WAIT_RESIDENT"            = "textures"
    "VICTORY_HELPER_PRIORITY"          = "1"
    "VICTORY_WC_NO_BACK"               = "1"
    "VICTORY_WC_NO_BACK_MIN_KB"        = "64"
    "VICTORY_WIDE_THREADS"             = "4"
    "VICTORY_WIDE_CHUNK"               = "16"
    "VICTORY_WIDE_SPIN"                = "0"
    "VICTORY_LAZY_COMPARE_MB"          = "16"
    "VICTORY_LAZY_NARROW"              = "1"
    "VICTORY_RT_SKIP_DEAD"             = "1"
    "VICTORY_RT_SKIP_GATHER_COPY"      = "1"
    "VICTORY_WAVE_FOLDED"              = "0"
    "VICTORY_SOFT_VIEWS"               = "copies"
    "VICTORY_TEXTURE_POOL"             = "1"
    "VICTORY_RIPE_BLOCKS"              = "0"
    "VICTORY_TEXTURE_NO_WAIT"          = "1"
    "VICTORY_TEXTURE_CATCHUP"          = "0"
    "VICTORY_TEXTURE_STAGE_MS"         = "24"
    "VICTORY_LEVELS_ON_DEMAND"         = "0"
    "VICTORY_PRELUDE_UPLOADS"          = "1"
    "VICTORY_SHOW_NEW_LATER"           = "1"
    "VICTORY_POOL_SMALL"               = "0"
    "VICTORY_TABLED_REREAD"            = "1"
    "VICTORY_QUEUE_HOST_TEXTURES"      = "0"
    "VICTORY_HEAP_SYNC_FIRST"          = "1"
    "VICTORY_SYNC_IN_PLACE"            = "1"
    "VICTORY_SPANS_QUICK"              = "1"
    "VICTORY_SYNC_FINE"                = "1"
    "VICTORY_HEAP_SYNC_AT_SUBMIT"      = "1"
    "VICTORY_AMBIENT"                  = "0.8"
    "VICTORY_AMBIENT_AIR"              = "1.5"
    "VICTORY_AMBIENT_SPECULAR"         = "1"
    "VICTORY_AMBIENT_REFLECT"          = "1"
    "VICTORY_AMBIENT_REFLECT_IN"       = "CS_TemporalResolve2_Opaque,CS_TemporalResolve1_Alpha"
    "VICTORY_AMBIENT_ALPHA"            = "4"
    "VICTORY_BVH_MISS"                 = "1"
    "VICTORY_NAN_SCRUB"                = "1"
    "VICTORY_EARLY_DEPTH"              = "1"
    "VICTORY_FAULT_UNLOCKED"           = "1"
    "VICTORY_STORE_BESIDE"             = "1"
    "VICTORY_OWN_CPUS"                 = "auto"
    "VICTORY_CACHE_CORES"              = "0"
    "VICTORY_SUBMIT_CORE"              = "0"
    "VICTORY_LEAVE_OUT"                = "02384a60fda6f2d0,731a39171b568298"
    "VICTORY_FRAME_INTERVAL_MS"        = "16.667"
    "VICTORY_TEXTURE_HASH_EVERY"       = "24"
    "VICTORY_PIPELINE_BOOK"            = "1"
    "VICTORY_HOST_WAVE"                = "32"
    "VICTORY_TEARING"                  = "1"
}

$highfpsEnv = $currentEnv.Clone()
$highfpsEnv["VICTORY_NATIVE_1440P"]         = "0"
$highfpsEnv["VICTORY_DLSS"]                 = "1"
$highfpsEnv["VICTORY_DLSS_MODE"]            = "performance"
$highfpsEnv["VICTORY_FRAMEGEN"]             = "0"
$highfpsEnv["VICTORY_FSR_FRAMEGEN"]         = "1"
$highfpsEnv["VICTORY_TEARING"]              = "0"
$highfpsEnv["VICTORY_TEXTURE_MAX"]          = "1024"
$fsrDir = Join-Path $DataRoot "fidelityfx"
if ([string]::IsNullOrWhiteSpace($env:VICTORY_FIDELITYFX_DIR) -and (Test-Path $fsrDir)) {
    $highfpsEnv["VICTORY_FIDELITYFX_DIR"] = $fsrDir
}

$highfps1080Env = $highfpsEnv.Clone()

switch ($Preset) {
    "baseline0"   { foreach ($k in $baseline0Env.Keys) { $envMap[$k] = $baseline0Env[$k] } }
    "baseline1"   { foreach ($k in $baseline1Env.Keys) { $envMap[$k] = $baseline1Env[$k] } }
    "current"     { foreach ($k in $currentEnv.Keys) { $envMap[$k] = $currentEnv[$k] } }
    "highfps"     { foreach ($k in $highfpsEnv.Keys) { $envMap[$k] = $highfpsEnv[$k] } }
    "highfps1080" { foreach ($k in $highfps1080Env.Keys) { $envMap[$k] = $highfps1080Env[$k] } }
    "custom"      { }
}

foreach ($k in $ExtraEnv.Keys) {
    $envMap[$k] = [string]$ExtraEnv[$k]
}

$savedEnv = @{}
foreach ($k in $envMap.Keys) {
    $savedEnv[$k] = [Environment]::GetEnvironmentVariable($k, "Process")
    [Environment]::SetEnvironmentVariable($k, $envMap[$k], "Process")
}

Write-Host "[bench] Running $Label ($BuildProfile, $Console) -> $jsonOut (log: $logOut, shots: $shotDir)"
$sw = [System.Diagnostics.Stopwatch]::StartNew()
$errLog = "$logOut.err"
$exitCode = 1
try {
    $proc = Start-Process -FilePath $exe -ArgumentList @("run", $TitleExe, "--execute", "--console", $Console) `
        -WorkingDirectory $RepoRoot -NoNewWindow -PassThru -Wait `
        -RedirectStandardOutput $logOut -RedirectStandardError $errLog
    $exitCode = $proc.ExitCode
    if ((Test-Path $errLog) -and ((Get-Item $errLog).Length -gt 0)) {
        Get-Content $errLog -Raw | Add-Content -Path $logOut -Encoding utf8
    }
    if (Test-Path $errLog) { Remove-Item $errLog -Force -ErrorAction SilentlyContinue }
} finally {
    foreach ($k in $envMap.Keys) {
        [Environment]::SetEnvironmentVariable($k, $savedEnv[$k], "Process")
    }
}
$sw.Stop()

Write-Host "[bench] Finished in $([math]::Round($sw.Elapsed.TotalSeconds, 1))s with exit code $exitCode"
if (Test-Path $jsonOut) {
    Get-Content $jsonOut -Raw
} else {
    Write-Warning "No benchmark JSON written at $jsonOut"
    exit 1
}
