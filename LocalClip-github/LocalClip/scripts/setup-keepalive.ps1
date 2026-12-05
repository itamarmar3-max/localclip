# Runs OUTSIDE the Claude app (via Task Scheduler): installs keepalive.cmd next to
# LocalClip.exe and points the "LocalClip keep-alive" task at it. Report: setup-keepalive.txt
$out = Join-Path $PSScriptRoot "setup-keepalive.txt"
$dir = Join-Path $env:LOCALAPPDATA "Programs\LocalClip"
$cmd = Join-Path $dir "keepalive.cmd"
$lines = @()
try {
    Copy-Item (Join-Path $PSScriptRoot "keepalive.cmd") $cmd -Force
    $lines += "installed $cmd"
    $task = Get-ScheduledTask -TaskName "LocalClip keep-alive"
    $task.Actions = @(New-ScheduledTaskAction -Execute "conhost.exe" -Argument "--headless `"$cmd`"")
    Set-ScheduledTask -InputObject $task | Out-Null
    $lines += "task action: $((Get-ScheduledTask -TaskName 'LocalClip keep-alive').Actions[0].Execute) $((Get-ScheduledTask -TaskName 'LocalClip keep-alive').Actions[0].Arguments)"
    # quick self-check of the "already running" test, in this (real) context
    $found = (& cmd.exe /c "tasklist /NH /FI ""IMAGENAME eq LocalClip.exe"" | find /I ""LocalClip.exe""")
    $lines += "running-check sees LocalClip: $([bool]$found)"
} catch { $lines += "ERROR: $($_.Exception.Message)" }
$lines | Set-Content $out -Encoding UTF8
