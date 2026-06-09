param(
  [string]$Output = "runs/security/endpoint-telemetry-smoke.json",
  [switch]$Require
)

$ErrorActionPreference = "Stop"

function Test-CommandPresent {
  param([string]$Name)
  return [bool](Get-Command $Name -ErrorAction SilentlyContinue)
}

function Test-ServicePresent {
  param([string[]]$Names)
  foreach ($Name in $Names) {
    if (Get-Service -Name $Name -ErrorAction SilentlyContinue) {
      return $true
    }
  }
  return $false
}

$tools = @(
  [ordered]@{
    id = "sysmon"
    command = "Sysmon64"
    role = "primary"
    present = ((Test-CommandPresent "Sysmon64") -or (Test-CommandPresent "Sysmon") -or (Test-ServicePresent @("Sysmon64", "Sysmon")))
    note = "Windows Sysmon event telemetry when installed with an operator-approved config."
  },
  [ordered]@{
    id = "osquery"
    command = "osqueryi"
    role = "primary"
    present = (Test-CommandPresent "osqueryi")
    note = "Queryable Windows process, service, network, and inventory telemetry."
  },
  [ordered]@{
    id = "windows-event-log"
    command = "Get-WinEvent"
    role = "supplemental"
    present = (Test-CommandPresent "Get-WinEvent")
    note = "Native Windows event log access for Security, Sysmon, and operational channels."
  }
)

$primaryAvailable = [bool]($tools | Where-Object { $_.role -eq "primary" -and $_.present } | Select-Object -First 1)
$passed = (-not $Require) -or $primaryAvailable
$state = if ($primaryAvailable) { "available" } else { "missing" }

$evidence = [ordered]@{
  schema = "company-os.endpoint-telemetry-smoke.v1"
  passed = $passed
  generatedAt = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
  platform = [ordered]@{
    kind = "windows"
    os = (Get-CimInstance Win32_OperatingSystem).Caption
  }
  telemetryState = $state
  requirePrimary = [bool]$Require
  tools = $tools
}

$OutputDir = Split-Path -Parent $Output
if ($OutputDir) {
  New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
}

$json = $evidence | ConvertTo-Json -Depth 6
$json | Set-Content -Path $Output -Encoding UTF8
$json

if (-not $passed) {
  exit 1
}
