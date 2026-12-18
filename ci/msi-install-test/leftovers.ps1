# SPDX-License-Identifier: AGPL-3.0-or-later
# Footprint leftovers: what the uninstall may leave, and the runner's own folders that are not Puddle's.
# Dot-sourced by ci/msi-install-test.ps1 at script scope: it shares the main script's variables and parameters.

# Two folders a GitHub Windows runner makes by itself, not Puddle (Puddle's window is WebView2; it writes no
# Mozilla folder). The image's Firefox has a daily task, "Firefox Default Browser Agent", set to start when
# available and never run on the image, so it runs once 5 to 10 minutes after every boot (firefox.exe
# --backgroundtask defaultagent) and makes these two; an idle runner showed it 6 times in 6. They are allowed
# only as these exact top-level paths: anything new inside another folder, or elsewhere, still fails.
# Disable-RunnerBackgroundTasks stops the task before the first footprint, so normally these never appear;
# this allow-list is the second line, for a runner where disabling fails or the task is already running.
$RunnerLeftovers = @((Join-Path $env:LOCALAPPDATA 'Mozilla'), (Join-Path $env:APPDATA 'Mozilla'))

# The footprint lines in $After and not in $Before, less the runner's own folders and the top-level names in $Keep.
function Get-Leftovers([string[]]$Before, [string[]]$After, [string[]]$Keep = @()) {
    @($After | Where-Object { $Before -notcontains $_ } | Where-Object {
        $path = $_ -replace '^\w+ ', ''
        -not ($_.StartsWith('top ') -and (($RunnerLeftovers -contains $path) -or ($Keep -contains (Split-Path -Leaf $path))))
    })
}

# The hosted runner image has Firefox, whose scheduled tasks (background update, default browser
# agent, under \Mozilla\) create %LOCALAPPDATA%\Mozilla and %APPDATA%\Mozilla when they first run.
# Since the install test became its own job it starts a few minutes after the runner boots, and in
# most runs those folders appeared during the test, so the footprint check reported them as
# Puddle's leftovers (Puddle never writes there). Disabled before the first footprint, they cannot
# write into the watched folders while the test runs.
function Disable-RunnerBackgroundTasks {
    $tasks = @(Get-ScheduledTask -TaskPath '\Mozilla\' -ErrorAction SilentlyContinue)
    foreach ($task in $tasks) {
        $info = $task | Get-ScheduledTaskInfo -ErrorAction SilentlyContinue
        $task | Stop-ScheduledTask -ErrorAction SilentlyContinue
        try {
            $task | Disable-ScheduledTask -ErrorAction Stop | Out-Null
            Write-Host "disabled the runner's scheduled task '$($task.TaskName)' (last run $($info.LastRunTime))"
        } catch {
            Write-Host "could not disable the runner's scheduled task '$($task.TaskName)': $_"
        }
    }
}

# A leftover with what tells its owner: when it was made and the first paths inside it.
function Format-Leftover([string]$Line) {
    $path = $Line -replace '^\w+ ', ''
    $item = Get-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue
    if ($null -eq $item) { return $Line }
    $inside = @(Get-ChildItem -LiteralPath $path -Recurse -Force -ErrorAction SilentlyContinue |
            Select-Object -First 3 | ForEach-Object FullName)
    "$Line (made $($item.CreationTimeUtc.ToString('HH:mm:ss')) UTC$(if ($inside) { "; holds $($inside -join ', ')" }))"
}
