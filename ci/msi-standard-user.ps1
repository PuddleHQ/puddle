# SPDX-License-Identifier: AGPL-3.0-or-later
# The update a person without administrator rights makes: installs -BaselineMsi, upgrades to -UpgradeMsi and
# uninstalls, each as a new local standard user (not in Administrators), and fails unless every run exits 0 and
# its log says Windows Installer ran it with that user's own rights. A package that needs elevation (ALLUSERS=1,
# the no-elevation bit cleared, an old version that only an administrator may remove) fails here: a standard user
# has no administrator to elevate to, and /qn cannot show a prompt.
#
# Then the locked-down company PC: the person installed the older version while an administrator for a
# moment (Admin By Request, "Run as administrator"), so that run was elevated, and updates later as a standard
# user. The elevated install must still register per user, under the person's own account: a per-machine or
# managed registration is one only an administrator may remove, and the update's removal of the old version then
# asks for an administrator's name and password (in /qn: error 1730, "You must be an Administrator to remove this
# application"). Both scenarios also check where Windows Installer registered the older version.
#
#   ci/msi-standard-user.ps1 -BaselineMsi <older.msi> -UpgradeMsi <newer.msi> -LogDir <dir>
#
# Why a second user: the hosted runner's own account is the built-in administrator and runs every msiexec already
# elevated (its logs say "MsiRunningElevated = 1"), so the other install tests cannot see a prompt. Windows Server
# images also set the machine policy DisableMsi=1 (only administrators may install unmanaged packages), which a
# desktop does not; this script sets it to 0 first, or every run here would stop with 1625.
param(
    [Parameter(Mandatory)][string]$BaselineMsi,
    [Parameter(Mandatory)][string]$UpgradeMsi,
    [Parameter(Mandatory)][string]$LogDir,
    # Negative self-test (ci/msi-standard-user-negative.ps1): skip the standard user's own install and install the
    # older version per machine (ALLUSERS=1) while elevated, so the run must stop at the registration check.
    [switch]$PerMachineBaseline
)
$ErrorActionPreference = 'Stop'

# The line the installer service writes when it starts an elevated install. The end-of-log property summary
# ("Property(S): MsiRunningElevated = 1") is not used: the client and the service both write the log, and in a
# 22 MB log their last writes can interleave and lose the summary (run 50117915745: an elevated install, no summary).
$ElevatedLine = "PROPERTY CHANGE: Adding MsiRunningElevated property. Its value is '1'."

function Fail([string]$Message) { Write-Host "::error title=update as a standard user::$Message"; throw $Message }

$policy = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Installer'
New-Item -Force -Path $policy | Out-Null
Set-ItemProperty -Path $policy -Name DisableMsi -Value 0 -Type DWord
Start-Service seclogon

# The packages and logs go where the new user may read and write: the runner's temp folder is its own.
$work = Join-Path $env:SystemDrive 'puddle-standard-user'
New-Item -ItemType Directory -Force -Path $work | Out-Null
icacls $work /grant 'Users:(OI)(CI)M' | Out-Null
$baseline = Join-Path $work 'baseline.msi'
$upgrade = Join-Path $work 'upgrade.msi'
Copy-Item -LiteralPath $BaselineMsi -Destination $baseline
Copy-Item -LiteralPath $UpgradeMsi -Destination $upgrade
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null

$passwordText = 'Ps1!' + [guid]::NewGuid().ToString('N')
$password = ConvertTo-SecureString $passwordText -AsPlainText -Force

# A fresh name per call (at most 20 characters), so a second call in one job starts from a new profile.
function New-TestUser([string]$Prefix) {
    $name = $Prefix + [guid]::NewGuid().ToString('N').Substring(0, 8)
    New-LocalUser -Name $name -Password $password -PasswordNeverExpires -Description 'user for the MSI update test' | Out-Null
    $name
}
function Assert-StandardUser([string]$User) {
    $admins = @(Get-LocalGroupMember -Group Administrators | Where-Object { $_.Name -like "*\$User" })
    if ($admins) { Fail "$User is in Administrators; the test needs a standard user" }
}

