# Generates localclip/assets/app.ico and paused.ico (multi-size, PNG-compressed entries).
param([string]$OutDir = (Join-Path $PSScriptRoot "..\localclip\assets"))
Add-Type -AssemblyName System.Drawing
New-Item -ItemType Directory -Force $OutDir | Out-Null

function New-RoundedPath([float]$x, [float]$y, [float]$w, [float]$h, [float]$r) {
    $p = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = $r * 2
    $p.AddArc($x, $y, $d, $d, 180, 90)
    $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
    $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $p.CloseFigure()
    return $p
}

function New-IconPng([int]$s, [System.Drawing.Color]$bg) {
    $bmp = New-Object System.Drawing.Bitmap $s, $s, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.Clear([System.Drawing.Color]::Transparent)
    $f = $s / 32.0
    # background tile
    $tile = New-RoundedPath (1*$f) (1*$f) (30*$f) (30*$f) (7*$f)
    $g.FillPath((New-Object System.Drawing.SolidBrush $bg), $tile)
    # paper
    $paper = New-RoundedPath (8*$f) (7*$f) (16*$f) (20*$f) (2.5*$f)
    $g.FillPath([System.Drawing.Brushes]::White, $paper)
    # clip tab
    $clip = New-RoundedPath (12*$f) (4.5*$f) (8*$f) (5*$f) (1.8*$f)
    $g.FillPath((New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 30, 41, 59))), $clip)
    # text lines
    if ($s -ge 24) {
        $lineBrush = New-Object System.Drawing.SolidBrush $bg
        foreach ($yy in 13, 17, 21) {
            $w = if ($yy -eq 21) { 7 } else { 10 }
            $ln = New-RoundedPath (11*$f) ($yy*$f) ($w*$f) (1.8*$f) (0.9*$f)
            $g.FillPath($lineBrush, $ln)
        }
    }
    $g.Dispose()
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    Write-Output -NoEnumerate ([byte[]]$ms.ToArray())
}

function Write-Ico([string]$path, [System.Drawing.Color]$bg) {
    $sizes = 16, 20, 24, 32, 40, 48, 64, 256
    $images = @(); foreach ($s in $sizes) { [byte[]]$png = New-IconPng $s $bg; $images += ,$png }
    $fs = [System.IO.File]::Create($path)
    $bw = New-Object System.IO.BinaryWriter $fs
    $bw.Write([UInt16]0); $bw.Write([UInt16]1); $bw.Write([UInt16]$sizes.Count)
    $offset = 6 + 16 * $sizes.Count
    for ($i = 0; $i -lt $sizes.Count; $i++) {
        $s = $sizes[$i]; $len = $images[$i].Length
        $b = if ($s -ge 256) { 0 } else { $s }
        $bw.Write([byte]$b); $bw.Write([byte]$b); $bw.Write([byte]0); $bw.Write([byte]0)
        $bw.Write([UInt16]1); $bw.Write([UInt16]32); $bw.Write([UInt32]$len); $bw.Write([UInt32]$offset)
        $offset += $len
    }
    foreach ($img in $images) { $bw.Write($img) }
    $bw.Close()
}

Write-Ico (Join-Path $OutDir "app.ico") ([System.Drawing.Color]::FromArgb(255, 47, 111, 235))
Write-Ico (Join-Path $OutDir "paused.ico") ([System.Drawing.Color]::FromArgb(255, 128, 128, 136))
Get-ChildItem $OutDir
