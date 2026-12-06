<#
.SYNOPSIS
    Downloads the pinned PDFium build (bblanchon/pdfium-binaries) and unpacks it.

.DESCRIPTION
    The program loads pdfium.dll at run time (see docs/development.md). The release is pinned
    here and the archive is verified against a SHA-256, so every release and CI run ships /
    tests with the same, known binary. The build must match the `pdfium_latest` API feature of
    the vendored pdfium-render. To upgrade: change $Tag and $Sha256 and run the tests.

    Result in -Out (default target\pdfium): pdfium.dll, LICENSE, VERSION, licenses\*.

.PARAMETER Out
    Folder to unpack into. Reused when it already holds the pinned version.

.PARAMETER Dest
    Optional: also copy pdfium.dll into this folder (e.g. target\spike for the debug build).
#>
param(
    [string]$Out = "",
    [string]$Dest = ""
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
if (-not $Out) { $Out = Join-Path $root 'target\pdfium' }

$Tag = 'chromium/8193'
$Sha256 = '7af887b8d1644395b5b2f536c67e58c8901e6cd5d3ae78b6d1aa94e6cb92017f'
$Url = "https://github.com/bblanchon/pdfium-binaries/releases/download/$Tag/pdfium-win-x64.tgz"
$marker = Join-Path $Out '.pinned'

if ((Test-Path $marker) -and ((Get-Content $marker -Raw).Trim() -eq $Sha256) -and
    (Test-Path (Join-Path $Out 'bin\pdfium.dll'))) {
    Write-Host "PDFium $Tag already in $Out"
} else {
    # Never wipe a folder that is not ours (e.g. -Out target\spike holds test files).
    if ((Test-Path $Out) -and (Get-ChildItem $Out -Force | Select-Object -First 1) -and
        -not (Test-Path $marker)) {
        throw "$Out is not empty and was not created by this script - choose another -Out folder."
    }
    if (Test-Path $Out) { Remove-Item $Out -Recurse -Force }
    New-Item -ItemType Directory -Force $Out | Out-Null
    $tgz = Join-Path $Out 'pdfium-win-x64.tgz'
    Write-Host "Downloading $Url"
    $ProgressPreference = 'SilentlyContinue'  # 5.1's progress bar slows the download down a lot
    Invoke-WebRequest -Uri $Url -OutFile $tgz -UseBasicParsing
    $hash = (Get-FileHash $tgz -Algorithm SHA256).Hash.ToLower()
    if ($hash -ne $Sha256) { throw "SHA-256 of the PDFium archive is $hash, expected $Sha256" }
    # Relative names: GNU tar (Git Bash on the PATH) reads "D:\..." as a remote host.
    Push-Location $Out
    try {
        & tar -xzf 'pdfium-win-x64.tgz'
        if ($LASTEXITCODE -ne 0) { throw "tar failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
    Remove-Item $tgz -Force
    [System.IO.File]::WriteAllText($marker, "$Sha256`n")
}

if ($Dest) {
    New-Item -ItemType Directory -Force $Dest | Out-Null
    Copy-Item (Join-Path $Out 'bin\pdfium.dll') $Dest -Force
}
