# SPDX-License-Identifier: AGPL-3.0-or-later
# Launch speed of the installed program: what the machine is, and the LAUNCH lines (cold and warm starts).
# Dot-sourced by ci/msi-install-test.ps1; measures only, never fails the test.

# What the machine is, once, so a launch time can be read against it (cores, memory, load, disk, scanner).
function Write-RunnerFacts {
    try {
        $cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
        $os = Get-CimInstance Win32_OperatingSystem
        $disk = Get-PSDrive -Name ($env:SystemDrive.TrimEnd(':'))
        $load = (Get-Counter '\Processor(_Total)\% Processor Time' -SampleInterval 1 -MaxSamples 3).CounterSamples.CookedValue
        $mp = try { (Get-MpComputerStatus).RealTimeProtectionEnabled } catch { 'unknown' }
        Write-Host ("LAUNCH-RUNNER cpu='{0}' logical={1} ram_gb={2:N1} ram_free_gb={3:N1} cpu_busy_pct={4:N0} disk_free_gb={5:N0} defender_realtime={6}" -f `
            $cpu.Name, $env:NUMBER_OF_PROCESSORS, ($os.TotalVisibleMemorySize / 1MB), ($os.FreePhysicalMemory / 1MB), (($load | Measure-Object -Average).Average), ($disk.Free / 1GB), $mp)
    } catch { Write-Host "LAUNCH-RUNNER unavailable: $_" }
}

# Launch speed, printed and never failed on: milliseconds from $Clock (started just before the process) until the
# connection file exists, GET /api/health answers, GET /api/workspaces answers (the list's data) and the program shows a
# window. $App is the Process. The release build has no DevTools port, so "list rendered" is the API reply, not pixels.
$script:LaunchCount = 0
function Watch-Launch([string]$Label, $App, [System.Diagnostics.Stopwatch]$Clock, [string]$ConnectionFile) {
    $script:LaunchCount++
    $t = [ordered]@{ file = $null; health = $null; list = $null; window = $null }
    $conn = $null
    $cpuMs = -1
    $deadline = (Get-Date).AddSeconds(60)
    try {
        while ((Get-Date) -lt $deadline) {
            # A start with no window (--at-login) waits 3 s past the list for one, then reports 'none'.
            if ($null -ne $t.list -and ($null -ne $t.window -or ($Clock.ElapsedMilliseconds - $t.list) -gt 3000)) { break }
            if ($null -eq $t.file -and (Test-Path -LiteralPath $ConnectionFile)) {
                $t.file = $Clock.ElapsedMilliseconds
                $conn = Get-Content -LiteralPath $ConnectionFile -Raw | ConvertFrom-Json
            }
            if ($null -ne $conn) {
                foreach ($probe in @(@('health', '/api/health'), @('list', '/api/workspaces'))) {
                    if ($null -ne $t[$probe[0]] -or ($probe[0] -eq 'list' -and $null -eq $t.health)) { continue }
                    try {
                        $r = Invoke-WebRequest -Uri "$($conn.url)$($probe[1])" -Headers @{ Authorization = "Bearer $($conn.token)" } -TimeoutSec 5 -SkipHttpErrorCheck # fetch-ok: the local API of the program under test, polled until it answers
                        if ($r.StatusCode -eq 200) { $t[$probe[0]] = $Clock.ElapsedMilliseconds }
                    } catch { }
                }
            }
            if ($null -eq $t.window -and @([PuddleWin]::VisibleWindows($App.Id)).Count -gt 0) { $t.window = $Clock.ElapsedMilliseconds }
            Start-Sleep -Milliseconds 25
        }
        $App.Refresh()
        $cpuMs = [int]$App.TotalProcessorTime.TotalMilliseconds
    } catch { Write-Host "LAUNCH measure error: $_" }
    $fmt = { param($v) if ($null -eq $v) { 'none' } else { "$v" } }
    Write-Host ("LAUNCH label={0} n={1} connection_file_ms={2} health_ms={3} list_ms={4} window_ms={5} app_cpu_ms={6}" -f `
        $Label, $script:LaunchCount, (& $fmt $t.file), (& $fmt $t.health), (& $fmt $t.list), (& $fmt $t.window), $cpuMs)
}
