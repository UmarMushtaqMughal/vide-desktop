<#
.SYNOPSIS
Installs the packages of package.ps1, simulates, updates and removes them again.

.DESCRIPTION
The program goes to target/installed, without entries in PATH and in Explorer's menus. If it is already
installed on this computer, nothing happens.
#>
[CmdletBinding()]
param([string]$Packages)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$product = Get-Product
if (-not $Packages) { $Packages = Join-Path $repository 'target\package' }
$folder = Join-Path $repository 'target\installed'
$scratch = Join-Path $repository 'target\installed-test'
$prefix = Join-Path $Packages "$($product.name)-$($product.version)"

$id = Select-String (Join-Path $repository 'installer\setup.iss') -Pattern '^AppId=\{(\{.+\})'
$id = $id.Matches[0].Groups[1].Value
if (Test-Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\${id}_is1") {
    throw "$($product.name) is installed on this computer. This test would replace it."
}
if (Test-Path $scratch) { Remove-Item $scratch -Recurse -Force }
New-Item -ItemType Directory $scratch | Out-Null

function Invoke-Program([string]$Program, [string[]]$Arguments, [int]$Seconds = 900) {
    $process = Start-Process $Program $Arguments -PassThru -NoNewWindow
    # Without this, PowerShell forgets the exit code.
    $null = $process.Handle
    if (-not $process.WaitForExit($Seconds * 1000)) {
        $process.Kill()
        throw "$Program did not end within $Seconds seconds"
    }
    if ($process.ExitCode -ne 0) { throw "$Program $Arguments ended with $($process.ExitCode)" }
}

function Assert([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw $Message }
    Write-Host "ok: $Message"
}

$editor = Join-Path $folder "$($product.executable).exe"
$cli = Join-Path $folder "bin\$($product.executable)-cli.exe"
$silent = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
try {
    Write-Host '--- setup'
    Invoke-Program "$prefix-setup.exe" ($silent + '/TASKS=""', "/DIR=`"$folder`"")
    Assert ((& $cli --version) -match [regex]::Escape($product.version)) 'the command line has the version'
    Invoke-Program $cli 'toolchain', 'verify'

    Write-Host '--- a UVM project'
    Invoke-Program $cli 'new', "`"$scratch\demo`"", '--template', 'uvm'
    Invoke-Program $cli '-C', "`"$scratch\demo`"", 'run'

    Write-Host '--- the editor'
    $data = "--user-data-dir `"$scratch\data`""
    $process = Start-Process $editor $data -PassThru -WindowStyle Minimized
    $null = $process.Handle
    Start-Sleep 25
    Assert (-not $process.HasExited) 'the editor runs'
    Assert (Test-Path "$scratch\data\logs") 'the editor writes its log'
    $process.Kill()
    $process.WaitForExit()

    Write-Host '--- update'
    New-Item -ItemType Directory -Force "$folder\updates" | Out-Null
    Invoke-Program "$prefix-update.exe" ($silent + '/update=true', "/DIR=`"$folder`"")
    Assert (Test-Path "$folder\install\$($product.executable).exe") 'the new version waits'
    $before = (Get-Item $editor).CreationTimeUtc
    Invoke-Program "$folder\tools\auto_update_helper.exe" '--launch', 'false'
    Assert ((Get-Item $editor).CreationTimeUtc -ne $before) 'the new version is in place'
    $left = 'install', 'old', 'updates' | Where-Object { Test-Path "$folder\$_" }
    Assert (-not $left) 'the update left nothing behind'
    Invoke-Program $cli 'toolchain', 'verify'
}
finally {
    Write-Host '--- removal'
    if (Test-Path "$folder\unins000.exe") { Invoke-Program "$folder\unins000.exe" $silent }
    for ($i = 0; $i -lt 60 -and (Test-Path $folder); $i++) { Start-Sleep 1 }
    Remove-Item $scratch -Recurse -Force -ErrorAction SilentlyContinue
}
Assert (-not (Test-Path $folder)) 'nothing is left'
