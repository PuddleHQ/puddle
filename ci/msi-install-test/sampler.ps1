# SPDX-License-Identifier: AGPL-3.0-or-later
# A sampler for the msi install job that outlives a lost runner. The job's own log is lost when the
# hosted runner stops talking to GitHub (the job then ends 45 min after its start with "The hosted
# runner lost communication with the server"), so this process, started before the test step by
# .github/actions/msi-sampler, writes every $IntervalSec seconds to sampler.log: the test's current
# phase (the last '==>' step, from the file $env:MSI_PHASE_FILE), memory, commit, CPU, free disk,
# whether GitHub's hosts resolve and accept a connection, the Puddle, msiexec, msb, pwsh and runner
# processes with their command lines, the busiest processes and every visible window title. Every
# $UploadEverySec seconds it uploads that log as an artifact through the job's own results service
# (the token a JavaScript action gets; the job keeps `contents: read`) and deletes the one before, so
# the run keeps one msi-install-sampler-* artifact, the newest the machine could send.
# At $WatchdogMin it writes the full process table and ends the test's stuck children (msiexec, msb,
# the Puddle programs), so a hung test fails by itself with its logs; whether each one died is logged.
# The runner ends every process a step started when the step ends, so -Detach starts the sampler as a scheduled
# task (outside the step's processes) with the settings in -SettingsFile (the token, the results URL, the phase
# file: a JSON file the sampler deletes once read, never in the uploaded log folder).
# Usage: pwsh ci/msi-install-test/sampler.ps1 -Detach -SettingsFile <json> -OutDir <dir>   (returns at once)
#        pwsh ci/msi-install-test/sampler.ps1 -SelfTest           (the helpers' own checks)
param(
    [string]$OutDir = $(if ($env:RUNNER_TEMP) { Join-Path $env:RUNNER_TEMP 'msi-logs' } else { $env:TEMP }),
    [int]$IntervalSec = 10,
    [int]$UploadEverySec = 30,
    [int]$WatchdogMin = 25,
    [string]$ArtifactPrefix = 'msi-install-sampler',
    [string]$SettingsFile = '',
    [switch]$Detach,
    [switch]$SelfTest
)
$ErrorActionPreference = 'Continue'
$ProgressPreference = 'SilentlyContinue'

if ($Detach) {
    $ErrorActionPreference = 'Stop'
    $log = Join-Path $OutDir 'sampler.log'
    $arguments = "-NoProfile -NonInteractive -WindowStyle Hidden -File `"$PSCommandPath`" -OutDir `"$OutDir`" -WatchdogMin $WatchdogMin -SettingsFile `"$SettingsFile`""
    $action = New-ScheduledTaskAction -Execute (Get-Command pwsh).Source -Argument $arguments
    $principal = New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -LogonType S4U -RunLevel Highest
    $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit (New-TimeSpan -Hours 2) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
    Register-ScheduledTask -TaskName 'msi-install-sampler' -Action $action -Principal $principal -Settings $settings -Force | Out-Null
    Start-ScheduledTask -TaskName 'msi-install-sampler'
    $deadline = (Get-Date).AddSeconds(30)
    while (-not (Test-Path -LiteralPath $log) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
    $info = Get-ScheduledTaskInfo -TaskName 'msi-install-sampler'
    Write-Host "msi-sampler: scheduled task $((Get-ScheduledTask -TaskName 'msi-install-sampler').State), last result $($info.LastTaskResult)"
    if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log -TotalCount 1 } else { Write-Host '::warning::msi-sampler: no sampler.log 30 s after the start' }
    return
}

# The settings -Detach handed over: environment variables for this process, and the file is gone once read.
if ($SettingsFile -and (Test-Path -LiteralPath $SettingsFile)) {
    $given = Get-Content -LiteralPath $SettingsFile -Raw | ConvertFrom-Json
    [IO.File]::Delete($SettingsFile)
    foreach ($property in $given.PSObject.Properties) { [Environment]::SetEnvironmentVariable($property.Name, "$($property.Value)") }
}

# The workflow-run and job ids the results service wants, from the runtime token's 'Actions.Results:<run>:<job>' scope.
function Get-BackendIds([string]$Token) {
    $part = $Token.Split('.')[1].Replace('-', '+').Replace('_', '/')
    $part += '=' * ((4 - $part.Length % 4) % 4)
    $claims = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($part)) | ConvertFrom-Json
    $scope = @("$($claims.scp)".Split(' ') | Where-Object { $_ -like 'Actions.Results:*' })[0]
    $ids = "$scope".Split(':')
    if ($ids.Count -ne 3) { throw "the runtime token has no Actions.Results scope: '$($claims.scp)'" }
    [pscustomobject]@{ Run = $ids[1]; Job = $ids[2] }
}

