# Soak test (test data folder only): continuous mixed activity for N minutes, checking
# responsiveness, unexpected restarts/hangs and memory growth.
param([int]$Minutes = 10, [string]$Data = (Join-Path $env:TEMP ("localclip-soak-" + [guid]::NewGuid().ToString("N").Substring(0, 6))))
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -Namespace W -Name U -MemberDefinition '[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t); [DllImport("user32.dll")] public static extern IntPtr SendMessageTimeout(IntPtr h, uint m, IntPtr w, IntPtr l, uint f, uint t, out IntPtr r);'
$Exe = (Resolve-Path (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe")).Path
$failed = 0
function Check([string]$name, [bool]$ok, [string]$d = "") { if ($ok) { "PASS  $name" } else { "FAIL  $name $d"; $script:failed++ } }
function Run([string[]]$a) { Start-Process -FilePath $Exe -ArgumentList (@("--data-dir", "`"$Data`"") + $a) -Wait -NoNewWindow }
New-Item -ItemType Directory -Force $Data | Out-Null
$p = Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--no-hotkey") -PassThru
Start-Sleep -Seconds 3
$end = (Get-Date).AddMinutes($Minutes)
$i = 0; $unresponsive = 0; $copyErrors = 0; $mem = @()
$bmp = New-Object System.Drawing.Bitmap 300, 200
try {
    while ((Get-Date) -lt $end) {
        $i++
        try {
            if ($i % 7 -eq 0) {
                $g = [System.Drawing.Graphics]::FromImage($bmp); $g.Clear([System.Drawing.Color]::FromArgb(255, ($i * 37) % 255, ($i * 11) % 255, 120)); $g.Dispose()
                [System.Windows.Forms.Clipboard]::SetImage($bmp)
            } else {
                [System.Windows.Forms.Clipboard]::SetText("soak item $i " + ("שלום עולם " * ($i % 5)) + (Get-Random))
            }
        } catch { $copyErrors++ }
        if ($i % 5 -eq 0) { Run @("--show"); Start-Sleep -Milliseconds 300; Run @("--hide") }
        if ($i % 9 -eq 0) { Run @("--test-copy") }
        Start-Sleep -Milliseconds 1200
        $h = [W.U]::FindWindow("LocalClipHost", [NullString]::Value); $r = [IntPtr]::Zero
        if ($h -eq 0 -or [W.U]::SendMessageTimeout($h, 0, 0, 0, 2, 3000, [ref]$r) -eq 0) { $unresponsive++ }
        if ($i % 20 -eq 0) { $p.Refresh(); if (-not $p.HasExited) { $mem += [math]::Round($p.PrivateMemorySize64 / 1MB, 1) } }
    }
    $p.Refresh()
    $log = Get-Content (Join-Path $Data "log.txt")
    "   iterations: $i, copy errors in the test script: $copyErrors, memory samples (MB): $($mem -join ' ')"
    Check "same process alive for the whole run (no crash/restart)" (-not $p.HasExited)
    Check "never unresponsive" ($unresponsive -eq 0) "unresponsive checks: $unresponsive"
    Check "no hang/health/panic events" (-not ($log | Select-String "ui.hang|health\.|panic|clipboard.stuck"))
    $growth = if ($mem.Count -ge 4) { $mem[-1] - $mem[1] } else { 0 }
    Check "memory stable (growth < 10 MB)" ($growth -lt 10) "growth: $growth MB"
}
catch { Check "test ran without errors" $false $_.Exception.Message }
finally { Run @("--quit"); Start-Sleep -Seconds 1; if (-not $p.HasExited) { $p.Kill() } }
if ($failed -eq 0) { "ALL PASSED"; Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue } else { "$failed FAILED (data: $Data)" }
