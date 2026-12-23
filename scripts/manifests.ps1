<#
.SYNOPSIS
    Writes the winget and Scoop manifests of a release into target\manifests\<version>.

.DESCRIPTION
    Takes the SHA-256 sums from the .sha256 files of the published release (or from a local folder
    with -Dist) and writes:

        target\manifests\<version>\winget\*.yaml     version, installer and two locale manifests
        target\manifests\<version>\scoop\mmpdfedit.json

    Only files: nothing is uploaded and no pull request is made; sending them to
    microsoft/winget-pkgs or a Scoop bucket is up to the owner.

    Runs under PowerShell 7 and Windows PowerShell 5.1.

.PARAMETER Version
    Version of the release, "1.2.3" or "v1.2.3".

.PARAMETER Dist
    A folder with the .sha256 files of package.ps1 (e.g. dist), instead of the published release.
    The URLs in the manifests are those of the release either way.
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$Version,
    [string]$Dist = ""
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent

$Version = $Version -replace '^v', ''
if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "Not a version: $Version" }

$identifier = 'MiroM73.MMPdfEdit'
$repository = 'https://github.com/MiroM73/MMPdfEdit'
# AppId of installer\mmpdfedit.iss; Inno Setup appends "_is1" to the name of the registry key.
$productCode = '{F90F1130-1D01-4196-921A-75ABAEAA756C}_is1'
$schema = '1.10.0'
$release = "$repository/releases/download/v$Version"
$zipName = "MMPdfEdit-v$Version-windows-x64.zip"
$setupName = "MMPdfEdit-v$Version-windows-x64-setup.exe"

# The hash of one asset from its .sha256 file ("<hex>  <name>").
function Get-AssetHash([string]$Name) {
    if ($Dist) {
        $text = [System.IO.File]::ReadAllText((Join-Path (Resolve-Path $Dist) "$Name.sha256"))
    } else {
        # Windows PowerShell 5.1 does not offer TLS 1.2 on its own everywhere.
        [Net.ServicePointManager]::SecurityProtocol =
            [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $temp = [System.IO.Path]::GetTempFileName()
        try {
            Invoke-WebRequest "$release/$Name.sha256" -OutFile $temp -UseBasicParsing
            $text = [System.IO.File]::ReadAllText($temp)
        } finally {
            Remove-Item $temp -Force
        }
    }
    $hash = ($text.Trim() -split '\s+')[0]
    if ($hash -notmatch '^[0-9a-fA-F]{64}$') { throw "No SHA-256 in $Name.sha256" }
    return $hash.ToLower()
}

$setupHash = Get-AssetHash $setupName
$zipHash = Get-AssetHash $zipName

$out = Join-Path $root "target\manifests\$Version"
if (Test-Path $out) { Remove-Item $out -Recurse -Force }
$winget = Join-Path $out 'winget'
$scoop = Join-Path $out 'scoop'
New-Item -ItemType Directory -Force $winget, $scoop | Out-Null

# UTF-8 without BOM and LF line endings, in both PowerShells.
function Save-Text([string]$Path, [string]$Text) {
    $text = $Text.Replace("`r`n", "`n").TrimEnd() + "`n"
    [System.IO.File]::WriteAllText($Path, $text, (New-Object System.Text.UTF8Encoding($false)))
}

function Save-Manifest([string]$FileName, [string]$Type, [string]$Body) {
    Save-Text (Join-Path $winget $FileName) @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.$Type.$schema.schema.json

PackageIdentifier: $identifier
PackageVersion: $Version
$($Body.TrimEnd())
ManifestType: $Type
ManifestVersion: $schema
"@
}

Save-Manifest "$identifier.yaml" 'version' @"
DefaultLocale: en-US
"@

Save-Manifest "$identifier.installer.yaml" 'installer' @"
InstallerType: inno
Scope: user
UpgradeBehavior: install
ProductCode: '$productCode'
Installers:
- Architecture: x64
  InstallerUrl: $release/$setupName
  InstallerSha256: $($setupHash.ToUpper())
"@

$common = @"
Publisher: MiroM73
PublisherUrl: https://github.com/MiroM73
PublisherSupportUrl: $repository/issues
PackageName: MM PdfEdit
PackageUrl: $repository
License: Unlicense
LicenseUrl: $repository/blob/master/LICENSE
ReleaseNotesUrl: $repository/releases/tag/v$Version
"@

Save-Manifest "$identifier.locale.en-US.yaml" 'defaultLocale' @"
PackageLocale: en-US
$common
ShortDescription: A PDF reader and editor
Moniker: mmpdfedit
Tags:
- pdf
- pdf-editor
- pdf-reader
"@

Save-Manifest "$identifier.locale.sk-SK.yaml" 'locale' @"
PackageLocale: sk-SK
$common
ShortDescription: Čítačka a editor PDF
"@

# '$version' below is Scoop's own placeholder, hence single quotes.
$autoUrl = "$repository/releases/download/v" + '$version/MMPdfEdit-v$version-windows-x64.zip'
$manifest = [ordered]@{
    version      = $Version
    description  = 'A PDF reader and editor'
    homepage     = $repository
    license      = 'Unlicense'
    notes        = 'Update with "scoop update mmpdfedit", not from inside the program.'
    architecture = [ordered]@{
        '64bit' = [ordered]@{
            url  = "$release/$zipName"
            hash = $zipHash
        }
    }
    extract_dir  = 'MMPdfEdit'
    bin          = 'mmpdfedit.exe'
    shortcuts    = @(, @('mmpdfedit.exe', 'MM PdfEdit'))
    checkver     = 'github'
    autoupdate   = [ordered]@{
        architecture = [ordered]@{
            '64bit' = [ordered]@{ url = $autoUrl }
        }
        hash         = [ordered]@{ url = '$url.sha256' }
    }
}
Save-Text (Join-Path $scoop 'mmpdfedit.json') (ConvertTo-Json $manifest -Depth 6)

Write-Host "Manifests written to $out"
if (Get-Command winget -ErrorAction SilentlyContinue) {
    & winget validate --manifest $winget
    if ($LASTEXITCODE -ne 0) { throw "winget validate failed with exit code $LASTEXITCODE" }
} else {
    Write-Host 'winget not found: the manifests were not validated.'
}
