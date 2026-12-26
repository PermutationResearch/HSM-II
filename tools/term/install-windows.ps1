# Package Blood Terminal for Windows. This script writes an install layout and
# a zip. A signed installer still needs a Windows SDK and a code-signing cert.
param(
  [string]$Source = "",
  [string]$OutDir = ""
)
$ErrorActionPreference = "Stop"
if (-not $Source) { $Source = Join-Path $PSScriptRoot "build/app" }
if (-not $OutDir) { $OutDir = Join-Path $PSScriptRoot "build/windows" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$stage = Join-Path $OutDir "BloodTerminal"
New-Item -ItemType Directory -Force -Path $stage | Out-Null
foreach ($name in @("bterm", "keep", "look", "bterm.exe", "keep.exe", "look.exe")) {
  $from = Join-Path $Source $name
  if (Test-Path $from) { Copy-Item $from $stage }
}
@"
Blood Terminal
Run bterm.exe from this folder. keep.exe and look.exe stay beside it.
"@ | Set-Content -Encoding utf8 (Join-Path $stage "README.txt")
$zip = Join-Path $OutDir "BloodTerminal.zip"
if (Test-Path $zip) { Remove-Item $zip }
Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip
Write-Output $zip
