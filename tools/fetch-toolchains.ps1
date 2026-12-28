<#
.SYNOPSIS
Downloads the EDA tools and arranges them the way toolchains/manifest.lock expects.

.DESCRIPTION
About 800 MB are downloaded and 1.3 GB installed. Every archive is pinned by its SHA-256, and at the
end every installed file is compared with the lock. Files that are already downloaded are used again.

.PARAMETER Destination
Where to install. The default is the directory `toolchains` next to this script's directory.

.PARAMETER Downloads
Where to keep the archives. They can be deleted afterwards.
#>
[CmdletBinding()]
param(
    [string]$Destination = (Join-Path (Split-Path $PSScriptRoot) 'toolchains'),
    [string]$Downloads = (Join-Path $Destination '_downloads')
)

$ErrorActionPreference = 'Stop'
$repository = Split-Path $PSScriptRoot
# Git for Windows puts another tar first in PATH, which reads neither zip nor zst.
$tar = Join-Path $env:SystemRoot 'System32\tar.exe'
if ((& $tar --version) -notmatch 'libzstd') {
    throw 'The tar of this Windows cannot read .zst archives. Windows 11 23H2 or later is needed.'
}

$msys2 = 'https://repo.msys2.org/mingw/clang64/mingw-w64-clang-x86_64-'
$github = 'https://github.com'
$archives = @{
    'llvm-mingw-20261215-ucrt-x86_64.zip' = @(
        "$github/mstorsjo/llvm-mingw/releases/download/20261215/llvm-mingw-20261215-ucrt-x86_64.zip",
        '3a8a99a53ba23f48e8f9c41214e3170a97aeb1b0b7d9dd2eb4e2c514669a2797')
    'ccache-4.14.4-windows-x86_64.zip' = @(
        "$github/ccache/ccache/releases/download/v4.14.4/ccache-4.14.4-windows-x86_64.zip",
        'e3084bd3660319dd27d561edb95e33a926b11ca1617985ea50ed8a2ec24fe80e')
    'zlib-1.4-3.pkg.tar.zst' = @(
        "${msys2}zlib-1.4-3-any.pkg.tar.zst",
        '7aa94952f051c8fc18af1d0eb893f29935fba83fc9f1a5dc7714e77ad64dac0d')
    'lz4-1.12.0-1.pkg.tar.zst' = @(
        "${msys2}lz4-1.12.0-1-any.pkg.tar.zst",
        'd3a13e721a0737230e4ccd48fe823aba8ef7e2d990c2792335ccdc97dc52aeea')
    'verilator-5.054-1.pkg.tar.zst' = @(
        "${msys2}verilator-5.054-1-any.pkg.tar.zst",
        'd054b3072751806d09fe9e92629c56890ef35b502c00afafc4ad09317aa32af0')
    'libwinpthread.pkg.tar.zst' = @(
        "${msys2}libwinpthread-git-12.0.0.r747.g1a99f8514-1-any.pkg.tar.zst",
        '5b67ba4fcbf90f932fff034e3122d2762e05a1b9234f29d0ded79994d24e7b75')
    'oss-cad-suite-windows-x64-20261227.tgz' = @(
        "$github/YosysHQ/oss-cad-suite-build/releases/download/2026-12-27/oss-cad-suite-windows-x64-20261227.tgz",
        'd20e66824d8a1a640cf54fc8fa19aa60994e2946f094ad198574625d772fb9e5')
    'yowasp_yosys-0.72.0.0.post1310-py3-none-any.whl' = @(
        'https://files.pythonhosted.org/packages/a7/2a/5b7dadce098d2986fc1a04b9f472f8abd493b8a6b450824fcc38168acdd0/yowasp_yosys-0.72.0.0.post1310-py3-none-any.whl',
        'dd1399950a55b71a9e4bbfeeb3b7cc8218019da9a872d9e3204f403ea6f73f38')
    'wasmtime-v52.0.1-x86_64-windows.zip' = @(
        "$github/bytecodealliance/wasmtime/releases/download/v52.0.1/wasmtime-v52.0.1-x86_64-windows.zip",
        '7dd398f6c5347d5f0b421fb13c3805ee0e1c08198d2fc499cdcedb539bb986c6')
    'svls-v0.2.14-x86_64-win.zip' = @(
        "$github/dalance/svls/releases/download/v0.2.14/svls-v0.2.14-x86_64-win.zip",
        '78beb3d865bed02dd888ca146976c9597e5a4baadbf4023de7460d5c35f79263')
    'verible-v0.0-4318-g18044dc8-win64.zip' = @(
        "$github/chipsalliance/verible/releases/download/v0.0-4318-g18044dc8/verible-v0.0-4318-g18044dc8-win64.zip",
        '6fcb359b9bfde0c2c0a4ccc5e13a4eb0529cc7aecba70face15f87c16a10e812')
    # GitHub makes this archive on demand and does not promise the same bytes every time. The lock
    # covers its contents.
    'uvm-1eab10a.zip' = @(
        'https://codeload.github.com/chipsalliance/uvm-verilator/zip/1eab10a7995c7846dcad7305b995ddb265880433',
        $null)
}

