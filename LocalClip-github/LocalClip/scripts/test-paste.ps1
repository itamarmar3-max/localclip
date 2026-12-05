# M4/M5 test: real paste through the popup into a window THIS SCRIPT creates.
# Never targets the user's own applications.
param([string]$Data = (Join-Path $env:TEMP ("localclip-paste-" + [guid]::NewGuid().ToString("N").Substring(0, 6))))
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$Exe = (Resolve-Path (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe")).Path
$failed = 0
function Check([string]$name, [bool]$ok, [string]$d = "") { if ($ok) { "PASS  $name" } else { "FAIL  $name $d"; $script:failed++ } }
function Pump([int]$ms) { $end = [DateTime]::Now.AddMilliseconds($ms); while ([DateTime]::Now -lt $end) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 15 } }
Add-Type -Namespace W -Name Fg -MemberDefinition '[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow(); [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);'
# Safety: only ever open the popup (and paste) while OUR test window is in front.
function ShowPopup {
    for ($i = 0; $i -lt 20 -and [W.Fg]::GetForegroundWindow() -ne $form.Handle; $i++) { $form.Activate(); [void][W.Fg]::SetForegroundWindow($form.Handle); Pump 100 }
    if ([W.Fg]::GetForegroundWindow() -ne $form.Handle) { throw "test window is not in the foreground; aborting so nothing is pasted elsewhere" }
    Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--show"); Pump 700
}

New-Item -ItemType Directory -Force $Data | Out-Null
$app = Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--no-hotkey") -PassThru
Pump 1000
$tag = Get-Random
$target = "paste-target-שלום-$tag"
[System.Windows.Forms.Clipboard]::SetText($target); Pump 400
[System.Windows.Forms.Clipboard]::SetText("other-item-$tag"); Pump 400
$f1 = Join-Path $Data "file-one.txt"; Set-Content $f1 "1"
$list = New-Object System.Collections.Specialized.StringCollection; [void]$list.Add($f1)
[System.Windows.Forms.Clipboard]::SetFileDropList($list); Pump 400
[System.Windows.Forms.Clipboard]::SetText("latest-$tag"); Pump 400

$form = New-Object System.Windows.Forms.Form
$form.Text = "LocalClip paste test target"; $form.Width = 700; $form.Height = 300; $form.TopMost = $true
$tb = New-Object System.Windows.Forms.TextBox
$tb.Multiline = $true; $tb.Dock = 'Fill'
$form.Controls.Add($tb)
$form.Show(); $form.Activate(); $tb.Focus() | Out-Null
Pump 500
try {
    # Order now: latest, file, other, target. Target is item 4 -> three steps "next" (Left in RTL).
    ShowPopup
    [System.Windows.Forms.SendKeys]::SendWait("{LEFT 3}{ENTER}"); Pump 1200
    Check "Enter pasted the selected item into the target window" ($tb.Text -eq $target) "got: [$($tb.Text)]"

    $tb.Clear(); $form.Activate(); $tb.Focus() | Out-Null; Pump 300
    ShowPopup
    [System.Windows.Forms.SendKeys]::SendWait("^1"); Pump 1200
    # Pasting never reorders the list, so card 1 is still the newest item.
    Check "Ctrl+1 pasted item 1 (the list order did not change)" ($tb.Text -eq "latest-$tag") "got: [$($tb.Text)]"

    $tb.Clear(); $form.Activate(); $tb.Focus() | Out-Null; Pump 300
    ShowPopup
    [System.Windows.Forms.SendKeys]::SendWait("other-item"); Pump 300
    [System.Windows.Forms.SendKeys]::SendWait("{ENTER}"); Pump 1200
    Check "search then Enter pastes the match" ($tb.Text -eq "other-item-$tag") "got: [$($tb.Text)]"

    $tb.Clear(); $form.Activate(); $tb.Focus() | Out-Null; Pump 300
    ShowPopup
    [System.Windows.Forms.SendKeys]::SendWait("{ESC}"); Pump 600
    Check "Esc closes without pasting" ($tb.Text -eq "")
    Check "focus returns to the target window after Esc" ($form.ContainsFocus)

    # Copy-only: Ctrl+Enter puts the item on the clipboard without pasting.
    ShowPopup
    [System.Windows.Forms.SendKeys]::SendWait("^{ENTER}"); Pump 800
    Check "Ctrl+Enter copies without pasting (focus was used up by the previous opening)" (($tb.Text -eq "") -and ([System.Windows.Forms.Clipboard]::GetText() -eq "latest-$tag")) "clip: [$([System.Windows.Forms.Clipboard]::GetText())]"

    # Files item: re-copied as a file list with "copy" (never "move") effect.
    $form.Activate(); Pump 200
    ShowPopup
    [System.Windows.Forms.SendKeys]::SendWait("file-one"); Pump 300
    [System.Windows.Forms.SendKeys]::SendWait("^{ENTER}"); Pump 800
    $drop = [System.Windows.Forms.Clipboard]::GetFileDropList()
    $eff = [System.Windows.Forms.Clipboard]::GetData("Preferred DropEffect")
    $effVal = if ($eff -is [IO.MemoryStream]) { $eff.ReadByte() } else { -1 }
    Check "file item restored as a file list" (($drop.Count -eq 1) -and ($drop[0] -eq $f1)) "got: $($drop -join ',')"
    Check "file item uses copy effect (not move)" ($effVal -eq 1) "effect: $effVal"

    # Our own writes must not create new history entries.
    $out = Join-Path $Data "dump.tsv"
    Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--dump", "`"$out`"") -Wait -NoNewWindow
    $rows = @(Import-Csv $out -Delimiter "`t" -Encoding UTF8)
    Check "pasting did not add duplicate history items" ($rows.Count -eq 4) "rows: $($rows.Count)"
    $t = $rows | Where-Object { $_.preview -eq $target }
    Check "paste count recorded" ([int]$t.uses -ge 1) "uses: $($t.uses)"
}
finally {
    $form.Close()
    Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--quit") -Wait
    Pump 500
}
if ($failed -eq 0) { "ALL PASSED"; Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue } else { "$failed FAILED (data: $Data)" }
