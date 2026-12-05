# Delete safety test (test data folder only): plain Delete does nothing, holding
# Shift+Delete removes exactly one item, Ctrl+Z restores it, closing makes deletes final.
param([string]$Data = (Join-Path $env:TEMP ("localclip-del-" + [guid]::NewGuid().ToString("N").Substring(0, 6))))
Add-Type -AssemblyName System.Windows.Forms
Add-Type -Namespace W -Name K -MemberDefinition @'
[DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
'@
$Exe = (Resolve-Path (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe")).Path
$failed = 0
function Check([string]$name, [bool]$ok, [string]$d = "") { if ($ok) { "PASS  $name" } else { "FAIL  $name $d"; $script:failed++ } }
function Run([string[]]$a) { Start-Process -FilePath $Exe -ArgumentList (@("--data-dir", "`"$Data`"") + $a) -Wait -NoNewWindow }
function Down($vk) { $ext = if ($vk -eq 0x2E) { 1 } else { 0 }; [W.K]::keybd_event($vk, 0, $ext, [UIntPtr]::Zero) }
function Up($vk) { $ext = if ($vk -eq 0x2E) { 1 } else { 0 }; [W.K]::keybd_event($vk, 0, 2 -bor $ext, [UIntPtr]::Zero) }
function Count { $o = Join-Path $Data "d.tsv"; Run @("--dump", "`"$o`""); @(Import-Csv $o -Delimiter "`t" -Encoding UTF8).Count }
function ShowPopup {
    Run @("--show"); Start-Sleep -Milliseconds 700
    $h = [W.K]::FindWindow("LocalClipPopup", [NullString]::Value)
    if ($h -eq 0 -or [W.K]::GetForegroundWindow() -ne $h) { throw "test popup is not in the foreground; aborting before sending keys" }
}
New-Item -ItemType Directory -Force $Data | Out-Null
$p = Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--no-hotkey") -PassThru
Start-Sleep -Seconds 1
1..6 | ForEach-Object { [System.Windows.Forms.Clipboard]::SetText("delete-test-$_"); Start-Sleep -Milliseconds 300 }
Start-Sleep -Milliseconds 500
try {
    ShowPopup
    Down 0x2E; Up 0x2E; Start-Sleep -Milliseconds 400                       # plain Delete
    Check "plain Delete does not delete" ((Count) -eq 6)
    Down 0x10; foreach ($i in 1..6) { Down 0x2E; Start-Sleep -Milliseconds 60 }; Up 0x2E; Up 0x10   # hold Shift+Delete
    Start-Sleep -Milliseconds 600
    Check "holding Shift+Delete deletes exactly one item" ((Count) -eq 5) "count: $(Count)"
    Down 0x11; Down 0x5A; Up 0x5A; Up 0x11; Start-Sleep -Milliseconds 600   # Ctrl+Z
    Check "Ctrl+Z restores the deleted item" ((Count) -eq 6)
    Down 0x10; Down 0x2E; Up 0x2E; Up 0x10; Start-Sleep -Milliseconds 500   # delete one, then close
    Run @("--hide"); Start-Sleep -Milliseconds 800
    Check "after closing, the deletion is final" ((Count) -eq 5)
    $bk = Join-Path $Data "backup\localclip-backup.db"
    Check "daily backup file exists" (Test-Path $bk)
}
catch { Check "test ran without errors" $false $_.Exception.Message }
finally {
    Up 0x10; Up 0x11; Up 0x2E
    Run @("--quit"); Start-Sleep -Milliseconds 800
}
if ($failed -eq 0) { "ALL PASSED"; Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue } else { "$failed FAILED (data: $Data)" }
