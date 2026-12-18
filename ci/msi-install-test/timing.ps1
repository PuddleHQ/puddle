# SPDX-License-Identifier: AGPL-3.0-or-later
# Workspace lifecycle through the installed program's API, with a TIMING line per step: the create, the first start,
# restarts and stops. Dot-sourced by ci/msi-install-test.ps1; the timings are measured and printed, never failed on.

# The newest 'workspace start timings' line of the app's log (the data folder's logs\puddle.log), or $null. The log
# is read while the app has it open, and a missing or unreadable file is no line.
function Get-StartTimingLine {
    try {
        $fs = [System.IO.File]::Open((Join-Path $DataDir 'logs\puddle.log'), 'Open', 'Read', 'ReadWrite,Delete')
        try { $text = (New-Object System.IO.StreamReader($fs)).ReadToEnd() } finally { $fs.Dispose() }
        @($text -split "`r?`n" | Where-Object { $_ -like '*workspace start timings*' }) | Select-Object -Last 1
    } catch { $null }
}

# Every line of the app's log that contains $Text, oldest first (none when the log cannot be read).
function Get-AppLogLines([string]$Text) {
    try {
        $fs = [System.IO.File]::Open((Join-Path $DataDir 'logs\puddle.log'), 'Open', 'Read', 'ReadWrite,Delete')
        try { $log = (New-Object System.IO.StreamReader($fs)).ReadToEnd() } finally { $fs.Dispose() }
        @($log -split "`r?`n" | Where-Object { $_ -like "*$Text*" })
    } catch { @() }
}

# The editor's folder that the running program unpacks from the install's runtime\code-server\code-server.tar.zst
# (crates/puddle-host/src/boot.rs): complete when its marker holds the install's code-server.json. Prints
# TIMING label=<Label> with the wall ms of the wait, the elapsed_ms of the newest unpack in the app log and how many
# unpacks the log holds (an update whose archive did not change adds none). A failed unpack fails at once with the
# log's reason.
function Wait-EditorUnpacked([string]$Label, [int]$TimeoutSec = 180) {
    $folder = Join-Path $DataDir 'guest-share\puddle\code-server'
    $marker = Join-Path $folder '.puddle-installed'
    $manifest = [IO.File]::ReadAllText((Join-Path $InstallDir 'runtime\code-server\code-server.json'))
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    Wait-Until "the program unpacked the editor into $folder" $TimeoutSec {
        $failed = @(Get-AppLogLines 'code-server could not be installed for the guests')
        if ($failed.Count -gt 0) { Fail "the program could not unpack the editor: $($failed[-1])" }
        (Test-Path -LiteralPath $marker) -and ([IO.File]::ReadAllText($marker) -eq $manifest)
    } -PollMs 250 | Out-Null
    $wallMs = $clock.ElapsedMilliseconds
    Expect (Test-Path -LiteralPath (Join-Path $folder 'bin\code-server') -PathType Leaf) "$folder has no bin\code-server"
    Expect (-not (Test-Path -LiteralPath "$folder.partial")) "$folder.partial is left after the unpack"
    $done = @(Get-AppLogLines 'code-server installed for the guests')
    $unpackMs = if ($done.Count -gt 0 -and $done[-1] -match 'elapsed_ms=(\d+)') { $Matches[1] } else { 'none' }
    $files = @(Get-ChildItem -LiteralPath $folder -Recurse -Force -File).Count
    Write-Host ("TIMING label={0} wall_ms={1} last_unpack_ms={2} unpacks_in_log={3} files={4}" -f $Label, $wallMs, $unpackMs, $done.Count, $files)
}

# The fields of one 'workspace start timings' line (look_ms, boot_ms, settle_ms, total_ms, restarted_in_place) that it has.
function Read-StartTimings([string]$Line) {
    $t = @{}
    foreach ($key in @('look_ms', 'boot_ms', 'settle_ms', 'total_ms')) {
        if ($Line -match "(?<![A-Za-z_])$key=(\d+)") { $t[$key] = $Matches[1] }
    }
    if ($Line -match 'restarted_in_place=(true|false)') { $t['restarted_in_place'] = $Matches[1] }
    $t
}

