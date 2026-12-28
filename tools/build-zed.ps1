<#
.SYNOPSIS
Builds the editor: Zed with everything for SystemVerilog.

.DESCRIPTION
prepare-zed.ps1 puts the sources into vendor/zed, and cargo builds them. A first build takes long and
needs up to 40 GB. Visual Studio with the C++ workload, a Windows SDK and CMake are required, as for
Zed itself.

.PARAMETER BuildProfile
`dist` is for releases: small and without debug information. It also builds the launcher and the
updater, and collects the licences of all libraries. `release-fast` has debug information and `dev`
is not optimised.

.PARAMETER WithoutSpectreLibraries
Links the ordinary C runtime instead of the Spectre-mitigated one, which is a separate component of
Visual Studio.
#>
[CmdletBinding()]
param(
    [ValidateSet('dist', 'release-fast', 'dev')]
    [string]$BuildProfile = 'release-fast',
    [switch]$WithoutSpectreLibraries
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$product = Get-Product
$checkout = Join-Path $repository 'vendor\zed'

# One of Zed's dependencies would notice only after twenty minutes.
$visualStudio = 'Microsoft Visual Studio\*\*\VC\Tools\MSVC\*\lib\spectre\x64'
$libraries = $env:ProgramFiles, ${env:ProgramFiles(x86)} | ForEach-Object { Join-Path $_ $visualStudio }
if (-not $WithoutSpectreLibraries -and -not (Test-Path $libraries)) {
    throw 'Visual Studio has no Spectre-mitigated libraries. Add the component "MSVC C++ x64/x86 ' +
        'Spectre-mitigated libs (Latest)" in its installer, or pass -WithoutSpectreLibraries.'
}

& (Join-Path $PSScriptRoot 'prepare-zed.ps1')
# With -WithoutSpectreLibraries cargo changes this file.
Set-Text (Join-Path $checkout 'Cargo.lock') ([IO.File]::ReadAllText("$checkout\.git\prepared.lock"))

# "View Dependency Licenses" in the Help menu shows this file.
function Update-Licenses {
    $archive = Get-Download ('https://github.com/EmbarkStudios/cargo-about/releases/download/0.8.2/' +
        'cargo-about-0.8.2-x86_64-pc-windows-msvc.tar.gz') `
        '15aa6e7b7475e6aeb7498fffdb0034fc322b2023beac14b123c36c5a641a8826'
    $about = Join-Path (Expand-Download $archive 'cargo-about') '*\cargo-about.exe' | Resolve-Path
    $file = Join-Path $repository 'target\editor-licenses.md'
    & $about generate -c script/licenses/zed-licenses.toml script/licenses/template.md.hbs -o $file
    if ($LASTEXITCODE -ne 0) { throw 'cannot collect the licences of the libraries' }
    $code = [Net.WebUtility]::HtmlDecode([IO.File]::ReadAllText($file))
    $themes, $icons = 'themes', 'icons' | ForEach-Object {
        [IO.File]::ReadAllText((Join-Path $checkout "assets\$_\LICENSES"))
    }
    Set-Text (Join-Path $checkout 'assets\licenses.md') ("# Themes`n`n$themes`n`n" +
        "# Icons`n`n$icons`n`n# Libraries`n`n$code")
}

$options = @('--profile', $BuildProfile, '-p', 'zed')
$toolchainBefore = $env:RUSTUP_TOOLCHAIN
$env:RUSTUP_TOOLCHAIN = Get-RustVersion
Push-Location $checkout
try {
    if ($BuildProfile -eq 'dist') {
        Update-Licenses
        $options += '-p', 'cli', '-p', 'auto_update_helper', '--config', '../../zed/dist.toml'
    }
    if ($WithoutSpectreLibraries) {
        # The replacement changes the lock file, but no version of anything else.
        $stub = (Join-Path $repository 'zed\no_spectre').Replace('\', '/')
        $options += '--config', "patch.crates-io.msvc_spectre_libs.path='$stub'"
    }
    else {
        $options += '--locked'
    }
    & cargo build @options
    if ($LASTEXITCODE -ne 0) { throw 'the build failed' }
}
finally {
    Pop-Location
    $env:RUSTUP_TOOLCHAIN = $toolchainBefore
}
$directory = if ($BuildProfile -eq 'dev') { 'debug' } else { $BuildProfile }
Write-Host "built $(Join-Path $checkout "target\$directory\$($product.executable).exe")"
