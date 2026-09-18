[CmdletBinding()]
param([switch]$Purge)
$ErrorActionPreference = 'Stop'
$root = Join-Path $env:APPDATA 'CompanyOS'
Unregister-ScheduledTask -TaskName 'CompanyOS Daemon' -Confirm:$false -ErrorAction SilentlyContinue
Remove-Item -LiteralPath (Join-Path $root 'bin') -Recurse -Force -ErrorAction SilentlyContinue
if ($Purge) { Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue; Write-Output 'Company OS removed, including local sessions.' }
else { Write-Output 'Company OS binaries removed; local sessions and policy were kept. Re-run with -Purge to delete them.' }