# One workspace step: $Begin makes the API call (a create returns the new id), $Done is true for the workspace record
# ($w) when the step is over. TIMING prints the wall ms from before the call until $Done, 100 ms polls; for a start
# ($Start) also the app log's look_ms, boot_ms, settle_ms and total_ms, or log_line=not found when the line does not
# come within 5 s. A step that does not end within $TimeoutSec, or a crashed workspace, fails as it always did.
# Returns the workspace id.
$script:TimingCount = 0
function Measure-WorkspaceStep([string]$Label, $Conn, [string]$Id, [scriptblock]$Begin, [scriptblock]$Done, [int]$TimeoutSec, [switch]$Start) {
    $script:TimingCount++
    $before = Get-StartTimingLine
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    $made = & $Begin
    if (-not $Id -and $made) { $Id = "$made" }
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ($true) {
        $w = Get-WorkspaceNow $Conn $Id
        if ($null -ne $w -and $w.status -in @('crashed', 'volume_missing')) { Fail "workspace $Id is $($w.status) during '$Label'" }
        if ($null -ne $w -and (& $Done $w)) { break }
        if ((Get-Date) -gt $deadline) { Fail "workspace $Id did not finish '$Label' (gave up after $TimeoutSec s)" }
        Start-Sleep -Milliseconds 100
    }
    $wallMs = $clock.ElapsedMilliseconds
    try {
        $fields = @{}
        $found = 'n/a'
        if ($Start) {
            $line = $before
            $until = (Get-Date).AddSeconds(5)
            while ($line -eq $before -and (Get-Date) -lt $until) { Start-Sleep -Milliseconds 250; $line = Get-StartTimingLine }
            if ($line -ne $before) { $fields = Read-StartTimings $line; $found = 'found' } else { $found = 'not found' }
        }
        $fmt = { param($k) if ($fields.ContainsKey($k)) { $fields[$k] } else { 'none' } }
        Write-Host ("TIMING label={0} n={1} wall_ms={2} look_ms={3} boot_ms={4} settle_ms={5} total_ms={6} restarted_in_place={7} log_line={8}" -f `
            $Label, $script:TimingCount, $wallMs, (& $fmt 'look_ms'), (& $fmt 'boot_ms'), (& $fmt 'settle_ms'), (& $fmt 'total_ms'), (& $fmt 'restarted_in_place'), $found)
    } catch { Write-Host "TIMING measure error: $_" }
    $Id
}

# A workspace from the stock image, made, run in, stopped, started again twice and deleted through the installed
# program's API, the way the app's own buttons do. Puddle picks the id; the create's answer carries it, and every
# later call and the runtime's sandbox go by it. Each create, start and stop prints a TIMING line.
function Test-WorkspaceLifecycle($Conn) {
    $name = 'msi-test'
    $idle = { param($w) -not $w.busy }
    $running = { param($w) $w.status -eq 'running' -and -not $w.busy }
    $stopped = { param($w) $w.status -eq 'stopped' -and -not $w.busy }
    $begin = { Invoke-PuddleApi $Conn 'Post' "/api/workspaces/$Id/start" | Out-Null }
    $end = { Invoke-PuddleApi $Conn 'Post' "/api/workspaces/$Id/stop" | Out-Null }
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    # The create also starts the workspace (it is running when the call is over), so its start timings line is read too.
    $wsId = Measure-WorkspaceStep 'create' $Conn '' { New-Workspace $Conn $name } $idle $CreateBudgetSec -Start
    if ((Get-WorkspaceNow $Conn $wsId).status -ne 'running') {
        Measure-WorkspaceStep 'start-first' $Conn $wsId $begin $running $CreateBudgetSec -Start | Out-Null
    } else {
        Write-Host 'TIMING label=start-first n=- skipped: the create left the workspace running (its timings are on the create line)'
    }
    $started = Get-WorkspaceNow $Conn $wsId
    Write-Host "workspace $name ($wsId) running $([math]::Round($clock.Elapsed.TotalSeconds)) s after the create (image: $($started.image))"
    Expect ($clock.Elapsed.TotalSeconds -le $CreateBudgetSec) "the create took over $CreateBudgetSec s"

    $token = [guid]::NewGuid().ToString()
    $out = Invoke-InWorkspace $wsId "echo $token; . /etc/os-release; echo `$ID" 'the command'
    Expect ($out -match [regex]::Escape($token)) "the command in $wsId did not run: $out"
    Expect ($out -match '(?m)^debian\s*$') "the workspace is not the stock debian image: $out"
    Write-Host "ran a command inside $wsId"

    foreach ($n in 1, 2) {
        Measure-WorkspaceStep "stop-$n" $Conn $wsId $end $stopped 120 | Out-Null
        Measure-WorkspaceStep "restart-$n" $Conn $wsId $begin $running $CreateBudgetSec -Start | Out-Null
    }
    Measure-WorkspaceStep 'stop-3' $Conn $wsId $end $stopped 120 | Out-Null
    Remove-Workspace $Conn $wsId $name
}
