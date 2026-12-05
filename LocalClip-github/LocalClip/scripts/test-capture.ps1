# End-to-end capture test. Runs LocalClip against a throwaway data folder, performs
# real clipboard copies, then checks what was stored. Run with: powershell -STA -File
param(
    [string]$Exe = (Join-Path $PSScriptRoot "..\localclip\target\release\localclip.exe"),
    [switch]$Quick
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
function SetClip([string]$t) { for ($k = 0; $k -lt 10; $k++) { try { [System.Windows.Forms.Clipboard]::SetText($t); return } catch { Start-Sleep -Milliseconds 200 } }; throw "clipboard busy (held by another program) for 2s" }
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class CB {
  [DllImport("user32.dll")] public static extern bool OpenClipboard(IntPtr h);
  [DllImport("user32.dll")] public static extern bool CloseClipboard();
}
"@

$Exe = (Resolve-Path $Exe).Path
$data = Join-Path $env:TEMP ("localclip-test-" + [guid]::NewGuid().ToString("N").Substring(0, 8))
New-Item -ItemType Directory -Force $data | Out-Null
$results = New-Object System.Collections.Generic.List[string]
$failed = 0
function Check([string]$name, [bool]$ok, [string]$detail = "") {
    if ($ok) { $script:results.Add("PASS  $name") } else { $script:results.Add("FAIL  $name  $detail"); $script:failed++ }
}
function Pause-Copy { Start-Sleep -Milliseconds 300 }
function Set-Text([string]$t) { SetClip($t); Pause-Copy }
function Dump {
    $out = Join-Path $data "dump.tsv"
    Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$data`"", "--dump", "`"$out`"") -Wait -NoNewWindow
    return Import-Csv -Path $out -Delimiter "`t" -Encoding UTF8
}

$saved = $null
try { $saved = [System.Windows.Forms.Clipboard]::GetDataObject() } catch {}

$p = Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$data`"", "--no-hotkey") -PassThru
Start-Sleep -Milliseconds 1200
try {
    Set-Text "Hello world from the capture test"
    Set-Text "שלום עולם, זה טקסט בעברית לבדיקה"
    Set-Text "https://example.com/path?q=1"
    Set-Text '{"name": "LocalClip", "items": [1, 2, 3]}'

    # HTML (rich text) with a plain-text alternative
    $frag = "<b>Bold</b> rich <i>text</i>"
    $body = "<html><body><!--StartFragment-->$frag<!--EndFragment--></body></html>"
    $hdrLen = 105
    $bytes = [Text.Encoding]::UTF8
    $sf = $hdrLen + $bytes.GetByteCount($body.Substring(0, $body.IndexOf("<b>")))
    $ef = $hdrLen + $bytes.GetByteCount($body.Substring(0, $body.IndexOf("<!--EndFragment")))
    $hdr = "Version:0.9`r`nStartHTML:{0:D10}`r`nEndHTML:{1:D10}`r`nStartFragment:{2:D10}`r`nEndFragment:{3:D10}`r`n" -f $hdrLen, ($hdrLen + $bytes.GetByteCount($body)), $sf, $ef
    $do = New-Object System.Windows.Forms.DataObject
    $do.SetData([System.Windows.Forms.DataFormats]::Html, (New-Object IO.MemoryStream (, $bytes.GetBytes($hdr + $body + "`0"))))
    $do.SetData([System.Windows.Forms.DataFormats]::UnicodeText, "Bold rich text")
    [System.Windows.Forms.Clipboard]::SetDataObject($do, $true); Pause-Copy

    # Image
    $bmp = New-Object System.Drawing.Bitmap 320, 180
    $g = [System.Drawing.Graphics]::FromImage($bmp); $g.Clear([System.Drawing.Color]::SteelBlue)
    $g.FillEllipse([System.Drawing.Brushes]::Orange, 40, 30, 120, 120); $g.Dispose()
    [System.Windows.Forms.Clipboard]::SetImage($bmp); Pause-Copy

    # Files (via Explorer's CF_HDROP format)
    $f1 = Join-Path $data "report-test.txt"; $f2 = Join-Path $data "photo-test.txt"
    Set-Content $f1 "a"; Set-Content $f2 "b"
    $list = New-Object System.Collections.Specialized.StringCollection
    [void]$list.Add($f1); [void]$list.Add($f2)
    [System.Windows.Forms.Clipboard]::SetFileDropList($list); Pause-Copy

    # Duplicate: must bump, not add
    Set-Text "Hello world from the capture test"

    # Flagged by password managers: must NOT be stored
    $do = New-Object System.Windows.Forms.DataObject
    $do.SetData([System.Windows.Forms.DataFormats]::UnicodeText, "SECRET-EXCLUDED-1")
    $do.SetData("ExcludeClipboardContentFromMonitorProcessing", (New-Object IO.MemoryStream (, [byte[]](0, 0, 0, 0))))
    [System.Windows.Forms.Clipboard]::SetDataObject($do, $true); Pause-Copy
    $do = New-Object System.Windows.Forms.DataObject
    $do.SetData([System.Windows.Forms.DataFormats]::UnicodeText, "SECRET-EXCLUDED-2")
    $do.SetData("CanIncludeInClipboardHistory", (New-Object IO.MemoryStream (, [byte[]](0, 0, 0, 0))))
    [System.Windows.Forms.Clipboard]::SetDataObject($do, $true); Pause-Copy

    # Clipboard held by another program: no hang, and the next copy still works
    Set-Text "before-lock"
    [void][CB]::OpenClipboard([IntPtr]::Zero); Start-Sleep -Milliseconds 1500; [void][CB]::CloseClipboard()
    Set-Text "after-lock"

    $n = if ($Quick) { 10 } else { 100 }
    for ($i = 1; $i -le $n; $i++) { SetClip("order-item-$i"); Start-Sleep -Milliseconds 150 }
    Start-Sleep -Milliseconds 800

    $rows = @(Dump)
    $byPreview = @{}; foreach ($r in $rows) { $byPreview[$r.preview] = $r }
    Check "plain text stored" ($byPreview.ContainsKey("Hello world from the capture test"))
    Check "duplicate bumped (copies=2, no second row)" (($byPreview["Hello world from the capture test"].copies -eq "2") -and (@($rows | Where-Object { $_.preview -eq "Hello world from the capture test" }).Count -eq 1))
    Check "hebrew text stored" ($byPreview.ContainsKey("שלום עולם, זה טקסט בעברית לבדיקה"))
    Check "url flagged" ($byPreview["https://example.com/path?q=1"].flags -band 1)
    Check "json flagged" ($byPreview['{"name": "LocalClip", "items": [1, 2, 3]}'].flags -band 2)
    Check "html stored as rich" ($byPreview["Bold rich text"].flags -band 4)
    $img = @($rows | Where-Object { $_.kind -eq "Image" })
    Check "image stored with size 320x180" (($img.Count -eq 1) -and ($img[0].width -eq "320") -and ($img[0].height -eq "180")) "found $($img.Count)"
    $blobs = @(Get-ChildItem (Join-Path $data "blobs") -Filter *.png)
    Check "image blob + thumbnail files exist" ($blobs.Count -eq 2) "found $($blobs.Count)"
    $files = @($rows | Where-Object { $_.kind -eq "Files" })
    Check "file list stored (2 paths, no copies)" (($files.Count -eq 1) -and ($files[0].files -eq "2"))
    Check "source app recorded" ($byPreview["Hello world from the capture test"].source -like "powershell*")
    Check "excluded-format item not stored" (-not ($rows | Where-Object { $_.preview -like "SECRET-EXCLUDED*" }))
    Check "item after a locked clipboard still captured" ($byPreview.ContainsKey("after-lock"))
    $order = @($rows | Where-Object { $_.preview -like "order-item-*" } | ForEach-Object { [int]($_.preview -replace "order-item-", "") })
    $expected = @($n..1)
    Check "$n quick copies stored in order" (($order.Count -eq $n) -and (($order -join ",") -eq ($expected -join ","))) "got $($order.Count)"
    Check "app still running" (-not $p.HasExited)
    $log = Get-Content (Join-Path $data "log.txt") -Raw
    Check "log has no clip content" (-not ($log -match "Hello world|SECRET|שלום|order-item"))
}
finally {
    Start-Process -FilePath $Exe -ArgumentList @("--data-dir", "`"$data`"", "--quit") -Wait -NoNewWindow
    Start-Sleep -Milliseconds 800
    if (-not $p.HasExited) { $p.Kill() }
    if ($saved) { try { [System.Windows.Forms.Clipboard]::SetDataObject($saved, $true) } catch {} }
}
$results | ForEach-Object { Write-Output $_ }
Write-Output ("data dir: " + $data)
if ($failed -eq 0) { Write-Output "ALL PASSED"; Remove-Item -Recurse -Force $data } else { Write-Output "$failed FAILED" }
