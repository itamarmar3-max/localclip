# M3 test: global hotkey registration, single instance, pause/resume, clean exit.
param([string]$Exe = (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe"))
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class HK {
  [DllImport("user32.dll")] public static extern bool RegisterHotKey(IntPtr h, int id, uint mods, uint vk);
  [DllImport("user32.dll")] public static extern bool UnregisterHotKey(IntPtr h, int id);
}
"@
$Exe = (Resolve-Path $Exe).Path
$data = Join-Path $env:TEMP ("localclip-inst-" + [guid]::NewGuid().ToString("N").Substring(0, 8))
New-Item -ItemType Directory -Force $data | Out-Null
$failed = 0
function Check([string]$name, [bool]$ok) { if ($ok) { "PASS  $name" } else { "FAIL  $name"; $script:failed++ } }
function Run([string[]]$a) { Start-Process -FilePath $Exe -ArgumentList (@("--data-dir", "`"$data`"") + $a) -Wait -NoNewWindow }

$p = Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$data`"", "--background") -PassThru
Start-Sleep -Milliseconds 1200
try {
    $free = [HK]::RegisterHotKey([IntPtr]::Zero, 77, 0x2 -bor 0x4, 0x56)
    if ($free) { [void][HK]::UnregisterHotKey([IntPtr]::Zero, 77) }
    Check "Ctrl+Shift+V is registered by LocalClip" (-not $free)

    $second = Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$data`"") -PassThru
    Start-Sleep -Milliseconds 1500
    Check "second launch exits (single instance)" ($second.HasExited)
    Check "first instance keeps running" (-not $p.HasExited)

    Run @("--pause", "on"); Start-Sleep -Milliseconds 300
    [System.Windows.Forms.Clipboard]::SetText("copied-while-paused"); Start-Sleep -Milliseconds 400
    Run @("--pause", "off"); Start-Sleep -Milliseconds 300
    [System.Windows.Forms.Clipboard]::SetText("copied-after-resume"); Start-Sleep -Milliseconds 600
    $out = Join-Path $data "dump.tsv"
    Run @("--dump", "`"$out`"")
    $rows = Import-Csv $out -Delimiter "`t" -Encoding UTF8
    Check "nothing captured while paused" (-not ($rows | Where-Object { $_.preview -eq "copied-while-paused" }))
    Check "capture resumes after unpause" ([bool]($rows | Where-Object { $_.preview -eq "copied-after-resume" }))

    Run @("--quit")
    $p.WaitForExit(3000) | Out-Null
    Check "exits cleanly on --quit" ($p.HasExited)
    $free2 = [HK]::RegisterHotKey([IntPtr]::Zero, 78, 0x2 -bor 0x4, 0x56)
    if ($free2) { [void][HK]::UnregisterHotKey([IntPtr]::Zero, 78) }
    Check "hotkey released after exit" $free2
}
finally {
    if (-not $p.HasExited) { $p.Kill() }
}
if ($failed -eq 0) { "ALL PASSED"; Remove-Item -Recurse -Force $data } else { "$failed FAILED (data: $data)" }
