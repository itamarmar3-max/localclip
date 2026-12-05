# M7: resource measurements. For each history size: fill, start, measure idle memory,
# popup open latency and memory while open/after close, search latency, network use.
# Optionally measures idle CPU over -CpuMinutes.
param([int[]]$Sizes = @(500, 10000), [double]$CpuMinutes = 5, [string]$Report = (Join-Path $PSScriptRoot "..\docs\measurements.md"))
$Exe = (Resolve-Path (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe")).Path
function Mem($p) { $p.Refresh(); [pscustomobject]@{ Private = [math]::Round($p.PrivateMemorySize64 / 1MB, 1); WorkingSet = [math]::Round($p.WorkingSet64 / 1MB, 1) } }
function Net($id) {
    $tcp = @(Get-NetTCPConnection -OwningProcess $id -ErrorAction SilentlyContinue).Count
    $udp = @(Get-NetUDPEndpoint -OwningProcess $id -ErrorAction SilentlyContinue).Count
    "$tcp TCP / $udp UDP"
}
$lines = New-Object System.Collections.Generic.List[string]
$lines.Add("# LocalClip — measured resource use")
$lines.Add("")
$cpu = [Environment]::ProcessorCount
$lines.Add("Machine: $((Get-CimInstance Win32_Processor).Name.Trim()), $cpu logical CPUs, $([math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB, 1)) GB RAM. Measured $(Get-Date -Format 'yyyy-MM-dd HH:mm'). Release build, exe size $([math]::Round((Get-Item $Exe).Length / 1MB, 2)) MB.")
$lines.Add("")
$lines.Add("| History size | Idle private bytes | Idle working set | Popup open (first paint) | While open: private / WS | After close: private / WS | Network sockets |")
$lines.Add("|---|---|---|---|---|---|---|")
$searchSections = @()
foreach ($n in $Sizes) {
    $d = Join-Path $env:TEMP "localclip-measure-$n"
    if (Test-Path $d) { Remove-Item -Recurse -Force $d }
    New-Item -ItemType Directory -Force $d | Out-Null
    $bench = Join-Path $d "bench.txt"
    Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$d`"", "--bench", "$n", "`"$bench`"") -Wait -NoNewWindow
    $searchSections += "### Search, $n items`n" + ((Get-Content $bench -Encoding UTF8 | ForEach-Object { "- $_" }) -join "`n")
    $p = Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$d`"", "--no-hotkey") -PassThru
    Start-Sleep -Seconds 4
    $idle = Mem $p
    $opens = @()
    $open = $null
    for ($i = 0; $i -lt 3; $i++) {
        Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$d`"", "--show") -Wait
        Start-Sleep -Milliseconds 900
        if ($i -eq 0) { $open = Mem $p }
        Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$d`"", "--hide") -Wait
        Start-Sleep -Milliseconds 700
    }
    Start-Sleep -Seconds 2
    $after = Mem $p
    $opens = Get-Content (Join-Path $d "log.txt") | Select-String "popup.open ms=([\d.]+)" | ForEach-Object { $_.Matches[0].Groups[1].Value }
    $net = Net $p.Id
    $lines.Add("| $n | $($idle.Private) MB | $($idle.WorkingSet) MB | $($opens -join ' / ') ms | $($open.Private) / $($open.WorkingSet) MB | $($after.Private) / $($after.WorkingSet) MB | $net |")
    if ($n -eq $Sizes[0] -and $CpuMinutes -gt 0) {
        $t0 = $p.TotalProcessorTime.TotalMilliseconds
        Start-Sleep -Seconds ([int]($CpuMinutes * 60))
        $p.Refresh()
        $t1 = $p.TotalProcessorTime.TotalMilliseconds
        $pct = ($t1 - $t0) / ($CpuMinutes * 60 * 1000) / $cpu * 100
        $cpuLine = "Idle CPU over $CpuMinutes min with $n items: $([math]::Round($t1 - $t0, 1)) ms of CPU time = $([math]::Round($pct, 4))% of the machine. Sockets: $(Net $p.Id)."
    }
    Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$d`"", "--quit") -Wait
    Start-Sleep -Seconds 1
    $dbSize = [math]::Round(((Get-ChildItem $d -Recurse -File | Measure-Object Length -Sum).Sum) / 1MB, 1)
    $searchSections[-1] += "`n- data folder size: $dbSize MB"
    Remove-Item -Recurse -Force $d -ErrorAction SilentlyContinue
}
$lines.Add("")
if ($cpuLine) { $lines.Add($cpuLine); $lines.Add("") }
foreach ($s in $searchSections) { $lines.Add($s); $lines.Add("") }
$lines.Add("Targets from the plan: idle ≤ 40 MB (hard max 60 MB, stretch < 15 MB), CPU < 0.2%, search p95 < 100 ms, popup open < 150 ms, zero network sockets.")
[IO.File]::WriteAllLines((Resolve-Path (Split-Path $Report)).Path + "\" + (Split-Path $Report -Leaf), $lines, (New-Object Text.UTF8Encoding $true))
$lines
