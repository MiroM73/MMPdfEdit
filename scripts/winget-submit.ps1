<#
.SYNOPSIS
    Sends a published release to the winget catalogue: a pull request to microsoft/winget-pkgs.

.DESCRIPTION
    Writes the manifests with manifests.ps1 (which also validates them), puts them as one commit on
    a branch of the fork <account>/winget-pkgs and opens the pull request. Everything goes through
    the GitHub API with the login of gh, so the (very large) repository is not cloned and no token
    is stored anywhere. The fork is created when it does not exist.

    It stops when the version is already in the catalogue or a pull request for it is open.

    Runs under PowerShell 7 and Windows PowerShell 5.1.

.PARAMETER Version
    Version of the published release, "1.2.3" or "v1.2.3".

.PARAMETER Tested
    States in the pull request that "winget install --manifest" was tried with these manifests.

.PARAMETER DryRun
    Makes the manifests and the checks, shows the pull request and sends nothing.
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$Version,
    [switch]$Tested,
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent

$Version = $Version -replace '^v', ''
if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "Not a version: $Version" }

$identifier = 'MiroM73.MMPdfEdit'
$upstream = 'microsoft/winget-pkgs'
$packagePath = 'manifests/m/MiroM73/MMPdfEdit'
$branch = "$identifier-$Version"
$work = Join-Path $root "target\manifests\$Version"

# Runs gh and returns its output; a failure ends the script.
function Invoke-Gh([string[]]$Arguments) {
    $output = & gh @Arguments
    if ($LASTEXITCODE -ne 0) { throw "gh $($Arguments[0]) $($Arguments[1]) failed with exit code $LASTEXITCODE" }
    return ($output -join "`n")
}

# A POST with a JSON body from a file: Windows PowerShell 5.1 drops quotes inside arguments.
function Send-Json([string]$Endpoint, $Body) {
    $file = Join-Path $work 'request.json'
    $json = $Body | ConvertTo-Json -Depth 6
    [System.IO.File]::WriteAllText($file, $json, (New-Object System.Text.UTF8Encoding $false))
    try { return Invoke-Gh @('api', '--method', 'POST', $Endpoint, '--input', $file) | ConvertFrom-Json }
    finally { Remove-Item $file }
}

# The names in a folder of the catalogue; empty when the folder does not exist. Any other failure
# (network, login) ends the script instead of looking like "not there".
function Get-CatalogueNames([string]$Path) {
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue' # 5.1 turns the error output of a program into an exception
    $output = (& gh api "repos/$upstream/contents/$Path" 2>&1 | ForEach-Object { "$_" }) -join "`n"
    $code = $LASTEXITCODE
    $ErrorActionPreference = $previous
    if ($code -ne 0) {
        if ($output -match 'HTTP 404') { return @() }
        throw "The catalogue could not be read: $output"
    }
    return @(($output | ConvertFrom-Json) | ForEach-Object { $_.name })
}

$release = Invoke-Gh @('release', 'view', "v$Version", '--repo', 'MiroM73/MMPdfEdit', '--json', 'isDraft') |
    ConvertFrom-Json
if ($release.isDraft) { throw "The release v$Version is still a draft." }

$published = @(Get-CatalogueNames $packagePath)
if ($published -contains $Version) { throw "Version $Version is already in the catalogue." }
$open = Invoke-Gh @('pr', 'list', '--repo', $upstream, '--state', 'open', '--search', $identifier,
    '--json', 'url,title') | ConvertFrom-Json
$same = @($open | Where-Object { $_ -and $_.title -match "$([regex]::Escape($Version))$" })
if ($same.Count) { throw "A pull request for this version is open: $($same[0].url)" }

& (Join-Path $PSScriptRoot 'manifests.ps1') $Version
$files = @(Get-ChildItem (Join-Path $work 'winget') -Filter '*.yaml')
if ($files.Count -ne 4) { throw "Expected 4 manifests, found $($files.Count)." }
$schema = [regex]::Match([System.IO.File]::ReadAllText($files[0].FullName), 'ManifestVersion: (\d+\.\d+)').Groups[1].Value

$new = $published.Count -eq 0
$title = if ($new) { "New package: $identifier version $Version" } else { "Update: $identifier to $Version" }
# The licence agreement is accepted once, with the first pull request.
$cla = if ($new) { ' ' } else { 'x' }
$test = if ($Tested) { 'x' } else { ' ' }
$body = @"
## Description
$title. MM PdfEdit is a PDF reader and editor: https://github.com/MiroM73/MMPdfEdit

## Checklist
- [$cla] Signed the [Contributor License Agreement](https://cla.opensource.microsoft.com)

## Manifest Checklist
- [x] Checked that there aren't other open [pull requests](https://github.com/microsoft/winget-pkgs/pulls) for the same manifest update/change
- [x] This PR only modifies one (1) manifest
- [x] Validated manifest locally with ``winget validate --manifest <path>``
- [$test] Tested manifest locally with ``winget install --manifest <path>``
- [x] Manifest conforms to the [$schema schema](https://github.com/microsoft/winget-pkgs/tree/master/doc/manifest/schema/$schema.0)
"@ -replace "`r`n", "`n"

if ($DryRun) {
    Write-Host "Dry run, nothing was sent.`n`n$title`n`n$body`n"
    $files | ForEach-Object { Write-Host "$packagePath/$Version/$($_.Name)" }
    return
}
if (-not (Get-Command winget -ErrorAction SilentlyContinue)) {
    throw 'winget not found: the manifests must be validated before they are sent.'
}

$user = Invoke-Gh @('api', 'user') | ConvertFrom-Json
$fork = "$($user.login)/winget-pkgs"
Invoke-Gh @('repo', 'fork', $upstream, '--clone=false') | Out-Null
# A new fork needs a moment until its branches can be read.
for ($try = 1; ; $try++) {
    try { Send-Json "repos/$fork/merge-upstream" @{ branch = 'master' } | Out-Null; break }
    catch { if ($try -ge 10) { throw }; Start-Sleep -Seconds 3 }
}
$base = (Invoke-Gh @('api', "repos/$fork/git/ref/heads/master") | ConvertFrom-Json).object.sha
$baseTree = (Invoke-Gh @('api', "repos/$fork/git/commits/$base") | ConvertFrom-Json).tree.sha

$entries = @($files | ForEach-Object {
        @{
            path    = "$packagePath/$Version/$($_.Name)"
            mode    = '100644'
            type    = 'blob'
            content = [System.IO.File]::ReadAllText($_.FullName)
        }
    })
$tree = Send-Json "repos/$fork/git/trees" @{ base_tree = $baseTree; tree = $entries }
# The noreply address: the e-mail of the account does not belong into a foreign repository.
$author = @{ name = $user.login; email = "$($user.id)+$($user.login)@users.noreply.github.com" }
$commit = Send-Json "repos/$fork/git/commits" @{
    message = $title; tree = $tree.sha; parents = @($base); author = $author
}
Send-Json "repos/$fork/git/refs" @{ ref = "refs/heads/$branch"; sha = $commit.sha } | Out-Null
$pull = Send-Json "repos/$upstream/pulls" @{
    title = $title; body = $body; head = "$($user.login):$branch"; base = 'master'
}
Write-Host "Pull request: $($pull.html_url)"
