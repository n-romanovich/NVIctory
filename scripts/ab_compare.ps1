param(
    [string]$LabelA = "ab_base",
    [hashtable]$EnvA = @{},
    [string]$LabelB = "ab_cand",
    [hashtable]$EnvB = @{},
    [string]$BuildProfile = "release",
    [double]$BenchSecs = 15,
    [double]$WaitWorldSecs = 60,
    [int]$MaxSecs = 300,
    [string]$DataRoot = ""
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot

if ([string]::IsNullOrWhiteSpace($DataRoot)) {
    $DataRoot = $env:VICTORY_DATA_ROOT
    if ([string]::IsNullOrWhiteSpace($DataRoot)) {
        $cfg = Join-Path $RepoRoot "victory.toml"
        if (Test-Path $cfg) {
            foreach ($line in Get-Content $cfg) {
                if ($line -match '^\s*data_dir\s*=\s*[''"](.+?)[''"]') {
                    $DataRoot = Split-Path -Parent $Matches[1]
                    break
                }
            }
        }
    }
    if ([string]::IsNullOrWhiteSpace($DataRoot)) { $DataRoot = Join-Path $RepoRoot ".victory_data" }
}

$benchScript = Join-Path $PSScriptRoot "bench.ps1"
Write-Host "[ab] Running A: $LabelA"
& $benchScript -BuildProfile $BuildProfile -Console series-x -Label $LabelA -BenchSecs $BenchSecs -WaitWorldSecs $WaitWorldSecs -MaxSecs $MaxSecs -DataRoot $DataRoot -ExtraEnv $EnvA | Out-Null

Write-Host "[ab] Running B: $LabelB"
& $benchScript -BuildProfile $BuildProfile -Console series-x -Label $LabelB -BenchSecs $BenchSecs -WaitWorldSecs $WaitWorldSecs -MaxSecs $MaxSecs -DataRoot $DataRoot -ExtraEnv $EnvB | Out-Null

$logsDir = Join-Path $DataRoot "logs"
$shotsDir = Join-Path $DataRoot "shots"
$jsonA = Get-ChildItem $logsDir -Filter "bench_${LabelA}_*.json" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
$jsonB = Get-ChildItem $logsDir -Filter "bench_${LabelB}_*.json" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $jsonA -or -not $jsonB) { throw "Missing benchmark JSON output for $LabelA or $LabelB" }

$a = Get-Content $jsonA.FullName | ConvertFrom-Json
$b = Get-Content $jsonB.FullName | ConvertFrom-Json

function Find-ShotB64($label) {
    $d = Get-ChildItem $shotsDir -Directory -Filter "${label}_*" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if ($d) {
        $p = Join-Path $d.FullName "shot_1_end.png"
        if (Test-Path $p) { return [Convert]::ToBase64String([IO.File]::ReadAllBytes($p)) }
    }
    return ""
}

$imgA = Find-ShotB64 $LabelA
$imgB = Find-ShotB64 $LabelB

$metrics = @("avg_world_fps", "mean_ms", "p50_ms", "prepare_ms", "copy_ms", "copy_mb", "copy_back_ms", "remap_ms", "card_lists_ms", "dropped_draws", "min_free_mb")
Write-Host ""
Write-Host ("{0,-16} {1,12} {2,12} {3,12}" -f "Metric", $LabelA, $LabelB, "Delta")
Write-Host ("-" * 56)
$rowsHtml = ""
foreach ($m in $metrics) {
    $va = [double]$a.$m; $vb = [double]$b.$m; $d = $vb - $va
    Write-Host ("{0,-16} {1,12:N2} {2,12:N2} {3,+12:N2}" -f $m, $va, $vb, $d)
    $rowsHtml += "<tr><td>$m</td><td>$([math]::Round($va, 3))</td><td>$([math]::Round($vb, 3))</td><td>$('{0:+0.000;-0.000;0}' -f $d)</td></tr>`n"
}

$reportDir = Join-Path $DataRoot "reports"
New-Item -ItemType Directory -Force $reportDir | Out-Null
$reportPath = Join-Path $reportDir ("ab_{0}_vs_{1}_{2:yyyyMMdd_HHmmss}.html" -f $LabelA, $LabelB, (Get-Date))

$html = @"
<!doctype html>
<html><head><meta charset="utf-8"><title>NVIctory A/B: $LabelA vs $LabelB</title>
<style>
body{font-family:Segoe UI,sans-serif;margin:24px;color:#111;background:#f5f5f5}
table{border-collapse:collapse;background:#fff;margin-bottom:24px}
th,td{border:1px solid #ccc;padding:6px 12px;text-align:right}th:first-child,td:first-child{text-align:left}
.cmp{position:relative;width:100%;max-width:1280px;overflow:hidden;border:1px solid #888;background:#000}
.cmp img{display:block;width:100%;height:auto}
.cmp .top{position:absolute;top:0;left:0;height:100%;overflow:hidden}
.cmp .top img{width:100%;max-width:none}
</style></head><body>
<h2>NVIctory A/B Report: $LabelA vs $LabelB</h2>
<table><tr><th>Metric</th><th>$LabelA</th><th>$LabelB</th><th>Delta</th></tr>
$rowsHtml
</table>
<input id="sl" type="range" min="0" max="100" value="50" style="width:100%;max-width:1280px">
<div class="cmp">
  <img src="data:image/png;base64,$imgB">
  <div class="top" id="top" style="width:50%"><img id="ti" src="data:image/png;base64,$imgA"></div>
</div>
<script>
const sl=document.getElementById('sl'),topDiv=document.getElementById('top'),ti=document.getElementById('ti');
function fit(){ti.style.width=document.querySelector('.cmp').clientWidth+'px';}
sl.oninput=()=>{topDiv.style.width=sl.value+'%';}; window.onresize=fit; window.onload=fit;
</script></body></html>
"@
Set-Content -Path $reportPath -Value $html -Encoding UTF8
Write-Host "[ab] HTML report written to: $reportPath"
