<#
.SYNOPSIS
Installs glint on Windows: the programs, PawnIO for memory lights and the processor temperature,
the group `glint`, and the service `glintd`.

.DESCRIPTION
Run it from a build (`cargo build --release` first) or from an unpacked release. It asks for
administrator rights by itself. An existing configuration is never changed.

  -Config <file>   copies a configuration to C:\ProgramData\glint\config.toml, replacing one
  -NoPawnIO        skips PawnIO: no memory lights, and no `coretemp` processor sensor
  -Uninstall       removes the service and the programs, keeps C:\ProgramData\glint
#>
[CmdletBinding()]
param(
    [string]$Config,
    [switch]$NoPawnIO,
    [switch]$Uninstall,
    # Who joins the group `glint`. The elevated copy of this script is told who started it.
    [string]$Member = "$env:USERDOMAIN\$env:USERNAME"
)

Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'

$Service = 'glintd'
$Group = 'glint'
$Programs = Join-Path $env:ProgramFiles 'glint'
$Data = Join-Path $env:ProgramData 'glint'
# Signed modules for PawnIO, see https://github.com/namazso/PawnIO.Modules.
$ModulesUrl = 'https://github.com/namazso/PawnIO.Modules/releases/download/0.2.12/release_0_2_12.zip'
$ModulesSha256 = '09698897ce19b92f1043a2e322cfcf0b1fe823e0b576971b178a65244fb0af9d'
$Modules = @('SmbusI801.bin', 'IntelMSR.bin', 'COPYING')

function Say([string]$Text) { Write-Host "==> $Text" -ForegroundColor Cyan }

function Test-Admin {
    $me = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
    $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if (-not (Test-Admin)) {
    $line = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"",
        '-Member', "`"$Member`"")
    if ($Config) { $line += @('-Config', "`"$((Resolve-Path $Config).Path)`"") }
    if ($NoPawnIO) { $line += '-NoPawnIO' }
    if ($Uninstall) { $line += '-Uninstall' }
    $process = Start-Process powershell -Verb RunAs -ArgumentList $line -Wait -PassThru
    exit $process.ExitCode
}

function Stop-Glint {
    $existing = Get-Service $Service -ErrorAction SilentlyContinue
    if ($existing -and $existing.Status -ne 'Stopped') {
        Say "Stopping $Service, which gives all devices back"
        Stop-Service $Service
    }
    $existing
}

function Set-MachinePath([scriptblock]$Change) {
    $key = 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
    $old = (Get-ItemProperty $key).Path
    $parts = @($old -split ';' | Where-Object { $_ -and $_.TrimEnd('\') -ne $Programs })
    $new = (& $Change $parts) -join ';'
    if ($new -ne $old) { Set-ItemProperty $key -Name Path -Value $new -Type ExpandString }
}

if ($Uninstall) {
    if (Stop-Glint) {
        Say "Removing the service $Service"
        & sc.exe delete $Service | Out-Null
    }
    Set-MachinePath { param($parts) $parts }
    if (Test-Path $Programs) { Remove-Item -Recurse -Force $Programs }
    Say "Removed. $Data, the group $Group and PawnIO are still there."
    exit 0
}

# The programs: next to this script in a release, or in the build of this source tree.
$here = Split-Path -Parent $PSCommandPath
$from = @($here, (Join-Path $here '..\..\target\release')) |
    Where-Object { Test-Path (Join-Path $_ 'glintd.exe') } | Select-Object -First 1
if (-not $from) { throw 'glintd.exe not found: run `cargo build --release` first' }

$existing = Stop-Glint
Say "Programs to $Programs"
New-Item -ItemType Directory -Force $Programs | Out-Null
foreach ($exe in 'glint.exe', 'glintd.exe') {
    Copy-Item -Force (Join-Path $from $exe) $Programs
}
Set-MachinePath { param($parts) $parts + $Programs }

if (-not $NoPawnIO) {
    $library = Join-Path $env:ProgramFiles 'PawnIO\PawnIOLib.dll'
    if (-not (Test-Path $library)) {
        Say 'PawnIO, the signed driver that reaches memory lights and processor sensors'
        & winget install --id namazso.PawnIO --exact --silent --accept-package-agreements --accept-source-agreements
        if (-not (Test-Path $library)) { throw "PawnIO did not install, $library is missing" }
    }
    Say 'PawnIO modules'
    $zip = Join-Path $env:TEMP "glint-pawnio-$PID.zip"
    $unpacked = Join-Path $env:TEMP "glint-pawnio-$PID"
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        Invoke-WebRequest -UseBasicParsing $ModulesUrl -OutFile $zip
        $hash = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLower()
        if ($hash -ne $ModulesSha256) { throw "the PawnIO modules do not match: $hash" }
        Expand-Archive -Force $zip $unpacked
        $target = Join-Path $Programs 'pawnio'
        New-Item -ItemType Directory -Force $target | Out-Null
        foreach ($module in $Modules) { Copy-Item -Force (Join-Path $unpacked $module) $target }
    } finally {
        Remove-Item -Force -ErrorAction SilentlyContinue $zip
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $unpacked
    }
}

Say "Group $Group, with $Member"
if (-not (Get-LocalGroup $Group -ErrorAction SilentlyContinue)) {
    New-LocalGroup $Group -Description 'May use the glint daemon' | Out-Null
}
$members = @(Get-LocalGroupMember $Group | ForEach-Object { $_.Name })
if ($members -notcontains $Member) { Add-LocalGroupMember $Group -Member $Member }

# Sets the rights of a folder, and makes everything in it inherit them. Granting with /T instead
# would strip files of their inherited rights and leave them to nobody, as the grants are for
# folders (OI)(CI).
function Set-Rights([string]$Path, [string[]]$Grants) {
    & icacls.exe $Path /inheritance:r /grant:r @Grants /C /Q | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "icacls failed for $Path" }
    if (Get-ChildItem -Force $Path) {
        & icacls.exe "$Path\*" /reset /T /C /Q | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "icacls failed below $Path" }
    }
    & icacls.exe $Path /setowner '*S-1-5-32-544' /T /C /Q | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "icacls failed for $Path" }
}

