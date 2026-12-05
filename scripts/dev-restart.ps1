# Dev loop: stop running dev instances, rebuild, start on the demo data folder.
param([string]$Data = (Join-Path $env:TEMP "localclip-demo"), [switch]$NoStart)
$root = Resolve-Path (Join-Path $PSScriptRoot "..\localclip")
$exe = Join-Path $root "target\release\localclip.exe"
Get-Process localclip -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | ForEach-Object { $_.Kill(); $_.WaitForExit(2000) | Out-Null }
Push-Location $root
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
cargo build --release 2>&1 | Select-String -Pattern "^(error|warning: unused)" -Context 0, 8 | ForEach-Object { $_.ToString() }
$ok = $LASTEXITCODE -eq 0
Pop-Location
if (-not $ok) { "BUILD FAILED"; exit 1 }
"build ok"
if (-not $NoStart) { Start-Process -FilePath $exe -ArgumentList @("--data-dir", "`"$Data`"", "--background"); Start-Sleep -Milliseconds 1200; "started" }
