# Scroll pacing test: simulates a strong touchpad swipe and checks how far the selection moved.
param([string]$Data = (Join-Path $env:TEMP ("localclip-scroll-" + [guid]::NewGuid().ToString("N").Substring(0, 6))))
Add-Type -Namespace W -Name U -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
[DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
'@
$Exe = (Resolve-Path (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe")).Path
New-Item -ItemType Directory -Force $Data | Out-Null
Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--bench", "60", "`"$Data\b.txt`"") -Wait -NoNewWindow
Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--no-hotkey")
Start-Sleep -Milliseconds 1000
function Swipe([int]$events, [int]$delta, [int]$gapMs) {
    Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--show") -Wait
    Start-Sleep -Milliseconds 600
    $h = [W.U]::FindWindow("LocalClipPopup", [NullString]::Value)
    $t0 = [DateTime]::Now
    for ($i = 0; $i -lt $events; $i++) {
        [void][W.U]::SendMessage($h, 0x020A, [IntPtr](((-$delta) -band 0xFFFF) -shl 16), [IntPtr]0)
        Start-Sleep -Milliseconds $gapMs
    }
    $ms = ([DateTime]::Now - $t0).TotalMilliseconds
    # Selected index = 0x8000 query via WM_APP+9 is not available; read it from the log instead.
    Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--hide") -Wait
    Start-Sleep -Milliseconds 300
    $sel = (Get-Content "$Data\log.txt" | Select-String "popup.close sel=(\d+)" | Select-Object -Last 1).Matches[0].Groups[1].Value
    "{0} events x {1} every {2}ms ({3:N0} ms): moved {4} cards" -f $events, $delta, $gapMs, $ms, $sel
}
Swipe 60 60 5     # strong, fast swipe
Swipe 10 40 30    # gentle swipe
Swipe 3 120 200   # mouse wheel, 3 notches
Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--quit") -Wait
Start-Sleep -Milliseconds 500
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
