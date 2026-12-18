# SPDX-License-Identifier: AGPL-3.0-or-later
# A per-machine Puddle (ALLUSERS=1) is installed, and a standard user runs the new per-user MSI: it must stop at
# once with the one sentence of main.wxs (PuddleMachine) and change nothing, instead of going on to Windows
# Installer's error 1310 or a request for an administrator's password. The older version is installed
# elevated per machine (the hosted runner's own account is an administrator), the new one is run as a fresh local
# standard user, and the old version is removed again at the end.
#
#   ci/msi-per-machine-stop.ps1 -BaselineMsi <older.msi> -UpgradeMsi <newer.msi> -LogDir <dir>
param(
    [Parameter(Mandatory)][string]$BaselineMsi,
    [Parameter(Mandatory)][string]$UpgradeMsi,
    [Parameter(Mandatory)][string]$LogDir
)
$ErrorActionPreference = 'Stop'

function Fail([string]$Message) { Write-Host "::error title=per-machine stop::$Message"; throw $Message }

# main.wxs, PuddleMachine: the text of the stop, kept in step with it.
$Sentence = 'Puddle is already installed for every user of this computer, and only an administrator can remove that copy. Ask an administrator to remove Puddle once (Settings, Apps), then run this installer again.'

$policy = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Installer'
New-Item -Force -Path $policy | Out-Null
Set-ItemProperty -Path $policy -Name DisableMsi -Value 0 -Type DWord
Start-Service seclogon

$work = Join-Path $env:SystemDrive 'puddle-machine-stop'
New-Item -ItemType Directory -Force -Path $work | Out-Null
icacls $work /grant 'Users:(OI)(CI)M' | Out-Null
$baseline = Join-Path $work 'baseline.msi'
$upgrade = Join-Path $work 'upgrade.msi'
Copy-Item -LiteralPath $BaselineMsi -Destination $baseline
Copy-Item -LiteralPath $UpgradeMsi -Destination $upgrade
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null

# Puddle's per-machine registrations: the product's InstallProperties under the SYSTEM account's UserData.
function Get-MachinePuddle {
    $root = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\UserData\S-1-5-18\Products'
    @(Get-ChildItem $root -ErrorAction SilentlyContinue | ForEach-Object {
        Get-ItemProperty "$($_.PSPath)\InstallProperties" -ErrorAction SilentlyContinue
    } | Where-Object { $_ -and $_.DisplayName -like 'Puddle*' })
}

$passwordText = 'Ps1!' + [guid]::NewGuid().ToString('N')
$password = ConvertTo-SecureString $passwordText -AsPlainText -Force
$user = 'puddle-pm-' + [guid]::NewGuid().ToString('N').Substring(0, 8)

