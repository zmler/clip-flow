# ClipFlow release script (PowerShell 5 compatible)
# Usage:
#   .\scripts\release.ps1                       # use version from package.json
#   .\scripts\release.ps1 -Version 1.2.1
#   .\scripts\release.ps1 -KeyPath "D:\secrets\clipflow-updater.key"
#   .\scripts\release.ps1 -DryRun              # build + tag + push, skip GH release
#   .\scripts\release.ps1 -SkipPush            # local build only
[CmdletBinding()]
param(
    [Parameter()] [string] $Version,
    [Parameter()] [string] $KeyPath = "C:\Users\EDY\clipflow\clipflow-updater.key",
    [Parameter()] [string] $Token,
    [Parameter()] [switch] $DryRun,
    [Parameter()] [switch] $SkipPush
)

$ErrorActionPreference = "Stop"
$OutputEncoding = [System.Text.Encoding]::UTF8
try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch {}

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    # ----- 1. preflight -----
    Write-Host "==> Preflight checks" -ForegroundColor Cyan

    $gitStatus = git status --porcelain 2>&1
    if ($LASTEXITCODE -ne 0) { throw "git not available or not in repo root" }
    if ($gitStatus) { throw "working tree dirty - commit or stash first: $gitStatus" }
    Write-Host "  OK  git clean" -ForegroundColor Green

    if (-not (Test-Path $KeyPath)) { throw "signing key not found: $KeyPath" }
    Write-Host "  OK  signing key: $KeyPath" -ForegroundColor Green

    # Determine release method: gh CLI preferred, REST API via token as fallback
    $useGh = [bool](Get-Command gh -ErrorAction SilentlyContinue)
    if ($useGh) {
        $null = gh auth status 2>&1
        if ($LASTEXITCODE -ne 0) { $useGh = $false }
    }

    if (-not $useGh -and -not $Token) {
        # Try to extract from Git Credential Manager (common on Windows with Git for Windows)
        try {
            $cred = & git credential fill 2>$null <<EOF
protocol=https
host=github.com

EOF
            if ($LASTEXITCODE -eq 0) {
                foreach ($line in ($cred -split "`n")) {
                    if ($line -match '^password=(.+)$') { $Token = $Matches[1].Trim(); break }
                }
            }
        } catch {}
    }

    if ($useGh) {
        Write-Host "  OK  using gh CLI" -ForegroundColor Green
    } elseif ($Token) {
        Write-Host "  OK  using REST API + token" -ForegroundColor Green
    } else {
        throw "no gh CLI and no GitHub token. Either install gh (winget install GitHub.cli) or pass -Token <your_pat>"
    }

    # ----- 2. version -----
    $pkgPath = Join-Path $repoRoot "package.json"
    $pkg = Get-Content $pkgPath -Raw | ConvertFrom-Json
    $currentVersion = $pkg.version

    if (-not $Version) { $Version = $currentVersion }
    Write-Host "==> Version: $currentVersion -> $Version" -ForegroundColor Cyan

    if ($Version -ne $currentVersion) {
        $pkg.version = $Version
        $json = $pkg | ConvertTo-Json -Depth 20
        $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
        [System.IO.File]::WriteAllText($pkgPath, $json + [Environment]::NewLine, $utf8NoBom)
        Write-Host "  OK  package.json updated" -ForegroundColor Green
    }

    if ($SkipPush) { Write-Host "  (SkipPush: git + release steps skipped)" -ForegroundColor Yellow }

    # ----- 3. build -----
    Write-Host "==> npm install" -ForegroundColor Cyan
    & npm install
    if ($LASTEXITCODE -ne 0) { throw "npm install failed" }

    Write-Host "==> tauri build (sign + nsis + msi + latest.json)" -ForegroundColor Cyan
    $env:TAURI_SIGNING_PRIVATE_KEY = $KeyPath
    $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ""
    try {
        & npm run tauri build
        if ($LASTEXITCODE -ne 0) { throw "tauri build failed" }
    } finally {
        Remove-Item Env:\TAURI_SIGNING_PRIVATE_KEY -ErrorAction SilentlyContinue
        Remove-Item Env:\TAURI_SIGNING_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue
    }
    Write-Host "  OK  build done" -ForegroundColor Green

    # ----- 4. artifact verify -----
    Write-Host "==> Verify artifacts" -ForegroundColor Cyan
    $nsisDir   = Join-Path $repoRoot "src-tauri\target\release\bundle\nsis"
    $msiDir    = Join-Path $repoRoot "src-tauri\target\release\bundle\msi"
    $latestJson = Join-Path $nsisDir "latest.json"

    $assets = @(
        (Join-Path $nsisDir "ClipFlow_$Version`_x64-setup.exe"),
        (Join-Path $nsisDir "ClipFlow_$Version`_x64-setup.exe.sig"),
        $latestJson,
        (Join-Path $msiDir  "ClipFlow_$Version`_x64_en-US.msi"),
        (Join-Path $msiDir  "ClipFlow_$Version`_x64_en-US.msi.sig")
    )
    foreach ($req in $assets) {
        if (-not (Test-Path $req)) { throw "artifact missing: $req" }
        Write-Host "  OK  $(Split-Path $req -Leaf)" -ForegroundColor Green
    }

    $updater = Get-Content $latestJson -Raw | ConvertFrom-Json
    if ($updater.version -ne $Version) { throw "latest.json version mismatch: $($updater.version) vs $Version" }
    Write-Host "  OK  latest.json version = $Version" -ForegroundColor Green

    # ----- 5. git tag + push -----
    if ($SkipPush) { return }

    Write-Host "==> git tag v$Version" -ForegroundColor Cyan
    if ($Version -ne $currentVersion) {
        git add package.json package-lock.json 2>&1 | Out-Null
        git commit -m "chore: bump version to v$Version" 2>&1 | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "git commit failed" }
    }
    git tag -f "v$Version"
    if ($LASTEXITCODE -ne 0) { throw "git tag failed" }
    git push origin "v$Version" --force
    if ($LASTEXITCODE -ne 0) { throw "git push tag failed" }
    Write-Host "  OK  tag v$Version pushed" -ForegroundColor Green

    # ----- 6. GH release -----
    if ($DryRun) {
        Write-Host "==> DryRun: skipping GitHub release" -ForegroundColor Yellow
        Write-Host "    artifacts at: $nsisDir" -ForegroundColor Yellow
        return
    }

    Write-Host "==> Create GitHub Release v$Version" -ForegroundColor Cyan

    $releaseBody = @{
        tag_name = "v$Version"
        name     = "v$Version"
        body     = "Bug fixes and improvements in v$Version."
        generate_release_notes = $true
    }

    if ($useGh) {
        & gh release create "v$Version" `
            --title "v$Version" `
            --notes "Bug fixes and improvements in v$Version." `
            ($assets -join " ")
        if ($LASTEXITCODE -ne 0) { throw "gh release create failed" }
    } else {
        # REST API path
        $apiHeaders = @{
            Authorization = "Bearer $Token"
            Accept        = "application/vnd.github+json"
        }
        $release = Invoke-RestMethod -Method Post `
            -Uri "https://api.github.com/repos/zmler/clip-flow/releases" `
            -Headers $apiHeaders `
            -ContentType "application/json" `
            -Body ($releaseBody | ConvertTo-Json)
        $uploadUrl = $release.upload_url -replace '\{.*\}', ''

        foreach ($asset in $assets) {
            $name = [System.IO.Path]::GetFileName($asset)
            Write-Host "    uploading $name ..." -ForegroundColor DarkGray
            Invoke-RestMethod -Method Post `
                -Uri ($uploadUrl + "?name=$name") `
                -Headers $apiHeaders `
                -ContentType "application/octet-stream" `
                -Body ([System.IO.File]::ReadAllBytes($asset)) | Out-Null
        }
    }
    Write-Host "  OK  Release v$Version created" -ForegroundColor Green

    # ----- 7. online verify -----
    Write-Host "==> Online verify latest.json" -ForegroundColor Cyan
    Start-Sleep -Seconds 3
    try {
        $online = Invoke-RestMethod -Uri "https://github.com/zmler/clip-flow/releases/latest/download/latest.json" -TimeoutSec 15
        if ($online.version -ne $Version) { Write-Warning "online version mismatch: $($online.version) vs $Version" }
        else { Write-Host "  OK  online latest.json version = $Version" -ForegroundColor Green }
    } catch {
        Write-Warning "online verify failed (CDN sync delay?): $($_.Exception.Message)"
    }

    Write-Host ""
    Write-Host "=== Release v$Version done ===" -ForegroundColor Green
    Write-Host "Release:     https://github.com/zmler/clip-flow/releases/tag/v$Version" -ForegroundColor Cyan
    Write-Host "Updater URL: https://github.com/zmler/clip-flow/releases/latest/download/latest.json" -ForegroundColor Cyan
} finally {
    Pop-Location
}
