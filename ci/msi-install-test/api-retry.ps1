# SPDX-License-Identifier: AGPL-3.0-or-later
# Retry of the msi install test's API calls when the client finds no free local port.
# Dot-sourced by ci/msi-install-test.ps1 at script scope.

# Runs $Call, and runs it again (3 tries, 2 s apart) when the client could not get a local port:
# "Only one usage of each socket address" (WSAEADDRINUSE) is raised before any byte leaves the
# machine, so a repeat cannot send a request twice. Windows hands out the client's source ports
# from a pool, and one still held in TIME_WAIT by the polling that ran before a workspace restart
# was refused once in about 40 runs (2026-12-17, run o30). A refusal, a timeout or an HTTP error
# is the program's answer and is raised at once.
function Invoke-WithAddressInUseRetry([scriptblock]$Call, [int]$Tries = 3, [int]$SleepMs = 2000) {
    for ($attempt = 1; ; $attempt++) {
        try { return (& $Call) } catch {
            if ($attempt -ge $Tries -or $_.Exception.Message -notmatch 'Only one usage of each socket address') { throw }
            Write-Host "the API call could not get a local port (try $attempt of $Tries): $($_.Exception.Message)"
            Start-Sleep -Milliseconds $SleepMs
        }
    }
}
