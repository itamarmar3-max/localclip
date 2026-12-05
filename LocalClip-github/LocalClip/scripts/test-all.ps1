# Runs every automated test (unit + end-to-end) and prints a summary.
# The UI tests only ever type into windows they create themselves.
$root = Resolve-Path (Join-Path $PSScriptRoot "..")
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Push-Location (Join-Path $root "localclip")
$unit = cargo test --release 2>&1 | Select-String "test result:"
Pop-Location
"unit tests: $unit"
foreach ($t in "test-capture", "test-instance", "test-paste", "test-actions", "test-settings", "test-delete", "test-order", "test-hang", "test-health", "test-hung-owner") {
    $out = Join-Path $env:TEMP "$t-result.txt"
    $p = Start-Process powershell -ArgumentList '-NoProfile', '-STA', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $PSScriptRoot "$t.ps1") -RedirectStandardOutput $out -PassThru -WindowStyle Hidden
    if (-not $p.WaitForExit(180000)) { $p.Kill(); "$t : TIMEOUT"; continue }
    $lines = Get-Content $out -Encoding UTF8
    $pass = @($lines | Where-Object { $_ -like "PASS*" }).Count
    $fail = @($lines | Where-Object { $_ -like "FAIL*" })
    "$t : $pass passed, $($fail.Count) failed"
    $fail | ForEach-Object { "    $_" }
}
