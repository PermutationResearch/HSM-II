param(
  [Parameter(Mandatory=$true)][string]$Bundle,
  [Parameter(Mandatory=$true)][string]$Organization,
  [Parameter(Mandatory=$true)][string]$EnrollmentToken
)
& "$PSScriptRoot/../install.ps1" -Bundle $Bundle -Org $Organization -Token $EnrollmentToken
exit $LASTEXITCODE
