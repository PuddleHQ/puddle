# SPDX-License-Identifier: AGPL-3.0-or-later
# Installs Puddle's MSI on a clean Windows machine the way a user would (per user, silent), starts
# the installed program, runs the system check against the installed runtime, upgrades it with a
# newer MSI, and uninstalls it, checking at each step what the installer promises:
#   - the install is per user (the MSI says no elevation is needed; the files go under
#     %LOCALAPPDATA%\Programs\Puddle; nothing under Program Files; one Uninstall entry);
#   - the program, the CLI, the runtime folder (msb, firmware, guest agent, code-server) and the
#     licences are where the program looks for them;
#   - the installed program starts, answers its API, and its system check finds the runtime; the
#     CLI's `doctor --json` agrees;
#   - an upgrade over the older MSI keeps what the first run wrote in the data folder;
#   - the "Start Puddle when I sign in" switch writes the sign-in entry (the current user's Run key)
#     for the installed program, and the switch off removes it; the entry survives an upgrade, and the uninstall removes it, so no sign-in starts a program that is gone;
#   - the installed program boots a real virtual machine: the system check's test boot passes within
#     30 s, and a workspace made over the API from the stock image runs a command, stops and is
#     deleted (create to running within 180 s, the first image pull included), leaving no runtime
#     process behind; where the machine has no usable hypervisor this is a named skip, and a
#     failure on a pull request (the policy of the vm-windows workflow);
#   - uninstalling removes the install folder, the Start menu entry and the registry keys, and
#     leaves no file outside Puddle's own data folders (listed below).
# With -BaselineMsi it tests instead the upgrade a user makes: from an older build (the last
# release, ci/fetch-baseline-msi.sh) to this one, with a workspace that holds files:
#   - the older build makes a workspace from the stock image and writes files to its volume, and
#     the workspace is stopped, as a user leaves it before an upgrade;
#   - after the upgrade the newer build lists the workspace under its id and name, its system check
#     passes against the older runtime's data (msb's home included), the workspace starts, and its
#     files are there byte for byte, read through the newer runtime;
#   - the older build also holds what a user builds up (crates/puddle-app/e2e/upgrade-state.mjs): a global allow
#     rule, a workspace deny rule, a pending request, an environment variable and a secret, three settings, an
#     identity and a file in the workspace folder, and every GET of the playbook is dumped; after the quit and the upgrade
#     every dump is equal, the build is not older, the guest sees the variable, the stand-in and the file, approving
#     the kept request lets the guest's retry return 200, the editor's server answers, and each main screen loads
#     with no error alert;
#   - the workspace is deleted and the newer build uninstalled.
# The steps before the upgrade drive the older build's API, so they use only the calls both have.
#   - with -UpgradeMsi, an upgrade while the program runs, and again with a workspace running, is
#     refused (the old install byte for byte as it was, nothing queued for a restart, the message
#     in the log); once Puddle is quit the upgrade goes through.
#   - the first install is made the way a person makes it, with the installer's own dialogs, driven
#     through UI Automation: each dialog's text is logged (msi-install-dialogs.log), none has a raw
#     "[1]" placeholder, and the whole install ends in under 60 s; the Start menu shortcut exists, targets
#     puddle-app.exe and opens a window on "Welcome to Puddle"; an interactive upgrade while the program
#     runs shows the refusal in a dialog that UI Automation reads; a launch with --at-login (the command
#     of the sign-in entry) has a tray icon and no visible window; an uninstall with a stopped workspace
#     that holds files keeps the data folder and the volume, and a reinstall lists the same workspace id
#     with its files byte for byte.
# Usage: pwsh ci/msi-install-test.ps1 -Msi <first.msi> [-UpgradeMsi <newer.msi>] [-LogDir <dir>] [-PlantFootprint <breakage>]
# -PlantFootprint (no-shortcut, wrong-shortcut-target, visible-at-login, data-lost, slow-install, no-refusal, kill-skipped)
# makes one of those footprint checks see the breakage it guards against; the run must then fail (the msi
# workflow's dispatch input plant_footprint runs it so and expects the failure).
#        pwsh ci/msi-install-test.ps1 -BaselineMsi <older.msi> -UpgradeMsi <newer.msi> [-LogDir <dir>] [-PlantBreakage drop-table|empty-env|empty-pending|route-throws]
# -PlantBreakage damages the older build's data after its quit, as a broken migration would; the run must then
# fail (the msi workflow's dispatch input plant_breakage runs it so and expects the failure).
#        pwsh ci/msi-install-test.ps1 -SelfTest      (the helpers' own checks; needs no MSI)
# Without -UpgradeMsi the upgrade step is skipped and the first MSI is the one uninstalled.
# Where the machine has no usable hypervisor, a failing `virtualization` or `hypervisor` check is
# reported but does not fail the test (it says nothing about the installer), the boot steps are
# skipped and say so (with -BaselineMsi that is the whole test); every other failing check fails.
[CmdletBinding(DefaultParameterSetName = 'Run')]
param(
    [Parameter(Mandatory = $true, ParameterSetName = 'Run')][string]$Msi,
    [Parameter(Mandatory = $true, ParameterSetName = 'CrossVersion')][string]$BaselineMsi,
    [Parameter(ParameterSetName = 'Run')]
    [Parameter(Mandatory = $true, ParameterSetName = 'CrossVersion')][string]$UpgradeMsi = '',
    [Parameter(ParameterSetName = 'Run')]
    [Parameter(ParameterSetName = 'CrossVersion')][string]$LogDir = $(if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { $env:TEMP }),
    [Parameter(ParameterSetName = 'CrossVersion')][ValidateSet('', 'drop-table', 'empty-env', 'empty-pending', 'route-throws')][string]$PlantBreakage = '',
    [Parameter(ParameterSetName = 'Run')][ValidateSet('', 'no-shortcut', 'wrong-shortcut-target', 'visible-at-login', 'data-lost', 'slow-install', 'no-refusal', 'kill-skipped')][string]$PlantFootprint = '',
    [Parameter(Mandatory = $true, ParameterSetName = 'SelfTest')][switch]$SelfTest
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$ProductName = 'Puddle'
$InstallDir = Join-Path $env:LOCALAPPDATA "Programs\$ProductName"
# Puddle's own data (the store, the API connection file, msb's home) and the shell's per-user
# state under its application identifier (the WebView2 profile, the window position). The
# uninstaller leaves these on purpose: they are the user's data and settings.
$DataDir = Join-Path $env:LOCALAPPDATA 'puddle'
$AllowedLeftovers = @('puddle', 'be.tijsvankampen.puddle')
function Step([string]$Message) { Write-Host "==> $Message"; if ($env:MSI_PHASE_FILE) { "$([DateTime]::UtcNow.ToString('HH:mm:ss')) $Message" | Add-Content -LiteralPath $env:MSI_PHASE_FILE } }
function Fail([string]$Message) { throw "msi-install-test: $Message" }
function Expect([bool]$Condition, [string]$Message) { if (-not $Condition) { Fail $Message } }

# Top-level names of the folders an installer could drop something into, plus the full listing of
# the per-user programs and Start menu folders, plus the Puddle registry keys.
function Get-Footprint {
    $lines = New-Object System.Collections.Generic.List[string]
    $startMenu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
    $shallow = @($env:LOCALAPPDATA, $env:APPDATA, $env:USERPROFILE, $env:ProgramFiles, ${env:ProgramFiles(x86)},
        $env:ProgramData, [Environment]::GetFolderPath('Desktop'))
    foreach ($root in $shallow | Where-Object { $_ -and (Test-Path -LiteralPath $_) }) {
        Get-ChildItem -LiteralPath $root -Force -ErrorAction SilentlyContinue |
            ForEach-Object { $lines.Add("top $($_.FullName)") }
    }
    foreach ($root in @((Join-Path $env:LOCALAPPDATA 'Programs'), $startMenu)) {
        if (Test-Path -LiteralPath $root) {
            Get-ChildItem -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue |
                ForEach-Object { $lines.Add("deep $($_.FullName)") }
        }
    }
    foreach ($key in @('HKCU:\Software\Puddle', 'HKLM:\Software\Puddle')) {
        if (Test-Path -LiteralPath $key) { $lines.Add("reg $key") }
    }
    $lines | Sort-Object -Unique
}

function Get-UninstallEntries {
    $views = @(
        'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall',
        'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall',
        'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall')
    foreach ($view in $views) {
        if (-not (Test-Path -LiteralPath $view)) { continue }
        Get-ChildItem -LiteralPath $view | ForEach-Object {
            $p = Get-ItemProperty -LiteralPath $_.PSPath
            if ($p.PSObject.Properties['DisplayName'] -and $p.DisplayName -eq $ProductName) {
                [pscustomobject]@{ Hive = $view.Substring(0, 4); Version = $p.DisplayVersion; Key = $_.PSPath }
            }
        }
    }
}

# Is the MSI marked "no elevation needed" (summary information word count, bit 8) and does it
# set no ALLUSERS value (which would make it per machine)?
function Test-PerUserPackage([string]$Path) {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $db = $installer.GetType().InvokeMember('OpenDatabase', 'InvokeMethod', $null, $installer, @((Resolve-Path $Path).Path, 0))
    $summary = $db.GetType().InvokeMember('SummaryInformation', 'GetProperty', $null, $db, @(0))
    $words = $summary.GetType().InvokeMember('Property', 'GetProperty', $null, $summary, @(15))
    $view = $db.GetType().InvokeMember('OpenView', 'InvokeMethod', $null, $db, @("SELECT Value FROM Property WHERE Property='ALLUSERS'"))
    $view.GetType().InvokeMember('Execute', 'InvokeMethod', $null, $view, $null) | Out-Null
    $row = $view.GetType().InvokeMember('Fetch', 'InvokeMethod', $null, $view, $null)
    $allUsers = $null -ne $row
    $view.GetType().InvokeMember('Close', 'InvokeMethod', $null, $view, $null) | Out-Null
    return ((($words -band 8) -eq 8) -and -not $allUsers)
}

# The rows of the MSI's ActionText table that still hold a raw placeholder such as "[1]" in the
# text or the template of the "Installing" page (Windows Installer fills those per item; WixUI's
# templates showed "File: [1], Directory: [9], Size: [6]" as written). Each row is named
# "Action: text | template".
function Find-PlaceholderRows($Rows) {
    foreach ($row in $Rows) {
        # A template holds fields by design ("Moving the file [1] to [9]", shown behind Show details); what
        # marks the stock one is the "Name: [1]" shape.
        if (("$($row.Description)" -match '\[[0-9A-Za-z_%#!$]*\]') -or ("$($row.Template)" -match '^\s*\w+:\s*\[')) {
            "$($row.Action): $($row.Description) | $($row.Template)"
        }
    }
}

# The actions this installer runs whose built-in text carries a per-item placeholder. Each needs its
# own plain text in the package (crates/puddle-app/wix/main.wxs), or Windows Installer shows its
# built-in "Folder: [1]" style text for it.
$ActionsWithText = @('InstallFiles', 'CreateFolders', 'RemoveFolders', 'RemoveFiles', 'CreateShortcuts', 'RemoveShortcuts',
    'WriteRegistryValues', 'RemoveRegistryValues', 'RegisterUser', 'RegisterProduct', 'PublishProduct', 'PublishFeatures', 'UnpublishFeatures',
    'RemoveExistingProducts', 'ProcessComponents', 'FindRelatedProducts', 'AppSearch', 'MigrateFeatureStates', 'RollbackCleanup',
    'InstallAdminPackage', 'InstallValidate')

# The actions that handle one item at a time and carry a template for the Show details line.
$ActionsWithTemplate = @('InstallFiles', 'CreateFolders', 'RemoveFolders', 'RemoveFiles', 'CreateShortcuts', 'RemoveShortcuts')

# The actions of $ActionsWithText that have no row, those of $ActionsWithTemplate with no template, then every
# row with a raw placeholder.
function Find-InstallerTextProblems($Rows) {
    foreach ($action in $ActionsWithText) {
        if (-not (@($Rows) | Where-Object { $_.Action -eq $action })) { "$action has no plain text (the built-in raw text is shown)" }
    }
    foreach ($action in $ActionsWithTemplate) {
        $row = @($Rows) | Where-Object { $_.Action -eq $action } | Select-Object -First 1
        if ($row -and "$($row.Template)" -notmatch '[A-Za-z]{3,}.*\[[0-9]+\]') { "$action has no template with plain words round a field (the Show details line would be empty)" }
    }
    foreach ($raw in Find-PlaceholderRows $Rows) { "raw placeholder: $raw" }
}

# The package's ProductVersion, the version an update page names.
function Get-PackageVersion([string]$Path) {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $db = $installer.GetType().InvokeMember('OpenDatabase', 'InvokeMethod', $null, $installer, @((Resolve-Path $Path).Path, 0))
    $view = $db.GetType().InvokeMember('OpenView', 'InvokeMethod', $null, $db, @("SELECT Value FROM Property WHERE Property='ProductVersion'"))
    $view.GetType().InvokeMember('Execute', 'InvokeMethod', $null, $view, $null) | Out-Null
    $row = $view.GetType().InvokeMember('Fetch', 'InvokeMethod', $null, $view, $null)
    $version = $row.GetType().InvokeMember('StringData', 'GetProperty', $null, $row, @(1))
    $view.GetType().InvokeMember('Close', 'InvokeMethod', $null, $view, $null) | Out-Null
    $version
}

# Every row of the MSI's ActionText table as Action, Description, Template.
function Get-ActionTextRows([string]$Path) {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $db = $installer.GetType().InvokeMember('OpenDatabase', 'InvokeMethod', $null, $installer, @((Resolve-Path $Path).Path, 0))
    # A package that sets no text has no ActionText table at all, and then shows the built-in raw texts.
    try {
        $view = $db.GetType().InvokeMember('OpenView', 'InvokeMethod', $null, $db, @('SELECT Action, Description, Template FROM ActionText'))
    } catch { return }
    $view.GetType().InvokeMember('Execute', 'InvokeMethod', $null, $view, $null) | Out-Null
    while ($true) {
        $row = $view.GetType().InvokeMember('Fetch', 'InvokeMethod', $null, $view, $null)
        if ($null -eq $row) { break }
        $field = { param($i) $row.GetType().InvokeMember('StringData', 'GetProperty', $null, $row, @($i)) }
        [pscustomobject]@{ Action = (& $field 1); Description = (& $field 2); Template = (& $field 3) }
    }
    $view.GetType().InvokeMember('Close', 'InvokeMethod', $null, $view, $null) | Out-Null
}

function Invoke-Msiexec([string[]]$Arguments, [string]$LogName) {
    $log = Join-Path $LogDir $LogName
    $all = $Arguments + @('/qn', '/norestart', '/l*v', "`"$log`"")
    Step "msiexec $($Arguments -join ' ')  (log: $log)"
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath 'msiexec.exe' -ArgumentList $all -Wait -PassThru
    Write-Host ("TIMING label=msiexec-{0} wall_ms={1}" -f ($LogName -replace '\.log$', ''), $clock.ElapsedMilliseconds)
    Expect ($p.ExitCode -eq 0) "msiexec $($Arguments -join ' ') exited with $($p.ExitCode); see $log"
}

# Runs msiexec on a package that must refuse: returns the exit code and the log's text. A run
# that succeeds is the failure.
function Invoke-MsiexecRefused([string[]]$Arguments, [string]$LogName) {
    $log = Join-Path $LogDir $LogName
    $all = $Arguments + @('/qn', '/norestart', '/l*v', "`"$log`"")
    Step "msiexec $($Arguments -join ' '), expecting a refusal  (log: $log)"
    $p = Start-Process -FilePath 'msiexec.exe' -ArgumentList $all -Wait -PassThru
    $text = if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log -Raw } else { '' }
    [pscustomobject]@{ Code = $p.ExitCode; Log = $text }
}

# Windows Installer shows a shortcut's or an Add-or-remove-programs entry's icon from a file it
# writes under the Icon table's name, and picks the file's type from the name's extension: a name
# without ".ico" or ".exe" (WiX's default is the bare Id) leaves a shortcut with a generic icon.
# Returns the Icon table's names and each shortcut's icon reference.
function Get-PackageIcons([string]$Path) {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $db = $installer.GetType().InvokeMember('OpenDatabase', 'InvokeMethod', $null, $installer, @((Resolve-Path $Path).Path, 0))
    function Select-Column([string]$Query) {
        $view = $db.GetType().InvokeMember('OpenView', 'InvokeMethod', $null, $db, @($Query))
        $view.GetType().InvokeMember('Execute', 'InvokeMethod', $null, $view, $null) | Out-Null
        while ($true) {
            $row = $view.GetType().InvokeMember('Fetch', 'InvokeMethod', $null, $view, $null)
            if ($null -eq $row) { break }
            $row.GetType().InvokeMember('StringData', 'GetProperty', $null, $row, @(1))
        }
        $view.GetType().InvokeMember('Close', 'InvokeMethod', $null, $view, $null) | Out-Null
    }
    [pscustomobject]@{
        Icons = @(Select-Column 'SELECT `Name` FROM `Icon`')
        ShortcutIcons = @(Select-Column 'SELECT `Icon_` FROM `Shortcut` WHERE `Icon_` IS NOT NULL')
        ProductIcon = @(Select-Column "SELECT `Value` FROM `Property` WHERE `Property`='ARPPRODUCTICON'")
    }
}

function Assert-PackageIcons([string]$Path) {
    $icons = Get-PackageIcons $Path
    Expect ($icons.Icons.Count -ge 1) "$Path has no Icon table entry"
    foreach ($name in $icons.Icons) {
        Expect ($name -match '\.(ico|exe)$') "$Path names an icon '$name' without an .ico or .exe extension, so Windows shows the shortcut's icon as a generic one"
    }
    Expect ($icons.ShortcutIcons.Count -ge 1) "$Path has a shortcut with no icon"
    foreach ($name in @($icons.ShortcutIcons) + @($icons.ProductIcon)) {
        Expect ($icons.Icons -contains $name) "$Path refers to icon '$name', which its Icon table does not hold"
    }
}

Add-Type -AssemblyName System.Drawing
Add-Type -Namespace Puddle -Name Icons -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("user32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
public static extern uint PrivateExtractIcons(string file, int index, int cx, int cy, System.IntPtr[] icons, uint[] ids, uint count, uint flags);
[System.Runtime.InteropServices.DllImport("user32.dll")]
public static extern bool DestroyIcon(System.IntPtr icon);
'@

# The 256 px image of the icon a file carries (an .exe's first icon resource, or an .ico), as a bitmap.
function Get-FileIconBitmap([string]$File) {
    $handles = New-Object 'System.IntPtr[]' 1
    $ids = New-Object 'uint32[]' 1
    $got = [Puddle.Icons]::PrivateExtractIcons($File, 0, 256, 256, $handles, $ids, 1, 0)
    # PrivateExtractIcons returns 0xFFFFFFFF (not 0) when it cannot open the file.
    Expect ($got -ge 1 -and $got -ne [uint32]::MaxValue) "$File carries no icon"
    try {
        $icon = [System.Drawing.Icon]::FromHandle($handles[0])
        $bitmap = New-Object System.Drawing.Bitmap 256, 256
        $g = [System.Drawing.Graphics]::FromImage($bitmap)
        $g.Clear([System.Drawing.Color]::Transparent)
        $g.DrawIcon($icon, (New-Object System.Drawing.Rectangle 0, 0, 256, 256))
        $g.Dispose()
        return $bitmap
    } finally { [void][Puddle.Icons]::DestroyIcon($handles[0]) }
}

# Share of pixels that differ clearly (a channel off by more than 24) between two 256 px bitmaps.
function Get-IconDifference([System.Drawing.Bitmap]$A, [System.Drawing.Bitmap]$B) {
    $bad = 0
    for ($y = 0; $y -lt 256; $y += 2) {
        for ($x = 0; $x -lt 256; $x += 2) {
            $p = $A.GetPixel($x, $y); $q = $B.GetPixel($x, $y)
            if ([math]::Abs($p.A - $q.A) -gt 24 -or [math]::Abs($p.R - $q.R) -gt 24 -or
                [math]::Abs($p.G - $q.G) -gt 24 -or [math]::Abs($p.B - $q.B) -gt 24) { $bad++ }
        }
    }
    $bad / (128 * 128)
}

# The duck: crates/puddle-app/icons/icon.png, which crates/puddle-appicon/tests/installed_icon.rs
# pins to the drawing the tray uses.
function Get-DuckBitmap {
    $png = Join-Path $PSScriptRoot '..\crates\puddle-app\icons\icon.png'
    # Convert-Path, not (Resolve-Path).Path: on a UNC checkout (\\wsl.localhost\...) the latter is
    # 'Microsoft.PowerShell.Core\FileSystem::\\...', which only PowerShell understands.
    New-Object System.Drawing.Bitmap (Convert-Path $png)
}

function Assert-FileIsDuck([string]$File, [string]$What) {
    $diff = Get-IconDifference (Get-FileIconBitmap $File) (Get-DuckBitmap)
    Expect ($diff -lt 0.02) ("{0}'s icon ({1}) is not the duck: {2:P1} of its pixels differ" -f $What, $File, $diff)
}

# What a user sees of the install: the program's own icon, and the icon file of the Start menu
# shortcut, are the duck.
function Assert-InstalledIcon {
    Assert-FileIsDuck (Join-Path $InstallDir 'puddle-app.exe') 'the installed program'
    $link = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\$ProductName\$ProductName.lnk"
    Expect (Test-Path -LiteralPath $link) "the Start menu has no $link"
    $shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut($link)
    $location = [Environment]::ExpandEnvironmentVariables(($shortcut.IconLocation -replace ',-?\d+$', ''))
    Expect (Test-Path -LiteralPath $location) "the Start menu shortcut's icon file $location does not exist"
    Assert-FileIsDuck $location 'the Start menu shortcut'
}

# Path, size and SHA-256 of every file under the install folder, sorted: two listings are equal
# when the folder is byte for byte the same.
function Get-TreeDigest {
    @(Get-ChildItem -LiteralPath $InstallDir -Recurse -Force -File | Sort-Object FullName | ForEach-Object {
        "$($_.FullName.Substring($InstallDir.Length)) $($_.Length) $((Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash)"
    })
}

# Names, as 'path' lines, of any install-folder file queued for replacement at the next restart.
function Get-PendingReplacements {
    $session = 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager'
    $queued = (Get-ItemProperty -LiteralPath $session -ErrorAction SilentlyContinue).PendingFileRenameOperations
    @($queued | Where-Object { $_ -and $_.IndexOf($InstallDir, [StringComparison]::OrdinalIgnoreCase) -ge 0 })
}

# The sentence the installer shows (and logs) when it refuses to run over a running Puddle (main.wxs, PuddleRunning).
$RefusalText = 'Puddle is running. Quit Puddle from its tray icon (this stops your workspaces), then run this installer again.'

# The refusal: the newer package changes nothing while the program or a workspace runs. $Why
# names the situation for the messages. The caller keeps the program (and workspace) running.
function Assert-UpgradeRefused([string]$UpgradeMsi, [string]$Why, [string]$LogName, [string]$FirstVersion) {
    $digest = Get-TreeDigest
    $running = @(Get-Process -ErrorAction SilentlyContinue | Where-Object {
        $_.Path -and $_.Path.StartsWith($InstallDir, [StringComparison]::OrdinalIgnoreCase) } | ForEach-Object Id | Sort-Object)
    $refused = Invoke-MsiexecRefused @('/i', "`"$UpgradeMsi`"") $LogName
    Expect ($refused.Code -ne 0) "the upgrade went ahead $Why; it must refuse"
    Expect ($refused.Log.Contains($RefusalText)) "the refusal $Why does not say to quit Puddle; see $(Join-Path $LogDir $LogName)"
    $same = Get-TreeDigest
    Expect (($same -join "`n") -eq ($digest -join "`n")) "the refused upgrade $Why changed the install folder"
    $entries = @(Get-UninstallEntries)
    Expect ($entries.Count -eq 1 -and $entries[0].Version -eq $FirstVersion) "the refused upgrade $Why changed the installed version: $(($entries | ForEach-Object Version) -join ', ')"
    $still = @(Get-Process -ErrorAction SilentlyContinue | Where-Object {
        $_.Path -and $_.Path.StartsWith($InstallDir, [StringComparison]::OrdinalIgnoreCase) } | ForEach-Object Id | Sort-Object)
    Expect (($still -join ',') -eq ($running -join ',')) "the refused upgrade $Why ended a Puddle process (before: $($running -join ','), after: $($still -join ','))"
    $pending = @(Get-PendingReplacements)
    Expect ($pending.Count -eq 0) "the refused upgrade $Why queued files for the next restart: $($pending -join '; ')"
    Write-Host "refused $Why (exit $($refused.Code)); the install folder is byte for byte as it was, nothing queued for a restart"
}

# The refusal of a downgrade: the lower package changes nothing. The installed program is the one
# of version $InstalledVersion. Tauri's WiX template words it as DowngradeErrorMessage does.
$DowngradeRefusalText = 'A newer version of Puddle is already installed.'
function Assert-DowngradeRefused([string]$LowerMsi, [string]$InstalledVersion, [string]$LogName) {
    $digest = Get-TreeDigest
    $refused = Invoke-MsiexecRefused @('/i', "`"$LowerMsi`"") $LogName
    Expect ($refused.Code -ne 0) 'the lower version installed over the higher one; it must refuse'
    Expect ($refused.Log.Contains($DowngradeRefusalText)) "the downgrade was refused without saying '$DowngradeRefusalText'; see $(Join-Path $LogDir $LogName)"
    $same = Get-TreeDigest
    Expect (($same -join "`n") -eq ($digest -join "`n")) 'the refused downgrade changed the install folder'
    $entries = @(Get-UninstallEntries)
    Expect ($entries.Count -eq 1 -and $entries[0].Version -eq $InstalledVersion) "the refused downgrade changed the installed version: $(($entries | ForEach-Object Version) -join ', ')"
    $pending = @(Get-PendingReplacements)
    Expect ($pending.Count -eq 0) "the refused downgrade queued files for the next restart: $($pending -join '; ')"
    Write-Host "refused the downgrade (exit $($refused.Code)); the install folder is byte for byte as it was"
}

function Stop-Installed {
    Get-Process -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and $_.Path.StartsWith($InstallDir, [StringComparison]::OrdinalIgnoreCase) } |
        ForEach-Object { Stop-Process -Id $_.Id -Force; $_.WaitForExit(30000) | Out-Null }
}

# Starts the installed program, waits for its connection file, and returns the API's connection.
function Start-Installed([string[]]$Arguments = @()) {
    $connectionFile = Join-Path $DataDir 'api.json'
    Remove-Item -LiteralPath $connectionFile -Force -ErrorAction SilentlyContinue
    $start = @{ FilePath = (Join-Path $InstallDir 'puddle-app.exe'); PassThru = $true }
    if ($Arguments.Count -gt 0) { $start.ArgumentList = $Arguments }
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    $app = Start-Process @start
    $script:StartedAppPid = $app.Id
    $deadline = (Get-Date).AddSeconds(120)
    while (-not (Test-Path -LiteralPath $connectionFile)) {
        if ($app.HasExited) { Fail "puddle-app exited with $($app.ExitCode) before it wrote $connectionFile" }
        if ((Get-Date) -gt $deadline) { Fail "puddle-app wrote no $connectionFile in 120 s" }
        Start-Sleep -Milliseconds 25
    }
    Watch-Launch 'warm' $app $clock $connectionFile
    Start-Sleep -Seconds 5
    Expect (-not $app.HasExited) "puddle-app exited with $($app.ExitCode) within 5 s of starting"
    Get-Content -LiteralPath $connectionFile -Raw | ConvertFrom-Json
}

# Puddle's start-at-sign-in entry: the value Windows starts programs from at sign-in.
$RunKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$RunValue = $ProductName

function Get-LoginEntry {
    $item = Get-ItemProperty -LiteralPath $RunKey -Name $RunValue -ErrorAction SilentlyContinue
    if ($item) { $item.$RunValue } else { $null }
}

# The command the program writes: its installed path in quotes, then the flag that opens it hidden.
function Get-ExpectedLoginEntry { "`"$(Join-Path $InstallDir 'puddle-app.exe')`" --at-login" }

# Turns the Settings switch on or off through the running program's API.
function Set-StartAtLogin($Connection, [bool]$On) {
    $headers = @{ Authorization = "Bearer $($Connection.token)" }
    $uri = "$($Connection.url)/api/settings"
    # A save replaces every section and names the revision it was read at, as the window does.
    $view = Invoke-RestMethod -Method Get -Uri $uri -Headers $headers
    $view.ui.start_at_login = $On
    $body = [ordered]@{
        workspace_defaults = $view.workspace_defaults
        vscode_server      = $view.vscode_server
        ui                 = $view.ui
        tools              = $view.tools
        limits             = $view.limits
        revision           = $view.revision
    } | ConvertTo-Json -Depth 20
    Invoke-RestMethod -Method Put -Uri $uri -Headers $headers -ContentType 'application/json' -Body $body | Out-Null
}

# Waits for the entry to be $Expected ($null: gone). The program applies the switch within a few seconds.
function Wait-LoginEntry($Expected, [string]$What) {
    $deadline = (Get-Date).AddSeconds(60)
    while ((Get-LoginEntry) -ne $Expected) {
        if ((Get-Date) -gt $deadline) { Fail "$What; the sign-in entry is '$(Get-LoginEntry)', expected '$Expected'" }
        Start-Sleep -Milliseconds 500
    }
}

# The tolerated checks: what a hosted runner may lack, unrelated to the installer.
$RunnerLimits = @('virtualization', 'hypervisor')

# The bars: a test boot under 30 s; a workspace running within 180 s of the create, first pull included.
$BootBudgetSec = 30
$CreateBudgetSec = 180

# Polls $Probe about once a second until it returns something truthy, and returns that; fails
# naming $What when the bound runs out.
function Wait-Until([string]$What, [int]$TimeoutSec, [scriptblock]$Probe, [int]$PollMs = 1000) {
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ($true) {
        $value = & $Probe
        if ($value) { return $value }
        if ((Get-Date) -gt $deadline) { Fail "$What (gave up after $TimeoutSec s)" }
        Start-Sleep -Milliseconds $PollMs
    }
}

# Whether this machine may boot VMs, with the policy of the vm-windows workflow: no usable
# hypervisor is a skip, except on a pull request or in the merge queue, where a required result
# must not pass without running ('fail').
function Get-VmPolicy([bool]$HypervisorPresent, [string]$PlatformState, [string]$EventName) {
    if ($HypervisorPresent -and $PlatformState -eq 'Enabled') { return 'run' }
    if ($EventName -in @('pull_request', 'merge_group')) { return 'fail' }
    'skip'
}

function Get-VmFacts {
    $present = [bool](Get-CimInstance Win32_ComputerSystem).HypervisorPresent
    # Asking needs administrator rights; a machine that will not say is one that cannot be counted on.
    $platform = try { "$((Get-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform -ErrorAction Stop).State)" } catch { 'Unknown' }
    [pscustomobject]@{ Present = $present; Platform = $platform }
}

# The seconds the test boot took, from a doctor report whose test boot passed.
function Get-TestBootSeconds($Report, [string]$Source) {
    $check = $Report.checks | Where-Object { $_.id -eq 'test_boot' }
    Expect ($null -ne $check) "${Source}: the report has no 'test_boot' check"
    Expect ($check.status -eq 'ok') "${Source}: the test boot is '$($check.status)': $($check.summary)"
    Expect ($check.summary -match 'in (\d+)\.(\d) s') "${Source}: the test boot's summary has no time: $($check.summary)"
    [double]::Parse("$($Matches[1]).$($Matches[2])", [cultureinfo]::InvariantCulture)
}

function Assert-DoctorGreen($Report, [string]$Source, [bool]$RequireBoot = $false) {
    Expect ($Report.schema_version -ge 1) "${Source}: no schema_version in the report"
    if ($RequireBoot) {
        $seconds = Get-TestBootSeconds $Report $Source
        Expect ($seconds -le $BootBudgetSec) "${Source}: the test boot took $seconds s, over the $BootBudgetSec s bar"
        Write-Host "${Source}: the test boot took $seconds s"
    }
    foreach ($id in @('runtime', 'launch')) {
        $check = $Report.checks | Where-Object { $_.id -eq $id }
        Expect ($null -ne $check) "${Source}: the report has no '$id' check"
        Expect ($check.status -eq 'ok') "${Source}: check '$id' is '$($check.status)': $($check.summary)"
    }
    foreach ($check in $Report.checks | Where-Object { $_.status -eq 'fail' }) {
        Expect ($RunnerLimits -contains $check.id) "${Source}: check '$($check.id)' failed: $($check.summary)"
        Write-Host "::notice::${Source}: '$($check.id)' fails on this machine ($($check.summary)); not an installer problem"
    }
    Write-Host "${Source}: ok=$($Report.ok), checks: $(($Report.checks | ForEach-Object { "$($_.id)=$($_.status)" }) -join ', ')"
}

# Puddle's REST API on the running program: $Conn is the connection file's content.
function Invoke-PuddleApi($Conn, [string]$Method, [string]$Path, $Body = $null, [int]$TimeoutSec = 60) {
    $request = @{
        Method = $Method; Uri = "$($Conn.url)$Path"; TimeoutSec = $TimeoutSec
        Headers = @{ Authorization = "Bearer $($Conn.token)" }
    }
    if ($null -ne $Body) { $request.ContentType = 'application/json'; $request.Body = ($Body | ConvertTo-Json -Depth 6) }
    Invoke-WithAddressInUseRetry { Invoke-RestMethod @request }
}

# $Policy is 'run' (boot VMs) or 'skip' (this machine cannot; the doctor's test boot is left out).
function Assert-InstalledWorks([string]$Policy) {
    $boot = $Policy -eq 'run'
    $conn = Start-Installed
    try {
        $query = if ($boot) { '' } else { '?boot=false' }
        $apiReport = Invoke-PuddleApi $conn 'Get' "/api/doctor$query" -TimeoutSec 120
        Assert-DoctorGreen $apiReport 'installed program, GET /api/doctor' $boot
    } finally {
        Stop-Installed
    }
    $flags = if ($boot) { @() } else { @('--no-boot') }
    $json = & (Join-Path $InstallDir 'puddle.exe') doctor --json @flags
    $cliReport = $json | ConvertFrom-Json
    Assert-DoctorGreen $cliReport "puddle doctor --json $flags" $boot
}

# Processes running from the install folder, other than the program itself: msb and the VMs it
# runs. A workspace that is gone must leave none.
function Get-RuntimeProcesses {
    @(Get-Process -ErrorAction SilentlyContinue | Where-Object {
        $_.Path -and $_.Path.StartsWith($InstallDir, [StringComparison]::OrdinalIgnoreCase) -and $_.Name -ne 'puddle-app'
    })
}

# Runs the installed msb with Puddle's private home, as the program itself does.
function Invoke-InstalledMsb([string[]]$Arguments) {
    $runtime = Join-Path $InstallDir 'runtime'
    $home_ = Join-Path $DataDir 'msb'
    $saved = @{}
    $set = @{ MSB_PATH = (Join-Path $runtime 'msb.exe'); MSB_HOME = $home_; MSB_CONFIG_PATH = (Join-Path $home_ 'config.json') }
    foreach ($name in $set.Keys) { $saved[$name] = [Environment]::GetEnvironmentVariable($name); [Environment]::SetEnvironmentVariable($name, $set[$name]) }
    try {
        $out = & (Join-Path $runtime 'msb.exe') @Arguments 2>&1
        [pscustomobject]@{ Code = $LASTEXITCODE; Output = (($out | ForEach-Object { "$_" }) -join "`n") }
    } finally {
        foreach ($name in $set.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
    }
}

# The activity log's records of workspace $Id (a failed create's says why it failed and its entry went), as
# compact JSON, or why they could not be read.
function Get-ActivityOf($Conn, [string]$Id) {
    try {
        (Invoke-PuddleApi $Conn 'Get' "/api/audit?workspace=$Id&limit=20").entries | ConvertTo-Json -Depth 8 -Compress
    } catch {
        "(not readable: $_)"
    }
}

function Get-WorkspaceNow($Conn, [string]$Id) {
    (Invoke-PuddleApi $Conn 'Get' '/api/workspaces').workspaces | Where-Object { $_.id -eq $Id }
}

# Waits until workspace $Id runs and is not busy, and returns it. A workspace that is made or
# stopped and not busy is started once, as the app's own button does; crashed or volume_missing
# fails at once.
function Wait-WorkspaceRunning($Conn, [string]$Id, [string]$Name, [int]$TimeoutSec) {
    # A hashtable, so the probe's change is seen by its next call (a scriptblock's own variables
    # are new each time).
    $state = @{ Started = $false }
    Wait-Until "workspace $Name ($Id) is not running" $TimeoutSec {
        $w = Get-WorkspaceNow $Conn $Id
        if ($null -eq $w) { Fail "workspace $Name ($Id) vanished while it was being made or started; its activity log: $(Get-ActivityOf $Conn $Id)" }
        if ($w.status -in @('crashed', 'volume_missing')) { Fail "workspace $Name ($Id) is $($w.status)" }
        if ($w.status -eq 'running' -and -not $w.busy) { return $w }
        if (-not $state.Started -and -not $w.busy -and $w.status -in @('created', 'stopped')) {
            $state.Started = $true
            Invoke-PuddleApi $Conn 'Post' "/api/workspaces/$Id/start" | Out-Null
        }
    }
}

function Stop-Workspace($Conn, [string]$Id, [string]$Name) {
    Invoke-PuddleApi $Conn 'Post' "/api/workspaces/$Id/stop" | Out-Null
    Wait-Until "workspace $Name ($Id) did not stop" 120 {
        $w = Get-WorkspaceNow $Conn $Id
        $null -ne $w -and -not $w.busy -and $w.status -eq 'stopped'
    } | Out-Null
}

# Deletes a stopped workspace and checks that nothing of it runs or stays in the runtime.
function Remove-Workspace($Conn, [string]$Id, [string]$Name) {
    # The delete check's fingerprint is the user's "I reviewed this": a workspace holding data
    # outside a checkout (the upgrade test's files) is refused without it.
    $check = Invoke-PuddleApi $Conn 'Get' "/api/workspaces/$Id/delete-check" -TimeoutSec 120
    Invoke-PuddleApi $Conn 'Delete' "/api/workspaces/$Id" @{ confirm = $true; fingerprint = $check.fingerprint } | Out-Null
    Wait-Until "workspace $Name ($Id) is still listed after the delete" 120 { $null -eq (Get-WorkspaceNow $Conn $Id) } | Out-Null
    Wait-Until 'a runtime process is still running after the workspace was deleted' 60 {
        @(Get-RuntimeProcesses).Count -eq 0
    } | Out-Null
    $left = Invoke-InstalledMsb @('ls')
    Expect ($left.Output -notmatch [regex]::Escape($Id)) "msb still lists $Id after the delete: $($left.Output)"
    Write-Host "workspace $Name ($Id) stopped and deleted; no runtime process left"
}

# Runs a shell command in workspace $Id through the installed msb and returns its output; fails
# naming $What when it exits non-zero.
function Invoke-InWorkspace([string]$Id, [string]$Command, [string]$What) {
    $ran = Invoke-InstalledMsb @('exec', $Id, '--', 'sh', '-c', $Command)
    Expect ($ran.Code -eq 0) "${What}: msb exec in $Id exited with $($ran.Code): $($ran.Output)"
    $ran.Output
}

# The phases live in ci/msi-install-test/: dot-sourced here, at script scope, so they share the
# parameters and variables above and every function they define is visible to the code below.
. "$PSScriptRoot/msi-install-test/leftovers.ps1"
. "$PSScriptRoot/msi-install-test/launch.ps1"
. "$PSScriptRoot/msi-install-test/layout.ps1"
. "$PSScriptRoot/msi-install-test/timing.ps1"
. "$PSScriptRoot/msi-install-test/workspace.ps1"
. "$PSScriptRoot/msi-install-test/upgrade.ps1"
. "$PSScriptRoot/msi-install-test/dialogs.ps1"
. "$PSScriptRoot/msi-install-test/uninstall.ps1"
. "$PSScriptRoot/msi-install-test/uninstall-edges.ps1"
. "$PSScriptRoot/msi-install-test/api-retry.ps1"

if ($SelfTest) {
    $failures = 0
    function Check([string]$What, [bool]$Ok) {
        if ($Ok) { Write-Host "ok   $What" } else { Write-Host "FAIL $What"; $script:failures++ }
    }
    function Throws([scriptblock]$Block, [string]$Match) {
        try { & $Block; return $false } catch { return ($_.Exception.Message -match $Match) }
    }
    function Report([string]$BootStatus, [string]$BootSummary) {
        [pscustomobject]@{
            schema_version = 1
            checks = @(
                [pscustomobject]@{ id = 'runtime'; status = 'ok'; summary = 'found' },
                [pscustomobject]@{ id = 'launch'; status = 'ok'; summary = 'starts' },
                [pscustomobject]@{ id = 'test_boot'; status = $BootStatus; summary = $BootSummary })
        }
    }
    Check 'usable hypervisor runs everywhere' ((Get-VmPolicy $true 'Enabled' 'pull_request') -eq 'run')
    Check 'no hypervisor fails a pull request' ((Get-VmPolicy $false 'Disabled' 'pull_request') -eq 'fail')
    Check 'no hypervisor fails the merge queue' ((Get-VmPolicy $true 'Disabled' 'merge_group') -eq 'fail')
    Check 'no hypervisor skips a nightly run' ((Get-VmPolicy $false 'Disabled' 'schedule') -eq 'skip')
    Check 'no hypervisor skips a dispatched run' ((Get-VmPolicy $true 'Disabled' 'workflow_dispatch') -eq 'skip')
    Check 'boot seconds parsed' ((Get-TestBootSeconds (Report 'ok' 'a test VM booted and ran a program in 2.3 s') 't') -eq 2.3)
    Check 'a failed boot is named' (Throws { Get-TestBootSeconds (Report 'fail' 'msb crashed') 't' } "test boot is 'fail': msb crashed")
    Check 'a boot without a time is named' (Throws { Get-TestBootSeconds (Report 'ok' 'booted') 't' } 'has no time')
    Check 'a missing boot check is named' (Throws { Get-TestBootSeconds ([pscustomobject]@{ checks = @() }) 't' } "no 'test_boot' check")
    Check 'a fast boot passes the doctor check' (-not (Throws { Assert-DoctorGreen (Report 'ok' 'booted in 29.9 s') 't' $true } '.'))
    Check 'a slow boot fails the bar' (Throws { Assert-DoctorGreen (Report 'ok' 'booted in 30.1 s') 't' $true } 'over the 30 s bar')
    Check 'a skipped boot passes when no boot is required' (-not (Throws { Assert-DoctorGreen (Report 'skip' '--no-boot') 't' $false } '.'))
    Check 'a skipped boot fails when one is required' (Throws { Assert-DoctorGreen (Report 'skip' '--no-boot') 't' $true } "is 'skip'")
    Check 'a raw template is found' (@(Find-PlaceholderRows @([pscustomobject]@{ Action = 'InstallFiles'; Description = 'Copying new files'; Template = 'File: [1],  Directory: [9],  Size: [6]' })).Count -eq 1)
    Check 'a placeholder in the text is found' (@(Find-PlaceholderRows @([pscustomobject]@{ Action = 'X'; Description = 'Folder: [1]'; Template = '' })).Count -eq 1)
    Check 'plain text with no template passes' (@(Find-PlaceholderRows @([pscustomobject]@{ Action = 'InstallFiles'; Description = "Copying Puddle's files"; Template = '' })).Count -eq 0)
    Check 'a package with no text is named' (@(Find-InstallerTextProblems @()).Count -eq $ActionsWithText.Count)
    $goodRows = @($ActionsWithText | ForEach-Object { [pscustomobject]@{ Action = $_; Description = 'Plain'; Template = $(if ($ActionsWithTemplate -contains $_) { 'Moving the file [1] to [9]' } else { '' }) } })
    Check 'a package with every text and a plain template passes' (@(Find-InstallerTextProblems $goodRows).Count -eq 0)
    Check 'a plain template with fields is not a raw placeholder' (@(Find-PlaceholderRows $goodRows).Count -eq 0)
    Check 'an item action with no template is named' ((@(Find-InstallerTextProblems @($goodRows | ForEach-Object { if ($_.Action -eq 'InstallFiles') { [pscustomobject]@{ Action = 'InstallFiles'; Description = 'Plain'; Template = '' } } else { $_ } })) -join ';') -match 'InstallFiles has no template')
    Check 'Wait-Until returns what the probe found' ((Wait-Until 'x' 5 { 'found' } 10) -eq 'found')
    $calls = 0
    Check 'Wait-Until polls until the probe succeeds' ((Wait-Until 'x' 5 { $script:calls++; $script:calls -ge 3 } 10) -eq $true -and $calls -eq 3)
    Check 'Wait-Until gives up and says what it waited for' (Throws { Wait-Until 'the thing' 1 { $false } 100 } 'the thing \(gave up after 1 s\)')
    $script:tries = 0
    Check 'an API call that finds no free local port twice then succeeds' ((Invoke-WithAddressInUseRetry { $script:tries++; if ($script:tries -lt 3) { throw 'Only one usage of each socket address (protocol/network address/port) is normally permitted.' }; 'answer' } 3 1) -eq 'answer' -and $script:tries -eq 3)
    $script:tries = 0
    Check 'an API call that never finds a local port raises after 3 tries' ((Throws { Invoke-WithAddressInUseRetry { $script:tries++; throw 'Only one usage of each socket address' } 3 1 } 'Only one usage') -and $script:tries -eq 3)
    $script:tries = 0
    Check 'a refused connection is raised at once' ((Throws { Invoke-WithAddressInUseRetry { $script:tries++; throw 'No connection could be made because the target machine actively refused it.' } 3 1 } 'actively refused') -and $script:tries -eq 1)
    $script:tries = 0
    Check 'an HTTP error is raised at once' ((Throws { Invoke-WithAddressInUseRetry { $script:tries++; throw 'Response status code does not indicate success: 404 (Not Found).' } 3 1 } '404') -and $script:tries -eq 1)
    $sum = 'a' * 64
    $files = Read-FilesReport "f81d4fae-7dec-11d0-a765-00a0c91e6bf6`r`n$sum  /workspaces/w1/upgrade-check/random.bin`n"
    Check 'the files report gives the token' ($files.Token -eq 'f81d4fae-7dec-11d0-a765-00a0c91e6bf6')
    Check 'the files report gives the checksum' ($files.Sha256 -eq $sum)
    $none = Read-FilesReport "cat: /workspaces/w1/upgrade-check/token.txt: No such file or directory`n"
    Check 'a files report without them gives neither' ($null -eq $none.Token -and $null -eq $none.Sha256)
    $write = Get-WriteFilesScript '/workspaces/w1' 'tok'
    Check 'the write script refuses a folder that is not a mount' ($write -match [regex]::Escape("grep -q ' /workspaces/w1 ' /proc/mounts"))
    Check 'the write script writes where the read script reads' (($write -match [regex]::Escape('/workspaces/w1/upgrade-check/random.bin')) -and ((Get-ReadFilesScript '/workspaces/w1') -match [regex]::Escape('sha256sum /workspaces/w1/upgrade-check/random.bin')))
    # Wait-WorkspaceRunning against a fake API: made and down twice, then starting, then running.
    $script:seen = @(
        [pscustomobject]@{ status = 'created'; busy = $false }, [pscustomobject]@{ status = 'created'; busy = $false },
        [pscustomobject]@{ status = 'starting'; busy = $true }, [pscustomobject]@{ status = 'running'; busy = $false; image = 'debian' })
    $script:polls = 0
    $script:starts = @()
    function Get-WorkspaceNow($Conn, [string]$Id) { $script:seen[[math]::Min($script:polls++, $script:seen.Count - 1)] }
    function Invoke-PuddleApi($Conn, [string]$Method, [string]$Path) { $script:starts += "$Method $Path" }
    $ran = Wait-WorkspaceRunning $null 'w1' 'test' 10
    Check 'a workspace made but down is started once and waited for' ($ran.status -eq 'running' -and ($script:starts -join ',') -eq 'Post /api/workspaces/w1/start')
    $script:seen = @([pscustomobject]@{ status = 'volume_missing'; busy = $false })
    $script:polls = 0
    Check 'a workspace without its volume fails at once' (Throws { Wait-WorkspaceRunning $null 'w1' 'test' 10 } 'test \(w1\) is volume_missing')
    # A workspace gone from the list: the failure carries its activity log (a failed create says why).
    $script:seen = @($null)
    $script:polls = 0
    function Invoke-PuddleApi($Conn, [string]$Method, [string]$Path) {
        if ($Path -ne '/api/audit?workspace=w1&limit=20') { throw "unexpected $Method $Path" }
        [pscustomobject]@{ entries = @([pscustomobject]@{ id = 7; record = [pscustomobject]@{ type = 'workspace_op'; op = 'create'; outcome = 'failed'; detail = 'the boot hook failed' } }) }
    }
    Check 'a vanished workspace fails with its activity log' (Throws { Wait-WorkspaceRunning $null 'w1' 'test' 10 } 'test \(w1\) vanished .*its activity log: .*the boot hook failed')
    function Invoke-PuddleApi($Conn, [string]$Method, [string]$Path) { throw 'connection refused' }
    $script:polls = 0
    Check 'a vanished workspace whose activity log cannot be read still fails, saying so' (Throws { Wait-WorkspaceRunning $null 'w1' 'test' 10 } 'vanished .*not readable: connection refused')
    Check 'a newer package version passes' (-not (Throws { Assert-NewerVersion '0.0.0' '0.0.1' } '.'))
    Check 'the same version is not an upgrade' (Throws { Assert-NewerVersion '0.2.0' '0.2.0' } 'not newer')
    Check 'versions compare as numbers' (Throws { Assert-NewerVersion '0.10.0' '0.9.1' } 'not newer')
    # The installer's dialogs: which button a person presses, and what is wrong with what they read.
    function Btn([string]$Name, [bool]$Enabled = $true) { [pscustomobject]@{ Name = $Name; Enabled = $Enabled } }
    function Dlg([string]$Title, [string[]]$Texts, $Buttons = @()) { [pscustomobject]@{ Title = $Title; Texts = $Texts; Buttons = $Buttons } }
    Check 'the first page gets Install, the Default setup' ((Select-DialogButton @((Btn '&Install'), (Btn '&Custom setup'), (Btn 'Cancel'))).Name -eq '&Install')
    Check 'the Custom setup run presses Custom setup on the first page' ((Select-DialogButton @((Btn '&Install'), (Btn '&Custom setup'), (Btn 'Cancel')) $CustomSetupButtonOrder).Name -eq '&Custom setup')
    Check 'the Custom setup run presses Install on the custom page' ((Select-DialogButton @((Btn '&Back'), (Btn '&Install'), (Btn 'Cancel')) $CustomSetupButtonOrder).Name -eq '&Install')
    Check 'the finish page gets Finish' ((Select-DialogButton @((Btn '&Back' $false), (Btn '&Finish'), (Btn 'Cancel' $false))).Name -eq '&Finish')
    Check 'a message gets OK' ((Select-DialogButton @((Btn 'OK'))).Name -eq 'OK')
    Check 'the progress page gets no button (Cancel is never pressed)' ($null -eq (Select-DialogButton @((Btn '&Back' $false), (Btn '&Next >' $false), (Btn 'Cancel'))))
    $first = Dlg 'Puddle Setup' @('Install Puddle', 'Puddle runs your coding agents') @((Btn '&Install'), (Btn '&Custom setup'), (Btn 'Cancel'))
    $customPage = Dlg 'Puddle Setup' @('Custom setup', 'Install Puddle in this folder:') @((Btn '&Back'), (Btn '&Install'), (Btn 'Cancel'))
    $copying = Dlg 'Puddle Setup' @("Copying Puddle's files")
    $done = Dlg 'Puddle Setup' @('Puddle is installed', 'The setup log is saved here:', 'C:\Temp\MSI1.LOG') @((Btn 'Open the &log'), (Btn '&Finish'))
    $pages = @($first, $copying, $done)
    Check 'a plain installer run has no dialog problem' (@(Find-DialogProblems $pages).Count -eq 0)
    Check 'a run with too few dialogs is named' ((@(Find-DialogProblems $pages[0..1]) -join ';') -match 'only 2 dialogs')
    $installing = Dlg 'Puddle Setup' @('Installing Puddle', "Copying Puddle's files.") @((Btn 'Show &details'), (Btn 'Cancel'))
    Check 'an Installing page with Show details passes the wizard check' (@(Find-WizardProblems @($first, $installing, $done) 'default').Count -eq 0)
    Check 'an Installing page without Show details is named' ((@(Find-WizardProblems @($first, (Dlg 'Puddle Setup' @('Installing Puddle') @((Btn 'Cancel'))), $done) 'default') -join ';') -match 'no Show details button')
    Check 'the Default setup run passes the wizard check' (@(Find-WizardProblems $pages 'default').Count -eq 0)
    Check 'the Custom setup run passes the wizard check' (@(Find-WizardProblems @($first, $customPage, $copying, $done) 'custom').Count -eq 0)
    Check 'a Custom setup run that skipped its page is named' ((@(Find-WizardProblems $pages 'custom') -join ';') -match 'never showed its page')
    Check 'a Default setup run that shows the Custom setup page is named' ((@(Find-WizardProblems @($first, $customPage, $copying, $done) 'default') -join ';') -match 'showed the Custom setup page')
    $prepare = Dlg 'Puddle Setup' @('Please wait while the Setup Wizard prepares to guide you through the installation.', 'Welcome to the Puddle Setup Wizard') @((Btn 'Cancel'), (Btn '&Back' $false), (Btn '&Next' $false))
    Check 'the preparing page before the first page is not the first page' (@(Find-WizardProblems @($prepare, $first, $copying, $done) 'default').Count -eq 0)
    $installerPrepare = Dlg 'Windows Installer' @('Preparing to install...') @((Btn 'Cancel'))
    Check "Windows Installer's own preparing box before the first page is not the first page" (@(Find-WizardProblems @($installerPrepare, $first, $copying, $done) 'default').Count -eq 0)
    $logFile = [pscustomobject]@{ Name = 'MSI42a8b.LOG'; FullName = 'C:\Users\runneradmin\AppData\Local\Temp\MSI42a8b.LOG' }
    Check 'a finish page that prints the log path in its short form names the log' (@(Find-NamedLogs @($logFile) 'The setup log is saved here: / C:\Users\RUNNER~1\AppData\Local\Temp\MSI42a8b.LOG / x').Count -eq 1)
    Check 'a finish page that names another log does not name this one' (@(Find-NamedLogs @($logFile) 'saved here: / C:\Users\RUNNER~1\AppData\Local\Temp\MSIffff0.LOG').Count -eq 0)
    Check 'a first page without Custom setup is named' ((@(Find-WizardProblems @((Dlg 'Puddle Setup' @('Install Puddle') @((Btn '&Install'))), $copying, $done) 'default') -join ';') -match 'does not offer Install and Custom setup')
    Check "WixUI's own folder page is named" ((@(Find-WizardProblems ($pages + (Dlg 'Puddle Setup' @('Destination Folder'))) 'default') -join ';') -match "WixUI's own page")
    Check 'a run whose only "Puddle is installed" is a status line is named' ((@(Find-WizardProblems @($first, $copying, (Dlg 'Puddle Setup' @('Saving where Puddle is installed'))) 'default') -join ';') -match "Puddle is installed")
    Check 'a dialog with no text is named' ((@(Find-DialogProblems ($pages + (Dlg 'Puddle Setup' @()))) -join ';') -match 'shows no text')
    Check 'the installer own script-generation line is not a raw placeholder' (@(Find-DialogProblems ($pages + (Dlg 'Puddle Setup' @('Generating script operations for action: [1]')))).Count -eq 0)
    Check 'a raw placeholder in a dialog is named' ((@(Find-DialogProblems ($pages + (Dlg 'Puddle Setup' @('File: [1],  Directory: [9]')))) -join ';') -match 'raw placeholder')
    Check 'the update page gets Update' ((Select-DialogButton @((Btn '&Update'), (Btn 'Cancel'))).Name -eq '&Update')
    $updateFirst = Dlg 'Puddle Setup' @('Update Puddle', 'From version 0.2.1 to version 0.3.0.', 'Puddle stays in its folder.') @((Btn '&Update'), (Btn 'Cancel'))
    $updating = Dlg 'Puddle Setup' @('Saving where Puddle is installed', 'Updating Puddle', 'Status:') @((Btn 'Show &details'), (Btn 'Cancel'))
    $updated = Dlg 'Puddle Setup' @('Puddle was updated', 'The setup log is saved here:') @((Btn '&Finish'))
    Check 'an update with its own pages passes the update check' (@(Find-UpdateProblems @($prepare, $updateFirst, $updating, $updated) '0.2.1' '0.3.0').Count -eq 0)
    Check 'an update that shows the install pages is named' ((@(Find-UpdateProblems $pages '0.2.1' '0.3.0') -join ';') -match 'does not offer Update alone')
    Check 'an update page with the wrong versions is named' ((@(Find-UpdateProblems @($updateFirst, $updating, $updated) '0.2.0' '0.3.0') -join ';') -match "From version 0.2.0 to version 0.3.0")
    Check 'an update that shows the folder page is named' ((@(Find-UpdateProblems @($updateFirst, $customPage, $updated) '0.2.1' '0.3.0') -join ';') -match 'folder page')
    Check 'an update that ends on Puddle is installed is named' ((@(Find-UpdateProblems @($updateFirst, $updating, $done) '0.2.1' '0.3.0') -join ';') -match 'install page')
    $timed = Read-StartTimings '2026-12-11T10:00:00.1Z  INFO puddle_host: workspace start timings workspace=ab12cd34 restarted_in_place=true look_ms=12 boot_ms=3400 settle_ms=800 total_ms=4212'
    Check 'a start timings line gives its four times and the restart flag' (($timed.look_ms + $timed.boot_ms + $timed.settle_ms + $timed.total_ms + $timed.restarted_in_place) -eq '123400800' + '4212true')
    Check 'a line without the times gives no field and no error' ((Read-StartTimings 'INFO other line').Count -eq 0)
    Check 'a run that never says Puddle is named' ((@(Find-DialogProblems @((Dlg 'Setup' @('a')), (Dlg 'Setup' @('b')), (Dlg 'Setup' @('c')), (Dlg 'Setup' @('d')))) -join ';') -match 'names Puddle')
    Check 'the refusal is found in a message box' (Test-RefusalShown @((Dlg 'Puddle' @("$RefusalText"))))
    Check 'a wrapped refusal is found' (Test-RefusalShown @((Dlg 'Puddle' @($RefusalText.Replace(', then', ",`r`nthen")))))
    Check 'no refusal is found when the upgrade went through' (-not (Test-RefusalShown $pages))
    $refusal = Dlg 'Puddle Setup' @($RefusalText, 'Puddle is running') @((Btn 'OK'))
    Check 'the preparing pages sampled before the refusal are skipped' (@(Skip-PreparingDialogs @($prepare, $prepare, $refusal)).Count -eq 1 -and (Test-RefusalShown @(@(Skip-PreparingDialogs @($prepare, $prepare, $refusal))[0])))
    Check 'a refusal sampled with no preparing page is kept first' (@(Skip-PreparingDialogs @($refusal))[0] -eq $refusal)
    Check 'the preparing page alone is not a refusal' (-not (Test-RefusalShown @(Skip-PreparingDialogs @($prepare))))
    Check 'a shortcut to the program passes' ($null -eq (Find-ShortcutProblem 'C:\x\Puddle\puddle-app.exe' 'C:\X\Puddle\puddle-app.exe'))
    Check 'a shortcut to another program is named' ((Find-ShortcutProblem 'C:\x\Puddle\puddle.exe' 'C:\x\Puddle\puddle-app.exe') -match 'opens .*puddle.exe, not')
    Check 'a shortcut with no target is named' ((Find-ShortcutProblem '' 'C:\x') -match 'no target')
    # The leftover check: the runner's two Mozilla folders and Puddle's data pass; the same name anywhere else does not.
    $was = @("top $env:TEMP")
    Check "the runner's Firefox folders are not leftovers" (@(Get-Leftovers $was ($was + ($RunnerLeftovers | ForEach-Object { "top $_" })) $AllowedLeftovers).Count -eq 0)
    Check 'Puddle data folders are kept only when named' (@(Get-Leftovers $was ($was + "top $DataDir") $AllowedLeftovers).Count -eq 0 -and @(Get-Leftovers $was ($was + "top $DataDir")).Count -eq 1)
    Check 'a Mozilla folder elsewhere is a leftover' (@(Get-Leftovers $was ($was + "top $(Join-Path $env:USERPROFILE 'Mozilla')", "deep $(Join-Path $InstallDir 'Mozilla')") $AllowedLeftovers).Count -eq 2)
    Check 'another new folder in AppData is a leftover' (@(Get-Leftovers $was ($was + "top $(Join-Path $env:APPDATA 'com.example.stray')") $AllowedLeftovers).Count -eq 1)
    Check 'this process sees its own visible windows as none when it has none' (@([PuddleWin]::VisibleWindows(0)).Count -eq 0)
    # The install-folder digest: equal for the same bytes, different when one byte or one file changes.
    $savedInstallDir = $InstallDir
    $InstallDir = Join-Path ([IO.Path]::GetTempPath()) "msi-digest-$([guid]::NewGuid())"
    try {
        New-Item -ItemType Directory -Force -Path (Join-Path $InstallDir 'runtime') | Out-Null
        Set-Content -LiteralPath (Join-Path $InstallDir 'a.exe') -Value 'one'
        Set-Content -LiteralPath (Join-Path $InstallDir 'runtime\b.dll') -Value 'two'
        $d1 = (Get-TreeDigest) -join "`n"
        Check 'the digest is stable' ($d1 -eq ((Get-TreeDigest) -join "`n"))
        Set-Content -LiteralPath (Join-Path $InstallDir 'runtime\b.dll') -Value 'twp'
        Check 'the digest sees one changed byte' ($d1 -ne ((Get-TreeDigest) -join "`n"))
        Set-Content -LiteralPath (Join-Path $InstallDir 'runtime\b.dll') -Value 'two'
        Set-Content -LiteralPath (Join-Path $InstallDir 'c.txt') -Value 'x'
        Check 'the digest sees an added file' ($d1 -ne ((Get-TreeDigest) -join "`n"))
    } finally {
        Remove-Item -LiteralPath $InstallDir -Recurse -Force -ErrorAction SilentlyContinue
        $InstallDir = $savedInstallDir
    }
    # The icon checks: the duck passes, a plain yellow disc (what the installer once shipped) does not.
    $duckIco = Convert-Path (Join-Path $PSScriptRoot '..\crates\puddle-app\icons\icon.ico')
    Check 'the duck icon file is the duck' (-not (Throws { Assert-FileIsDuck $duckIco 'the file' } '.'))
    $discIco = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName() + '.ico')
    $disc = New-Object System.Drawing.Bitmap 256, 256
    $g = [System.Drawing.Graphics]::FromImage($disc)
    $g.FillEllipse((New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(246, 196, 49))), 12, 12, 232, 232)
    $g.Dispose()
    $stream = [IO.File]::Create($discIco)
    ([System.Drawing.Icon]::FromHandle($disc.GetHicon())).Save($stream)
    $stream.Dispose()
    Check 'a yellow disc is refused as the icon' (Throws { Assert-FileIsDuck $discIco 'the file' } 'is not the duck')
    [IO.File]::Delete($discIco)
    if ($failures -gt 0) { Fail "$failures self-test checks failed" }
    Write-Host 'self-test ok'
    return
}