# Uploads $Zip as the artifact $Name, as actions/upload-artifact does: CreateArtifact, a PUT of the
# blob to the signed URL, FinalizeArtifact. Returns the artifact id.
function Send-Artifact([string]$Name, [string]$Zip) {
    $ids = Get-BackendIds $env:ACTIONS_RUNTIME_TOKEN
    $headers = @{ Authorization = "Bearer $env:ACTIONS_RUNTIME_TOKEN" }
    $service = [Uri]::new([Uri]$env:ACTIONS_RESULTS_URL, '/twirp/github.actions.results.api.v1.ArtifactService/')
    $common = @{ Method = 'Post'; Headers = $headers; ContentType = 'application/json'; TimeoutSec = 30 }
    # fetch-ok: the job's own results service; the sampler's loop tries again every 30 s
    $made = Invoke-RestMethod @common -Uri "$($service)CreateArtifact" -Body (@{
            workflowRunBackendId = $ids.Run; workflowJobRunBackendId = $ids.Job; name = $Name; version = 4 } | ConvertTo-Json)
    $url = if ($made.signedUploadUrl) { $made.signedUploadUrl } else { $made.signed_upload_url }
    if (-not $url) { throw "CreateArtifact gave no upload URL: $($made | ConvertTo-Json -Compress)" }
    # fetch-ok: the signed upload URL CreateArtifact gave; the sampler's loop tries again every 30 s
    Invoke-RestMethod -Method Put -Uri $url -InFile $Zip -ContentType 'application/zip' -TimeoutSec 60 -Headers @{ 'x-ms-blob-type' = 'BlockBlob' } | Out-Null
    $hash = (Get-FileHash -LiteralPath $Zip -Algorithm SHA256).Hash.ToLowerInvariant()
    # fetch-ok: the job's own results service; the sampler's loop tries again every 30 s
    $done = Invoke-RestMethod @common -Uri "$($service)FinalizeArtifact" -Body (@{
            workflowRunBackendId = $ids.Run; workflowJobRunBackendId = $ids.Job; name = $Name
            size = "$((Get-Item -LiteralPath $Zip).Length)"; hash = "sha256:$hash" } | ConvertTo-Json)
    if ($done.artifactId) { $done.artifactId } else { $done.artifact_id }
}

# Deletes this job's artifact $Name (the snapshot a newer one replaced).
function Remove-Artifact([string]$Name) {
    $ids = Get-BackendIds $env:ACTIONS_RUNTIME_TOKEN
    $service = [Uri]::new([Uri]$env:ACTIONS_RESULTS_URL, '/twirp/github.actions.results.api.v1.ArtifactService/')
    # fetch-ok: the job's own results service; a snapshot left undeleted is only one more artifact
    Invoke-RestMethod -Method Post -Uri "$($service)DeleteArtifact" -Headers @{ Authorization = "Bearer $env:ACTIONS_RUNTIME_TOKEN" } -ContentType 'application/json' -TimeoutSec 30 -Body (@{
            workflowRunBackendId = $ids.Run; workflowJobRunBackendId = $ids.Job; name = $Name } | ConvertTo-Json) | Out-Null
}

# 'host=ms' when $HostName resolves and takes a TCP connection on 443 within 3 s, else 'host=dns-fail' or 'host=tcp-fail'.
function Test-Reach([string]$HostName) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    try { $address = @([Net.Dns]::GetHostAddresses($HostName))[0] } catch { return "$HostName=dns-fail" }
    $client = New-Object Net.Sockets.TcpClient
    try {
        if ($client.ConnectAsync($address, 443).Wait(3000) -and $client.Connected) { "$HostName=$($clock.ElapsedMilliseconds)ms" } else { "$HostName=tcp-fail" }
    } catch { "$HostName=tcp-fail" } finally { $client.Dispose() }
}

# The processes a sample names: Puddle's, the installer's, msb and the shells that run the test.
$WatchedNames = @('puddle-app', 'puddle', 'msb', 'msiexec', 'pwsh', 'powershell', 'WerFault', 'node', 'Runner.Listener', 'Runner.Worker', 'provjobd')
# The test's children that the watchdog ends.
$StuckNames = @('msiexec', 'msb', 'puddle', 'puddle-app')

function Format-Process($P, [double]$CpuDelta) {
    $cmd = "$($P.CommandLine)" -replace '\s+', ' '
    if ($cmd.Length -gt 240) { $cmd = $cmd.Substring(0, 240) + '...' }
    '  pid={0} ppid={1} name={2} cpu_delta_s={3:0.0} ws_mb={4:0} cmd={5}' -f $P.ProcessId, $P.ParentProcessId, $P.Name, $CpuDelta, ($P.WorkingSetSize / 1MB), $cmd
}

