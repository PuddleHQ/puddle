# Probe (T-3511, never lands): which install context of the old version, or which Installer policy, makes a
# standard user's update ask for administrator rights at the removal of the old version.
#   ci/update-context-probe.ps1 -Case <name> -OldMsi <v0.2.1.msi> -NewMsi <develop.msi> -Out <dir>
param(
    [Parameter(Mandatory)][string]$Case,
    [Parameter(Mandatory)][string]$OldMsi,
    [Parameter(Mandatory)][string]$NewMsi,
    [Parameter(Mandatory)][string]$Out
)
$ErrorActionPreference = 'Stop'
$work = 'C:\probe'
New-Item -ItemType Directory -Force -Path $work, $Out | Out-Null
icacls $work /grant 'Everyone:(OI)(CI)M' | Out-Null
Copy-Item -LiteralPath $OldMsi (Join-Path $work 'old.msi')
Copy-Item -LiteralPath $NewMsi (Join-Path $work 'new.msi')
$old = Join-Path $work 'old.msi'; $new = Join-Path $work 'new.msi'
Start-Service seclogon
$policy = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Installer'
New-Item -Force -Path $policy | Out-Null
Set-ItemProperty -Path $policy -Name DisableMsi -Value 0 -Type DWord
$summary = [System.Collections.Generic.List[string]]::new()

function Note([string]$s) { Write-Host "## $s"; $summary.Add($s) }
function Reset-Msiserver { Stop-Service msiserver -Force -ErrorAction SilentlyContinue }

$pw = 'Pw1!' + [guid]::NewGuid().ToString('N').Substring(0, 16)
$sec = ConvertTo-SecureString $pw -AsPlainText -Force
function New-User([string]$name, [switch]$Admin) {
    New-LocalUser -Name $name -Password $sec -PasswordNeverExpires | Out-Null
    if ($Admin) { Add-LocalGroupMember -Group Administrators -Member $name }
}
function Sid([string]$name) { (Get-LocalUser -Name $name).SID.Value }

# The log lines that say how Windows Installer ran and why it refused.
$pattern = 'MSI_LUA|with user privileges|with elevated privileges|MsiRunningElevated|Privileged =|AdminUser =|UserSID =|Rejecting product|must be an Administrator|Error \d{4}|forbidden|system policy|Return value 3|Installation success or error status|Nested installation|FindRelatedProducts: Found|current install is|Skipping|managed|AlwaysInstallElevated|DisableUserInstalls|Machine policy value|User policy value|1625|1730|elevat'

function Show-Log([string]$log) {
    if (-not (Test-Path -LiteralPath $log)) { Write-Host "   (no log)"; return }
    Copy-Item -LiteralPath $log -Destination $Out
    Select-String -LiteralPath $log -Encoding Unicode -Pattern $pattern | Select-Object -First 80 | ForEach-Object { Write-Host "   $($_.Line)" }
}

