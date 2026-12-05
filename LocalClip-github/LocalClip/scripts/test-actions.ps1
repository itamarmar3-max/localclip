# M5 test: rename (F2), delete via context menu, "never save from this app".
# Keys are only sent while the test's own window is in front (popup opens over it).
param([string]$Data = (Join-Path $env:TEMP ("localclip-act-" + [guid]::NewGuid().ToString("N").Substring(0, 6))))
Add-Type -AssemblyName System.Windows.Forms
Add-Type -Namespace W -Name Fg -MemberDefinition '[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow(); [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);'
$Exe = (Resolve-Path (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe")).Path
$failed = 0
function Check([string]$name, [bool]$ok, [string]$d = "") { if ($ok) { "PASS  $name" } else { "FAIL  $name $d"; $script:failed++ } }
function Pump([int]$ms) { $end = [DateTime]::Now.AddMilliseconds($ms); while ([DateTime]::Now -lt $end) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 15 } }
function ShowPopup {
    for ($i = 0; $i -lt 20 -and [W.Fg]::GetForegroundWindow() -ne $form.Handle; $i++) { $form.Activate(); [void][W.Fg]::SetForegroundWindow($form.Handle); Pump 100 }
    if ([W.Fg]::GetForegroundWindow() -ne $form.Handle) { throw "test window is not in the foreground; aborting" }
    Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--show"); Pump 700
}
function Dump {
    $out = Join-Path $Data "dump.tsv"
    Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--dump", "`"$out`"") -Wait -NoNewWindow
    return @(Import-Csv $out -Delimiter "`t" -Encoding UTF8)
}

New-Item -ItemType Directory -Force $Data | Out-Null
$app = Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--no-hotkey") -PassThru
Pump 1000
foreach ($t in "first-item", "second-item", "third-item") { [System.Windows.Forms.Clipboard]::SetText($t); Pump 400 }

$form = New-Object System.Windows.Forms.Form
$form.Text = "LocalClip action test target"; $form.TopMost = $true
$form.Show(); Pump 400
try {
    ShowPopup
    [System.Windows.Forms.SendKeys]::SendWait("{F2}"); Pump 600
    [System.Windows.Forms.SendKeys]::SendWait("כותרת בדיקה{ENTER}"); Pump 600
    [System.Windows.Forms.SendKeys]::SendWait("{ESC}"); Pump 500
    $rows = Dump
    Check "F2 renames the selected item (Hebrew title)" (($rows | Where-Object { $_.preview -eq "third-item" }).title -eq "כותרת בדיקה")

    ShowPopup
    [System.Windows.Forms.SendKeys]::SendWait("+{F10}"); Pump 500
    [System.Windows.Forms.SendKeys]::SendWait("{UP}{ENTER}"); Pump 700
    [System.Windows.Forms.SendKeys]::SendWait("{ESC}"); Pump 500
    $rows = Dump
    Check "context menu Delete removes the item" ((-not ($rows | Where-Object { $_.preview -eq "third-item" })) -and $rows.Count -eq 2) "rows: $($rows.Count)"

    ShowPopup
    [System.Windows.Forms.SendKeys]::SendWait("+{F10}"); Pump 500
    [System.Windows.Forms.SendKeys]::SendWait("{UP 2}{ENTER}"); Pump 700
    [System.Windows.Forms.SendKeys]::SendWait("{ESC}"); Pump 500
    [System.Windows.Forms.Clipboard]::SetText("after-exclusion"); Pump 600
    $rows = Dump
    Check "'never save from this app' stops capture from it" (-not ($rows | Where-Object { $_.preview -eq "after-exclusion" }))

    # Folders: right-click > Add to folder > New folder… creates it and adds the item.
    ShowPopup
    [System.Windows.Forms.SendKeys]::SendWait("+{F10}"); Pump 500
    [System.Windows.Forms.SendKeys]::SendWait("{DOWN 7}{ENTER}"); Pump 400
    [System.Windows.Forms.SendKeys]::SendWait("{ENTER}"); Pump 700
    [System.Windows.Forms.SendKeys]::SendWait("עבודה{ENTER}"); Pump 800
    # Second item: Add to folder > the existing folder (first entry of the submenu).
    [System.Windows.Forms.SendKeys]::SendWait("{LEFT}"); Pump 300
    [System.Windows.Forms.SendKeys]::SendWait("+{F10}"); Pump 500
    [System.Windows.Forms.SendKeys]::SendWait("{DOWN 7}{ENTER}"); Pump 400
    [System.Windows.Forms.SendKeys]::SendWait("{ENTER}"); Pump 700
    [System.Windows.Forms.SendKeys]::SendWait("{ESC}"); Pump 500
    $rows = Dump
    Check "new folder created from the card menu holds the item" (($rows | Where-Object { $_.preview -eq "second-item" }).folders -eq "עבודה") "got: $(($rows | Where-Object { $_.preview -eq 'second-item' }).folders)"
    Check "another item added to the existing folder" (($rows | Where-Object { $_.preview -eq "first-item" }).folders -eq "עבודה") "got: $(($rows | Where-Object { $_.preview -eq 'first-item' }).folders)"
}
finally {
    $form.Close()
    Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--quit") -Wait
    Pump 500
}
if ($failed -eq 0) { "ALL PASSED"; Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue } else { "$failed FAILED (data: $Data)" }
