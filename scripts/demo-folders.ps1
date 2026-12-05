# Visual check: demo history with two folders, then simulated touchpad scrolling.
param([string]$Out = (Join-Path $env:TEMP "localclip-folders.png"))
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -Namespace W -Name U -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
[DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
[DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
'@
[void][W.U]::SetProcessDpiAwarenessContext([IntPtr]-4)
$Exe = (Resolve-Path (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe")).Path
$Data = Join-Path $env:TEMP "localclip-demo"
$inst = Join-Path $env:LOCALAPPDATA "Programs\LocalClip\LocalClip.exe"
Start-Process $inst -ArgumentList '--pause', 'on' -Wait
try {
    powershell -NoProfile -STA -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "seed-demo.ps1") | Out-Null
    # Two folders via the card menu (same keys as the automated test).
    foreach ($name in "עבודה", "מתכונים") {
        Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--show") -Wait; Start-Sleep -Milliseconds 700
        [System.Windows.Forms.SendKeys]::SendWait("+{F10}"); Start-Sleep -Milliseconds 400
        [System.Windows.Forms.SendKeys]::SendWait("{DOWN 7}{ENTER}"); Start-Sleep -Milliseconds 300
        $n = if ($name -eq "עבודה") { "{ENTER}" } else { "{UP}{ENTER}" }  # "New folder…" is last once a folder exists
        [System.Windows.Forms.SendKeys]::SendWait($n); Start-Sleep -Milliseconds 600
        [System.Windows.Forms.SendKeys]::SendWait("$name{ENTER}"); Start-Sleep -Milliseconds 700
        [System.Windows.Forms.SendKeys]::SendWait("{ESC}"); Start-Sleep -Milliseconds 500
    }
    Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--show") -Wait; Start-Sleep -Milliseconds 800
    # Simulated touchpad: 8 small deltas of 30 (= 240 in total) should move exactly one card.
    $h = [W.U]::FindWindow("LocalClipPopup", [NullString]::Value)
    for ($i = 0; $i -lt 8; $i++) { [void][W.U]::PostMessage($h, 0x020A, [IntPtr]((-30 -band 0xFFFF) -shl 16), [IntPtr]0); Start-Sleep -Milliseconds 20 }
    Start-Sleep -Milliseconds 600
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $hgt = [int]($b.Height * 0.5)
    $bmp = New-Object System.Drawing.Bitmap $b.Width, $hgt
    [System.Drawing.Graphics]::FromImage($bmp).CopyFromScreen(0, $b.Height - $hgt, 0, 0, $bmp.Size)
    $bmp.Save($Out)
    Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--hide") -Wait
    $d = Join-Path $Data "dump.tsv"
    Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--dump", "`"$d`"") -Wait -NoNewWindow
    Import-Csv $d -Delimiter "`t" -Encoding UTF8 | Where-Object { $_.folders } | ForEach-Object { "folder item: $($_.preview.Substring(0, [Math]::Min(30, $_.preview.Length))) -> $($_.folders)" }
}
finally {
    Start-Process $inst -ArgumentList '--pause', 'off' -Wait
}
"saved $Out"