function Get-Sample($Previous, [datetime]$Started) {
    $os = Get-CimInstance Win32_OperatingSystem
    $cpu = (Get-CimInstance Win32_PerfFormattedData_PerfOS_Processor -Filter "Name='_Total'").PercentProcessorTime
    $procs = @(Get-CimInstance Win32_Process)
    $times = @{}
    foreach ($p in $procs) { $times[[int]$p.ProcessId] = ([double]$p.KernelModeTime + [double]$p.UserModeTime) / 1e7 }
    $delta = @{}
    foreach ($id in $times.Keys) { $delta[$id] = $times[$id] - $(if ($Previous -and $Previous.ContainsKey($id)) { $Previous[$id] } else { $times[$id] }) }
    $phase = if ($env:MSI_PHASE_FILE -and (Test-Path -LiteralPath $env:MSI_PHASE_FILE)) { @(Get-Content -LiteralPath $env:MSI_PHASE_FILE -Tail 1)[0] } else { '(none yet)' }
    $hosts = @('github.com')
    if ($env:ACTIONS_RESULTS_URL) { $hosts += ([Uri]$env:ACTIONS_RESULTS_URL).Host }
    $reach = ($hosts | ForEach-Object { Test-Reach $_ }) -join ' '
    $drives = (Get-PSDrive -PSProvider FileSystem | Where-Object { $_.Name -in 'C', 'D' } | ForEach-Object { '{0}_free_gb={1:0.0}' -f $_.Name, ($_.Free / 1GB) }) -join ' '
    $lines = @('{0} elapsed_s={1:0} cpu_pct={2} mem_free_mb={3:0} mem_total_mb={4:0} commit_free_mb={5:0} commit_total_mb={6:0} {7} procs={8} {10} phase={9}' -f
        [DateTime]::UtcNow.ToString('HH:mm:ss'), ([DateTime]::UtcNow - $Started).TotalSeconds, $cpu, ($os.FreePhysicalMemory / 1KB),
        ($os.TotalVisibleMemorySize / 1KB), ($os.FreeVirtualMemory / 1KB), ($os.TotalVirtualMemorySize / 1KB), $drives, $procs.Count, $phase, $reach)
    $busy = @($procs | Where-Object { $_.ProcessId -ne 0 } | Sort-Object { $delta[[int]$_.ProcessId] } -Descending | Select-Object -First 4)
    $named = @($procs | Where-Object { $WatchedNames -contains [IO.Path]::GetFileNameWithoutExtension($_.Name) })
    foreach ($p in @($named + ($busy | Where-Object { $named -notcontains $_ }))) { $lines += Format-Process $p $delta[[int]$p.ProcessId] }
    $windows = @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowTitle } | ForEach-Object { "$($_.ProcessName)[$($_.Id)]: $($_.MainWindowTitle)" })
    if ($windows.Count -gt 0) { $lines += "  windows: $($windows -join ' | ')" }
    [pscustomobject]@{ Lines = $lines; Times = $times }
}

# Zips the sampler log, the phase trail and the tail of the app's log, and uploads them as $Name.
function Send-Snapshot([string]$Log, [string]$Name) {
    # Outside $OutDir: the job's last upload zips $OutDir while this still runs and removes these files below
    # (run 50124574199: ENOENT on phase.txt, a green test with a red job).
    $dir = Join-Path (Split-Path -Parent $OutDir) "sampler-upload-$Name"
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Copy-Item -LiteralPath $Log -Destination $dir -Force
    if ($env:MSI_PHASE_FILE -and (Test-Path -LiteralPath $env:MSI_PHASE_FILE)) { Copy-Item -LiteralPath $env:MSI_PHASE_FILE -Destination $dir -Force }
    $appLog = Join-Path $env:LOCALAPPDATA 'puddle\logs\puddle.log'
    try {
        $fs = [IO.File]::Open($appLog, 'Open', 'Read', 'ReadWrite,Delete')
        try { $text = (New-Object IO.StreamReader($fs)).ReadToEnd() } finally { $fs.Dispose() }
        @($text -split "`r?`n" | Select-Object -Last 400) | Set-Content -LiteralPath (Join-Path $dir 'puddle-log-tail.txt')
    } catch { }
    $zip = "$dir.zip"
    Compress-Archive -Path (Join-Path $dir '*') -DestinationPath $zip -Force
    try { Send-Artifact $Name $zip } finally { Remove-Item -LiteralPath $dir, $zip -Recurse -Force -ErrorAction SilentlyContinue }
}

