param([switch]$NoFuzzyOnly, [switch]$FuzzyOnly, [switch]$PerformanceOnly)
if (([int]$NoFuzzyOnly.IsPresent + [int]$FuzzyOnly.IsPresent + [int]$PerformanceOnly.IsPresent) -gt 1) { throw "請只指定一組" }
$ErrorActionPreference='Stop'
$w='work/rebuild'
New-Item -ItemType Directory -Force $w | Out-Null
function Invoke-Measurement([string]$name,[scriptblock]$job) {
    & $job *> "$w/$name.log"
    if($LASTEXITCODE){throw "$name failed"}
}
function Measure-Fuzzy {
    Invoke-Measurement engine {cargo test --offline --locked --release --lib benchmark_jyutping -- --ignored --nocapture}
}
function Measure-NoFuzzy {
    Invoke-Measurement no-fuzzy {cargo test --offline --locked --release --lib benchmark_exact_jyutping -- --ignored --nocapture}
}
if ($NoFuzzyOnly -or $FuzzyOnly) {
    if ($FuzzyOnly) { Measure-Fuzzy; $option = '--fuzzy-only' }
    else { Measure-NoFuzzy; $option = '--no-fuzzy-only' }
    python -X utf8 -B scripts/eval/collect.py $option
    if ($LASTEXITCODE) { throw '核對模糊音評測失敗' }
    python -X utf8 -B scripts/eval/report.py
    if ($LASTEXITCODE) { throw '更新評測報告失敗' }
    return
}
Invoke-Measurement build {pwsh -NoProfile -File scripts/build-release.ps1 -Offline}
Invoke-Measurement rust {cargo test --offline --locked --release --lib}
Invoke-Measurement snapshot {python -X utf8 -B scripts/eval/collect.py --snapshot}
Invoke-Measurement lookup {cargo test --offline --locked --release --lib benchmark_resident_tables -- --ignored --nocapture}
if (!$PerformanceOnly) { Measure-Fuzzy; Measure-NoFuzzy }
$v=(Get-Content release-version.txt).Trim()
$dll="outputs/oxide_ime_$v.dll"
$broker="outputs/oxide_ime_broker_$v.exe"
Invoke-Measurement ipc {python -X utf8 -B scripts/eval/broker.py $dll $broker}
foreach($n in 1..2) {
    Invoke-Measurement "tsf$n" {python -X utf8 -B tests/tsf_smart_test.py $dll $broker --samples 40}
}

if ($PerformanceOnly) {
    python -X utf8 -B scripts/eval/collect.py --performance-only
    if ($LASTEXITCODE) { throw '核對效能量度失敗' }
    python -X utf8 -B scripts/eval/report.py
    if ($LASTEXITCODE) { throw '更新評測報告失敗' }
}
