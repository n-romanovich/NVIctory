param(
    [string]$Label = "bench",
    [ValidateSet("diag", "release")]
    [string]$BuildProfile = "release",
    [ValidateSet("baseline0", "baseline1", "current", "highfps", "highfps1080", "custom")]
    [string]$Preset = "current",
    [ValidateSet("series-x", "series-s")]
    [string]$Console = "series-x",
    [double]$BenchSecs = 20,
    [int]$Warmup = 5,
    [int]$MaxRetries = 3,
    [int]$TimeoutSecs = 360,
    [string]$GoldenDir = "",
    [double]$MinSsim = 0.0,
    [switch]$AllowResize,
    [string]$BaselineJson = "",
    [hashtable]$ExtraEnv = @{},
    [switch]$Build,
    [switch]$NoShots,
    [int]$MinDraws = 1500,
    [string]$DataRoot = "",
    [string]$TitleExe = ""
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$BenchScript = Join-Path $PSScriptRoot "bench.ps1"
$VerifyScript = Join-Path $PSScriptRoot "verify_render.py"

function Resolve-DataRoot([string]$ExplicitRoot) {
    if (-not [string]::IsNullOrWhiteSpace($ExplicitRoot)) { return $ExplicitRoot }
    if (-not [string]::IsNullOrWhiteSpace($env:VICTORY_DATA_ROOT)) { return $env:VICTORY_DATA_ROOT }
    $cfgPath = Join-Path $RepoRoot "victory.toml"
    if (Test-Path $cfgPath) {
        foreach ($line in Get-Content $cfgPath) {
            if ($line -match '^\s*data_dir\s*=\s*[''"](.+?)[''"]') {
                return (Split-Path -Parent $Matches[1])
            }
        }
    }
    return (Join-Path $RepoRoot ".victory_data")
}

function Resolve-TitleExePath([string]$ExplicitExe) {
    if (-not [string]::IsNullOrWhiteSpace($ExplicitExe)) { return $ExplicitExe }
    if (-not [string]::IsNullOrWhiteSpace($env:VICTORY_TITLE_EXE)) { return $env:VICTORY_TITLE_EXE }
    $gameDir = $env:VICTORY_GAME_DIR
    $cfgPath = Join-Path $RepoRoot "victory.toml"
    if ([string]::IsNullOrWhiteSpace($gameDir) -and (Test-Path $cfgPath)) {
        foreach ($line in Get-Content $cfgPath) {
            if ($line -match '^\s*game_dir\s*=\s*[''"](.+?)[''"]') {
                $gameDir = $Matches[1]
                break
            }
        }
    }
    if (-not [string]::IsNullOrWhiteSpace($gameDir) -and (Test-Path $gameDir)) {
        $found = Get-ChildItem -Path $gameDir -Filter "*.exe" -File | Sort-Object Length -Descending | Select-Object -First 1
        if ($null -ne $found) { return $found.FullName }
    }
    return ""
}

function Stop-StrayProcesses([string]$TitlePath) {
    Get-Process -Name "victory","nvictory" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    if (-not [string]::IsNullOrWhiteSpace($TitlePath)) {
        $titleName = [System.IO.Path]::GetFileNameWithoutExtension($TitlePath)
        if (-not [string]::IsNullOrWhiteSpace($titleName)) {
            Get-Process -Name $titleName -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
        }
    }
    Start-Sleep -Milliseconds 300
}

function Invoke-BenchOnce(
    [string]$RunLabel,
    [hashtable]$EnvMap,
    [int]$TimeoutSec,
    [string]$LogsDir
) {
    $envEntries = @()
    foreach ($k in $EnvMap.Keys) {
        $ek = $k -replace "'", "''"
        $ev = ([string]$EnvMap[$k]) -replace "'", "''"
        $envEntries += "    '$ek' = '$ev'"
    }
    $envLit = "@{`n" + ($envEntries -join "`n") + "`n}"

    $noShotsArg = if ($NoShots) { "-NoShots" } else { "" }
    $dataArg = if ([string]::IsNullOrWhiteSpace($DataRoot)) { "" } else { "-DataRoot '$($DataRoot -replace "'","''")'" }
    $exeArg = if ([string]::IsNullOrWhiteSpace($TitleExe)) { "" } else { "-TitleExe '$($TitleExe -replace "'","''")'" }
    $safeRunLabel = ($RunLabel -replace '[^a-zA-Z0-9._-]', '_')

    $cmdText = @"
`$ErrorActionPreference = 'Stop'
`$extra = $envLit
& '$($BenchScript -replace "'","''")' -Preset '$Preset' -BuildProfile '$BuildProfile' -Console '$Console' -BenchSecs $BenchSecs -Warmup $Warmup -Label '$($RunLabel -replace "'","''")' $noShotsArg $dataArg $exeArg -ExtraEnv `$extra
exit `$LASTEXITCODE
"@
    $encoded = [Convert]::ToBase64String([System.Text.Encoding]::Unicode.GetBytes($cmdText))
    $stdoutPath = Join-Path $LogsDir "bench_auto_${RunLabel}_stdout.txt"
    $stderrPath = Join-Path $LogsDir "bench_auto_${RunLabel}_stderr.txt"

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = "powershell.exe"
    $psi.Arguments = "-NoProfile -ExecutionPolicy Bypass -EncodedCommand $encoded"
    $psi.WorkingDirectory = $RepoRoot
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true

    $proc = New-Object System.Diagnostics.Process
    $proc.StartInfo = $psi
    $startTime = Get-Date
    [void]$proc.Start()
    $outTask = $proc.StandardOutput.ReadToEndAsync()
    $errTask = $proc.StandardError.ReadToEndAsync()

    $deadline = $startTime.AddSeconds($TimeoutSec)
    $jsonSeenAt = $null
    $forcedExitAfterJson = $false
    while (-not $proc.HasExited) {
        if ((Get-Date) -ge $deadline) {
            Write-Warning "[bench_auto] Timeout after ${TimeoutSec}s; killing process tree..."
            cmd /c "taskkill /F /T /PID $($proc.Id) >nul 2>&1"
            Stop-StrayProcesses $ResolvedExe
            return [PSCustomObject]@{
                TimedOut = $true
                ExitCode = -1
                StartTime = $startTime
                Stdout = ""
                Stderr = "Timed out after ${TimeoutSec}s"
            }
        }
        $j = Get-ChildItem -Path $LogsDir -Filter "bench_${safeRunLabel}_*.json" -ErrorAction SilentlyContinue |
            Where-Object { $_.LastWriteTime -ge $startTime.AddSeconds(-2) } |
            Select-Object -First 1
        if ($null -ne $j) {
            if ($null -eq $jsonSeenAt) {
                $jsonSeenAt = Get-Date
            } elseif (((Get-Date) - $jsonSeenAt).TotalSeconds -ge 6) {
                Write-Warning "[bench_auto] victory.exe hung in teardown after writing JSON; terminating child tree cleanly..."
                cmd /c "taskkill /F /T /PID $($proc.Id) >nul 2>&1"
                Stop-StrayProcesses $ResolvedExe
                $forcedExitAfterJson = $true
                break
            }
        }
        Start-Sleep -Milliseconds 500
    }

    if (-not $forcedExitAfterJson) {
        $stdout = $outTask.GetAwaiter().GetResult()
        $stderr = $errTask.GetAwaiter().GetResult()
        Set-Content -Path $stdoutPath -Value $stdout -Encoding utf8
        if (-not [string]::IsNullOrWhiteSpace($stderr)) {
            Set-Content -Path $stderrPath -Value $stderr -Encoding utf8
        }
    } else {
        $stdout = ""
        $stderr = ""
    }
    return [PSCustomObject]@{
        TimedOut = $false
        ExitCode = $(if ($forcedExitAfterJson) { 0 } else { $proc.ExitCode })
        StartTime = $startTime
        Stdout = $stdout
        Stderr = $stderr
    }
}

function Format-Delta([double]$Cur, [double]$Base, [string]$Unit, [bool]$HigherBetter) {
    $diff = $Cur - $Base
    $sign = if ($diff -ge 0) { "+" } else { "" }
    $pct = if ([math]::Abs($Base) -gt 1e-9) { ($diff / $Base) * 100.0 } else { 0.0 }
    $pctSign = if ($pct -ge 0) { "+" } else { "" }
    $tag = if ([math]::Abs($pct) -lt 0.5) { "=" } elseif (($diff -gt 0) -eq $HigherBetter) { "BETTER" } else { "WORSE" }
    return ("{0:N2}{1} ({2}{3:N2}, {4}{5:N1}% {6})" -f $Cur, $Unit, $sign, $diff, $pctSign, $pct, $tag)
}

$ResolvedDataRoot = Resolve-DataRoot $DataRoot
$ResolvedExe = Resolve-TitleExePath $TitleExe
$LogsDir = Join-Path $ResolvedDataRoot "logs"
$ShotsBase = Join-Path $ResolvedDataRoot "shots"
New-Item -ItemType Directory -Force -Path $LogsDir | Out-Null

if ($Build) {
    Write-Host "[bench_auto] Building ($BuildProfile)..."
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

$runEnv = @{}
foreach ($k in $ExtraEnv.Keys) {
    $runEnv[$k] = [string]$ExtraEnv[$k]
}
if (-not $runEnv.ContainsKey("VICTORY_NO_WARM")) {
    $runEnv["VICTORY_NO_WARM"] = "1"
}

$safeLabel = ($Label -replace '[^a-zA-Z0-9._-]', '_')
$crashAttempt = 0
$warmPasses = 0
$finalJson = $null
$finalJsonPath = ""
$finalShotDir = ""

while ($true) {
    Stop-StrayProcesses $ResolvedExe
    $attemptNum = $crashAttempt + 1
    Write-Host "[bench_auto] Launch attempt $attemptNum/$MaxRetries (warm_pass=$warmPasses, label=$Label, profile=$BuildProfile, console=$Console)..."
    $res = Invoke-BenchOnce -RunLabel $Label -EnvMap $runEnv -TimeoutSec $TimeoutSecs -LogsDir $LogsDir
    Stop-StrayProcesses $ResolvedExe

    $jsonFile = Get-ChildItem -Path $LogsDir -Filter "bench_${safeLabel}_*.json" -ErrorAction SilentlyContinue |
        Where-Object { $_.LastWriteTime -ge $res.StartTime.AddSeconds(-2) } |
        Sort-Object LastWriteTime -Descending |
        Select-Object -First 1

    if ($res.TimedOut -or $res.ExitCode -ne 0 -or $null -eq $jsonFile) {
        $crashAttempt += 1
        Write-Warning "[bench_auto] Attempt failed (timedOut=$($res.TimedOut), exit=$($res.ExitCode), jsonFound=$($null -ne $jsonFile))."
        if ($crashAttempt -ge $MaxRetries) {
            throw "bench_auto exhausted $MaxRetries retries without a valid benchmark run."
        }
        continue
    }

    $data = Get-Content $jsonFile.FullName -Raw | ConvertFrom-Json
    if ($null -eq $data -or $data.world_frames -le 0 -or $data.draws -lt $MinDraws) {
        $crashAttempt += 1
        $dVal = if ($null -ne $data) { $data.draws } else { -1 }
        $wfVal = if ($null -ne $data) { $data.world_frames } else { -1 }
        Write-Warning "[bench_auto] INVALID_MENU_OR_LOADING (draws=$dVal < $MinDraws, world_frames=$wfVal). Retrying..."
        if ($crashAttempt -ge $MaxRetries) {
            throw "bench_auto failed: draws=$dVal < $MinDraws after $MaxRetries attempts."
        }
        continue
    }

    if ([double]$data.pipelines_made -gt 0.0) {
        Write-Host "[bench_auto] Cold pipelines detected (pipelines_made=$($data.pipelines_made))."
        if ($warmPasses -lt 2) {
            $warmPasses += 1
            Write-Host "[bench_auto] Running warm pass $warmPasses/2 to achieve pipelines_made == 0.0..."
            continue
        }
        Write-Warning "[bench_auto] pipelines_made still > 0 after 2 warm passes ($($data.pipelines_made))."
    }

    $finalJson = $data
    $finalJsonPath = $jsonFile.FullName
    if (-not $NoShots -and (Test-Path $ShotsBase)) {
        $shotCand = Get-ChildItem -Path $ShotsBase -Directory -Filter "${safeLabel}_*" -ErrorAction SilentlyContinue |
            Where-Object { $_.LastWriteTime -ge $res.StartTime.AddSeconds(-2) } |
            Sort-Object LastWriteTime -Descending |
            Select-Object -First 1
        if ($null -ne $shotCand) {
            $finalShotDir = $shotCand.FullName
        }
    }
    break
}

Write-Host ""
Write-Host "=== BENCHMARK RESULT ($Label) ==="
Write-Host ("JSON           : {0}" -f $finalJsonPath)
Write-Host ("Shots          : {0}" -f $(if ($finalShotDir) { $finalShotDir } else { "(none)" }))
Write-Host ("FPS (avg/wall) : {0:N3} / {1:N3} FPS (shown={2:N3} FPS)" -f $finalJson.avg_world_fps, $finalJson.wall_world_fps, $finalJson.shown_fps)
Write-Host ("Frame ms       : mean={0:N2}  p50={1:N2}  p95={2:N2}  p99={3:N2}  min={4:N2}  max={5:N2}" -f $finalJson.mean_ms, $finalJson.p50_ms, $finalJson.p95_ms, $finalJson.p99_ms, $finalJson.min_ms, $finalJson.max_ms)
Write-Host ("CPU/GPU stages : prepare={0:N2}  refresh={1:N2}  card_lists={2:N2}  card_idle={3:N2}  copy={4:N2}  copy_back={5:N2} ({6:N2} MB)  remap={7:N2}" -f $finalJson.prepare_ms, $finalJson.refresh_ms, $finalJson.card_lists_ms, $finalJson.card_idle_ms, $finalJson.copy_ms, $finalJson.copy_back_ms, $finalJson.copy_back_mb, $finalJson.remap_ms)
Write-Host ("Scene health   : draws={0:N1}  dropped={1}  refused_tables={2}  pipelines_made={3:N1}  page_faults={4:N1}  min_free_mb={5}" -f $finalJson.draws, $finalJson.dropped_draws, $finalJson.refused_tables, $finalJson.pipelines_made, $finalJson.page_faults, $finalJson.min_free_mb)

if (-not [string]::IsNullOrWhiteSpace($BaselineJson) -and (Test-Path $BaselineJson)) {
    $base = Get-Content $BaselineJson -Raw | ConvertFrom-Json
    Write-Host ""
    Write-Host "=== DELTA VS BASELINE ==="
    Write-Host ("avg_world_fps  : {0}" -f (Format-Delta $finalJson.avg_world_fps $base.avg_world_fps " FPS" $true))
    Write-Host ("mean_ms        : {0}" -f (Format-Delta $finalJson.mean_ms $base.mean_ms " ms" $false))
    Write-Host ("p95_ms         : {0}" -f (Format-Delta $finalJson.p95_ms $base.p95_ms " ms" $false))
    Write-Host ("prepare_ms     : {0}" -f (Format-Delta $finalJson.prepare_ms $base.prepare_ms " ms" $false))
    Write-Host ("refresh_ms     : {0}" -f (Format-Delta $finalJson.refresh_ms $base.refresh_ms " ms" $false))
    Write-Host ("card_lists_ms  : {0}" -f (Format-Delta $finalJson.card_lists_ms $base.card_lists_ms " ms" $false))
    Write-Host ("card_idle_ms   : {0}" -f (Format-Delta $finalJson.card_idle_ms $base.card_idle_ms " ms" $false))
    Write-Host ("copy_back_mb   : {0}" -f (Format-Delta $finalJson.copy_back_mb $base.copy_back_mb " MB" $false))
    Write-Host ("remap_ms       : {0}" -f (Format-Delta $finalJson.remap_ms $base.remap_ms " ms" $false))
    Write-Host ("page_faults    : {0}" -f (Format-Delta $finalJson.page_faults $base.page_faults "" $false))
}

if (-not $NoShots -and -not [string]::IsNullOrWhiteSpace($finalShotDir)) {
    Write-Host ""
    Write-Host "=== VISUAL VERIFICATION (verify_render.py) ==="
    $pyArgs = @($VerifyScript, "--cand", $finalShotDir, "--min-ssim", "$MinSsim")
    if (-not [string]::IsNullOrWhiteSpace($GoldenDir) -and (Test-Path $GoldenDir)) {
        $pyArgs += @("--golden", $GoldenDir)
    }
    if ($AllowResize) {
        $pyArgs += "--allow-resize"
    }
    python @pyArgs
    if ($LASTEXITCODE -ne 0) {
        throw "Visual verification failed with exit code $LASTEXITCODE"
    }
}

if ($finalJson.dropped_draws -gt 0 -or $finalJson.refused_tables -gt 0) {
    Write-Warning "[bench_auto] Non-zero dropped_draws=$($finalJson.dropped_draws) or refused_tables=$($finalJson.refused_tables)!"
}
