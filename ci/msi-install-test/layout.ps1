# SPDX-License-Identifier: AGPL-3.0-or-later
# Layout phase: what the installed folder must hold, and how many files at most.
# Dot-sourced by ci/msi-install-test.ps1 at script scope: it shares the main script's variables and parameters.

# $Baseline: the older release being upgraded from. A release before v0.3.0 predates some of today's
# files (the licence texts) and carried code-server as a folder of about 5900 files; v0.3.0 and later
# carry the archive. So a baseline must hold the files every release shipped and one of the two
# code-server layouts. Today's build carries code-server as one archive, which the program
# unpacks into its data folder (Wait-EditorUnpacked), so the install folder holds under
# $InstallFileBudget files: Windows Installer and the virus scanner pay per file at every install and update.
$InstallFileBudget = 100
function Assert-InstalledLayout([switch]$Baseline) {
    $required = @(
        'puddle-app.exe', 'puddle.exe',
        'runtime\msb.exe', 'runtime\libkrunfw.dll', 'runtime\runtime.json', 'runtime\puddle-agent')
    if ($Baseline) {
        $folder = Test-Path -LiteralPath (Join-Path $InstallDir 'runtime\code-server\bin\code-server') -PathType Leaf
        $required += if ($folder) { @('runtime\code-server\package.json') } else { @('runtime\code-server\code-server.json', 'runtime\code-server\code-server.tar.zst') }
    }
    if (-not $Baseline) { $required += @(
        'runtime\code-server\code-server.json', 'runtime\code-server\code-server.tar.zst',
        'runtime\licenses\NOTICE.txt', 'runtime\licenses\AGPL-3.0.txt',
        'runtime\licenses\THIRD-PARTY-msb.txt', 'runtime\licenses\THIRD-PARTY-puddle.txt',
        'runtime\licenses\THIRD-PARTY-ui.txt', 'runtime\licenses\code-server\LICENSE') }
    foreach ($name in $required) {
        Expect (Test-Path -LiteralPath (Join-Path $InstallDir $name) -PathType Leaf) "the install has no $name"
    }
    if (-not $Baseline) {
        $files = @(Get-ChildItem -LiteralPath $InstallDir -Recurse -Force -File)
        Write-Host "the install folder holds $($files.Count) files"
        Expect ($files.Count -lt $InstallFileBudget) "the install folder holds $($files.Count) files, $InstallFileBudget or more: is code-server a folder again?"
    }
    $entries = @(Get-UninstallEntries)
    Expect ($entries.Count -eq 1) "expected one '$ProductName' entry in Add or remove programs, found $($entries.Count)"
    # An elevated per-user install (a runner's) may register its entry in HKLM; where the files and
    # the package flag say per user, the hive is only reported.
    Write-Host "Add or remove programs entry: $($entries[0].Key)"
    Expect (-not (Test-Path -LiteralPath (Join-Path $env:ProgramFiles $ProductName))) "something was installed under Program Files"
    $entries[0]
}
