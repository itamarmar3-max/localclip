# Final cleanup after development (run only after the user approved it):
#  1. zips the source code (without build output) to LocalClip-source.zip
#  2. deletes build output and test leftovers
#  3. optionally uninstalls Rust (-RemoveRust) and VS Build Tools (-RemoveBuildTools, shows a UAC prompt)
param([switch]$RemoveRust, [switch]$RemoveBuildTools)
$root = Resolve-Path (Join-Path $PSScriptRoot "..")
$zip = Join-Path $root "LocalClip-source.zip"
$stage = Join-Path $env:TEMP "localclip-source-stage"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null
foreach ($item in "localclip", "scripts", "docs", "PLAN.md", "CLAUDE.md", "README.md", ".gitignore") {
    $src = Join-Path $root $item
    if (Test-Path $src) { Copy-Item $src -Destination $stage -Recurse -Force }
}
Remove-Item -Recurse -Force (Join-Path $stage "localclip\target") -ErrorAction SilentlyContinue
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip
Remove-Item -Recurse -Force $stage
"Source saved: $zip ($([math]::Round((Get-Item $zip).Length / 1KB)) KB)"

Remove-Item -Recurse -Force (Join-Path $root "localclip\target") -ErrorAction SilentlyContinue
"Removed build output (localclip\target)."
Get-ChildItem $env:TEMP -Directory -Filter "localclip-*" -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
"Removed test folders from %TEMP%."

if ($RemoveRust) {
    $rustup = Join-Path $env:USERPROFILE ".cargo\bin\rustup.exe"
    if (Test-Path $rustup) { & $rustup self uninstall -y; "Rust removed." } else { "Rust not found." }
}
if ($RemoveBuildTools) {
    winget uninstall --id Microsoft.VisualStudio.2022.BuildTools --exact --silent --accept-source-agreements
    "Visual Studio Build Tools uninstall finished (exit $LASTEXITCODE)."
}