if ($SelfTest) {
    $failures = 0
    function Check([string]$What, [bool]$Ok) { if ($Ok) { Write-Host "ok   $What" } else { Write-Host "FAIL $What"; $script:failures++ } }
    function B64Url([string]$Text) { [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($Text)).TrimEnd('=').Replace('+', '-').Replace('/', '_') }
    $token = "$(B64Url '{"alg":"none"}').$(B64Url '{"scp":"Actions.ExampleScope Actions.Results:run-1:job-2","x":"??>"}').sig"
    $ids = Get-BackendIds $token
    Check 'the backend ids come from the Actions.Results scope' ($ids.Run -eq 'run-1' -and $ids.Job -eq 'job-2')
    $threw = try { Get-BackendIds "$(B64Url '{}').$(B64Url '{"scp":"Actions.Other"}').s" | Out-Null; $false } catch { $_.Exception.Message -match 'no Actions.Results scope' }
    Check 'a token without the scope is named' $threw
    $sample = Get-Sample $null ([DateTime]::UtcNow)
    Check 'a sample has its header line' ($sample.Lines[0] -match 'cpu_pct=\d+ mem_free_mb=\d+ .*C_free_gb=[\d.]+ .*procs=\d+ github\.com=\S+ .*phase=')
    Check 'a sample names this shell' (@($sample.Lines | Where-Object { $_ -match "pid=$PID " }).Count -eq 1)
    if ($failures -gt 0) { throw "$failures sampler self-test checks failed" }
    Write-Host 'sampler self-test ok'
    return
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$log = Join-Path $OutDir 'sampler.log'
$started = [DateTime]::UtcNow
$canUpload = [bool]($env:ACTIONS_RUNTIME_TOKEN -and $env:ACTIONS_RESULTS_URL)
"sampler pid=$PID started $($started.ToString('o')) interval_s=$IntervalSec upload_every_s=$UploadEverySec watchdog_min=$WatchdogMin can_upload=$canUpload" | Add-Content -LiteralPath $log
$previous = $null
$lastUpload = $null
$lastName = $null
$uploads = 0
$watchdogDone = $false
while ($true) {
    try {
        $sample = Get-Sample $previous $started
        $previous = $sample.Times
        $sample.Lines | Add-Content -LiteralPath $log
    } catch { "$([DateTime]::UtcNow.ToString('HH:mm:ss')) sample failed: $($_.Exception.Message)" | Add-Content -LiteralPath $log }
    $minutes = ([DateTime]::UtcNow - $started).TotalMinutes
    if (-not $watchdogDone -and $minutes -ge $WatchdogMin) {
        $watchdogDone = $true
        "$([DateTime]::UtcNow.ToString('HH:mm:ss')) WATCHDOG at $WatchdogMin min: the full process table, then the test's children are ended" | Add-Content -LiteralPath $log
        Get-CimInstance Win32_Process | ForEach-Object { Format-Process $_ 0 } | Add-Content -LiteralPath $log
        $stuck = @(Get-Process -Name $StuckNames -ErrorAction SilentlyContinue)
        foreach ($p in $stuck) {
            try { Stop-Process -Id $p.Id -Force -ErrorAction Stop } catch { "  stop $($p.Name) $($p.Id): $($_.Exception.Message)" | Add-Content -LiteralPath $log }
        }
        foreach ($p in $stuck) {
            $gone = $p.WaitForExit(30000)
            "  WATCHDOG ended $($p.Name) $($p.Id): $(if ($gone) { 'gone' } else { 'STILL RUNNING after 30 s' })" | Add-Content -LiteralPath $log
        }
        $lastUpload = $null
    }
    if ($canUpload -and (-not $lastUpload -or ([DateTime]::UtcNow - $lastUpload).TotalSeconds -ge $UploadEverySec)) {
        $uploads++
        $name = '{0}-{1}-{2:000}-at-{3:00}-min' -f $ArtifactPrefix, $env:GITHUB_RUN_ATTEMPT, $uploads, [math]::Floor($minutes)
        $lastUpload = [DateTime]::UtcNow
        try {
            $id = Send-Snapshot $log $name
            "$([DateTime]::UtcNow.ToString('HH:mm:ss')) uploaded $name (artifact $id)" | Add-Content -LiteralPath $log
            if ($lastName) {
                try { Remove-Artifact $lastName } catch { "$([DateTime]::UtcNow.ToString('HH:mm:ss')) delete of $lastName failed: $($_.Exception.Message)" | Add-Content -LiteralPath $log }
            }
            $lastName = $name
        } catch { "$([DateTime]::UtcNow.ToString('HH:mm:ss')) upload of $name failed: $($_.Exception.Message)" | Add-Content -LiteralPath $log }
    }
    Start-Sleep -Seconds $IntervalSec
}
