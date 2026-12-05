# Runs OUTSIDE the Claude app (via Task Scheduler): moves the user's LocalClip data out of
# Claude's redirected AppData into the real folder, sets "start with Windows" in the real
# registry, and starts LocalClip in the normal Windows context. Report: migrate-real.txt
$ErrorActionPreference = 'Continue'
$out = Join-Path $PSScriptRoot "migrate-real.txt"
$log = New-Object System.Collections.Generic.List[string]
function Note($s) { $log.Add("$(Get-Date -Format HH:mm:ss) $s") }
$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
$real = Join-Path $env:LOCALAPPDATA "LocalClip"
$pkg = Get-ChildItem "$env:LOCALAPPDATA\Packages" -Directory -Filter "Claude_*" | Select-Object -First 1
$redir = Join-Path $pkg.FullName "LocalCache\Local\LocalClip"
$exe = Join-Path $env:LOCALAPPDATA "Programs\LocalClip\LocalClip.exe"
try {
    # 1. stop every LocalClip (no clean exit needed: nothing valuable is in the real copy)
    Get-Process localclip -ErrorAction SilentlyContinue | ForEach-Object { Note "stopping pid $($_.Id)"; $_.Kill(); $_.WaitForExit(5000) | Out-Null }
    Start-Sleep -Seconds 1
    # 2. keep the current real folder aside, just in case
    if (Test-Path $real) { $aside = "$real-real-before-migration-$stamp"; Move-Item $real $aside; Note "real folder kept as $aside" }
    # 3. copy the user's data (database, images, backups) into the real folder
    if (-not (Test-Path (Join-Path $redir "localclip.db"))) { throw "redirected data not found at $redir" }
    Copy-Item $redir $real -Recurse
    $n = (Get-ChildItem $real -Recurse -File | Measure-Object).Count
    Note "copied $n files from $redir to $real"
    # 4. start with Windows (real registry)
    Set-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name LocalClip -Value "`"$exe`" --background"
    Note "Run key: $((Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name LocalClip).LocalClip)"
    # 5. start LocalClip in the normal Windows context
    Start-Process -FilePath $exe -ArgumentList "--background"
    Start-Sleep -Seconds 5
    $p = Get-CimInstance Win32_Process -Filter "Name='LocalClip.exe'"
    Note "running: $(@($p).Count) instance(s): $(($p | ForEach-Object { $_.ProcessId }) -join ',')"
    Note "real log tail: $((Get-Content (Join-Path $real 'log.txt') -Tail 2) -join ' | ')"
    # 6. retire the redirected copy so nothing ever reads it again
    Rename-Item $redir "LocalClip-migrated-$stamp"
    Note "redirected copy renamed to LocalClip-migrated-$stamp"
    Note "OK"
}
catch { Note "ERROR: $($_.Exception.Message)" }
$log | Set-Content $out -Encoding UTF8
