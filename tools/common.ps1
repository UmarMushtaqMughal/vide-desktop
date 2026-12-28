# Functions for the scripts in this folder.

$repository = Split-Path $PSScriptRoot

# What product.toml says, and the version.
function Get-Product {
    $product = @{}
    foreach ($line in Get-Content (Join-Path $repository 'product.toml')) {
        if ($line -match '^(\w+) = "(.*)"$') { $product[$matches[1]] = $matches[2] }
    }
    $product.version = (Get-Content (Join-Path $repository 'VERSION') -TotalCount 1).Trim()
    [pscustomobject]$product
}

# The Rust version of this repository. Zed's own toolchain file asks for targets that only its
# extensions and servers need, so cargo gets the version by name there.
function Get-RustVersion {
    $line = Select-String -Path (Join-Path $repository 'rust-toolchain.toml') -Pattern 'channel = "(.+)"'
    $line.Matches[0].Groups[1].Value
}

# Downloads a file. The network fails now and then, and hours of building can depend on it.
function Invoke-Download([string]$Url, [string]$Path) {
    & curl.exe --location --fail --silent --show-error --retry 6 --retry-all-errors `
        --connect-timeout 30 --speed-limit 1000 --speed-time 60 --output "$Path.new" $Url
    if ($LASTEXITCODE -ne 0) { throw "cannot download $Url" }
    Move-Item "$Path.new" $Path -Force
}

# Downloads a file unless it is there, and makes sure that it is the expected one.
function Get-Download([string]$Url, [string]$Sha256, [string]$Name = (Split-Path $Url -Leaf)) {
    $folder = Join-Path $repository 'target\downloads'
    New-Item -ItemType Directory -Force $folder | Out-Null
    $path = Join-Path $folder $Name
    $isGood = { (Get-FileHash $path -Algorithm SHA256).Hash -eq $Sha256 }
    if (-not (Test-Path $path) -or -not (& $isGood)) {
        Write-Host "downloading $Name"
        Invoke-Download $Url $path
        if (-not (& $isGood)) { throw "$Name does not have the expected SHA-256" }
    }
    $path
}

# Unpacks an archive of any kind into a new folder below target\tools.
function Expand-Download([string]$Path, [string]$Folder) {
    $target = Join-Path $repository "target\tools\$Folder"
    if (-not (Test-Path $target)) {
        New-Item -ItemType Directory -Force "$target.new" | Out-Null
        # Git for Windows puts another tar first in PATH, which cannot read zip.
        & (Join-Path $env:SystemRoot 'System32\tar.exe') -xf $Path -C "$target.new"
        if ($LASTEXITCODE -ne 0) { throw "cannot unpack $Path" }
        Rename-Item "$target.new" $target
    }
    $target
}

# Writes a file only if that changes it, because cargo goes by the time of a file.
function Set-Text([string]$Path, [string]$Text) {
    $Text = $Text.Replace("`r`n", "`n")
    if (-not (Test-Path $Path) -or [IO.File]::ReadAllText($Path) -cne $Text) {
        [IO.File]::WriteAllText($Path, $Text)
    }
}