try {
    # An earlier step that failed half-way can leave Puddle registered per machine (the guard's self-test removes its
    # copy with msiexec /x, which can remove a leftover per-user copy instead). From v0.3.0 on, the older MSI's own scan then
    # stops the install below with 1603, which would hide that step's failure behind this one.
    $left = Get-MachinePuddle
    if ($left) { Fail "Puddle $($left[0].DisplayVersion) is already registered per machine before this step: an earlier step left it (see that step's failure)" }
    $log = Join-Path $work 'per-machine-baseline-install.log'
    $p = Start-Process msiexec.exe -ArgumentList '/i', "`"$baseline`"", 'ALLUSERS=1', '/qn', '/norestart', '/l*v', "`"$log`"" -Wait -PassThru
    Copy-Item -LiteralPath $log -Destination $LogDir -ErrorAction SilentlyContinue
    if ($p.ExitCode -ne 0) { Fail "the elevated per-machine install of the older version exited with $($p.ExitCode)" }
    $before = Get-MachinePuddle
    if (-not $before) { Fail 'the older version is not registered per machine after ALLUSERS=1: the test has no per-machine baseline' }
    Write-Host "per-machine baseline: Puddle $($before[0].DisplayVersion) registered under S-1-5-18"
    # The evidence for the scan's key: every UpgradeCodes key that has a value, with the product it names.
    foreach ($key in Get-ChildItem 'HKLM:\SOFTWARE\Classes\Installer\UpgradeCodes' -ErrorAction SilentlyContinue) {
        $names = @($key.GetValueNames())
        if ($names) { Write-Host "UpgradeCodes\$($key.PSChildName): $($names -join ', ')" }
    }

    New-LocalUser -Name $user -Password $password -PasswordNeverExpires -Description 'user for the MSI per-machine stop test' | Out-Null
    if (@(Get-LocalGroupMember -Group Administrators | Where-Object { $_.Name -like "*\$user" })) { Fail "$user is in Administrators" }

    $log = Join-Path $work 'standard-user-install-over-per-machine.log'
    $credential = New-Object System.Management.Automation.PSCredential("$env:COMPUTERNAME\$user", $password)
    $arguments = @('/i', "`"$upgrade`"", '/qn', '/norestart', '/l*v', "`"$log`"")
    Write-Host "msiexec $($arguments -join ' ') as $user  (log: $(Join-Path $LogDir 'standard-user-install-over-per-machine.log'))"
    $run = Start-Process -FilePath 'msiexec.exe' -ArgumentList $arguments -Credential $credential -LoadUserProfile -WorkingDirectory $work -PassThru
    $done = $run.WaitForExit(10 * 60 * 1000)
    Copy-Item -LiteralPath $log -Destination $LogDir -ErrorAction SilentlyContinue
    if (-not $done) { $run.Kill(); Fail 'the new MSI still ran after 10 minutes: it waits for something nobody can answer' }
    $text = if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log -Raw -Encoding Unicode } else { '' }

    if ($run.ExitCode -eq 0) { Fail 'the new MSI exited 0 over a per-machine Puddle: it did not stop' }
    if (-not $text.Contains($Sentence)) {
        $why = @($text -split "`r?`n" | Where-Object { $_ -match 'Error \d{4}\.|MSI_LUA|PUDDLE_MACHINE_INSTALL|PuddleMachine' } | Select-Object -First 6) -join ' | '
        Fail "the new MSI exited $($run.ExitCode) but its log does not hold the stop sentence; relevant lines: $why"
    }
    if ($text -match 'Error 1310|Error 1730|MSI_LUA: Credential Request') { Fail 'the log shows a Windows error 1310 or 1730 or a credential request: the stop came too late' }
    # Nothing changed: the scan runs before InstallInitialize, so no script was built and no file was copied.
    if ($text -match 'Doing action: InstallInitialize|Doing action: InstallFiles|Doing action: RemoveExistingProducts') { Fail 'the log shows the install went past the stop (InstallInitialize, InstallFiles or RemoveExistingProducts ran)' }
    $profileDir = Join-Path (Split-Path -Parent $env:USERPROFILE) "$user\AppData\Local\Programs\Puddle"
    if (Test-Path -LiteralPath $profileDir) { Fail "$profileDir exists: the new MSI installed files" }
    $after = Get-MachinePuddle
    if (-not $after -or $after[0].DisplayVersion -ne $before[0].DisplayVersion) { Fail 'the per-machine Puddle changed' }
    Write-Host "per-machine stop: the new MSI exited $($run.ExitCode) with the sentence, ran no install action and left Puddle $($after[0].DisplayVersion) as it was"
} finally {
    # The runner is an administrator: remove the per-machine install and the user, whatever happened.
    if (Test-Path -LiteralPath $baseline) { Start-Process msiexec.exe -ArgumentList '/x', "`"$baseline`"", '/qn', '/norestart' -Wait | Out-Null }
    if (Get-LocalUser -Name $user -ErrorAction SilentlyContinue) { Remove-LocalUser -Name $user }
}
