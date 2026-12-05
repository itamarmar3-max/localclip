# M6 test: settings window driven with plain Win32 messages ג€” max items cap, autostart,
# persistence. Restores the "start with Windows" registry entry to its prior state.
param([string]$Data = (Join-Path $env:TEMP ("localclip-set-" + [guid]::NewGuid().ToString("N").Substring(0, 6))))
Add-Type -AssemblyName System.Windows.Forms
Add-Type -Namespace W -Name U -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
[DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr h, int id);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, string l);
[DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, System.Text.StringBuilder l);
[DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
'@
$Exe = (Resolve-Path (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe")).Path
$failed = 0
function Check([string]$name, [bool]$ok, [string]$d = "") { if ($ok) { "PASS  $name" } else { "FAIL  $name $d"; $script:failed++ } }
function Run([string[]]$a) { Start-Process -FilePath $Exe -ArgumentList (@("--data-dir", "`"$Data`"") + $a) -Wait -NoNewWindow }
function SettingsWindow {
    Run @("--settings")
    for ($i = 0; $i -lt 30; $i++) { Start-Sleep -Milliseconds 200; $h = [W.U]::FindWindow("LocalClipSettings", [NullString]::Value); if ($h -ne 0) { return $h } }
    throw "settings window not found"
}
function SetText($w, $id, $text) { [void][W.U]::SendMessage([W.U]::GetDlgItem($w, $id), 0x000C, [IntPtr]::Zero, $text) }
function GetText($w, $id) { $sb = New-Object System.Text.StringBuilder 64; [void][W.U]::SendMessage([W.U]::GetDlgItem($w, $id), 0x000D, [IntPtr]64, $sb); $sb.ToString() }
function Checked($w, $id) { [W.U]::SendMessage([W.U]::GetDlgItem($w, $id), 0x00F0, [IntPtr]::Zero, [IntPtr]::Zero) -eq 1 }
function Click($w, $id) { [void][W.U]::PostMessage([W.U]::GetDlgItem($w, $id), 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero); Start-Sleep -Milliseconds 300 }
function RunKey { (Get-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name LocalClip -ErrorAction SilentlyContinue).LocalClip }

$hadAutostart = RunKey
New-Item -ItemType Directory -Force $Data | Out-Null
$app = Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--no-hotkey") -PassThru
Start-Sleep -Milliseconds 1000
1..15 | ForEach-Object { [System.Windows.Forms.Clipboard]::SetText("settings-item-$_"); Start-Sleep -Milliseconds 250 }
Start-Sleep -Milliseconds 500
try {
    $w = SettingsWindow
    SetText $w 107 "10"
    if (-not (Checked $w 101)) { Click $w 101 }
    Click $w 1
    Start-Sleep -Milliseconds 1200
    Check "window closes after Save" ([W.U]::FindWindow("LocalClipSettings", [NullString]::Value) -eq 0)
    $out = Join-Path $Data "dump.tsv"
    Run @("--dump", "`"$out`"")
    $rows = @(Import-Csv $out -Delimiter "`t" -Encoding UTF8)
    Check "max items = 10 trims history immediately" ($rows.Count -eq 10) "rows: $($rows.Count)"
    Check "newest items are the ones kept" ($rows[0].preview -eq "settings-item-15" -and $rows[9].preview -eq "settings-item-6")
    Check "start with Windows writes the per-user Run entry" ((RunKey) -like "*localclip.exe*--background*") "value: $(RunKey)"

    $w = SettingsWindow
    Check "settings persist when reopened" ((GetText $w 107) -eq "10") "value: $(GetText $w 107)"
    Check "autostart checkbox reflects registry" (Checked $w 101)
    Click $w 101
    SetText $w 107 "abc"
    Click $w 1
    Start-Sleep -Milliseconds 600
    $err = [W.U]::FindWindow("#32770", "LocalClip")
    Check "invalid number is rejected with a message" ($err -ne 0)
    if ($err -ne 0) { [void][W.U]::SendMessage($err, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero); Start-Sleep -Milliseconds 300 }
    SetText $w 107 "500"
    Click $w 1
    Start-Sleep -Milliseconds 800
    Check "turning autostart off removes the Run entry" (-not (RunKey))
}
catch { Check "test ran without errors" $false $_.Exception.Message }
finally {
    $s = [W.U]::FindWindow("LocalClipSettings", [NullString]::Value); if ($s -ne 0) { [void][W.U]::SendMessage($s, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) }
    if ($hadAutostart) { Set-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name LocalClip -Value $hadAutostart }
    elseif (RunKey) { Remove-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name LocalClip }
    Run @("--quit")
    Start-Sleep -Milliseconds 500
}
if ($failed -eq 0) { "ALL PASSED"; Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue } else { "$failed FAILED (data: $Data)" }

