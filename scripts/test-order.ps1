# Stable order test: copying an existing item keeps its place; the next opening starts on it;
# opening again (or copying something new) starts at the beginning. No keys are sent.
param([string]$Data = (Join-Path $env:TEMP ("localclip-order-" + [guid]::NewGuid().ToString("N").Substring(0, 6))))
Add-Type -AssemblyName System.Windows.Forms
function SetClip([string]$t) { for ($k = 0; $k -lt 10; $k++) { try { [System.Windows.Forms.Clipboard]::SetText($t); return } catch { Start-Sleep -Milliseconds 200 } }; throw "clipboard busy (held by another program) for 2s" }
$Exe = (Resolve-Path (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe")).Path
$failed = 0
function Check([string]$name, [bool]$ok, [string]$d = "") { if ($ok) { "PASS  $name" } else { "FAIL  $name $d"; $script:failed++ } }
function Run([string[]]$a) { Start-Process -FilePath $Exe -ArgumentList (@("--data-dir", "`"$Data`"") + $a) -Wait -NoNewWindow }
function CopyText([string]$t) { SetClip($t); Start-Sleep -Milliseconds 400 }
function OpenClose { Run @("--show"); Start-Sleep -Milliseconds 600; Run @("--hide"); Start-Sleep -Milliseconds 400
    $m = Get-Content (Join-Path $Data "log.txt") | Select-String "popup.close sel=(\d+)" | Select-Object -Last 1
    [int]$m.Matches[0].Groups[1].Value }
function Order { $o = Join-Path $Data "d.tsv"; Run @("--dump", "`"$o`""); @(Import-Csv $o -Delimiter "`t" -Encoding UTF8 | ForEach-Object { $_.preview }) -join "," }
New-Item -ItemType Directory -Force $Data | Out-Null
$p = Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--no-hotkey") -PassThru
Start-Sleep -Seconds 1
try {
    CopyText "item-a"; CopyText "item-b"; CopyText "item-c"; CopyText "item-d"
    CopyText "item-b"
    Check "copying an existing item keeps the order" ((Order) -eq "item-d,item-c,item-b,item-a") "order: $(Order)"
    Check "next opening starts on the re-copied item" ((OpenClose) -eq 2)
    Check "opening again starts at the beginning" ((OpenClose) -eq 0)
    CopyText "item-a"; CopyText "item-e"
    Check "a new copy afterwards resets to the beginning" ((OpenClose) -eq 0)
    Check "new item goes first" ((Order) -eq "item-e,item-d,item-c,item-b,item-a") "order: $(Order)"
}
catch { Check "test ran without errors" $false $_.Exception.Message }
finally { Run @("--quit"); Start-Sleep -Milliseconds 800 }
if ($failed -eq 0) { "ALL PASSED"; Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue } else { "$failed FAILED (data: $Data)" }
