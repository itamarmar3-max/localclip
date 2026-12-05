# Installs LocalClip for the current user (no admin rights):
#   %LOCALAPPDATA%\Programs\LocalClip\LocalClip.exe  + Start-menu shortcut, then starts it.
# Data stays in %LOCALAPPDATA%\LocalClip. "Start with Windows" is chosen in Settings.
param([string]$Source = (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe"))
$ErrorActionPreference = 'Stop'
$Source = (Resolve-Path $Source).Path
$dir = Join-Path $env:LOCALAPPDATA "Programs\LocalClip"
$exe = Join-Path $dir "LocalClip.exe"

# Stop a running installed copy so the file can be replaced.
if (Test-Path $exe) {
    Start-Process -FilePath $exe -ArgumentList "--quit" -Wait
    Start-Sleep -Milliseconds 800
    Get-Process localclip -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | ForEach-Object { $_.Kill() }
}
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item $Source $exe -Force
# Debug symbols: lets hang reports name the exact function.
$pdb = [IO.Path]::ChangeExtension($Source, ".pdb"); if (Test-Path $pdb) { Copy-Item $pdb (Join-Path $dir "localclip.pdb") -Force }
$dist = Join-Path $PSScriptRoot "..\dist"
New-Item -ItemType Directory -Force $dist | Out-Null
Copy-Item $Source (Join-Path $dist "LocalClip.exe") -Force

$lnkDir = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
$shell = New-Object -ComObject WScript.Shell
$lnk = $shell.CreateShortcut((Join-Path $lnkDir "LocalClip.lnk"))
$lnk.TargetPath = $exe
$lnk.WorkingDirectory = $dir
$lnk.Description = "LocalClip - local clipboard history"
$lnk.Save()

# If "start with Windows" was enabled from a dev build, point it at the installed copy.
$run = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
if ((Get-ItemProperty $run -Name LocalClip -ErrorAction SilentlyContinue).LocalClip) {
    Set-ItemProperty $run -Name LocalClip -Value "`"$exe`" --background"
}

Start-Process -FilePath $exe
"Installed: $exe"
"Start menu: LocalClip"
"Data folder: $(Join-Path $env:LOCALAPPDATA 'LocalClip')"
