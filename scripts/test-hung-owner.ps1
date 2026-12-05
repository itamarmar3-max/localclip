# Fault injection: a program puts delayed-render data on the clipboard and then hangs.
# Reading that data blocks; LocalClip must stay responsive, notice the stuck clipboard,
# restart itself (which releases the clipboard) and keep working afterwards.
param([string]$Data = (Join-Path $env:TEMP ("localclip-hungowner-" + [guid]::NewGuid().ToString("N").Substring(0, 6))))
Add-Type -AssemblyName System.Windows.Forms
Add-Type -Namespace W -Name U -MemberDefinition '[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t); [DllImport("user32.dll")] public static extern IntPtr SendMessageTimeout(IntPtr h, uint m, IntPtr w, IntPtr l, uint f, uint t, out IntPtr r); [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow(); [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);'
$Exe = (Resolve-Path (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe")).Path
$failed = 0
function Check([string]$name, [bool]$ok, [string]$d = "") { if ($ok) { "PASS  $name" } else { "FAIL  $name $d"; $script:failed++ } }
function Run([string[]]$a) { Start-Process -FilePath $Exe -ArgumentList (@("--data-dir", "`"$Data`"") + $a) -Wait -NoNewWindow }
function Instances { @(Get-Process localclip -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Exe }) }
$hungScript = Join-Path $env:TEMP "localclip-hung-owner.ps1"
@'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -Namespace H -Name C -MemberDefinition '[DllImport("user32.dll")] public static extern bool OpenClipboard(IntPtr h); [DllImport("user32.dll")] public static extern bool EmptyClipboard(); [DllImport("user32.dll")] public static extern IntPtr SetClipboardData(uint f, IntPtr d); [DllImport("user32.dll")] public static extern bool CloseClipboard();'
$f = New-Object System.Windows.Forms.Form
$h = $f.Handle
[void][H.C]::OpenClipboard($h); [void][H.C]::EmptyClipboard()
[void][H.C]::SetClipboardData(13, [IntPtr]::Zero)   # CF_UNICODETEXT, delayed rendering
[void][H.C]::CloseClipboard()
Start-Sleep -Seconds 90                              # hung: never answers WM_RENDERFORMAT
'@ | Set-Content $hungScript -Encoding UTF8
New-Item -ItemType Directory -Force $Data | Out-Null
try {
    $p = Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--no-hotkey") -PassThru
    Start-Sleep -Seconds 2
    [System.Windows.Forms.Clipboard]::SetText("item-before-hang"); Start-Sleep -Milliseconds 600
    $hung = Start-Process powershell -ArgumentList '-NoProfile', '-STA', '-File', $hungScript -PassThru -WindowStyle Hidden
    Start-Sleep -Seconds 5
    $h = [W.U]::FindWindow("LocalClipHost", [NullString]::Value)
    $r = [IntPtr]::Zero
    Check "UI stays responsive while the clipboard owner is hung" ([W.U]::SendMessageTimeout($h, 0, 0, 0, 2, 3000, [ref]$r) -ne 0)
    # Reading delayed-render data from a hung program must not leave us stuck:
    # either Windows gives up quickly (normal) or our watchdog restarts us.
    Start-Sleep -Seconds 20
    $h = [W.U]::FindWindow("LocalClipHost", [NullString]::Value)
    Check "still responsive 20s later (not stuck on the clipboard)" ($h -ne 0 -and [W.U]::SendMessageTimeout($h, 0, 0, 0, 2, 3000, [ref]$r) -ne 0)
    $log = Get-Content (Join-Path $Data "log.txt")
    Check "the unreadable copy was handled (failed fast or restarted)" ([bool]($log | Select-String "capture.fail render-failed|clipboard.stuck"))

    # Pasting (copy-only) while the hung program still owns the clipboard: the UI must
    # not freeze; the write either succeeds, or times out with a notice.
    Run @("--test-copy"); Start-Sleep -Seconds 1
    $h = [W.U]::FindWindow("LocalClipHost", [NullString]::Value)
    Check "UI responsive right after writing over a hung clipboard owner" ($h -ne 0 -and [W.U]::SendMessageTimeout($h, 0, 0, 0, 2, 6000, [ref]$r) -ne 0)
    Start-Sleep -Seconds 4
    $line = Get-Content (Join-Path $Data "log.txt") | Select-String "test.copy" | Select-Object -Last 1
    Check "clipboard write finished or timed out within 3s" ($line -and ([int]($line.Line -replace '.*ms=(\d+).*','$1')) -le 3500) "log: $line"
    "   $line"
    if (-not $hung.HasExited) { $hung.Kill() }; Start-Sleep -Seconds 2
    # After the hung program is gone, copying works normally again.
    [System.Windows.Forms.Clipboard]::SetText("after-hung-owner"); Start-Sleep -Seconds 1
    $o = Join-Path $Data "d.tsv"; Run @("--dump", "`"$o`"")
    Check "capturing works again afterwards" ([bool](Import-Csv $o -Delimiter "`t" | Where-Object { $_.preview -eq "after-hung-owner" }))
}
catch { Check "test ran without errors" $false $_.Exception.Message }
finally {
    if ($hung -and -not $hung.HasExited) { $hung.Kill() }
    Run @("--quit"); Start-Sleep -Seconds 1
    Instances | ForEach-Object { $_.Kill() }
    Remove-Item $hungScript -ErrorAction SilentlyContinue
}
if ($failed -eq 0) { "ALL PASSED"; Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue } else { "$failed FAILED (data: $Data)" }
