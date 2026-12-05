@echo off
rem LocalClip keep-alive: starts LocalClip only if it is not already running.
tasklist /NH /FI "IMAGENAME eq LocalClip.exe" 2>nul | find /I "LocalClip.exe" >nul && exit /b 0
start "" "%LOCALAPPDATA%\Programs\LocalClip\LocalClip.exe" --background
