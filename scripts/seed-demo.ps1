# Starts LocalClip on a demo data folder and fills it with varied sample items.
param(
    [string]$Exe = (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe"),
    [string]$Data = (Join-Path $env:TEMP "localclip-demo")
)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$Exe = (Resolve-Path $Exe).Path
Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--quit") -Wait -NoNewWindow
Start-Sleep -Milliseconds 500
if (Test-Path $Data) { Remove-Item -Recurse -Force $Data }
New-Item -ItemType Directory -Force $Data | Out-Null
Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$Data`"", "--background")
Start-Sleep -Milliseconds 1200
function C([string]$t) { [System.Windows.Forms.Clipboard]::SetText($t); Start-Sleep -Milliseconds 300 }

$f1 = Join-Path $Data "דוח רבעוני.pdf"; Set-Content $f1 "x"
$f2 = Join-Path $Data "presentation.pptx"; Set-Content $f2 "x"
$list = New-Object System.Collections.Specialized.StringCollection
[void]$list.Add($f1); [void]$list.Add($f2)
[System.Windows.Forms.Clipboard]::SetFileDropList($list); Start-Sleep -Milliseconds 300

C '{"user": "itamar", "role": "admin", "tags": ["a", "b"], "active": true}'
$bmp = New-Object System.Drawing.Bitmap 640, 360
$g = [System.Drawing.Graphics]::FromImage($bmp); $g.Clear([System.Drawing.Color]::FromArgb(255, 40, 90, 160))
$g.FillEllipse([System.Drawing.Brushes]::Gold, 220, 60, 200, 200)
$g.DrawString("Screenshot", (New-Object System.Drawing.Font "Segoe UI", 28), [System.Drawing.Brushes]::White, 20, 290); $g.Dispose()
[System.Windows.Forms.Clipboard]::SetImage($bmp); Start-Sleep -Milliseconds 400
C "https://www.ynet.co.il/news/article/abc123"
C "Meeting notes: discuss Q4 roadmap, hiring plan and the new onboarding flow. Follow up with design next week."
C "שלום! מצרף את הכתובת: רחוב הרצל 15, תל אביב. נתראה ביום שלישי בשעה 10:00."
C "SELECT id, name FROM users WHERE created_at > '2026-01-01' ORDER BY name;"
C "תזכורת: לשלם חשבון חשמל עד סוף החודש"
