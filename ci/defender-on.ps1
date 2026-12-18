# SPDX-License-Identifier: AGPL-3.0-or-later
# Switches Microsoft Defender's real-time scanning on for the rest of a hosted Windows runner's job, so the msi
# workflow's install, update and upgrade times are the ones a user's machine sees (the dispatch input `defender`).
# The runner image comes with it off: policies that disable it, ForceDefenderPassiveMode and exclusions for whole
# drives. This removes those, keeps only the runner agent's own folders and processes excluded (without that the
# runner lost its connection in 3 of 4 legs of the measurement of 2026-12-11), and fails unless a freshly written
# EICAR test file is caught: Get-MpComputerStatus alone is not proof.
# Usage: pwsh ci/defender-on.ps1     (as the runner's administrator; changes this machine, never run it elsewhere)
$ErrorActionPreference = 'Stop'
function Note([string]$Text) { Write-Host "defender-on: $Text" }

foreach ($key in 'HKLM:\SOFTWARE\Policies\Microsoft\Windows Defender', 'HKLM:\SOFTWARE\Policies\Microsoft\Windows Defender\Real-Time Protection') {
    foreach ($name in 'DisableAntiSpyware', 'DisableAntiVirus', 'DisableRealtimeMonitoring', 'DisableBehaviorMonitoring', 'DisableOnAccessProtection', 'DisableScanOnRealtimeEnable', 'DisableIOAVProtection') {
        if ((Test-Path $key) -and ($null -ne (Get-ItemProperty $key -Name $name -ErrorAction SilentlyContinue))) {
            Remove-ItemProperty $key -Name $name -Force
            Note "removed the policy $key\$name"
        }
    }
}
$atp = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows Advanced Threat Protection'
if ((Test-Path $atp) -and ($null -ne (Get-ItemProperty $atp -Name ForceDefenderPassiveMode -ErrorAction SilentlyContinue))) {
    Remove-ItemProperty $atp -Name ForceDefenderPassiveMode -Force
    Note 'removed ForceDefenderPassiveMode'
}
try { Start-Service WinDefend } catch { Note "Start-Service WinDefend: $($_.Exception.Message)" }

$pref = Get-MpPreference
foreach ($path in @($pref.ExclusionPath) | Where-Object { $_ }) { Remove-MpPreference -ExclusionPath $path; Note "removed the excluded path $path" }
foreach ($process in @($pref.ExclusionProcess) | Where-Object { $_ }) { Remove-MpPreference -ExclusionProcess $process; Note "removed the excluded process $process" }
foreach ($ext in @($pref.ExclusionExtension) | Where-Object { $_ }) { Remove-MpPreference -ExclusionExtension $ext; Note "removed the excluded extension $ext" }

# The runner agent stays excluded: its processes and its own folders, never the profile, the temp folder, the install
# folder or the folder the MSIs lie in.
$agentDirs = @(Get-Process Runner.Listener, Runner.Worker -ErrorAction SilentlyContinue |
    ForEach-Object { try { Split-Path (Split-Path $_.Path) } catch { } } | Sort-Object -Unique)
foreach ($dir in ($agentDirs + @('C:\actions-runner', 'C:\hostedtoolcache'))) {
    if ($dir -and (Test-Path $dir)) { Add-MpPreference -ExclusionPath (Resolve-Path $dir).Path; Note "kept excluded: $dir" }
}
foreach ($process in 'Runner.Listener.exe', 'Runner.Worker.exe', 'Runner.PluginHost.exe', 'hosted-compute-agent.exe', 'provjobd.exe') {
    Add-MpPreference -ExclusionProcess $process
}
Set-MpPreference -DisableRealtimeMonitoring $false -DisableBehaviorMonitoring $false -DisableIOAVProtection $false `
    -DisableScriptScanning $false -DisableArchiveScanning $false -DisableCatchupFullScan $true -MAPSReporting 0 -SubmitSamplesConsent 2
try { Update-MpSignature; Note 'signatures updated' } catch { Note "Update-MpSignature: $($_.Exception.Message)" }
$deadline = (Get-Date).AddSeconds(180)
while (-not (Get-MpComputerStatus).RealTimeProtectionEnabled -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 5 }

# The proof: a freshly written EICAR test file is removed or made unreadable.
$dir = Join-Path $env:LOCALAPPDATA 'Programs\defender-on-eicar'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$file = Join-Path $dir 'eicar.com'
$caught = $false
try { [IO.File]::WriteAllText($file, 'X5O!P%@AP[4\PZX54(P^)7CC)7}$' + 'EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*') } catch { $caught = $true }
$deadline = (Get-Date).AddSeconds(90)
while (-not $caught -and (Get-Date) -lt $deadline) {
    Start-Sleep -Seconds 2
    if (-not (Test-Path -LiteralPath $file)) { $caught = $true; break }
    try { [void][IO.File]::ReadAllText($file) } catch { $caught = $true }
}
Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue
if (-not $caught) { throw 'defender-on: real-time scanning is not active (the EICAR test file was left alone)' }
Note "real-time scanning is on: the EICAR test file was caught (RealTimeProtectionEnabled=$((Get-MpComputerStatus).RealTimeProtectionEnabled))"
