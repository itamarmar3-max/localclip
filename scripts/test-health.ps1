# Self-healing test (test data folder only): a simulated hang is recorded with a symbolized
# stack and auto-restarted; a lost hotkey is noticed and re-registered by the health monitor.
param([string]$Data = (Join-Path $env:TEMP ("localclip-health-" + [guid]::NewGuid().ToString("N").Substring(0, 6))))
Add-Type -Namespace W -Name H -MemberDefinition '[DllImport("user32.dll")] public static extern bool RegisterHotKey(IntPtr h, int id, uint m, uint vk); [DllImport("user32.dll")] public static extern bool UnregisterHotKey(IntPtr h, int id);'
$Exe = (Resolve-Path (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe")).Path
$diag = Join-Path $env:TEMP "LocalClip-diag.log"
$failed = 0
function Check([string]$name, [bool]$ok, [string]$d = "") { if ($ok) { "PASS  $name" } else { "FAIL  $name $d"; $script:failed++ } }
function Run([string[]]$a) { Start-Process -FilePath $Exe -ArgumentList (@("--data-dir", "`"$Data`"") + $a) -Wait -NoNewWindow }
function Instances { @(Get-Process localclip -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Exe }) }
function CtrlShiftVHeld { $free = [W.H]::RegisterHotKey([IntPtr]::Zero, 990, 6, 0x56); if ($free) { [void][W.H]::UnregisterHotKey([IntPtr]::Zero, 990) }; -not $free }
New-Item -ItemType Directory -Force $Data | Out-Null
$diagBefore = if (Test-Path $diag) { (Get-Item $diag).Length } else { 0 }
try {
    # Test instance uses the default hotkey Ctrl+Shift+V (the real LocalClip uses Alt+V).
    $p = Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"") -PassThru
    Start-Sleep -Seconds 3
    Check "test instance holds its hotkey" (CtrlShiftVHeld)

    # 1) lost hotkey is repaired by the health monitor (checks about once a minute)
    Run @("--test-drop-hotkey"); Start-Sleep -Milliseconds 500
    Check "hotkey dropped by the test hook" (-not (CtrlShiftVHeld))
    $t0 = Get-Date; $back = $false
    while (((Get-Date) - $t0).TotalSeconds -lt 80) { Start-Sleep -Seconds 3; if (CtrlShiftVHeld) { $back = $true; break } }
    Check "health monitor re-registered the hotkey by itself" $back "after $([int]((Get-Date) - $t0).TotalSeconds)s"
    Check "repair is logged" ([bool](Get-Content (Join-Path $Data "log.txt") | Select-String "health.hotkey"))

    # 2) hang -> symbolized stack in the diagnostics log + automatic restart
    $old = Instances | Select-Object -First 1
    Run @("--test-hang")
    $t0 = Get-Date; $ok = $false
    while (((Get-Date) - $t0).TotalSeconds -lt 60) { Start-Sleep -Seconds 2; $old.Refresh(); if ($old.HasExited -and (Instances).Count -eq 1) { $ok = $true; break } }
    Check "hang: frozen copy replaced automatically" $ok
    Start-Sleep -Seconds 3
    $new = (Get-Content $diag -Raw).Substring([Math]::Min($diagBefore, (Get-Item $diag).Length))
    $hang = ($new -split "`n" | Where-Object { $_ -match "ui.hang" } | Select-Object -Last 1)
    Check "hang report has function names from LocalClip" ($hang -match "LocalClip!.*host_proc" -or $hang -match "localclip!.*host_proc") "report: $($hang.Substring(0, [Math]::Min(300, $hang.Length)))"
    Check "restarted instance holds the hotkey again" (CtrlShiftVHeld)
    Check "restart counted in the log" ([bool](Get-Content (Join-Path $Data "log.txt") | Select-String "app.start .*restart=1"))
}
catch { Check "test ran without errors" $false $_.Exception.Message }
finally {
    Run @("--quit"); Start-Sleep -Seconds 1
    Instances | ForEach-Object { $_.Kill() }
}
if ($failed -eq 0) { "ALL PASSED"; Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue } else { "$failed FAILED (data: $Data)" }