# Where Windows Installer registered Puddle for $User: it must be per user and unmanaged, under that user's own
# SID; per machine (S-1-5-18) or managed is a registration only an administrator may remove.
function Assert-PerUserRegistration([string]$User, [string]$When) {
    $sid = (Get-LocalUser -Name $User).SID.Value
    $base = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Installer'
    $found = @()
    foreach ($sidKey in Get-ChildItem "$base\UserData" -ErrorAction SilentlyContinue) {
        foreach ($product in Get-ChildItem "$($sidKey.PSPath)\Products" -ErrorAction SilentlyContinue) {
            $properties = Get-ItemProperty "$($product.PSPath)\InstallProperties" -ErrorAction SilentlyContinue
            if (-not $properties -or $properties.DisplayName -notlike 'Puddle*') { continue }
            $context = if ($sidKey.PSChildName -eq 'S-1-5-18') { 'per machine' }
                elseif (Test-Path "$base\Managed\$($sidKey.PSChildName)\Installer\Products\$($product.PSChildName)") { 'per user, managed' }
                else { 'per user' }
            $found += [pscustomobject]@{ Sid = $sidKey.PSChildName; Context = $context; Version = $properties.DisplayVersion }
        }
    }
    $mine = @($found | Where-Object { $_.Sid -eq $sid -and $_.Context -eq 'per user' })
    $wrong = @($found | Where-Object { $_.Context -ne 'per user' })
    if ($wrong) { Fail "$When, Windows Installer registered Puddle $($wrong[0].Version) $($wrong[0].Context): only an administrator may remove it, so a standard user's update asks for an administrator's password" }
    if (-not $mine) { Fail "$When, Puddle is not registered per user under $User ($sid)" }
    Write-Host "$When, Puddle $($mine[0].Version) is registered per user under $User"
}

