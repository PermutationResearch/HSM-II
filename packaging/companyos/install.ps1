[CmdletBinding()]
param(
  [string]$Bundle,
  [ValidateSet('stable', 'beta', 'org-pinned')][string]$Channel = 'stable',
  [string]$Org,
  [string]$Token,
  [switch]$NoStart
)
$ErrorActionPreference = 'Stop'
if ($Token -match "`r|`n") { throw 'Invalid enrollment token.' }
$root = Join-Path $env:APPDATA 'CompanyOS'
$stage = Join-Path ([System.IO.Path]::GetTempPath()) ("companyos-install-" + [guid]::NewGuid())
New-Item -ItemType Directory -Force -Path $stage, (Join-Path $root 'bin'), (Join-Path $root 'config'), (Join-Path $root 'logs') | Out-Null
try {
  if (-not $Bundle) { throw 'Online installation requires the signed Company OS bundle URL; pass -Bundle for air-gapped or MDM installation.' }
  if (-not (Test-Path -LiteralPath $Bundle -PathType Leaf)) { throw "Bundle does not exist: $Bundle" }
  Expand-Archive -LiteralPath $Bundle -DestinationPath $stage -Force
  $bundleRoot = Get-ChildItem -LiteralPath $stage -Directory | Select-Object -First 1
  foreach ($file in 'manifest.sha256','manifest.sig','manifest.pub') { if (-not (Test-Path (Join-Path $bundleRoot.FullName $file))) { throw "Bundle signature material missing: $file" } }
  # Authenticode is the Windows trust root. MDM supplies COMPANYOS_SIGNER_THUMBPRINT.
  if (-not $env:COMPANYOS_SIGNER_THUMBPRINT) { throw 'COMPANYOS_SIGNER_THUMBPRINT must be set by MDM to trust a release signer.' }
  $signature = Get-AuthenticodeSignature (Join-Path $bundleRoot.FullName 'bin/companyos.exe')
  if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $env:COMPANYOS_SIGNER_THUMBPRINT) { throw 'Company OS binary signature is not trusted.' }
  Copy-Item (Join-Path $bundleRoot.FullName 'bin/companyos.exe') (Join-Path $root 'bin/companyos.exe') -Force
  Copy-Item (Join-Path $bundleRoot.FullName 'bin/companyos-daemon.exe') (Join-Path $root 'bin/companyos-daemon.exe') -Force
  if (-not (Test-Path (Join-Path $root 'config/policy.yaml'))) { Copy-Item (Join-Path $bundleRoot.FullName 'defaults/policy.yaml') (Join-Path $root 'config/policy.yaml') }
  Set-Content -LiteralPath (Join-Path $root 'config/update-channel') -Value $Channel -NoNewline
  if (-not $NoStart) {
    $action = New-ScheduledTaskAction -Execute (Join-Path $root 'bin/companyos-daemon.exe') -Argument '--foreground'
    $trigger = New-ScheduledTaskTrigger -AtLogOn
    Register-ScheduledTask -TaskName 'CompanyOS Daemon' -Action $action -Trigger $trigger -Force | Out-Null
    Start-ScheduledTask -TaskName 'CompanyOS Daemon'
  }
  $enrollStatus = 'not requested'
  if ($Org) {
    # A refused enrollment is reported, not fatal: the install is complete and
    # the device stays usable in local mode.
    & (Join-Path $root 'bin/companyos.exe') enroll --org $Org --token $Token
    if ($LASTEXITCODE -eq 0) { $enrollStatus = "enrolled in $Org" } else { $enrollStatus = 'not completed; local mode remains available (see the enrollment message above)' }
  }
  Write-Output "Company OS installed`nDaemon: $(if ($NoStart) {'not started'} else {'running'})`nEnrollment: $enrollStatus`nOpen UI: companyos open`nLogs: $(Join-Path $root 'logs/companyos.log')`nAttach: companyos adapters list`nTelemetry: visible in $(Join-Path $root 'config/policy.yaml')"
} finally { Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue }
