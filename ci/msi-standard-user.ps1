# SPDX-License-Identifier: AGPL-3.0-or-later
# The update a person without administrator rights makes: installs -BaselineMsi, upgrades to -UpgradeMsi and
# uninstalls, each as a new local standard user (not in Administrators), and fails unless every run exits 0 and
# its log says Windows Installer ran it with that user's own rights. A package that needs elevation (ALLUSERS=1,
# the no-elevation bit cleared, an old version that only an administrator may remove) fails here: a standard user
# has no administrator to elevate to, and /qn cannot show a prompt.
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
    [Parameter(Mandatory)][string]$LogDir
)
$ErrorActionPreference = 'Stop'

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

# A fresh name per call (at most 20 characters), so a second call in one job starts from a new profile.
$user = 'puddle-std-' + [guid]::NewGuid().ToString('N').Substring(0, 8)
$password = ConvertTo-SecureString ('Ps1!' + [guid]::NewGuid().ToString('N')) -AsPlainText -Force
New-LocalUser -Name $user -Password $password -PasswordNeverExpires -Description 'standard user for the MSI update test' | Out-Null
$admins = @(Get-LocalGroupMember -Group Administrators | Where-Object { $_.Name -like "*\$user" })
if ($admins) { Fail "$user is in Administrators; the test needs a standard user" }
$credential = New-Object System.Management.Automation.PSCredential("$env:COMPUTERNAME\$user", $password)

# Runs msiexec as the standard user and checks the exit code and the log's privilege lines. A wait over 15 minutes
# is a run that waits for something nobody can answer (a prompt), and fails like one.
function Invoke-AsStandardUser([string[]]$Arguments, [string]$Name) {
    $log = Join-Path $work "$Name.log"
    $all = $Arguments + @('/qn', '/norestart', '/l*v', "`"$log`"")
    Write-Host "msiexec $($Arguments -join ' ') as $user  (log: $(Join-Path $LogDir "$Name.log"))"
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
    foreach ($bad in 'with elevated privileges', 'MsiRunningElevated = 1', 'MSI_LUA: Elevation required') {
        if ($text.Contains($bad)) { Fail "$Name.log says '$bad': the run asked for administrator rights" }
    }
    $text
}

Invoke-AsStandardUser @('/i', "`"$baseline`"") 'standard-user-baseline-install' | Out-Null
$text = Invoke-AsStandardUser @('/i', "`"$upgrade`"") 'standard-user-upgrade'
# The old version's removal is a nested run inside the upgrade; it must have happened, and without elevation.
if ($text -notmatch 'Doing action: RemoveExistingProducts') { Fail 'the upgrade log has no RemoveExistingProducts: the old version was not removed' }
if ($text -notmatch 'Nested installation UAC elevation tracks that of parent \(is not elevated\)') {
    Fail 'the upgrade log has no unelevated removal of the old version (no "Nested installation UAC elevation tracks that of parent (is not elevated)" line)'
}
Invoke-AsStandardUser @('/x', "`"$upgrade`"") 'standard-user-uninstall' | Out-Null
Write-Host "update as a standard user: install, upgrade (old version removed without elevation) and uninstall passed"