# Runs msiexec as $User (a fresh logon: the standard token for a standard user) and checks the exit code and the
# log's privilege lines. A wait over 15 minutes is a run that waits for something nobody can answer (a prompt),
# and fails like one.
function Invoke-AsStandardUser([string]$User, [string[]]$Arguments, [string]$Name) {
    $log = Join-Path $work "$Name.log"
    $all = $Arguments + @('/qn', '/norestart', '/l*v', "`"$log`"")
    Write-Host "msiexec $($Arguments -join ' ') as $User  (log: $(Join-Path $LogDir "$Name.log"))"
    $credential = New-Object System.Management.Automation.PSCredential("$env:COMPUTERNAME\$User", $password)
    $p = Start-Process -FilePath 'msiexec.exe' -ArgumentList $all -Credential $credential -LoadUserProfile -WorkingDirectory $work -PassThru
    $done = $p.WaitForExit(15 * 60 * 1000)
    if (Test-Path -LiteralPath $log) { Copy-Item -LiteralPath $log -Destination $LogDir }
    if (-not $done) { $p.Kill(); Fail "msiexec $($Arguments -join ' ') as a standard user still ran after 15 minutes" }
    $text = if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log -Raw -Encoding Unicode } else { '' }
    if ($p.ExitCode -ne 0) {
        $why = @($text -split "`r?`n" | Where-Object { $_ -match 'MSI_LUA|Rejecting product|Error \d{4}\.|privileges' } | Select-Object -First 5) -join ' | '
        Fail "msiexec $($Arguments -join ' ') as a standard user exited with $($p.ExitCode): $why"
    }
    if ($text -notmatch "with user privileges") { Fail "$Name.log has no 'with user privileges' line: Windows Installer did not run it as the user" }
    foreach ($bad in 'with elevated privileges', 'MsiRunningElevated = 1', $ElevatedLine, 'MSI_LUA: Elevation required') {
        if ($text.Contains($bad)) { Fail "$Name.log says '$bad': the run asked for administrator rights" }
    }
    $text
}

# msiexec as $User with the full administrator token (a scheduled task at the highest run level): the token a
# person gets from "Run as administrator" or from Admin By Request's temporary administrator rights.
function Invoke-Elevated([string]$User, [string[]]$Arguments, [string]$Name) {
    $log = Join-Path $work "$Name.log"
    $task = "puddle-msi-$Name"
    Write-Host "msiexec $($Arguments -join ' ') as $User, elevated  (log: $(Join-Path $LogDir "$Name.log"))"
    $action = New-ScheduledTaskAction -Execute 'msiexec.exe' -Argument "$($Arguments -join ' ') /qn /norestart /l*v `"$log`"" -WorkingDirectory $work
    Register-ScheduledTask -TaskName $task -Action $action -User "$env:COMPUTERNAME\$User" -Password $passwordText -RunLevel Highest | Out-Null
    try {
        Start-ScheduledTask -TaskName $task
        $deadline = (Get-Date).AddMinutes(15)
        do { Start-Sleep -Seconds 3 } while ((Get-ScheduledTask -TaskName $task).State -eq 'Running' -and (Get-Date) -lt $deadline)
        if ((Get-ScheduledTask -TaskName $task).State -eq 'Running') { Fail "msiexec $($Arguments -join ' ') elevated still ran after 15 minutes" }
        $code = (Get-ScheduledTaskInfo -TaskName $task).LastTaskResult
    } finally {
        Unregister-ScheduledTask -TaskName $task -Confirm:$false
        if (Test-Path -LiteralPath $log) { Copy-Item -LiteralPath $log -Destination $LogDir }
    }
    if ($code -ne 0) { Fail "msiexec $($Arguments -join ' ') elevated exited with $code" }
    $text = Get-Content -LiteralPath $log -Raw -Encoding Unicode
    if (-not $text.Contains($ElevatedLine)) { Fail "$Name.log has no '$ElevatedLine': the install was not elevated, so this scenario tested nothing" }
}

function Assert-UnelevatedRemoval([string]$Text) {
    # The old version's removal is a nested run inside the upgrade; it must have happened, and without elevation.
    if ($Text -notmatch 'Doing action: RemoveExistingProducts') { Fail 'the upgrade log has no RemoveExistingProducts: the old version was not removed' }
    if ($Text -notmatch 'Nested installation UAC elevation tracks that of parent \(is not elevated\)') {
        Fail 'the upgrade log has no unelevated removal of the old version (no "Nested installation UAC elevation tracks that of parent (is not elevated)" line)'
    }
}

if (-not $PerMachineBaseline) {
    $user = New-TestUser 'puddle-std-'
    Assert-StandardUser $user
    Invoke-AsStandardUser $user @('/i', "`"$baseline`"") 'standard-user-baseline-install' | Out-Null
    Assert-PerUserRegistration $user 'after the standard user installed the older version'
    Assert-UnelevatedRemoval (Invoke-AsStandardUser $user @('/i', "`"$upgrade`"") 'standard-user-upgrade')
    Invoke-AsStandardUser $user @('/x', "`"$upgrade`"") 'standard-user-uninstall' | Out-Null
    Write-Host "update as a standard user: install, upgrade (old version removed without elevation) and uninstall passed"
}

$user = New-TestUser 'puddle-abr-'
Add-LocalGroupMember -Group Administrators -Member $user
$baselineArguments = @('/i', "`"$baseline`"")
if ($PerMachineBaseline) { $baselineArguments += 'ALLUSERS=1' }
Invoke-Elevated $user $baselineArguments 'elevated-baseline-install'
Assert-PerUserRegistration $user 'after the elevated install of the older version'
Remove-LocalGroupMember -Group Administrators -Member $user
Assert-StandardUser $user
Assert-UnelevatedRemoval (Invoke-AsStandardUser $user @('/i', "`"$upgrade`"") 'after-elevated-install-upgrade')
Invoke-AsStandardUser $user @('/x', "`"$upgrade`"") 'after-elevated-install-uninstall' | Out-Null
Write-Host "update as a standard user after an elevated install of the older version (temporary administrator rights): passed"
