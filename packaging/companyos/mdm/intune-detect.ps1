$binary = Join-Path $env:APPDATA 'CompanyOS/bin/companyos.exe'
if (Test-Path -LiteralPath $binary -PathType Leaf) { exit 0 }
exit 1