foreach ($path in @($Msi, $BaselineMsi, $UpgradeMsi) | Where-Object { $_ }) {
    Expect (Test-Path -LiteralPath $path) "no such MSI: $path"
}
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null
Expect (-not (Test-Path -LiteralPath $InstallDir)) "$InstallDir exists before the test: not a clean machine"
Expect (-not (Test-Path -LiteralPath $DataDir)) "$DataDir exists before the test: not a clean machine"
Disable-RunnerBackgroundTasks
$before = Get-Footprint

# Whether this machine can boot VMs, decided once. Where it cannot, the boot steps are skipped and
# the run says so (and fails on a pull request: a check that must not pass without running).
$vm = Get-VmFacts
Write-Host "HypervisorPresent=$($vm.Present) HypervisorPlatform=$($vm.Platform)"
$policy = Get-VmPolicy $vm.Present $vm.Platform $env:GITHUB_EVENT_NAME
$skipReason = "Windows Hypervisor Platform is not usable on this machine (HypervisorPresent=$($vm.Present), HypervisorPlatform=$($vm.Platform))"
if ($policy -eq 'fail') {
    Write-Host "::error title=msi boot cannot run::$skipReason; the boot steps must not be skipped on a pull request"
    Fail $skipReason
}
if ($policy -eq 'skip') {
    Write-Host "::warning title=msi boot skipped::$skipReason; the test boot and the workspace were not run (infrastructure, not a test result)"
    if ($env:GITHUB_STEP_SUMMARY) { "### msi: boot steps SKIPPED, $skipReason" | Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY }
}

