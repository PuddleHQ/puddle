# SPDX-License-Identifier: AGPL-3.0-or-later
# What a Windows msi or soak job keeps when puddle-app or msb dies: -Arm before the test, -Collect after it.
#   -Arm <dumps>      Windows Error Reporting writes a minidump (3 kept) of a faulting puddle-app.exe or
#                     msb.exe into <dumps>. A native fault has no panic, so no crash file. Needs admin.
#   -Collect <logs>   Copies the app's crash files (crates/puddle-app/src/crash.rs, from a panic) and its log
#                     (app_puddle.log, app_puddle.log.1; the newest 30 WARN/ERROR lines to the job log) into <logs>,
#                     and writes the Application events that name Puddle or msb (Application Error 1000,
#                     Windows Error Reporting 1001, Application Hang 1002) to <logs>/windows-faults.txt,
#                     the first 5 to the job log. A minidump in <logs>/dumps gets its faulting stack printed
#                     by cdb (when the runner has the Windows debuggers), with Microsoft's public symbols.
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
  # The app's own log (data folder logs\puddle.log, and the one before it): a workspace operation that failed
  # says why there ("workspace operation failed"), and nothing else on the runner does once the job ends.
  $appLogs = @(Get-ChildItem "$env:LOCALAPPDATA\puddle\logs" -Filter 'puddle.log*' -ErrorAction SilentlyContinue)
  foreach ($log in $appLogs) { Copy-Item -LiteralPath $log.FullName -Destination (Join-Path $Collect "app_$($log.Name)") }
  Write-Host "$($appLogs.Count) app log file(s) copied"
  $appLogs | Sort-Object Name -Descending | ForEach-Object { Get-Content -LiteralPath $_.FullName -ErrorAction SilentlyContinue } |
    Select-String -Pattern ' (WARN|ERROR) ' | Select-Object -Last 30 | ForEach-Object { Write-Host "app log: $($_.Line)" }
  $faults = @(Get-WinEvent -FilterHashtable @{ LogName = 'Application'; Id = 1000, 1001, 1002 } -MaxEvents 50 -ErrorAction SilentlyContinue |
      Where-Object { $_.Message -match 'puddle|msb' })
  $faults | ForEach-Object { "$($_.TimeCreated.ToUniversalTime().ToString('o')) id $($_.Id) $($_.ProviderName)`n$($_.Message)`n" } |
    Set-Content -LiteralPath (Join-Path $Collect 'windows-faults.txt')
  Write-Host "$($faults.Count) Windows fault record(s) name Puddle or msb"
  $faults | Select-Object -First 5 | ForEach-Object { Write-Host "$($_.TimeCreated.ToUniversalTime().ToString('o')) id $($_.Id): $(($_.Message -split "`n" | Select-Object -First 12) -join ' | ')" }
  $cdb = 'C:\Program Files (x86)\Windows Kits\10\Debuggers\x64\cdb.exe'
  $dumps = @(Get-ChildItem (Join-Path $Collect 'dumps') -Filter *.dmp -ErrorAction SilentlyContinue)
  Write-Host "$($dumps.Count) minidump(s)"
  if ($dumps.Count -gt 0 -and -not (Test-Path $cdb)) { Write-Host "no cdb at ${cdb}; read the dumps elsewhere" }
  foreach ($dump in ($dumps | Select-Object -First 2)) {
    if (-not (Test-Path $cdb)) { break }
    Write-Host "the faulting stack of $($dump.Name):"
    $env:_NT_SYMBOL_PATH = "srv*$env:RUNNER_TEMP\symbols*https://msdl.microsoft.com/download/symbols"
    & $cdb -z $dump.FullName -c '.lines -d; .exr -1; .ecxr; kn 40; lm o; q' 2>&1 | Select-Object -Last 120 | ForEach-Object { Write-Host $_ }
  }
  # cdb's own exit code says nothing about the run; the step must not end with it.
  $global:LASTEXITCODE = 0
}
