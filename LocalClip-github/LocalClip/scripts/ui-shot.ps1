# Opens the LocalClip popup (or sends keys) and saves a screenshot of the bottom of the screen.
param(
    [string]$Out = (Join-Path $env:TEMP "localclip-shot.png"),
    [string]$Data = (Join-Path $env:TEMP "localclip-demo"),
    [string]$Keys = "",
    [switch]$NoShow,
    [switch]$Full,
    [int]$Delay = 700
)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -Namespace W -Name Dpi -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);'
[void][W.Dpi]::SetProcessDpiAwarenessContext([IntPtr]-4)
$Exe = (Resolve-Path (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe")).Path
if (-not $NoShow) { Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--show") -Wait }
Start-Sleep -Milliseconds 400
if ($Keys) { [System.Windows.Forms.SendKeys]::SendWait($Keys) }
Start-Sleep -Milliseconds $Delay
$b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$h = if ($Full) { $b.Height } else { [int]($b.Height * 0.5) }
$y = $b.Height - $h
$bmp = New-Object System.Drawing.Bitmap $b.Width, $h
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($b.X, $b.Y + $y, 0, 0, $bmp.Size)
$bmp.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
"saved $Out ($($b.Width)x$h)"
