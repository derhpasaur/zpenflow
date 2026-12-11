<#
.SYNOPSIS
    Bump version manifests, commit, tag v<version>, and push to origin.

.EXAMPLE
    ./tools/release/Release.ps1            # Prompts once for the version
    ./tools/release/Release.ps1 0.3.1-a    # Non-interactive
    ./tools/release/Release.ps1 v0.3.1-a   # Leading 'v' is stripped automatically
    ./tools/release/Release.ps1 0.3.1-a -NoPush
#>
[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [string]$Version,

    [switch]$NoPush
)

$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
Push-Location $repo

try {
    if ([string]::IsNullOrWhiteSpace($Version)) {
        $Version = Read-Host 'Enter release version (e.g. 0.3.1-a or v0.3.1-a)'
    }

    # Normalize: strip optional leading 'v' for manifests, re-add for the Git tag
    $cleanVersion = $Version.Trim() -replace '^[vV]', ''
    if ($cleanVersion -notmatch '^\d+\.\d+\.\d+(-([0-9]|[1-9]\d{0,3}|[1-5]\d{4}|6[0-4]\d{3}|65[0-4]\d{2}|655[0-2]\d|6553[0-5]))?$') {
        throw "Invalid SemVer '$cleanVersion'. Expected format like 0.3.2 or 0.3.1-a."
    }
    $tag = "v$cleanVersion"

    # Pre-flight checks before Set-Version.ps1 increments Android versionCode
    git diff --cached --quiet
    if ($LASTEXITCODE -ne 0) {
        throw 'You have staged Git changes. Commit or unstage them before running Release.ps1.'
    }

    if (git tag -l $tag) {
        throw "Git tag '$tag' already exists locally."
    }

    $branch = (git rev-parse --abbrev-ref HEAD).Trim()
    if ($branch -eq 'HEAD') {
        throw 'Detached HEAD state. Check out your release branch first.'
    }

    # 1. Update all manifests + Cargo.lock and verify agreement
    & (Join-Path $PSScriptRoot 'Set-Version.ps1') $cleanVersion
    & (Join-Path $PSScriptRoot 'Set-Version.ps1') -Check

    # 2. Stage only the version-managed files, commit, and tag
    $versionFiles = @(
        'Cargo.toml',
        'Cargo.lock',
        'apps/penflow-gui/src-tauri/tauri.conf.json',
        'apps/penflow-gui/ui/package.json',
        'apps/penflow-gui/ui/package-lock.json',
        'android/app/build.gradle'
    )

    git add -- $versionFiles
    git commit -m "chore: bump version to $cleanVersion"
    git tag $tag

    if ($NoPush) {
        Write-Host "Committed and tagged $tag locally (-NoPush specified)."
    } else {
        git push origin $branch --tags
        Write-Host "Pushed $branch and tag $tag to origin - GitHub Actions release workflow triggered."
    }
}
finally {
    Pop-Location
}