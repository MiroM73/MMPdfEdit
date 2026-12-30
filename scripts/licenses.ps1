<#
.SYNOPSIS
    Collects the licences of the Rust crates and of the interface fonts for a release (#251).

.DESCRIPTION
    Writes into -Out:

        Rust-crates.txt     every crate linked into the Windows program (from Cargo.lock) with its version,
                            licence and authors, then the licence texts, each once
        font-*.txt          the licences of the fonts compiled into the program (crate epaint_default_fonts)

    Fails when a crate has a licence that is not in $allowed, or no licence text. So a new or updated
    crate is noticed: CI runs the script with every push, package.ps1 with every release.
    A missing text belongs into assets\licenses, with a line in $missingTexts.

.PARAMETER Out
    Folder for the files. Default: target\licenses.
#>
param([string]$Out = "")

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
if (-not $Out) { $Out = Join-Path $root 'target\licenses' }
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)

# Permissive licences, and MPL-2.0 for crates used unchanged.
$allowed = '0BSD', 'Apache-2.0', 'BSD-2-Clause', 'BSD-3-Clause', 'BSL-1.0', 'IJG', 'ISC', 'MIT', 'MPL-2.0',
    'OFL-1.1', 'Ubuntu-font-1.0', 'Unicode-3.0', 'Unlicense', 'Zlib'

# Crates whose package has no licence text (name pattern -> files in assets\licenses).
$missingTexts = [ordered]@{
    '^accesskit_winit$'                                        = @('accesskit-apache.txt')
    '^accesskit(_consumer|_windows)?$'                         = @('accesskit.txt', 'accesskit-chromium.txt')
    '^(ecolor|eframe|egui|egui[-_].+|emath|epaint|epaint_.+)$' = @('egui.txt')
    '^alloc-stdlib$'                                           = @('alloc-stdlib.txt')
    '^clipboard-win$'                                          = @('clipboard-win.txt')
    '^profiling$'                                              = @('profiling.txt')
    '^spirv$'                                                  = @('rspirv.txt')
}

# True when the licence expression can be met with $allowed: every part joined by AND needs one of its
# alternatives. Only the simple shapes crates use; anything else counts as not allowed.
function Test-License([string]$expression) {
    if (-not $expression) { return $false }
    foreach ($part in ($expression -replace '/', ' OR ') -split '\s+AND\s+') {
        $names = $part.Trim().TrimStart('(').TrimEnd(')') -split '\s+OR\s+'
        if (-not ($names | Where-Object { $allowed -contains $_ })) { return $false }
    }
    return $true
}

function Read-Text([string]$path) {
    $bytes = [System.IO.File]::ReadAllBytes($path)
    try { $text = (New-Object System.Text.UTF8Encoding($false, $true)).GetString($bytes) }
    catch { $text = [System.Text.Encoding]::GetEncoding(28591).GetString($bytes) }
    return ($text.TrimStart([char]0xFEFF) -replace "`r`n?", "`n").Trim("`n")
}

