# SPDX-License-Identifier: AGPL-3.0-or-later
# Edge cases of the uninstall and the install: an uninstall that does not finish keeps the sign-in entry, and
# an unrelated msb.exe does not stop an install.
# Dot-sourced by ci/msi-install-test.ps1 at script scope: it shares the main script's variables and parameters.

# Runs one SQL statement on the open MSI database $Db (Windows Installer's SQL dialect).
function Invoke-MsiSql($Db, [string]$Sql) {
    $view = $Db.GetType().InvokeMember('OpenView', 'InvokeMethod', $null, $Db, @($Sql))
    $view.GetType().InvokeMember('Execute', 'InvokeMethod', $null, $view, $null) | Out-Null
    $view.GetType().InvokeMember('Close', 'InvokeMethod', $null, $view, $null) | Out-Null
}

# A copy of the MSI whose uninstall fails after the package's own removal steps when PUDDLE_TEST_FAIL=1 is set: a
# deferred action that exits 1, scheduled after RemoveFiles and before InstallFinalize. A failed action and a Cancel
# click both roll the uninstall back, and a click cannot be timed on a runner without a race; this fails at a known place.
function New-FailingUninstallCopy([string]$Package, [string]$Path) {
    Copy-Item -LiteralPath $Package -Destination $Path -Force
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $db = $installer.GetType().InvokeMember('OpenDatabase', 'InvokeMethod', $null, $installer, @($Path, 1))
    Invoke-MsiSql $db "INSERT INTO CustomAction (Action, Type, Source, Target) VALUES ('PuddleTestFail', 1058, 'TARGETDIR', '[SystemFolder]cmd.exe /c exit 1')"
    Invoke-MsiSql $db "INSERT INTO InstallExecuteSequence (Action, Condition, Sequence) VALUES ('PuddleTestFail', 'REMOVE=""ALL"" AND PUDDLE_TEST_FAIL=""1""', 6000)"
    $db.GetType().InvokeMember('Commit', 'InvokeMethod', $null, $db, $null) | Out-Null
    # The file stays open until the COM objects are collected, and msiexec then cannot open it (exit 1619).
    $db = $null
    $installer = $null
    [GC]::Collect()
    [GC]::WaitForPendingFinalizers()
}

# TL-6: an uninstall that fails (a Cancel rolls back the same way) leaves Puddle installed, so its start-at-sign-in
# entry must stay. An immediate RemoveStartAtSignIn deletes the entry while Windows Installer builds the script,
# before anything is removed.
function Test-CancelledUninstallKeepsLoginEntry([string]$Package) {
    Step 'an uninstall that does not finish leaves the sign-in entry and the program in place'
    $copy = Join-Path $LogDir 'puddle-failing-uninstall.msi'
    New-FailingUninstallCopy $Package $copy
    Invoke-Msiexec @('/i', "`"$copy`"") 'msi-cancelled-install.log'
    $entry = Get-ExpectedLoginEntry
    Set-ItemProperty -LiteralPath $RunKey -Name $RunValue -Value $entry
    try {
        $failed = Invoke-MsiexecRefused @('/x', "`"$copy`"", 'PUDDLE_TEST_FAIL=1') 'msi-cancelled-uninstall.log'
        Expect ($failed.Code -ne 0) 'the planted failure did not stop the uninstall, so the check below would prove nothing'
        Expect (Test-Path -LiteralPath (Join-Path $InstallDir 'puddle-app.exe')) 'the uninstall that failed removed the program: its rollback did not run'
        Expect ((Get-LoginEntry) -eq $entry) "the uninstall that failed left Puddle installed but deleted its sign-in entry: '$(Get-LoginEntry)'"
    } finally {
        Invoke-Msiexec @('/x', "`"$copy`"") 'msi-cancelled-cleanup.log'
        Remove-ItemProperty -LiteralPath $RunKey -Name $RunValue -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $copy -Force -ErrorAction SilentlyContinue
    }
    Expect (-not (Test-Path -LiteralPath $InstallDir)) "$InstallDir is still there after the cleanup uninstall"
    Write-Host 'the uninstall that failed kept the sign-in entry and the program'
}

# TL-7: the install's running check is for Puddle's own runtime. Another program called msb.exe (upstream
# microsandbox, another account's Puddle) is nothing of this install to quit, so the install goes on.
function Test-InstallBesideUnrelatedMsb([string]$Package) {
    Step 'an unrelated msb.exe running does not stop the install'
    $folder = Join-Path ([IO.Path]::GetTempPath()) "unrelated-msb-$([guid]::NewGuid())"
    New-Item -ItemType Directory -Path $folder | Out-Null
    $fake = Join-Path $folder 'msb.exe'
    Copy-Item -LiteralPath (Join-Path $env:SystemRoot 'System32\ping.exe') -Destination $fake
    $other = Start-Process -FilePath $fake -ArgumentList @('-t', '127.0.0.1') -PassThru -WindowStyle Hidden
    try {
        Start-Sleep -Seconds 2
        Expect (-not $other.HasExited) 'the stand-in msb.exe ended at once, so the check below would prove nothing'
        $result = Invoke-MsiexecRefused @('/i', "`"$Package`"") 'msi-unrelated-msb-install.log'
        $why = if ($result.Log.Contains($RefusalText)) { 'it said Puddle is running' } else { "see $(Join-Path $LogDir 'msi-unrelated-msb-install.log')" }
        Expect ($result.Code -eq 0) "an msb.exe outside the install folder stopped the install (exit $($result.Code)): $why"
        Expect (Test-Path -LiteralPath (Join-Path $InstallDir 'puddle-app.exe')) 'the install beside an unrelated msb.exe did not install the program'
        Expect (-not $other.HasExited) 'the install ended an msb.exe that is not Puddle''s'
    } finally {
        Stop-Process -Id $other.Id -Force -ErrorAction SilentlyContinue
        $other.WaitForExit(30000) | Out-Null
        Remove-Item -LiteralPath $folder -Recurse -Force -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $InstallDir) { Invoke-Msiexec @('/x', "`"$Package`"") 'msi-unrelated-msb-cleanup.log' }
    }
}

function Test-UninstallEdges([string]$Package) {
    Test-CancelledUninstallKeepsLoginEntry $Package
    Test-InstallBesideUnrelatedMsb $Package
}
