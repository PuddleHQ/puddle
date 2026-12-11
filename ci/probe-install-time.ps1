# SPDX-License-Identifier: AGPL-3.0-or-later
# PROBE (T-3477, never lands): where an install and an update of Puddle's MSI spend their time, with Microsoft
# Defender's real-time scanning off (the hosted runner's default) or on. Writes one msiexec verbose log per run and
# timings.tsv to -LogDir; the per-action split is parsed from the logs afterwards.
param(
    [Parameter(Mandatory)][string]$V010,
    [Parameter(Mandatory)][string]$V021,
    [Parameter(Mandatory)][string]$DevA,
    [Parameter(Mandatory)][string]$DevB,
    [Parameter(Mandatory)][string]$LogDir,
    [Parameter(Mandatory)][ValidateSet('off', 'on')][string]$Defender,
    [switch]$Dump,
    [string]$Round = '1',
    [switch]$NoDefenderSetup,
    [string]$Tool = ''
)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null
$Timings = Join-Path $LogDir 'timings.tsv'
if (-not (Test-Path -LiteralPath $Timings)) { "label`twall_s`texit`tdefender_cpu_s`tfiles_after`tnote" | Set-Content -LiteralPath $Timings }
$InstallDir = Join-Path $env:LOCALAPPDATA 'Programs\Puddle'

function Note([string]$m) { Write-Host "PROBE: $m" }

function DefenderCpu {
    try {
        $p = Get-CimInstance Win32_Process -Filter "Name='MsMpEng.exe'"
        if ($p) { return [math]::Round(($p.KernelModeTime + $p.UserModeTime) / 1e7, 2) }
    } catch { }
    return -1
}

function FileCount([string]$Dir = $InstallDir) {
    if (Test-Path -LiteralPath $Dir) { return [System.IO.Directory]::GetFiles($Dir, '*', [System.IO.SearchOption]::AllDirectories).Length }
    return 0
}

function Timed([string]$Label, [scriptblock]$Body, [string]$Remark = '') {
    $cpu0 = DefenderCpu
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $exit = 0
    try { $exit = & $Body } catch { $exit = "ERR $($_.Exception.Message -replace '\s+', ' ')" }
    $sw.Stop()
    $cpu1 = DefenderCpu
    $line = "{0}`t{1:N1}`t{2}`t{3:N1}`t{4}`t{5}" -f $Label, $sw.Elapsed.TotalSeconds, (@($exit)[-1]), ($cpu1 - $cpu0), (FileCount), $Remark
    Add-Content -LiteralPath $Timings -Value $line
    Note "TIMING $line"
}

