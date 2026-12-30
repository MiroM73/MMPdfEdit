<#
.SYNOPSIS
    Packages MM PdfEdit as a ZIP and a setup for Windows.

.DESCRIPTION
    Takes the release build of mmpdfedit.exe, the built-in language files and the license and
    produces dist\MMPdfEdit-<version>-windows-x64.zip with a .sha256 file. It holds the folder:

        MMPdfEdit\
            mmpdfedit.exe
            lang\*.lang
            pdfium.dll
            licenses\*          (PDFium and the libraries inside it, the Rust crates, fonts, the icon set)
            LICENSE
            THIRD-PARTY-NOTICES.txt

    The language files are also compiled into the exe; the copies in lang\ are there to be edited
    or used as a template for a new translation (the program reads lang\ next to the exe).

    The same folder is packed into dist\MMPdfEdit-<version>-windows-x64-setup.exe, a per-user setup
    (installer\mmpdfedit.iss), also with a .sha256 file.

    Requires 7-Zip (7z.exe), found in PATH or in "Program Files\7-Zip", and for the setup
    Inno Setup 6 (ISCC.exe), found in PATH, "Program Files (x86)\Inno Setup 6",
    "%LOCALAPPDATA%\Programs\Inno Setup 6" or target\innosetup.
    Build first with: cargo build --release

.PARAMETER Version
    Version used in the file name, e.g. "v0.1.0". Default: "v" + version from Cargo.toml.

.PARAMETER NoInstaller
    Only the ZIP, without the setup (Inno Setup is not needed then).
#>
param(
    [string]$Version = "",
    [switch]$NoInstaller
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent

if (-not $Version) {
    $match = Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' |
        Select-Object -First 1
    $Version = 'v' + $match.Matches[0].Groups[1].Value
}

$exe = Join-Path $root 'target\release\mmpdfedit.exe'
if (-not (Test-Path $exe)) { throw "$exe not found - run 'cargo build --release' first." }

# Locate 7-Zip.
$candidates = @(Join-Path $env:ProgramFiles '7-Zip\7z.exe')
$candidates += Get-Command 7z.exe -All -ErrorAction SilentlyContinue | ForEach-Object Source
$sevenZip = $candidates | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $sevenZip) { throw '7-Zip not found (install 7-Zip).' }

# Locate the Inno Setup compiler before anything is built.
$iscc = $null
if (-not $NoInstaller) {
    $places = @(Get-Command ISCC.exe -All -ErrorAction SilentlyContinue | ForEach-Object Source)
    if (${env:ProgramFiles(x86)}) { $places += Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe' }
    if ($env:LOCALAPPDATA) { $places += Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe' }
    $places += Join-Path $root 'target\innosetup\ISCC.exe'
    $iscc = $places | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
    if (-not $iscc) { throw 'Inno Setup 6 (ISCC.exe) not found - install it, or use -NoInstaller.' }
}

# Stage the folder layout exactly as it should appear after extraction.
$dist = Join-Path $root 'dist'
$stage = Join-Path $dist 'stage'
$appDir = Join-Path $stage 'MMPdfEdit'
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Force (Join-Path $appDir 'lang') | Out-Null
Copy-Item $exe $appDir
Copy-Item (Join-Path $root 'lang\*.lang') (Join-Path $appDir 'lang')
Copy-Item (Join-Path $root 'LICENSE') $appDir
Copy-Item (Join-Path $root 'THIRD-PARTY-NOTICES.txt') $appDir

# PDFium: the pinned, checksum-verified build (scripts\get-pdfium.ps1) and its license files.
$pdfiumDir = Join-Path $root 'target\pdfium'
& (Join-Path $PSScriptRoot 'get-pdfium.ps1') -Out $pdfiumDir
Copy-Item (Join-Path $pdfiumDir 'bin\pdfium.dll') $appDir
Copy-Item (Join-Path $pdfiumDir 'licenses') (Join-Path $appDir 'licenses') -Recurse
Copy-Item (Join-Path $pdfiumDir 'LICENSE') (Join-Path $appDir 'licenses\PDFium-binaries-LICENSE')
Copy-Item (Join-Path $root 'assets\icons\LICENSE.txt') (Join-Path $appDir 'licenses\icons-LICENSE.txt')
# The Rust crates and the fonts of the interface; stops at a licence that was not allowed before.
& (Join-Path $PSScriptRoot 'licenses.ps1') -Out (Join-Path $appDir 'licenses')

# The ZIP holds the MMPdfEdit folder itself, so everything extracts into <destination>\MMPdfEdit.
$zip = Join-Path $dist "MMPdfEdit-$Version-windows-x64.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Push-Location $stage
try {
    & $sevenZip a -tzip -mx=9 $zip 'MMPdfEdit' | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "7-Zip failed with exit code $LASTEXITCODE" }
} finally {
    Pop-Location
}
$packages = @($zip)

# The setup, from the same folder.
if ($iscc) {
    $plain = $Version -replace '^v', ''
    $setupName = "MMPdfEdit-$Version-windows-x64-setup"
    $defines = @(
        "/DAppVersion=$plain",
        "/DNumericVersion=$($plain -replace '[-+].*$', '')",
        "/DSourceDir=$appDir",
        "/DOutputDir=$dist",
        "/DOutputName=$setupName"
    )
    # The icon build.rs drew, for the setup file itself.
    $icon = Get-ChildItem (Join-Path $root 'target\release\build\mmpdfedit-*\out\mmpdfedit.ico') `
        -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if ($icon) { $defines += "/DIconFile=$($icon.FullName)" }
    & $iscc /Qp @defines (Join-Path $root 'installer\mmpdfedit.iss')
    if ($LASTEXITCODE -ne 0) { throw "ISCC failed with exit code $LASTEXITCODE" }
    $packages += Join-Path $dist "$setupName.exe"
}
Remove-Item $stage -Recurse -Force

foreach ($file in $packages) {
    $hash = (Get-FileHash $file -Algorithm SHA256).Hash.ToLower()
    # LF line ending, so "sha256sum -c" on Linux / macOS reads the file too.
    [System.IO.File]::WriteAllText("$file.sha256", "$hash  $(Split-Path $file -Leaf)`n",
        [System.Text.Encoding]::ASCII)
    Write-Host "Created $file"
    Write-Host "SHA256  $hash"
}