Step 'the package is per user'
foreach ($path in @($Msi, $BaselineMsi, $UpgradeMsi) | Where-Object { $_ }) {
    Expect (Test-PerUserPackage $path) "$path is not a per-user package (needs no elevation, no ALLUSERS)"
}
Step 'the package names its icon so the shortcut shows it'
foreach ($path in @($Msi, $UpgradeMsi) | Where-Object { $_ }) { Assert-PackageIcons $path }

Step 'the installer page says what it does in plain words'
# The older build of -BaselineMsi is a release made before this text; only the MSIs of this commit are held to it.
foreach ($path in @($Msi, $UpgradeMsi) | Where-Object { $_ }) {
    $rows = @(Get-ActionTextRows $path)
    $problems = @(Find-InstallerTextProblems $rows)
    Expect ($problems.Count -eq 0) "$path does not say what it does in plain words on the Installing page: $($problems -join '; ')"
    # No duration: the copy takes 12 to 23 s, and an update spends its long wait in InstallValidate, which has its own line.
    $copy = @($rows | Where-Object { $_.Action -eq 'InstallFiles' })
    Expect ($copy.Count -eq 1 -and $copy[0].Description -eq "Copying Puddle's files") "$path : InstallFiles says '$($copy.Description)', not the plain text"
}