$previous = [Console]::OutputEncoding
try {
    [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)
    $json = & cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc `
        --manifest-path (Join-Path $root 'Cargo.toml')
    if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed with exit code $LASTEXITCODE" }
} finally {
    [Console]::OutputEncoding = $previous
}
$metadata = ($json -join "`n") | ConvertFrom-Json

# What is linked: normal dependencies from the program down. Macros run in the compiler only.
$packages = @{}
foreach ($p in $metadata.packages) { $packages[$p.id] = $p }
$nodes = @{}
foreach ($n in $metadata.resolve.nodes) { $nodes[$n.id] = $n }
$program = $metadata.resolve.root
$seen = @{ $program = $true }
$queue = New-Object System.Collections.Queue
$queue.Enqueue($program)
$crates = @()
while ($queue.Count) {
    $id = $queue.Dequeue()
    if ($id -ne $program) {
        if ($packages[$id].targets | Where-Object { $_.kind -contains 'proc-macro' }) { continue }
        $crates += $packages[$id]
    }
    foreach ($dep in $nodes[$id].deps) {
        if (($dep.dep_kinds | Where-Object { $null -eq $_.kind }) -and -not $seen[$dep.pkg]) {
            $seen[$dep.pkg] = $true
            $queue.Enqueue($dep.pkg)
        }
    }
}
# By the character codes: Sort-Object orders names with "-" differently in PowerShell 5.1 and 7.
$keys = [string[]]($crates | ForEach-Object { "$($_.name) $($_.version)" })
$crates = [object[]]$crates
[Array]::Sort($keys, $crates, [System.StringComparer]::Ordinal)

$problems = @()
$texts = [ordered]@{}   # text without its line breaks and spaces -> the text and who uses it
function Add-Text([string]$path, [string]$user) {
    $text = Read-Text $path
    $key = $text -replace '\s+', ''
    if (-not $texts.Contains($key)) {
        $texts[$key] = @{ Text = $text; Users = New-Object System.Collections.ArrayList }
    }
    if (-not $texts[$key].Users.Contains($user)) { [void]$texts[$key].Users.Add($user) }
}

$ours = Join-Path $root 'assets\licenses'
$list = @()
$fonts = $null
foreach ($crate in $crates) {
    $name = "$($crate.name) $($crate.version)"
    if (-not (Test-License $crate.license)) { $problems += "$name - licence not allowed: '$($crate.license)'" }
    $folder = Split-Path $crate.manifest_path
    if ($crate.name -eq 'epaint_default_fonts') { $fonts = Join-Path $folder 'fonts' }
    $found = @(Get-ChildItem $folder | Where-Object {
            $_.Name -match '^(un)?licen[sc]e|^copying|^copyright|^notice' -and $_.Extension -ne '.rs' } |
            ForEach-Object { if ($_.PSIsContainer) { Get-ChildItem $_.FullName -File -Recurse } else { $_ } } |
            ForEach-Object FullName)
    if (-not $found) {
        $pattern = $missingTexts.Keys | Where-Object { $crate.name -match $_ } | Select-Object -First 1
        if ($pattern) { $found = @($missingTexts[$pattern] | ForEach-Object { Join-Path $ours $_ }) }
        else { $problems += "$name - no licence text in the package ($($crate.repository))" }
    }
    foreach ($file in $found) { Add-Text $file $name }
    $list += "$name - $($crate.license)"
    if ($crate.authors) { $list += "    $($crate.authors -join ', ')" }
    if ($crate.repository) { $list += "    $($crate.repository)" }
}
if (-not $fonts) { $problems += 'the crate epaint_default_fonts was not found' }
if ($problems) { throw "Licences:`n  $($problems -join "`n  ")" }
Add-Text (Join-Path $ours 'rust-std.txt') 'Rust standard library'

$line = '=' * 80
$parts = @(
    'Rust libraries in MM PdfEdit'
    $line
    ''
    "The program is linked with the Rust standard library (MIT OR Apache-2.0) and these $($crates.Count) crates."
    'The licence texts follow after the list, each with the crates it comes from. Where a crate offers'
    'a choice ("OR"), a permissive licence is used. The source of each crate: https://crates.io/crates/<name>'
    ''
) + $list
foreach ($entry in $texts.Values) {
    $parts += '', $line, "Used by: $($entry.Users -join ', ')", $line, '', $entry.Text
}

New-Item -ItemType Directory -Force $Out | Out-Null
$utf8 = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText((Join-Path $Out 'Rust-crates.txt'), ($parts -join "`n") + "`n", $utf8)
foreach ($file in Get-ChildItem (Join-Path $fonts '*.txt')) {
    [System.IO.File]::WriteAllText((Join-Path $Out "font-$($file.Name)"), (Read-Text $file.FullName) + "`n", $utf8)
}
Write-Host "Licences of $($crates.Count) crates ($($texts.Count) texts) and of the fonts in $Out"
