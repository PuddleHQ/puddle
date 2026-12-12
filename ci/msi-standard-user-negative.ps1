# SPDX-License-Identifier: AGPL-3.0-or-later
# Self-test of ci/msi-standard-user.ps1's registration check: installs the older version per machine (ALLUSERS=1,
# elevated) and runs the guard, which must FAIL with the per-machine registration message. A guard that cannot
# fail proves nothing; this step fails when the guard passes, or fails for another reason.
#
#   ci/msi-standard-user-negative.ps1 -BaselineMsi <older.msi> -UpgradeMsi <newer.msi> -LogDir <dir>
param(
    [Parameter(Mandatory)][string]$BaselineMsi,
    [Parameter(Mandatory)][string]$UpgradeMsi,
    [Parameter(Mandatory)][string]$LogDir
)
$ErrorActionPreference = 'Stop'

$guard = Join-Path $PSScriptRoot 'msi-standard-user.ps1'
$output = (& pwsh -NoProfile -File $guard -BaselineMsi $BaselineMsi -UpgradeMsi $UpgradeMsi -LogDir $LogDir -PerMachineBaseline 2>&1 | Out-String)
$code = $LASTEXITCODE
# The guard's own ::error annotations would mark this step's run red; show them as plain text.
Write-Host ($output -replace '::error title=[^:]*::', 'expected guard failure: ')

# Clean up the per-machine install this left, whatever happened (the runner is an administrator).
$msi = Join-Path $env:SystemDrive 'puddle-standard-user\baseline.msi'
if (Test-Path -LiteralPath $msi) { Start-Process msiexec.exe -ArgumentList '/x', "`"$msi`"", '/qn', '/norestart' -Wait | Out-Null }

if ($code -eq 0) { throw 'the guard passed on a per-machine baseline: its registration check cannot fail' }
$expected = 'registered Puddle .* per machine: only an administrator may remove it'
if ($output -notmatch $expected) { throw "the guard failed (exit $code), but not at the registration check with the per-machine message; its output is above" }
Write-Host "the guard failed on a per-machine baseline with the intended message, as it must"
# The guard's own non-zero exit code (the expected one) is still in $LASTEXITCODE and would end the step red.
exit 0