# msiexec as $user with a fresh logon (the standard token for a standard user, the UAC-filtered one for an admin).
function Msi-As([string]$user, [string]$verb, [string]$pkg, [string]$name, [string[]]$extra = @()) {
    $log = Join-Path $work "$Case-$name.log"
    $cred = New-Object System.Management.Automation.PSCredential("$env:COMPUTERNAME\$user", $sec)
    $argv = @($verb, "`"$pkg`"") + $extra + @('/qn', '/norestart', '/l*v', "`"$log`"")
    $p = Start-Process -FilePath msiexec.exe -ArgumentList $argv -Credential $cred -LoadUserProfile -WorkingDirectory $work -PassThru
    $code = if ($p.WaitForExit(900000)) { $p.ExitCode } else { $p.Kill(); 'TIMEOUT' }
    Note "$name : $user (logon token) msiexec $verb $(Split-Path -Leaf $pkg) $($extra -join ' ') -> exit $code"
    Show-Log $log
    $code
}

# msiexec as $user with the FULL (elevated) token: a scheduled task with RunLevel Highest, the token a person gets
# from "Run as administrator" or a temporary admin grant (Admin By Request).
function Msi-Elevated([string]$user, [string]$verb, [string]$pkg, [string]$name) {
    $log = Join-Path $work "$Case-$name.log"
    $task = "probe-$name"
    $action = New-ScheduledTaskAction -Execute 'msiexec.exe' -Argument "$verb `"$pkg`" /qn /norestart /l*v `"$log`"" -WorkingDirectory $work
    Register-ScheduledTask -TaskName $task -Action $action -User "$env:COMPUTERNAME\$user" -Password $pw -RunLevel Highest | Out-Null
    Start-ScheduledTask -TaskName $task
    $deadline = (Get-Date).AddMinutes(15)
    do { Start-Sleep 3; $t = Get-ScheduledTask -TaskName $task } while ($t.State -eq 'Running' -and (Get-Date) -lt $deadline)
    Start-Sleep 2
    $code = (Get-ScheduledTaskInfo -TaskName $task).LastTaskResult
    Unregister-ScheduledTask -TaskName $task -Confirm:$false
    Note "$name : $user (ELEVATED token, task RunLevel Highest) msiexec $verb $(Split-Path -Leaf $pkg) -> exit $code"
    Show-Log $log
    $code
}

# Every Puddle Windows Installer knows of, in every user's context (needs the runner's admin rights).
function Show-Context([string]$when) {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $ctxName = @{ 1 = 'per-user-MANAGED'; 2 = 'per-user-unmanaged'; 4 = 'per-machine' }
    $found = @()
    foreach ($p in $installer.ProductsEx('', 's-1-1-0', 7)) {
        $name = try { $p.InstallProperty('ProductName') } catch { '' }
        if ($name -notlike 'Puddle*') { continue }
        $ver = try { $p.InstallProperty('VersionString') } catch { '?' }
        $loc = try { $p.InstallProperty('InstallLocation') } catch { '?' }
        $user = try { (New-Object System.Security.Principal.SecurityIdentifier($p.UserSid)).Translate([System.Security.Principal.NTAccount]).Value } catch { $p.UserSid }
        $found += "$($p.ProductCode) $ver $($ctxName[[int]$p.Context]) user=$user at $loc"
    }
    if (-not $found) { $found = @('none') }
    Note "context $when : $($found -join ' ; ')"
    $managed = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\Managed'
    if (Test-Path $managed) {
        Get-ChildItem $managed -Recurse -ErrorAction SilentlyContinue | Where-Object { $_.PSChildName -match '^[0-9A-F]{32}$' } |
            ForEach-Object { Write-Host "   managed key: $($_.Name)" }
    }
}

function Set-Policy([string]$name, $value) {
    if ($null -eq $value) { Remove-ItemProperty -Path $policy -Name $name -ErrorAction SilentlyContinue }
    else { Set-ItemProperty -Path $policy -Name $name -Value $value -Type DWord }
    Reset-Msiserver
    Note "machine policy $name = $value"
}
# AlwaysInstallElevated takes effect only when set in both HKLM and the user's HKCU policy key.
function Set-UserAie([string]$user, [int]$value) {
    $cred = New-Object System.Management.Automation.PSCredential("$env:COMPUTERNAME\$user", $sec)
    $p = Start-Process reg.exe -ArgumentList @('add', 'HKCU\SOFTWARE\Policies\Microsoft\Windows\Installer', '/v', 'AlwaysInstallElevated', '/t', 'REG_DWORD', '/d', "$value", '/f') -Credential $cred -LoadUserProfile -WorkingDirectory $work -PassThru -Wait
    Note "user policy AlwaysInstallElevated = $value for $user (reg exit $($p.ExitCode))"
}

function Snapshot-Hklm([string]$file) {
    reg.exe export HKLM\SOFTWARE $file /y | Out-Null
}

switch ($Case) {
    'control' {
        # A standard user installs and updates; plus every HKLM\SOFTWARE key the two runs add (H3).
        New-User pstd
        Snapshot-Hklm "$work\before.reg"
        Msi-As pstd '/i' $old 'install-old' | Out-Null
        Snapshot-Hklm "$work\after-install.reg"
        Show-Context 'after the install'
        Msi-As pstd '/i' $new 'update' | Out-Null
        Snapshot-Hklm "$work\after-update.reg"
        Show-Context 'after the update'
        $a = Get-Content "$work\before.reg" -Encoding Unicode | Where-Object { $_ -like '`[*' }
        foreach ($f in 'after-install', 'after-update') {
            $b = Get-Content "$work\$f.reg" -Encoding Unicode | Where-Object { $_ -like '`[*' }
            $added = Compare-Object $a $b | Where-Object SideIndicator -eq '=>' | ForEach-Object InputObject
            $added | Set-Content "$Out\hklm-keys-added-$f.txt"
            Note "HKLM\SOFTWARE keys added by $f : $(@($added).Count) (list in hklm-keys-added-$f.txt)"
            $added | Where-Object { $_ -notmatch 'Installer\\UserData|Installer\\Folders|Installer\\Managed|\\Microsoft\\Windows\\CurrentVersion\\Installer\\' } | Select-Object -First 40 | ForEach-Object { Write-Host "   other: $_" }
        }
        Get-ChildItem C:\ProgramData -Recurse -ErrorAction SilentlyContinue | Where-Object { $_.FullName -match 'puddle' } | Select-Object -First 20 | ForEach-Object { Note "ProgramData item: $($_.FullName)" }
        Get-ChildItem C:\Windows\Installer -Filter *.msi | ForEach-Object { Write-Host "   cached package (machine folder, written by the msiserver service): $($_.Name) $($_.Length)" }
    }
    'elevated-then-demoted' {
        # Admin By Request model: the person is an admin for the first install (elevated), then a standard user again.
        New-User pabr -Admin
        Msi-Elevated pabr '/i' $old 'install-old-elevated' | Out-Null
        Show-Context 'after the elevated install'
        Remove-LocalGroupMember -Group Administrators -Member pabr
        Note 'pabr removed from Administrators (temporary admin over)'
        Msi-As pabr '/i' $new 'update-as-standard' | Out-Null
        Show-Context 'after the update'
        Msi-As pabr '/x' $old 'uninstall-old-as-standard' | Out-Null
        Show-Context 'after the direct uninstall attempt'
    }
    'elevated-still-admin' {
        # The same elevated install, then an update from the admin's filtered (non-elevated) token: UAC would ask consent.
        New-User padm -Admin
        Msi-Elevated padm '/i' $old 'install-old-elevated' | Out-Null
        Show-Context 'after the elevated install'
        Msi-As padm '/i' $new 'update-filtered-admin' | Out-Null
        Show-Context 'after the update'
    }
    'filtered-admin-then-demoted' {
        # Control for the case above: an admin installs WITHOUT elevation, then is a standard user.
        New-User pfil -Admin
        Msi-As pfil '/i' $old 'install-old-filtered' | Out-Null
        Show-Context 'after the install'
        Remove-LocalGroupMember -Group Administrators -Member pfil
        Note 'pfil removed from Administrators'
        Msi-As pfil '/i' $new 'update-as-standard' | Out-Null
        Show-Context 'after the update'
    }
    'other-admin' {
        # Another admin (IT, or "run as" with an admin's credentials) installed it elevated; the person updates.
        New-User pit -Admin
        New-User pstd
        Msi-Elevated pit '/i' $old 'install-old-by-it-admin' | Out-Null
        Show-Context 'after the IT admin install'
        Msi-As pstd '/i' $new 'update-as-person' | Out-Null
        Show-Context 'after the update'
        Msi-Elevated pit '/i' $new 'update-by-it-admin-elevated' | Out-Null
        Show-Context 'after the IT admin update'
    }
    'policy-disablemsi' {
        New-User pstd
        Msi-As pstd '/i' $old 'install-old' | Out-Null
        Set-Policy DisableMsi 1
        Msi-As pstd '/i' $new 'update-disablemsi-1' | Out-Null
        Set-Policy DisableMsi 2
        Msi-As pstd '/i' $new 'update-disablemsi-2' | Out-Null
        Show-Context 'after both'
    }
    'policy-disableuserinstalls' {
        New-User pstd
        Msi-As pstd '/i' $old 'install-old' | Out-Null
        Set-Policy DisableUserInstalls 1
        Msi-As pstd '/i' $new 'update-disableuserinstalls-1' | Out-Null
        Show-Context 'after the update'
        Set-Policy DisableUserInstalls $null
        New-User pstd2
        Set-Policy DisableUserInstalls 1
        Msi-As pstd2 '/i' $old 'fresh-install-disableuserinstalls-1' | Out-Null
        Show-Context 'after the fresh install'
    }
    'policy-aie-on-install' {
        # AlwaysInstallElevated set (HKLM + HKCU) when the old version went in, cleared before the update.
        New-User paie
        Set-Policy AlwaysInstallElevated 1
        Set-UserAie paie 1
        Msi-As paie '/i' $old 'install-old-aie' | Out-Null
        Show-Context 'after the install under AlwaysInstallElevated'
        Set-Policy AlwaysInstallElevated $null
        Set-UserAie paie 0
        Msi-As paie '/i' $new 'update-no-aie' | Out-Null
        Show-Context 'after the update'
    }
    'policy-aie-both' {
        New-User paie
        Set-Policy AlwaysInstallElevated 1
        Set-UserAie paie 1
        Msi-As paie '/i' $old 'install-old-aie' | Out-Null
        Msi-As paie '/i' $new 'update-aie' | Out-Null
        Show-Context 'after the update'
    }
    'policy-disablerollback' {
        New-User pstd
        Msi-As pstd '/i' $old 'install-old' | Out-Null
        Set-Policy DisableRollback 1
        Msi-As pstd '/i' $new 'update-disablerollback' | Out-Null
    }
    default { throw "unknown case $Case" }
}
$summary | Set-Content (Join-Path $Out "summary-$Case.txt")
Write-Host '==== summary'
$summary | ForEach-Object { Write-Host $_ }
