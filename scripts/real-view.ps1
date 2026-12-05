# Runs OUTSIDE the Claude app (via Task Scheduler) and reports what really exists on disk.
# Writes its report next to this script (Downloads is not redirected for packaged apps).
$out = Join-Path $PSScriptRoot "real-view.txt"
$pkg = Get-ChildItem "$env:LOCALAPPDATA\Packages" -Directory -Filter "Claude_*" -ErrorAction SilentlyContinue | Select-Object -First 1
$lines = @("report time: $(Get-Date)", "")
foreach ($p in @(
    "$env:LOCALAPPDATA\LocalClip",
    "$env:LOCALAPPDATA\Programs\LocalClip",
    "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\LocalClip.lnk",
    $(if ($pkg) { Join-Path $pkg.FullName "LocalCache\Local\LocalClip" }),
    $(if ($pkg) { Join-Path $pkg.FullName "LocalCache\Local\Programs\LocalClip" }),
    $(if ($pkg) { Join-Path $pkg.FullName "LocalCache\Roaming\Microsoft\Windows\Start Menu\Programs\LocalClip.lnk" })
)) {
    if (-not $p) { continue }
    $lines += "== $p : exists=$(Test-Path $p)"
    if (Test-Path $p -PathType Container) {
        Get-ChildItem $p -File -ErrorAction SilentlyContinue | ForEach-Object { $lines += "   {0,-28} {1,10}  {2}" -f $_.Name, $_.Length, $_.LastWriteTime }
    }
}
$lines += ""
$lines += "Run key (real registry): " + (Get-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name LocalClip -ErrorAction SilentlyContinue).LocalClip
$lines += "LocalClip processes:"
Get-CimInstance Win32_Process -Filter "Name='LocalClip.exe'" | ForEach-Object { $lines += "   pid=$($_.ProcessId) parent=$($_.ParentProcessId) $($_.ExecutablePath) $($_.CommandLine)" }
$lines | Set-Content $out -Encoding UTF8