# Only SYSTEM and administrators may change anything below C:\ProgramData\glint, as below
# /etc/glint on Linux: the daemon refuses a configuration that others can change. Users may read.
# The daemon opens the socket itself to all users, and turns away who is not in the group.
# Every user may create folders in C:\ProgramData, so one that is there already could hold traps.
if (Test-Path $Data) {
    $owner = (Get-Acl $Data).GetOwner([Security.Principal.SecurityIdentifier]).Value
    $link = (Get-Item -Force $Data).Attributes -band [IO.FileAttributes]::ReparsePoint
    if ($link -or $owner -notin 'S-1-5-18', 'S-1-5-32-544') {
        throw "$Data belongs to neither SYSTEM nor the administrators. Look into it, then delete it."
    }
}
Say "Folders in $Data"
foreach ($dir in $Data, "$Data\devices", "$Data\state", "$Data\run") {
    New-Item -ItemType Directory -Force $dir | Out-Null
}
$system = '*S-1-5-18:(OI)(CI)F'
$admins = '*S-1-5-32-544:(OI)(CI)F'
Set-Rights $Data @($system, $admins, '*S-1-5-32-545:(OI)(CI)RX')
# The state holds copies of pictures, so users may not read it.
Set-Rights "$Data\state" @($system, $admins)

if ($Config) {
    Say "Configuration from $Config"
    $file = Join-Path $Data 'config.toml'
    Copy-Item -Force $Config $file
    # Only the rights of the folder, and administrators own it.
    & icacls.exe $file /reset /C /Q | Out-Null
    & icacls.exe $file /setowner '*S-1-5-32-544' /C /Q | Out-Null
}

$binary = '"' + (Join-Path $Programs 'glintd.exe') + '"'
if (-not $existing) {
    Say "Service $Service"
    New-Service -Name $Service -BinaryPathName $binary -DisplayName 'glint' -StartupType Automatic `
        -Description 'Lights, fans, pumps and screens, without the software of each vendor' | Out-Null
} else {
    & sc.exe config $Service start= auto | Out-Null
    # Not with sc.exe, which loses the quotes.
    Set-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Services\$Service" -Name ImagePath -Value $binary
}
# As with systemd: restarts after a failure, also one that the service reports itself. After five
# failures in five minutes it stays down.
& sc.exe failure $Service reset= 300 actions= "$('restart/2000/' * 5)/0" | Out-Null
& sc.exe failureflag $Service 1 | Out-Null

if (Test-Path (Join-Path $Data 'config.toml')) {
    Say "Starting $Service"
    Start-Service $Service
} else {
    Say "No configuration yet: run ``glint setup`` as administrator, then ``sc.exe start $Service``"
}
Write-Host ''
Write-Host "Done. Sign out and in again so that $Member can use glint without administrator rights."
Write-Host "The log is $Data\glintd.log."
