<#
.SYNOPSIS
Puts the sources of the editor into vendor/zed.

.DESCRIPTION
Takes the Zed release named in zed/ZED_VERSION and changes it in three steps:

1. The files in zed/overlay replace the ones of the same name: icons.
2. zed/zed.patch changes what the program does.
3. In texts that people read, Zed's name gives way to the one in product.toml. Zed asks forks to use
   neither its name nor its logo.

The index of the checkout has the result without the patch. So `git diff` in vendor/zed shows what
belongs in it, and -SavePatch writes it there. The patch says Zed wherever the checkout has the name
of the product, and so remains valid under another name. That name must not occur in Zed's sources.

.PARAMETER SavePatch
Writes the changes made in the checkout to zed/zed.patch.

.PARAMETER DiscardChanges
Throws them away. Without either, the script stops when it finds some and has something to do.

.PARAMETER Checkout
Another place than vendor/zed.
#>
[CmdletBinding()]
param(
    [switch]$SavePatch,
    [switch]$DiscardChanges,
    [string]$Checkout
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
if (-not $Checkout) { $Checkout = Join-Path $repository 'vendor\zed' }
$patch = Join-Path $repository 'zed\zed.patch'
$overlay = Join-Path $repository 'zed\overlay'
$product = (Get-Product).name

# What the checkout was made from, and how it looked then.
$state = Join-Path $Checkout '.git\prepared'
$stateDiff = Join-Path $Checkout '.git\prepared.diff'
$stateLock = Join-Path $Checkout '.git\prepared.lock'

function Invoke-Git {
    & git -C $Checkout @args
    if ($LASTEXITCODE -ne 0) { throw "git $args failed" }
}

function Get-Inputs {
    $files = @($PSCommandPath, $patch, (Join-Path $repository 'zed\ZED_VERSION'))
    $files += Get-ChildItem $overlay -Recurse -File | Sort-Object FullName | ForEach-Object FullName
    $lines = @($product) + ($files | ForEach-Object {
            $_.Substring($repository.Length) + ' ' + (Get-FileHash $_).Hash
        })
    $lines -join "`n"
}

# Cargo changes its lock file for a build without the Spectre libraries, so that is no edit.
function Save-Diff([string]$Path) {
    Invoke-Git add --intent-to-add --all
    Invoke-Git diff --binary --full-index "--output=$Path" '--' . ':!Cargo.lock'
}

function Save-State {
    Save-Diff $stateDiff
    Copy-Item (Join-Path $Checkout 'Cargo.lock') $stateLock
    [IO.File]::WriteAllText($state, (Get-Inputs))
}

function Test-Edited {
    if (-not (Test-Path $stateDiff)) { return [bool](Invoke-Git status --porcelain) }
    $now = Join-Path $Checkout '.git\now.diff'
    Save-Diff $now
    (Get-FileHash $now).Hash -ne (Get-FileHash $stateDiff).Hash
}

# --- Texts -----------------------------------------------------------------------------------------

# Names that stay: of Zed's keymap, icon theme and fonts, of a language, and in a protocol.
$name = [regex]'(?<!X-)\bZed\b(?! \(Default\)| Keybind Context| Plex| Mono| Sans| Industries)'
# A comment, a character or a string of Rust. Only strings are changed, but the others can contain
# quotation marks.
$token = [regex]('(?s)//[^\n]*|/\*.*?\*/|''(?:[^''\\\n]|\\[^\n]{1,10}?)''|' +
    '(?<string>r(?<hashes>#*)".*?"\k<hashes>|"(?:[^"\\]|\\.)*")')

# Crates that are not in the program, and files in which Zed means Zed: its service and its keymap.
$left = 'crates/(collab|livekit_\w+|eval\w*|extension_cli|docs_preprocessor|edit_prediction_cli|benchmarks|' +
    'remote_server|explorer_command_injector|zeta_prompt|cloud_\w+|language_models_cloud|language_model_core|' +
    'ai_onboarding)/|language_models/src/provider/cloud\.rs$|settings/src/base_keymap_setting\.rs$|' +
    'zed/src/visual_test_runner\.rs$'
# Here the editor shows comments: as descriptions of settings and of commands.
$documented = 'crates/(settings_content|zed_actions)/src/|crates/zed/src/zed\.rs$'

function Rename-InStrings([string]$Text) {
    $token.Replace($Text, [Text.RegularExpressions.MatchEvaluator] {
            param($match)
            if ($match.Groups['string'].Success) { $name.Replace($match.Value, $product) } else { $match.Value }
        })
}

function Rename-InComments([string]$Text, [string]$Marker) {
    [regex]::Replace($Text, "(?m)^\s*$Marker.*$", [Text.RegularExpressions.MatchEvaluator] {
            param($match)
            $name.Replace($match.Value, $product)
        })
}

function Update-Text([string[]]$Paths = @('crates/*.rs', 'crates/*.hbs', 'assets/settings/*.json',
        'assets/keymaps/*.json')) {
    foreach ($file in (Invoke-Git grep --name-only --word-regexp Zed '--' @Paths)) {
        if ($file -match $left) { continue }
        $path = Join-Path $Checkout $file
        $text = [IO.File]::ReadAllText($path)
        $changed = switch -Regex ($file) {
            '\.json$' { Rename-InComments $text '//' }
            '\.hbs$' { $name.Replace($text, $product) }
            $documented { Rename-InComments (Rename-InStrings $text) '///' }
            default { Rename-InStrings $text }
        }
        if ($changed -cne $text) { [IO.File]::WriteAllText($path, $changed) }
    }
}

# --- Work ------------------------------------------------------------------------------------------

if (-not (Test-Path (Join-Path $Checkout '.git'))) {
    $tag, $commit = Get-Content (Join-Path $repository 'zed\ZED_VERSION')
    & git clone --quiet --depth 1 --branch $tag -c core.autocrlf=false -c core.longpaths=true `
        -c advice.detachedHead=false https://github.com/zed-industries/zed $Checkout
    if ($LASTEXITCODE -ne 0) { throw 'cannot fetch Zed' }
}
$tag, $commit = Get-Content (Join-Path $repository 'zed\ZED_VERSION')
$present = Invoke-Git rev-parse HEAD
if ($present -ne $commit) { throw "$Checkout is at $present, not at $tag ($commit)" }

if ($SavePatch) {
    # A build without the Spectre libraries has changed their entry. The patch must not.
    $entry = [regex]'(?ms)^\[\[package\]\]\nname = "msvc_spectre_libs"\n.*?(?=^\[\[package\]\]|\z)'
    $lock = Join-Path $Checkout 'Cargo.lock'
    $original = $entry.Match((Invoke-Git show HEAD:Cargo.lock) -join "`n").Value
    Set-Text $lock $entry.Replace([IO.File]::ReadAllText($lock), $original)
    Invoke-Git add --intent-to-add --all
    Invoke-Git diff "--output=$patch"
    $text = [IO.File]::ReadAllText($patch)
    # The hashes of the changed files would be those of the renamed ones.
    $text = [regex]::Replace($text, '(?m)^index [0-9a-f]+\.\.[0-9a-f]+( \d+)?\n', '')
    [IO.File]::WriteAllText($patch, [regex]::Replace($text, "\b$product\b", 'Zed'))
    Save-State
    Write-Host "wrote $patch"
    return
}

if ((Test-Path $state) -and [IO.File]::ReadAllText($state) -ceq (Get-Inputs)) { return }
if (-not $DiscardChanges -and (Test-Edited)) {
    throw "$Checkout has changes that are not in zed/zed.patch. Pass -SavePatch to keep them or " +
        '-DiscardChanges.'
}

# Cargo goes by the time of a file. One that ends up as it was keeps its time.
$before = @{}
foreach ($file in (Invoke-Git diff --name-only HEAD)) {
    $item = Get-Item (Join-Path $Checkout $file) -ErrorAction SilentlyContinue
    if ($item) { $before[$item.FullName] = $item.LastWriteTimeUtc, (Get-FileHash $item.FullName).Hash }
}

Remove-Item $state -ErrorAction SilentlyContinue
Invoke-Git reset --quiet --hard HEAD
Invoke-Git clean --quiet --force -d
Copy-Item (Join-Path $overlay '*') $Checkout -Recurse -Force
Update-Text
Invoke-Git add --all
$patched = Invoke-Git apply --numstat $patch | ForEach-Object { ($_ -split "`t")[2] }
Invoke-Git restore --source=HEAD --worktree '--' @patched
Invoke-Git apply --whitespace=nowarn $patch
Update-Text ($patched -match '\.(rs|hbs|json)$')
Save-State

foreach ($path in $before.Keys) {
    $time, $hash = $before[$path]
    if ((Test-Path $path) -and (Get-FileHash $path).Hash -eq $hash) {
        (Get-Item $path).LastWriteTimeUtc = $time
    }
}
Write-Host "prepared $Checkout from $tag"