if ($BaselineMsi) {
    Test-UpgradeFromBaseline $BaselineMsi $UpgradeMsi $policy
    Step 'ok'
    return
}

Install-WithUi $Msi 'msi-install.log' $PlantFootprint
if (-not $PlantFootprint) { Test-CustomSetupAndLog $Msi }
$first = Assert-InstalledLayout
if ($PlantFootprint -eq 'no-shortcut') { Remove-Item -LiteralPath $StartMenuLink -Force }
if ($PlantFootprint -eq 'wrong-shortcut-target') {
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($StartMenuLink)
    $link.TargetPath = Join-Path $InstallDir 'puddle.exe'
    $link.Save()
}
Step 'the Start menu shortcut exists and opens the installed program'
Assert-StartMenuShortcut
Step 'the program and its Start menu shortcut carry the duck icon'
Assert-InstalledIcon
Write-Host "installed version $($first.Version) in $InstallDir"
# The program must report the version of the package it came in (the kept MSI is named by it).
$reported = (& (Join-Path $InstallDir 'puddle.exe') --version) -join ' '
Expect ($reported -match [regex]::Escape($first.Version)) "puddle --version says '$reported' for package version $($first.Version)"
Write-RunnerFacts
Step 'the Start menu shortcut opens a window on "Welcome to Puddle"'
Test-ShortcutOpensWelcome
Assert-InstalledWorks $policy
Step 'the program unpacks the editor into its data folder'
$conn = Start-Installed
try { Wait-EditorUnpacked 'editor-unpack-install' } finally { Stop-Installed }

