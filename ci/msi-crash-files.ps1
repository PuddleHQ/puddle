# SPDX-License-Identifier: AGPL-3.0-or-later
# What a Windows msi job keeps when puddle-app or msb dies: -Arm before the test, -Collect after it.
#   -Arm <dumps>      Windows Error Reporting writes a minidump (3 kept) of a faulting puddle-app.exe or
#                     msb.exe into <dumps>. A native fault has no panic, so no crash file. Needs admin.
#   -Collect <logs>   Copies the app's crash files (crates/puddle-app/src/crash.rs, from a panic) into <logs>,
#                     and writes the Application events that name Puddle or msb (Application Error 1000,
#                     Windows Error Reporting 1001, Application Hang 1002) to <logs>/windows-faults.txt,
#                     the first 5 to the job log.
param(
  [string]$Arm,
  [string]$Collect
)
$ErrorActionPreference = 'Stop'
if (-not $Arm -and -not $Collect) { throw 'name -Arm <dumps folder> or -Collect <logs folder>' }

if ($Arm) {
  New-Item -ItemType Directory -Force -Path $Arm | Out-Null
  foreach ($exe in 'puddle-app.exe', 'msb.exe') {
    $key = "HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps\$exe"
    New-Item -Path $key -Force | Out-Null
    New-ItemProperty -Path $key -Name DumpFolder -Value $Arm -PropertyType ExpandString -Force | Out-Null
    New-ItemProperty -Path $key -Name DumpType -Value 1 -PropertyType DWord -Force | Out-Null
    New-ItemProperty -Path $key -Name DumpCount -Value 3 -PropertyType DWord -Force | Out-Null
  }
}

if ($Collect) {
  New-Item -ItemType Directory -Force -Path $Collect | Out-Null
  Get-ChildItem "$env:LOCALAPPDATA\puddle\crashes" -Filter *.txt -ErrorAction SilentlyContinue |
    ForEach-Object { Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $Collect "crash_$($_.Name)"); Write-Host "crash file $($_.Name):"; Get-Content -LiteralPath $_.FullName -TotalCount 20 }
  $faults = @(Get-WinEvent -FilterHashtable @{ LogName = 'Application'; Id = 1000, 1001, 1002 } -MaxEvents 50 -ErrorAction SilentlyContinue |
      Where-Object { $_.Message -match 'puddle|msb' })
  $faults | ForEach-Object { "$($_.TimeCreated.ToUniversalTime().ToString('o')) id $($_.Id) $($_.ProviderName)`n$($_.Message)`n" } |
    Set-Content -LiteralPath (Join-Path $Collect 'windows-faults.txt')
  Write-Host "$($faults.Count) Windows fault record(s) name Puddle or msb"
  $faults | Select-Object -First 5 | ForEach-Object { Write-Host "$($_.TimeCreated.ToUniversalTime().ToString('o')) id $($_.Id): $(($_.Message -split "`n" | Select-Object -First 12) -join ' | ')" }
}