function Get-Archive([string]$Name) {
    $url, $sha256 = $archives[$Name]
    $path = Join-Path $Downloads $Name
    $isGood = { -not $sha256 -or (Get-FileHash $path -Algorithm SHA256).Hash -eq $sha256 }
    if (-not (Test-Path $path) -or -not (& $isGood)) {
        Write-Host "downloading $Name"
        & curl.exe --location --fail --silent --show-error --retry 5 --output $path $url
        if ($LASTEXITCODE -ne 0) { throw "cannot download $url" }
        if (-not (& $isGood)) { throw "$Name does not have the expected SHA-256" }
    }
    $path
}

function Expand-Into([string]$Target, [string]$Archive, [int]$Strip, [string[]]$Options) {
    New-Item -ItemType Directory -Force $Target | Out-Null
    & $tar -xf (Get-Archive $Archive) -C $Target --strip-components $Strip @Options
    if ($LASTEXITCODE -ne 0) { throw "cannot unpack $Archive" }
}

function Copy-Into([string]$Target, [string[]]$Files) {
    New-Item -ItemType Directory -Force $Target | Out-Null
    Copy-Item -Path $Files -Destination $Target -Recurse -Force
}

$tools = 'mingw-llvm', 'verilator', 'iverilog', 'yosys', 'lsp', 'uvm'
New-Item -ItemType Directory -Force $Destination, $Downloads | Out-Null
$Destination = (Resolve-Path $Destination).Path
$Downloads = (Resolve-Path $Downloads).Path
$scratch = Join-Path $Downloads 'unpacked'
foreach ($directory in @($scratch) + ($tools | ForEach-Object { Join-Path $Destination $_ })) {
    if (Test-Path $directory) { Remove-Item $directory -Recurse -Force }
}

Write-Host 'compiler'
$mingw = Join-Path $Destination 'mingw-llvm'
$otherTargets = 'python', 'aarch64-*', 'armv7-*', 'i686-*', 'arm64ec-*' |
    ForEach-Object { '--exclude', "*/$_" }
Expand-Into $mingw 'llvm-mingw-20261215-ucrt-x86_64.zip' 1 ($otherTargets + '--exclude', '*lldb*')
Expand-Into "$scratch\ccache" 'ccache-4.14.4-windows-x86_64.zip' 1
Copy-Into "$mingw\bin" "$scratch\ccache\ccache.exe"
# Verilator's FST writer needs these two as static libraries.
Expand-Into "$scratch\zlib" 'zlib-1.4-3.pkg.tar.zst' 1
Expand-Into "$scratch\lz4" 'lz4-1.12.0-1.pkg.tar.zst' 1
Copy-Into "$mingw\include" "$scratch\zlib\include\*.h", "$scratch\lz4\include\*.h"
Copy-Into "$mingw\x86_64-w64-mingw32\lib" "$scratch\zlib\lib\libz.a", "$scratch\lz4\lib\liblz4.a"

Write-Host 'Icarus Verilog and Yosys'
$oss = Join-Path $scratch 'oss'
$binaries = 'iverilog.exe', 'vvp.exe', 'libvvp-1.dll', 'yosys.exe', 'yosys-abc.exe', 'z3.exe'
$shared = 'libgcc_s_seh-1.dll', 'libreadline8.dll', 'libstdc++-6.dll', 'libtermcap-0.dll',
    'libwinpthread-1.dll', 'zlib1.dll'
$libraries = $shared + 'libbz2-1.dll', 'libffi-8.dll', 'tcl86.dll'
$wanted = @('*/VERSION') +
    ($binaries | ForEach-Object { "*/bin/$_" }) +
    ($libraries | ForEach-Object { "*/lib/$_" }) +
    '*/lib/ivl/*', '*/share/yosys/*.v', '*/share/yosys/include/*'
Expand-Into $oss 'oss-cad-suite-windows-x64-20261227.tgz' 1 $wanted