function Msi([string]$Label, [string[]]$Arguments, [string]$Remark = '') {
    $log = Join-Path $LogDir "$Label.log"
    $all = $Arguments + @('/qn', '/norestart', '/l*v', "`"$log`"")
    Timed $Label { (Start-Process -FilePath 'msiexec.exe' -ArgumentList $all -Wait -PassThru).ExitCode } $Remark
}
function Install([string]$Label, [string]$Package, [string[]]$Extra = @(), [string]$Remark = '') {
    Msi $Label (@('/i', "`"$Package`"") + $Extra) $Remark
}
function Uninstall([string]$Label, [string]$Package) { Msi $Label @('/x', "`"$Package`"") }

# ---- Windows Installer database access (COM, late bound) ----
function Com($o, [string]$Name, [string]$Kind, $CallArgs) { $o.GetType().InvokeMember($Name, $Kind, $null, $o, $CallArgs) }
function Release($o) { if ($null -ne $o) { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($o) } }
function OpenDb([string]$Path, [int]$Mode) {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $db = Com $installer 'OpenDatabase' 'InvokeMethod' @([string]$Path, $Mode)
    return @($installer, $db)
}
function CloseDb($pair) { Release $pair[1]; Release $pair[0]; [GC]::Collect(); [GC]::WaitForPendingFinalizers() }
function Rows($db, [string]$Sql, [int]$Cols) {
    $view = Com $db 'OpenView' 'InvokeMethod' @($Sql)
    Com $view 'Execute' 'InvokeMethod' $null | Out-Null
    $out = [System.Collections.Generic.List[string]]::new()
    while ($true) {
        $row = Com $view 'Fetch' 'InvokeMethod' $null
        if ($null -eq $row) { break }
        $cells = for ($i = 1; $i -le $Cols; $i++) { [string](Com $row 'StringData' 'GetProperty' @($i)) }
        $out.Add(($cells -join "`t"))
        Release $row
    }
    Com $view 'Close' 'InvokeMethod' $null | Out-Null
    Release $view
    return $out
}
function Exec($db, [string]$Sql) {
    $view = Com $db 'OpenView' 'InvokeMethod' @($Sql)
    Com $view 'Execute' 'InvokeMethod' $null | Out-Null
    Com $view 'Close' 'InvokeMethod' $null | Out-Null
    Release $view
}
function DumpMsi([string]$Path, [string]$Name) {
    $pair = OpenDb $Path 0
    $db = $pair[1]
    $tables = [ordered]@{
        File          = @('SELECT `File`, `Component_`, `FileName`, `FileSize`, `Version`, `Sequence` FROM `File`', 6)
        Component     = @('SELECT `Component`, `ComponentId`, `Directory_`, `Attributes`, `KeyPath` FROM `Component`', 5)
        Directory     = @('SELECT `Directory`, `Directory_Parent`, `DefaultDir` FROM `Directory`', 3)
        MsiFileHash   = @('SELECT `File_`, `HashPart1`, `HashPart2`, `HashPart3`, `HashPart4` FROM `MsiFileHash`', 5)
        Media         = @('SELECT `DiskId`, `LastSequence`, `Cabinet` FROM `Media`', 3)
        Property      = @('SELECT `Property`, `Value` FROM `Property`', 2)
        ExecSequence  = @('SELECT `Action`, `Condition`, `Sequence` FROM `InstallExecuteSequence`', 3)
        Upgrade       = @('SELECT `UpgradeCode`, `VersionMin`, `VersionMax`, `Attributes`, `ActionProperty` FROM `Upgrade`', 5)
    }
    foreach ($t in $tables.Keys) {
        try {
            $rows = Rows $db $tables[$t][0] $tables[$t][1]
            Set-Content -LiteralPath (Join-Path $LogDir "table-$Name-$t.tsv") -Value $rows
            Note "dump $Name ${t}: $($rows.Count) rows"
        } catch { Note "dump $Name ${t} failed: $($_.Exception.Message)" }
    }
    CloseDb $pair
}
# A copy of an MSI with a new product code and package code (an upgrade to "another product version" with the very
# same files and component ids) and, with -Late, RemoveExistingProducts moved to after InstallFinalize.
function Variant([string]$Source, [string]$Target, [switch]$NewCodes, [switch]$Late) {
    Copy-Item -LiteralPath $Source -Destination $Target -Force
    $pair = OpenDb $Target 1
    $db = $pair[1]
    if ($NewCodes) {
        $code = '{' + [guid]::NewGuid().ToString().ToUpper() + '}'
        Exec $db ('UPDATE `Property` SET `Value`=''' + $code + ''' WHERE `Property`=''ProductCode''')
        $si = Com $db 'SummaryInformation' 'GetProperty' @(1)
        Com $si 'Property' 'SetProperty' @(9, [string]('{' + [guid]::NewGuid().ToString().ToUpper() + '}')) | Out-Null
        Com $si 'Persist' 'InvokeMethod' $null | Out-Null
        Release $si
    }
    if ($Late) {
        $fin = [int](@(Rows $db 'SELECT `Sequence` FROM `InstallExecuteSequence` WHERE `Action`=''InstallFinalize''' 1)[0])
        Exec $db ('UPDATE `InstallExecuteSequence` SET `Sequence`=' + ($fin + 1) + ' WHERE `Action`=''RemoveExistingProducts''')
    }
    Com $db 'Commit' 'InvokeMethod' $null | Out-Null
    $seq = Rows $db 'SELECT `Action`, `Sequence` FROM `InstallExecuteSequence` WHERE `Action`=''RemoveExistingProducts''' 2
    $pc = Rows $db 'SELECT `Value` FROM `Property` WHERE `Property`=''ProductCode''' 1
    CloseDb $pair
    Note "variant $(Split-Path -Leaf $Target): $seq, ProductCode $pc"
}

# A copy of an MSI without the components under runtime\code-server (their File, Component and FeatureComponents
# rows deleted; the cabinet keeps the files, Windows Installer skips them): what the package would install if
# code-server travelled as one archive. An upper bound: the cabinet is still read through.
function Slim([string]$Source, [string]$Target) {
    Copy-Item -LiteralPath $Source -Destination $Target -Force
    $pair = OpenDb $Target 1
    $db = $pair[1]
    $dirs = @{}
    foreach ($r in (Rows $db 'SELECT `Directory`, `Directory_Parent`, `DefaultDir` FROM `Directory`' 3)) {
        $c = $r -split "`t"
        $name = ($c[2] -split ':')[0]
        if ($name -match '\|') { $name = ($name -split '\|')[1] }
        $dirs[$c[0]] = @($c[1], $name)
    }
    $pathOf = {
        param($id)
        $parts = @()
        $guard = 0
        while ($id -and $dirs.ContainsKey($id) -and $guard -lt 64) { $parts = @($dirs[$id][1]) + $parts; $id = $dirs[$id][0]; $guard++ }
        $parts -join '\'
    }
    $kill = [System.Collections.Generic.List[string]]::new()
    $kept = 0
    foreach ($r in (Rows $db 'SELECT `Component`, `Directory_` FROM `Component`' 2)) {
        $c = $r -split "`t"
        if ((& $pathOf $c[1]) -match '\\runtime\\code-server(\\|$)') { $kill.Add($c[0]) } else { $kept++ }
    }
    Note "slim: deleting $($kill.Count) components under runtime\code-server, keeping $kept"
    $q = [string][char]39
    foreach ($k in $kill) {
        Exec $db ('DELETE FROM `File` WHERE `Component_`=' + $q + $k + $q)
        Exec $db ('DELETE FROM `FeatureComponents` WHERE `Component_`=' + $q + $k + $q)
        Exec $db ('DELETE FROM `Component` WHERE `Component`=' + $q + $k + $q)
        try { Exec $db ('DELETE FROM `CreateFolder` WHERE `Component_`=' + $q + $k + $q) } catch { }
    }
    Com $db 'Commit' 'InvokeMethod' $null | Out-Null
    $left = @(Rows $db 'SELECT `File` FROM `File`' 1).Count
    CloseDb $pair
    Note "slim $(Split-Path -Leaf $Target): $left files left in the File table"
}

# ---- Defender ----
function DefenderState([string]$Tag) {
    Note "Defender state ($Tag):"
    try {
        Get-MpComputerStatus | Select-Object AMServiceEnabled, AntispywareEnabled, AntivirusEnabled, RealTimeProtectionEnabled, OnAccessProtectionEnabled, IoavProtectionEnabled, BehaviorMonitorEnabled, AMRunningMode, AntivirusSignatureLastUpdated, AMProductVersion, AMEngineVersion, IsTamperProtected | Format-List | Out-String | Write-Host
        Get-MpPreference | Select-Object Disable*, Exclusion*, MAPSReporting, SubmitSamplesConsent, ScanAvgCPULoadFactor, EnableLowCpuPriority | Format-List | Out-String -Width 400 | Write-Host
    } catch { Note "Defender state failed: $($_.Exception.Message)" }
    foreach ($k in 'HKLM:\SOFTWARE\Policies\Microsoft\Windows Defender', 'HKLM:\SOFTWARE\Policies\Microsoft\Windows Defender\Real-Time Protection', 'HKLM:\SOFTWARE\Policies\Microsoft\Windows Advanced Threat Protection') {
        if (Test-Path $k) { Note "policy key $k"; Get-ItemProperty $k | Out-String | Write-Host }
    }
}
# True when a freshly written EICAR test file is caught (removed, unreadable or reported) within the wait.
function EicarCaught([int]$WaitSec) {
    $dir = Join-Path $env:LOCALAPPDATA 'Programs\puddle-probe-eicar'
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $file = Join-Path $dir 'eicar.com'
    $text = 'X5O!P%@AP[4\PZX54(P^)7CC)7}$' + 'EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*'
    $caught = $false
    try { [System.IO.File]::WriteAllText($file, $text) } catch { $caught = $true; Note "EICAR write refused: $($_.Exception.Message)" }
    $deadline = (Get-Date).AddSeconds($WaitSec)
    while (-not $caught -and (Get-Date) -lt $deadline) {
        Start-Sleep -Seconds 2
        if (-not (Test-Path -LiteralPath $file)) { $caught = $true; break }
        try { [void][System.IO.File]::ReadAllText($file) } catch { $caught = $true; Note "EICAR read refused: $($_.Exception.Message)" }
    }
    Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue
    return $caught
}
function DefenderOn {
    foreach ($k in 'HKLM:\SOFTWARE\Policies\Microsoft\Windows Defender', 'HKLM:\SOFTWARE\Policies\Microsoft\Windows Defender\Real-Time Protection') {
        foreach ($v in 'DisableAntiSpyware', 'DisableAntiVirus', 'DisableRealtimeMonitoring', 'DisableBehaviorMonitoring', 'DisableOnAccessProtection', 'DisableScanOnRealtimeEnable', 'DisableIOAVProtection') {
            if ((Test-Path $k) -and ($null -ne (Get-ItemProperty $k -Name $v -ErrorAction SilentlyContinue))) { Remove-ItemProperty $k -Name $v -Force; Note "removed policy $k\$v" }
        }
    }
    $atp = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows Advanced Threat Protection'
    if ((Test-Path $atp) -and ($null -ne (Get-ItemProperty $atp -Name ForceDefenderPassiveMode -ErrorAction SilentlyContinue))) { Remove-ItemProperty $atp -Name ForceDefenderPassiveMode -Force; Note 'removed ForceDefenderPassiveMode' }
    try { Start-Service WinDefend -ErrorAction Stop } catch { Note "Start-Service WinDefend: $($_.Exception.Message)" }
    $p = Get-MpPreference
    foreach ($x in @($p.ExclusionPath)) { if ($x) { try { Remove-MpPreference -ExclusionPath $x; Note "removed exclusion path $x" } catch { Note "exclusion path ${x}: $($_.Exception.Message)" } } }
    foreach ($x in @($p.ExclusionProcess)) { if ($x) { try { Remove-MpPreference -ExclusionProcess $x; Note "removed exclusion process $x" } catch { Note "exclusion process ${x}: $($_.Exception.Message)" } } }
    foreach ($x in @($p.ExclusionExtension)) { if ($x) { try { Remove-MpPreference -ExclusionExtension $x; Note "removed exclusion extension $x" } catch { Note "exclusion extension ${x}: $($_.Exception.Message)" } } }
    # The runner agent itself stays excluded (3 of 4 legs without this lost the runner): its processes and its own
    # folders, never the install folder, the profile, the temp folder or the folder the MSIs lie in.
    $agentDirs = @(Get-Process Runner.Listener, Runner.Worker -ErrorAction SilentlyContinue | ForEach-Object { try { Split-Path (Split-Path $_.Path) } catch { } } | Sort-Object -Unique)
    foreach ($x in ($agentDirs + @('C:\actions-runner', 'C:\hostedtoolcache', (Join-Path $env:GITHUB_WORKSPACE '..\..\_actions')))) {
        if ($x -and (Test-Path $x)) { try { $full = (Resolve-Path $x).Path; Add-MpPreference -ExclusionPath $full; Note "kept excluded: $full" } catch { Note "exclusion ${x}: $($_.Exception.Message)" } }
    }
    foreach ($x in 'Runner.Listener.exe', 'Runner.Worker.exe', 'Runner.PluginHost.exe', 'hosted-compute-agent.exe', 'provjobd.exe') {
        try { Add-MpPreference -ExclusionProcess $x } catch { }
    }
    $settings = [ordered]@{
        DisableRealtimeMonitoring = $false; DisableBehaviorMonitoring = $false; DisableIOAVProtection = $false
        DisableScriptScanning = $false; DisableArchiveScanning = $false; DisableBlockAtFirstSeen = $false
        DisableRemovableDriveScanning = $false; DisableScanningNetworkFiles = $false; DisableCatchupFullScan = $true
        MAPSReporting = 0; SubmitSamplesConsent = 2; ScanAvgCPULoadFactor = 50
    }
    foreach ($s in $settings.Keys) {
        $one = @{ $s = $settings[$s] }
        try { Set-MpPreference @one; Note "set $s = $($settings[$s])" } catch { Note "set $s failed: $($_.Exception.Message)" }
    }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    try { Update-MpSignature -ErrorAction Stop; Note "signatures updated in $([int]$sw.Elapsed.TotalSeconds) s" } catch { Note "Update-MpSignature: $($_.Exception.Message)" }
    $deadline = (Get-Date).AddSeconds(180)
    while ((Get-Date) -lt $deadline) {
        try { if ((Get-MpComputerStatus).RealTimeProtectionEnabled) { break } } catch { }
        Start-Sleep -Seconds 5
    }
}

Note "runner: $((Get-CimInstance Win32_Processor | Select-Object -First 1).Name), $([Environment]::ProcessorCount) logical processors, $([math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)) GB"
Get-Volume | Where-Object DriveLetter | Format-Table DriveLetter, FileSystemType, Size, SizeRemaining | Out-String | Write-Host
Note "LOCALAPPDATA=$env:LOCALAPPDATA TEMP=$env:TEMP LogDir=$LogDir"
DefenderState 'as the runner comes'
if ($NoDefenderSetup) {
    Note 'Defender was set up by an earlier step of this job'
} elseif ($Defender -eq 'on') {
    DefenderOn
    DefenderState 'after switching it on'
    $caught = EicarCaught 90
    Note "EICAR test file caught: $caught"
    if (-not $caught) { throw 'Defender real-time scanning is not active (the EICAR test file was left alone): numbers from this leg would not be Defender numbers' }
} else {
    Note "EICAR test file caught: $(EicarCaught 15) (expected False on this leg)"
}
$rt = try { (Get-MpComputerStatus).RealTimeProtectionEnabled } catch { 'unknown' }
Add-Content -LiteralPath $Timings -Value "defender-$Defender`t0`t0`t0`t0`treal-time=$rt"

if ($Dump) {
    DumpMsi $V010 'v010'; DumpMsi $V021 'v021'; DumpMsi $DevA 'devA'; DumpMsi $DevB 'devB'
}

$work = Join-Path $env:RUNNER_TEMP 'probe-variants'
New-Item -ItemType Directory -Force -Path $work | Out-Null
$Bp = Join-Path $work 'devB-newcodes.msi'          # same files, new product: an upgrade as shipped (remove first)
$Bl = Join-Path $work 'devB-newcodes-late.msi'     # same files, new product, old version removed last
$BlReal = Join-Path $work 'devB-late.msi'          # develop B itself, old version removed last (for A to B)
if ($Round -eq '1') {
    Variant $DevB $Bp -NewCodes
    Variant $DevB $Bl -NewCodes -Late
    Variant $DevB $BlReal -Late
}

function Round1 {
# ---- the runs ----
Install '01-install-v021' $V021
Install '02-upgrade-v021-devA' $DevA
Install '03-upgrade-devA-devB' $DevB
Uninstall '04-uninstall-devB' $DevB
Install '05-install-v010' $V010
Install '06-upgrade-v010-devB' $DevB
Uninstall '07-uninstall-devB' $DevB
Install '08-install-devB' $DevB
Install '09-upgrade-devB-same-files-early' $Bp
Uninstall '10-uninstall' $Bp
Install '11-install-devB' $DevB
Install '12-upgrade-devB-same-files-late-omus' $Bl @('REINSTALLMODE=omus')
Note "after 12: app exe present: $(Test-Path (Join-Path $InstallDir 'puddle-app.exe')), files $(FileCount)"
Uninstall '13-uninstall' $Bl
Install '14-install-v021' $V021
Install '15-upgrade-v021-devA-norollback' $DevA @('DISABLEROLLBACK=1')
Uninstall '16-uninstall-devA' $DevA
Install '17-install-devA' $DevA
Install '18-upgrade-devA-devB-late-omus' $BlReal @('REINSTALLMODE=omus')
Note "after 18 (two real builds, old removed last): app exe present: $(Test-Path (Join-Path $InstallDir 'puddle-app.exe')), files $(FileCount)"
Uninstall '19-uninstall' $BlReal
if (FileCount) { Note "after 19: $(FileCount) files left in $InstallDir; removing them"; Remove-Item -LiteralPath $InstallDir -Recurse -Force -ErrorAction SilentlyContinue }

}

# ---- round 2: a package without the code-server tree, and Windows Installer's fast-install switch ----
function Round2 {
    $slim = Join-Path $work 'devB-slim.msi'
    $slimNew = Join-Path $work 'devB-slim-newcodes.msi'
    Slim $DevB $slim
    Variant $slim $slimNew -NewCodes
    Install '31-install-slim' $slim
    Install '32-upgrade-slim-slim-early' $slimNew
    Uninstall '33-uninstall-slim' $slimNew
    Install '34-install-devB-fast7' $DevB @('MSIFASTINSTALL=7')
    Uninstall '35-uninstall-devB' $DevB
    Install '36-install-v021' $V021
    Install '37-upgrade-v021-devB-fast7' $DevB @('MSIFASTINSTALL=7')
    Uninstall '38-uninstall-devB' $DevB
    Install '39-install-v021' $V021
    Install '40-upgrade-v021-devB' $DevB
    Uninstall '41-uninstall-devB' $DevB
    Install '42-install-devB' $DevB
    Uninstall '43-uninstall-devB' $DevB
}
# ---- round 3: is the first read of each installed file what costs? and what an unsigned program of ours pays ----
function Round3 {
    Install '50-install-devB' $DevB
    Timed 'tool-read-installed-first' { & $Tool read $InstallDir | Write-Host; $LASTEXITCODE }
    Timed 'tool-read-installed-second' { & $Tool read $InstallDir | Write-Host; $LASTEXITCODE }
    Uninstall '51-uninstall-devB' $DevB
    Install '52-install-v021' $V021
    Timed 'tool-read-v021-first' { & $Tool read $InstallDir | Write-Host; $LASTEXITCODE }
    Install '53-upgrade-v021-devB-after-a-read' $DevB
    Uninstall '54-uninstall-devB' $DevB
    Install '55-install-v021' $V021
    Install '56-upgrade-v021-devB' $DevB
    Uninstall '57-uninstall-devB' $DevB
}
function Archive {
Install '20-install-devB' $DevB

# ---- one archive against thousands of small files (the installed code-server tree) ----
$src = Join-Path $InstallDir 'runtime\code-server'
if (-not (Test-Path -LiteralPath $src)) { $src = Join-Path $InstallDir 'runtime' }
$files = [System.IO.Directory]::GetFiles($src, '*', [System.IO.SearchOption]::AllDirectories)
$bytes = ($files | ForEach-Object { ([System.IO.FileInfo]$_).Length } | Measure-Object -Sum).Sum
Note "archive source $src : $($files.Length) files, $([math]::Round($bytes / 1MB, 1)) MB; whole install: $(FileCount) files"
Get-ChildItem -LiteralPath $InstallDir -Directory -Recurse -Depth 2 | ForEach-Object {
    "{0}`t{1}" -f (FileCount $_.FullName), $_.FullName.Substring($InstallDir.Length)
} | Set-Content -LiteralPath (Join-Path $LogDir 'installed-dirs.tsv')
$arc = Join-Path $env:LOCALAPPDATA 'puddle-probe'
Remove-Item -LiteralPath $arc -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $arc | Out-Null
Add-Type -AssemblyName System.IO.Compression.FileSystem
Add-Type -Namespace Probe -Name Native -MemberDefinition '[DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateHardLink(string lpFileName, string lpExistingFileName, IntPtr lpSecurityAttributes);'
$tarExe = Join-Path $env:SystemRoot 'System32\tar.exe'
Timed 'arc-make-tar' { & $tarExe -cf (Join-Path $arc 'cs.tar') -C $src . ; $LASTEXITCODE }
Timed 'arc-make-tgz' { & $tarExe -czf (Join-Path $arc 'cs.tgz') -C $src . ; $LASTEXITCODE }
Timed 'arc-make-zip' { [System.IO.Compression.ZipFile]::CreateFromDirectory($src, (Join-Path $arc 'cs.zip'), [System.IO.Compression.CompressionLevel]::Optimal, $false); 0 }
foreach ($a in 'cs.tar', 'cs.tgz', 'cs.zip') { Note "archive $a : $([math]::Round((Get-Item (Join-Path $arc $a)).Length / 1MB, 1)) MB" }
function Fresh([string]$Name) { $d = Join-Path $arc $Name; New-Item -ItemType Directory -Force -Path $d | Out-Null; return $d }
foreach ($round in 1, 2) {
    $d = Fresh "tar$round";  Timed "arc-extract-tar-r$round" { & $tarExe -xf (Join-Path $arc 'cs.tar') -C $d; $LASTEXITCODE }
    Note "tar$round holds $(FileCount $d) files"
    $d = Fresh "tgz$round";  Timed "arc-extract-tgz-r$round" { & $tarExe -xf (Join-Path $arc 'cs.tgz') -C $d; $LASTEXITCODE }
    $d = Join-Path $arc "zip$round"; Timed "arc-extract-zip-dotnet-r$round" { [System.IO.Compression.ZipFile]::ExtractToDirectory((Join-Path $arc 'cs.zip'), $d); 0 }
    $d = Fresh "rc1-$round"; Timed "arc-copy-robocopy-1thread-r$round" { robocopy $src $d /E /MT:1 /NFL /NDL /NJH /NJS /NP /R:0 | Out-Null; $LASTEXITCODE }
    $d = Fresh "rc8-$round"; Timed "arc-copy-robocopy-8threads-r$round" { robocopy $src $d /E /MT:8 /NFL /NDL /NJH /NJS /NP /R:0 | Out-Null; $LASTEXITCODE }
    $d = Fresh "hl$round"
    Timed "arc-hardlink-tree-r$round" {
        $failed = 0
        foreach ($dir in [System.IO.Directory]::GetDirectories($src, '*', [System.IO.SearchOption]::AllDirectories)) { [void][System.IO.Directory]::CreateDirectory((Join-Path $d $dir.Substring($src.Length + 1))) }
        foreach ($f in $files) { if (-not [Probe.Native]::CreateHardLink((Join-Path $d $f.Substring($src.Length + 1)), $f, [IntPtr]::Zero)) { $failed++ } }
        $failed
    }
    if ($Tool) {
        $d = Join-Path $arc "rtar$round"; Timed "arc-extract-tar-own-program-r$round" { & $Tool untar (Join-Path $arc 'cs.tar') $d | Write-Host; $LASTEXITCODE }
        $d = Join-Path $arc "rtgz$round"; Timed "arc-extract-tgz-own-program-r$round" { & $Tool untgz (Join-Path $arc 'cs.tgz') $d | Write-Host; $LASTEXITCODE }
        $d = Join-Path $arc "rhl$round"; Timed "arc-hardlink-own-program-r$round" { & $Tool link $src $d | Write-Host; $LASTEXITCODE }
    }
    Timed "arc-copy-one-big-file-r$round" { Copy-Item -LiteralPath (Join-Path $arc 'cs.tar') -Destination (Join-Path $arc "big$round.tar"); 0 }
    Timed "arc-delete-tree-r$round" { [System.IO.Directory]::Delete((Join-Path $arc "tar$round"), $true); 0 }
}
Remove-Item -LiteralPath $arc -Recurse -Force -ErrorAction SilentlyContinue
Uninstall '21-uninstall-devB' $DevB
Note "files left after the last uninstall: $(FileCount)"
}

switch ($Round) {
    '1' { Round1; Archive }
    '2' { Round2; Archive }
    '3' { Round3; Archive }
    '4a' { $slim = Join-Path $work 'devB-slim.msi'; $slimNew = Join-Path $work 'devB-slim-newcodes.msi'; Slim $DevB $slim; Variant $slim $slimNew -NewCodes
           Install '31-install-slim' $slim; Install '32-upgrade-slim-slim-early' $slimNew; Uninstall '33-uninstall-slim' $slimNew }
    '4b' { Round3 }
    '4c' { Archive }
    default { throw "unknown round $Round" }
}
DefenderState 'at the end'
Get-Content -LiteralPath $Timings | Write-Host
exit 0
