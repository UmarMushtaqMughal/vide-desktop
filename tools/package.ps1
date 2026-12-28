<#
.SYNOPSIS
Makes the files of a release: the setup program, the package for updates and their description.

.DESCRIPTION
In target/package:

  <Name>-<Version>-setup.exe    installs the editor and the EDA tools
  <Name>-<Version>-update.exe   the same without the tools, for the updater
  latest.json                   tells the updater about the two
  <Name>-<Version>-source.zip   the source code, as the licences ask for it
  <Name>-<Version>-User-Manual.md
  SHA256SUMS.txt

.PARAMETER SkipBuild
Takes the programs as they are in the target folders.

.PARAMETER WithoutSpectreLibraries
See build-zed.ps1.

.PARAMETER BaseUrl
Where the packages can be downloaded, if not from the release on GitHub. For tests.

.PARAMETER Output
Another folder than target/package.
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [switch]$WithoutSpectreLibraries,
    [string]$BaseUrl,
    [string]$Output
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$product = Get-Product
$checkout = Join-Path $repository 'vendor\zed'
$toolchains = Join-Path $repository 'toolchains'
if (-not $Output) { $Output = Join-Path $repository 'target\package' }
if (-not $BaseUrl) {
    $BaseUrl = "https://github.com/$($product.repository)/releases/download/v$($product.version)"
}
if ($product.version -notmatch '^\d+\.\d+\.\d+$') { throw "VERSION must be like 1.2.3" }

# --- Downloads: before the build, because that takes hours ------------------------------------------

# A newer console host than the one of Windows, as Zed has it.
$conpty = Get-Download ('https://github.com/microsoft/terminal/releases/download/v1.25.3131.0/' +
    'Microsoft.Windows.Console.ConPTY.1.25.261109001.nupkg') `
    '2d4f846e9b59ab85977d4d15022c696b36e5400f6320608be1c75d3d0195fee7'
$conpty = Expand-Download $conpty 'conpty'

# In portable mode it leaves nothing outside of its folder.
$inno = Join-Path $repository 'target\tools\inno-setup'
if (-not (Test-Path "$inno\ISCC.exe")) {
    $setup = Get-Download ('https://github.com/jrsoftware/issrc/releases/download/is-7_1_1/' +
        'innosetup-7.1.1-x64.exe') '8a5a6711c3766a6e5fb74f280ba0e3551e719ce94538d901fdbd1f8f9920b3f0'
    $options = '/PORTABLE=1', '/CURRENTUSER', '/VERYSILENT', '/SUPPRESSMSGBOXES', "/DIR=`"$inno`""
    $process = Start-Process $setup $options -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw 'cannot unpack Inno Setup' }
}

# GitHub makes these archives on demand and does not promise the same bytes every time. The commit in
# the address says what is in them.
function Get-Source([string]$Project, [string]$Commit) {
    $path = Join-Path $repository "target\downloads\$(Split-Path $Project -Leaf)-$Commit.tar.gz"
    if (-not (Test-Path $path)) {
        Invoke-Download "https://codeload.github.com/$Project/tar.gz/$Commit" $path
    }
    $path
}
$busybox = Get-Source 'rmyorston/busybox-w32' '1f493261d16be3d984fe8a689f5113dafb6eaaa7'
$iverilog = Get-Source 'steveicarus/iverilog' 'f3017beb4721b249d3d0acd78506311f9a39f198'

# --- Build ------------------------------------------------------------------------------------------