$iverilog = Join-Path $Destination 'iverilog'
Copy-Into "$iverilog\bin" ($binaries[0..2] | ForEach-Object { "$oss\bin\$_" })
Copy-Into "$iverilog\bin" ($shared + 'libbz2-1.dll' | ForEach-Object { "$oss\lib\$_" })
Copy-Into "$iverilog\lib" "$oss\lib\ivl"
Copy-Item "$oss\VERSION" "$iverilog\OSS-CAD-SUITE-VERSION"

$yosys = Join-Path $Destination 'yosys'
Copy-Into "$yosys\bin" ($binaries[3..4] | ForEach-Object { "$oss\bin\$_" })
Copy-Into "$yosys\bin" ($shared + 'libffi-8.dll', 'tcl86.dll' | ForEach-Object { "$oss\lib\$_" })
Copy-Into "$yosys\share" "$oss\share\yosys"
Copy-Item "$oss\VERSION" "$yosys\OSS-CAD-SUITE-VERSION"

Write-Host 'Yosys with slang'
Expand-Into "$scratch\wasmtime" 'wasmtime-v52.0.1-x86_64-windows.zip' 1
Expand-Into "$scratch\yowasp" 'yowasp_yosys-0.72.0.0.post1310-py3-none-any.whl' 0 'yowasp_yosys/yosys.wasm'
Copy-Into "$yosys\slang" "$scratch\wasmtime\wasmtime.exe"
& "$yosys\slang\wasmtime.exe" compile -W exceptions=y --target x86_64-pc-windows-msvc `
    "$scratch\yowasp\yowasp_yosys\yosys.wasm" -o "$yosys\slang\yosys.cwasm"
if ($LASTEXITCODE -ne 0) { throw 'cannot compile yosys.wasm' }

Write-Host 'Verilator'
$verilator = Join-Path $Destination 'verilator'
Expand-Into "$scratch\verilator" 'verilator-5.054-1.pkg.tar.zst' 1
Expand-Into "$scratch\winpthread" 'libwinpthread.pkg.tar.zst' 1
$package = "$scratch\verilator\share\verilator"
Copy-Into $verilator "$package\include"
$scripts = Get-ChildItem "$package\bin" | Where-Object Name -NotLike '*_dbg.exe'
Copy-Into "$verilator\bin" $scripts.FullName
# What the package has under these names in `share` are scripts.
Copy-Into "$verilator\bin" "$scratch\verilator\bin\verilator_bin.exe",
    "$scratch\verilator\bin\verilator_coverage_bin.exe",
    "$scratch\winpthread\bin\libwinpthread-1.dll", "$oss\bin\z3.exe"
$license = Get-ChildItem "$scratch\verilator\share\licenses" -Recurse -Filter 'LICENSE' -File
Copy-Item $license.FullName "$verilator\LICENSE"

# The package reserves 1 MiB of stack, which Verilator exceeds on a design of three modules.
$program = "$verilator\bin\verilator_bin.exe"
$bytes = [IO.File]::ReadAllBytes($program)
$optionalHeader = [BitConverter]::ToInt32($bytes, 0x3C) + 24
[BitConverter]::GetBytes([uint64]256MB).CopyTo($bytes, $optionalHeader + 72)
[IO.File]::WriteAllBytes($program, $bytes)

Write-Host 'language servers and UVM'
$lsp = Join-Path $Destination 'lsp'
Expand-Into "$scratch\svls" 'svls-v0.2.14-x86_64-win.zip' 0
Expand-Into "$scratch\verible" 'verible-v0.0-4318-g18044dc8-win64.zip' 1
Copy-Into $lsp (Get-ChildItem "$scratch\svls" -Recurse -Filter 'svls.exe').FullName
Copy-Into $lsp ('ls', 'lint', 'format' | ForEach-Object { "$scratch\verible\verible-verilog-$_.exe" })
Expand-Into "$scratch\uvm" 'uvm-1eab10a.zip' 1
$uvm = 'src', 'LICENSE.txt', 'NOTICE.txt', 'README.md' | ForEach-Object { "$scratch\uvm\$_" }
Copy-Into (Join-Path $Destination 'uvm') $uvm

Remove-Item $scratch -Recurse -Force
$lock = Join-Path $repository 'toolchains\manifest.lock'
if (-not (Test-Path (Join-Path $Destination 'manifest.lock'))) { Copy-Item $lock $Destination }

Push-Location $repository
try {
    & cargo run --release --quiet -p eda_cli -- --toolchains $Destination toolchain verify
    if ($LASTEXITCODE -ne 0) { throw 'the installed tools do not match manifest.lock' }
}
finally {
    Pop-Location
}