if ($policy -eq 'run') {
    Step 'the installed program makes a workspace from the stock image, runs a command in it, stops and deletes it'
    $conn = Start-Installed
    try {
        Test-WorkspaceLifecycle $conn
    } finally {
        Stop-Installed
    }
    Step 'a hard kill of the app (TerminateProcess) ends its VMs within 5 s and loses no commit'
    try {
        Test-HardKill
    } finally {
        Stop-Installed
    }
}

Step 'the sign-in switch writes and removes the entry for the installed program'
Expect ($null -eq (Get-LoginEntry)) "a sign-in entry exists before the switch was turned on: $(Get-LoginEntry)"
$conn = Start-Installed
try {
    Set-StartAtLogin $conn $true
    Wait-LoginEntry (Get-ExpectedLoginEntry) 'turning the switch on wrote no entry for the installed program'
    Set-StartAtLogin $conn $false
    Wait-LoginEntry $null 'turning the switch off left the entry'
    # Left on for what follows: the upgrade and the uninstall must deal with a real entry.
    Set-StartAtLogin $conn $true
    Wait-LoginEntry (Get-ExpectedLoginEntry) 'turning the switch on again wrote no entry'
} finally {
    Stop-Installed
}

Step 'a launch with the sign-in entry command (--at-login) shows the tray icon and no window'
Test-AtLoginLaunch $PlantFootprint