if (-not $SkipBuild) {
    & (Join-Path $PSScriptRoot 'build-zed.ps1') -BuildProfile dist `
        -WithoutSpectreLibraries:$WithoutSpectreLibraries
    & cargo build --release --locked -p eda_cli --manifest-path (Join-Path $repository 'Cargo.toml')
    if ($LASTEXITCODE -ne 0) { throw 'the build failed' }
}

# --- Everything to install, but for the tools -------------------------------------------------------

$stage = Join-Path $repository 'target\stage'
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Force $Output, "$stage\bin", "$stage\tools", "$stage\x64",
    "$stage\licenses" | Out-Null
$built = Join-Path $checkout 'target\dist'
$cli = "$($product.executable)-cli.exe"
Copy-Item "$built\$($product.executable).exe" $stage
Copy-Item "$built\cli.exe" "$stage\bin\$($product.id).exe"
Copy-Item (Join-Path $repository "target\release\$cli") "$stage\bin"
Copy-Item "$built\auto-update-helper.exe" "$stage\tools\auto_update_helper.exe"
Copy-Item "$conpty\runtimes\win-x64\native\conpty.dll" $stage
Copy-Item "$conpty\build\native\runtimes\x64\OpenConsole.exe" "$stage\x64"

Copy-Item (Join-Path $repository 'licenses\*') "$stage\licenses" -Recurse
Copy-Item (Join-Path $repository 'LICENSE-GPL'), (Join-Path $repository 'LICENSE-APACHE') "$stage\licenses"
Copy-Item (Join-Path $checkout 'assets\licenses.md') "$stage\licenses\editor.md"

# --- Setup programs ---------------------------------------------------------------------------------

function New-Setup([string]$Kind, [string[]]$Options) {
    $name = "$($product.name)-$($product.version)-$Kind"
    $definitions = @{
        Name = $product.name
        Id = $product.id
        Executable = $product.executable
        Publisher = $product.publisher
        Repository = $product.repository
        Version = $product.version
        Stage = $stage
        Icon = Join-Path $repository 'zed\overlay\crates\zed\resources\windows\app-icon.ico'
        OutputDir = $Output
        OutputName = $name
    }
    $arguments = $definitions.Keys | ForEach-Object { "/D$_=$($definitions[$_])" }
    Write-Host "packing $name.exe"
    & "$inno\ISCC.exe" /Q @arguments @Options (Join-Path $repository 'installer\setup.iss')
    if ($LASTEXITCODE -ne 0) { throw "cannot make $name.exe" }
    Join-Path $Output "$name.exe"
}

$setup = New-Setup 'setup' "/DToolchains=$toolchains"
$update = New-Setup 'update'

# --- What the updater reads: crates/eda_update ------------------------------------------------------

function Get-Hash([string]$Path) { (Get-FileHash $Path -Algorithm SHA256).Hash.ToLowerInvariant() }

function Get-Package([string]$Path) {
    [ordered]@{
        url = "$BaseUrl/$(Split-Path $Path -Leaf)"
        sha256 = Get-Hash $Path
        size = (Get-Item $Path).Length
    }
}

$latest = [ordered]@{
    version = $product.version
    toolchains = Get-Hash (Join-Path $toolchains 'manifest.lock')
    platforms = [ordered]@{
        'windows-x86_64' = [ordered]@{
            setup = Get-Package $setup
            update = Get-Package $update
        }
    }
}
Set-Text (Join-Path $Output 'latest.json') (($latest | ConvertTo-Json -Depth 5) + "`n")

# --- Source code ------------------------------------------------------------------------------------

function Export-Tree([string]$Folder, [string]$Name, [string]$Target) {
    # The files as they are now, without touching the index of the repository.
    $index = "$Target.index"
    $env:GIT_INDEX_FILE = $index
    try {
        & git -C $Folder add --all
        $tree = & git -C $Folder write-tree
        & git -C $Folder archive --format=tar.gz "--prefix=$Name/" "--output=$Target" $tree
        if ($LASTEXITCODE -ne 0) { throw "cannot pack the source code in $Folder" }
    }
    finally {
        Remove-Item Env:GIT_INDEX_FILE
        Remove-Item $index -ErrorAction SilentlyContinue
    }
}

$sources = Join-Path $repository 'target\source'
if (Test-Path $sources) { Remove-Item $sources -Recurse -Force }
New-Item -ItemType Directory $sources | Out-Null
Export-Tree $repository $product.id "$sources\$($product.id).tar.gz"
Export-Tree $checkout 'zed' "$sources\zed.tar.gz"
Copy-Item $busybox "$sources\busybox-w32.tar.gz"
Copy-Item $iverilog "$sources\iverilog.tar.gz"
Set-Text "$sources\README.txt" @"
Source code of $($product.name) $($product.version)

$($product.id).tar.gz   the repository https://github.com/$($product.repository)
zed.tar.gz              Zed with all changes, as tools\prepare-zed.ps1 of the repository makes it
busybox-w32.tar.gz      BusyBox, which comes with the compiler
iverilog.tar.gz         Icarus Verilog

The README.md of the repository says how to build the program. The other tools and where their source
code is are in licenses\THIRD_PARTY.md there.
"@
$archive = Join-Path $Output "$($product.name)-$($product.version)-source.zip"
if (Test-Path $archive) { Remove-Item $archive }
& (Join-Path $env:SystemRoot 'System32\tar.exe') -a -cf $archive -C $sources .
if ($LASTEXITCODE -ne 0) { throw 'cannot pack the source code' }

$manual = Join-Path $Output "$($product.name)-$($product.version)-User-Manual.md"
Copy-Item (Join-Path $repository 'docs\USER_MANUAL.md') $manual -Force

$sums = foreach ($file in $setup, $update, $archive, $manual, (Join-Path $Output 'latest.json')) {
    "$(Get-Hash $file)  $(Split-Path $file -Leaf)"
}
Set-Text (Join-Path $Output 'SHA256SUMS.txt') (($sums -join "`n") + "`n")
Get-ChildItem $Output -File | Format-Table Name, @{ Name = 'MB'; Expression = { [math]::Round($_.Length / 1MB, 1) } }
