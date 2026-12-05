# Hang recovery test (test data folder only): freezes the UI thread on purpose and checks
# (1) the watchdog restarts the app by itself, (2) launching it again replaces a frozen copy.
param([string]$Data = (Join-Path $env:TEMP ("localclip-hang-" + [guid]::NewGuid().ToString("N").Substring(0, 6))))
$Exe = (Resolve-Path (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe")).Path
$failed = 0
function Check([string]$name, [bool]$ok, [string]$d = "") { if ($ok) { "PASS  $name" } else { "FAIL  $name $d"; $script:failed++ } }
function Run([string[]]$a) { Start-Process -FilePath $Exe -ArgumentList (@("--data-dir", "`"$Data`"") + $a) -Wait -NoNewWindow }
function Instances { @(Get-Process localclip -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Exe }) }
New-Item -ItemType Directory -Force $Data | Out-Null
try {
    # 1) watchdog self-restart
    $p = Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--no-hotkey") -PassThru
    Start-Sleep -Seconds 2
    Run @("--test-hang")
    $t0 = Get-Date
    $restarted = $false
    while (((Get-Date) - $t0).TotalSeconds -lt 60) {
        Start-Sleep -Seconds 2
        $p.Refresh()
        $new = Instances | Where-Object { $_.Id -ne $p.Id }
        if ($p.HasExited -and $new) { $restarted = $true; break }
    }
    $secs = [int]((Get-Date) - $t0).TotalSeconds
    Check "watchdog ends the frozen copy and starts a new one" $restarted "after ${secs}s"
    "   recovered after about $secs s"
    Start-Sleep -Seconds 2
    $log = Get-Content (Join-Path $Data "log.txt")
    Check "the hang is recorded in the log with its location" ([bool]($log | Select-String "ui.hang step=0x1"))
    Check "the new instance started normally" (@($log | Select-String "app.start").Count -ge 2)

    # 2) launching while frozen replaces the frozen copy right away
    $cur = Instances | Select-Object -First 1
    Run @("--test-hang")
    Start-Sleep -Seconds 7   # Windows treats a window as hung after ~5 s without messages
    $t1 = Get-Date
    Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--no-hotkey")
    Start-Sleep -Seconds 6
    $cur.Refresh()
    $now = Instances
    Check "opening the app while frozen replaces the frozen copy" ($cur.HasExited -and $now.Count -eq 1) "old exited=$($cur.HasExited) running=$($now.Count)"
    Check "replacement is logged" ([bool](Get-Content (Join-Path $Data "log.txt") | Select-String "instance.replace"))
}
finally {
    Run @("--quit")
    Start-Sleep -Seconds 1
    Instances | ForEach-Object { $_.Kill() }
}
if ($failed -eq 0) { "ALL PASSED"; Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue } else { "$failed FAILED (data: $Data)" }