$current = $Msi
if ($UpgradeMsi) {
    Step 'the upgrade refuses while the program, or a workspace, runs; then it goes through once Puddle is quit'
    $conn = Start-Installed
    try {
        Assert-UpgradeRefused $UpgradeMsi 'with the program running' 'msi-upgrade-refused-app.log' $first.Version
        # What the same refusal looks like to a person: a dialog whose text UI Automation reads.
        # -PlantFootprint no-refusal quits the program first, so the installer has nothing to refuse.
        if ($PlantFootprint -eq 'no-refusal') { Stop-Installed }
        Assert-UpgradeRefusalDialog $UpgradeMsi $first.Version
        if ($policy -eq 'run') {
            $name = 'refusal-test'
            $wsId = New-Workspace $conn $name
            Wait-WorkspaceRunning $conn $wsId $name $CreateBudgetSec | Out-Null
            Expect (@(Get-RuntimeProcesses).Count -gt 0) 'no workspace runtime process runs, so the refusal below would prove nothing'
            Assert-UpgradeRefused $UpgradeMsi 'with a workspace running' 'msi-upgrade-refused-workspace.log' $first.Version
            Expect ($null -ne (Get-WorkspaceNow $conn $wsId) -and (Get-WorkspaceNow $conn $wsId).status -eq 'running') 'the refused upgrade did not leave the workspace running'
            Stop-Workspace $conn $wsId $name
            Remove-Workspace $conn $wsId $name
        }
    } finally {
        # Quitting is the user's act; the test's stand-in for it ends what runs from the install folder.
        Stop-Installed
    }

    Step 'upgrade keeps what the first run wrote'
    $marker = Join-Path $DataDir 'upgrade-marker.txt'
    Set-Content -LiteralPath $marker -Value ([guid]::NewGuid().ToString())
    $markerText = Get-Content -LiteralPath $marker -Raw
    $dataBefore = @(Get-ChildItem -LiteralPath $DataDir -Recurse -Force -File | ForEach-Object { $_.FullName } | Sort-Object)
    Expect ($dataBefore.Count -gt 1) 'the first run wrote nothing but the marker to the data folder'

    Invoke-Msiexec @('/i', "`"$UpgradeMsi`"") 'msi-upgrade.log'
    $second = Assert-InstalledLayout
    Expect ($second.Version -ne $first.Version) "the upgrade left version $($second.Version) installed"
    Write-Host "upgraded $($first.Version) to $($second.Version)"
    Expect ((Get-Content -LiteralPath $marker -Raw) -eq $markerText) 'the upgrade changed the marker in the data folder'
    # The upgrade removes the old version first; that must not take the sign-in entry with it
    # (checked before the program is started again: the program would write it back itself).
    Expect ((Get-LoginEntry) -eq (Get-ExpectedLoginEntry)) "the upgrade removed or changed the sign-in entry: '$(Get-LoginEntry)'"
    # The first run's files are still there (the connection file is rewritten by every start).
    $dataAfter = @(Get-ChildItem -LiteralPath $DataDir -Recurse -Force -File | ForEach-Object { $_.FullName })
    $lost = @($dataBefore | Where-Object { $dataAfter -notcontains $_ })
    Expect ($lost.Count -eq 0) "the upgrade removed data files: $($lost -join ', ')"
    Assert-InstalledWorks $policy
    Step 'the upgraded program has the editor it brought (unpacked again only for another archive)'
    $conn = Start-Installed
    try { Wait-EditorUnpacked 'editor-unpack-upgrade' } finally { Stop-Installed }
    $current = $UpgradeMsi

    Step 'the lower version does not install over the higher one, and what the higher one holds stays'
    Assert-DowngradeRefused $Msi $second.Version 'msi-downgrade-refused.log'
    Expect ((Get-Content -LiteralPath $marker -Raw) -eq $markerText) 'the refused downgrade changed the marker in the data folder'
    $dataKept = @(Get-ChildItem -LiteralPath $DataDir -Recurse -Force -File | ForEach-Object { $_.FullName })
    $lostToDowngrade = @($dataAfter | Where-Object { $dataKept -notcontains $_ })
    Expect ($lostToDowngrade.Count -eq 0) "the refused downgrade removed data files: $($lostToDowngrade -join ', ')"
    Assert-InstalledWorks $policy
}

Expect ((Get-LoginEntry) -eq (Get-ExpectedLoginEntry)) 'the sign-in entry is not in place before the uninstall: the check below would prove nothing'
Invoke-Msiexec @('/x', "`"$current`"") 'msi-uninstall.log'
Step 'uninstall leaves nothing outside the data folders'
Stop-Installed
Expect (-not (Test-Path -LiteralPath $InstallDir)) "$InstallDir is still there after the uninstall: $(
    (Get-ChildItem -LiteralPath $InstallDir -Recurse -Force -ErrorAction SilentlyContinue | Select-Object -First 5 | ForEach-Object FullName) -join ', ')"
Expect (@(Get-UninstallEntries).Count -eq 0) 'the Add or remove programs entry is still there'
$strays = @(Get-Process -Name 'msb', 'puddle-app', 'puddle' -ErrorAction SilentlyContinue)
Expect ($strays.Count -eq 0) "the uninstall left Puddle processes running: $(($strays | ForEach-Object { "$($_.Name) $($_.Id)" }) -join ', ')"
Expect ($null -eq (Get-LoginEntry)) "the uninstall left the sign-in entry, which would start a program that is gone at every sign-in: $(Get-LoginEntry)"
$after = Get-Footprint
$added = @($after | Where-Object { $before -notcontains $_ })
$unexpected = Get-Leftovers $before $after $AllowedLeftovers
Expect ($unexpected.Count -eq 0) "the uninstall left: $(($unexpected | ForEach-Object { Format-Leftover $_ }) -join '; ')"
$removed = @($before | Where-Object { $after -notcontains $_ })
Write-Host "left behind on purpose: $(($added | ForEach-Object { $_ -replace '^\w+ ', '' }) -join ', ')"
Write-Host "gone from the machine since the start (not Puddle's): $($removed.Count)"
if ($policy -eq 'run') { Test-UninstallKeepsData $current $PlantFootprint }
Test-UninstallRunningApp $current $policy
Test-UninstallEdges $current
Step 'ok'
