# Removes LocalClip: program, Start-menu shortcut and "start with Windows" entry.
# History data is kept unless -RemoveData is given.
param([switch]$RemoveData)
$dir = Join-Path $env:LOCALAPPDATA "Programs\LocalClip"
$exe = Join-Path $dir "LocalClip.exe"
if (Test-Path $exe) { Start-Process -FilePath $exe -ArgumentList "--quit" -Wait; Start-Sleep -Milliseconds 800 }
Get-Process localclip -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | ForEach-Object { $_.Kill() }
Remove-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name LocalClip -ErrorAction SilentlyContinue
Unregister-ScheduledTask -TaskName "LocalClip keep-alive" -Confirm:$false -ErrorAction SilentlyContinue
Remove-Item (Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\LocalClip.lnk") -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
if ($RemoveData) {
    Remove-Item -Recurse -Force (Join-Path $env:LOCALAPPDATA "LocalClip") -ErrorAction SilentlyContinue
    "LocalClip and its history were removed."
} else {
    "LocalClip was removed. History kept in $(Join-Path $env:LOCALAPPDATA 'LocalClip') (run with -RemoveData to delete it)."
}
