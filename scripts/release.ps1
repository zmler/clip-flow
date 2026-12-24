# ClipFlow release script (PowerShell 5 compatible)
# Pipeline: pull latest code -> bump patch version -> build desktop bundles
#           -> generate update manifest -> commit + tag + push -> upload GitHub release
#           -> clean old build artifacts
# Usage:
#   .\scripts\release.ps1                   # pull, auto bump patch version, build, release
#   .\scripts\release.ps1 -Version 1.2.2    # use explicit version
#   .\scripts\release.ps1 -DryRun           # build + commit + tag + push, skip GitHub release
#   .\scripts\release.ps1 -SkipPush         # local build only
#   .\scripts\release.ps1 -SkipPull         # do not pull from remote (offline / flaky network)
#   .\scripts\release.ps1 -NoCleanup        # keep old artifacts
[CmdletBinding()]
param(
    [Parameter()] [string] $Version,
    [Parameter()] [string] $KeyPath = (Join-Path $env:USERPROFILE ".clipflow\clipflow-updater.key"),
    [Parameter()] [string] $Token,
    [Parameter()] [switch] $DryRun,
    [Parameter()] [switch] $SkipPush,
    [Parameter()] [switch] $SkipPull,
    [Parameter()] [switch] $NoCleanup
)

$ErrorActionPreference = "Stop"
$OutputEncoding = [System.Text.Encoding]::UTF8
try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch {}

$repoRoot = Split-Path -Parent $PSScriptRoot
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

# Run git and return stdout decoded as UTF-8 (native pipe in PS5 breaks non-ASCII output).
function Get-GitOutput {
    param([string[]] $GitArgs, [switch] $AllowFail)
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = "git"
    $psi.Arguments = ($GitArgs | ForEach-Object {
        if ($_ -match '[\s"]') { '"' + ($_ -replace '"', '\"') + '"' } else { $_ }
    }) -join " "
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    $psi.UseShellExecute = $false
    $p = [System.Diagnostics.Process]::Start($psi)
    $out = $p.StandardOutput.ReadToEnd()
    $err = $p.StandardError.ReadToEnd()
    $p.WaitForExit()
    if ($p.ExitCode -ne 0 -and -not $AllowFail) {
        throw "git $($GitArgs -join ' ') failed (exit $($p.ExitCode)): $err"
    }
    return $out.Trim()
}

# Read a GitHub token: explicit param, env vars, Git Credential Manager, then gh CLI.
function Get-GitHubToken {
    param([string] $Explicit)
    if ($Explicit) { return $Explicit }
    if ($env:GH_TOKEN) { return $env:GH_TOKEN }
    if ($env:GITHUB_TOKEN) { return $env:GITHUB_TOKEN }

    # git credential fill needs stdin; PS5 pipelines and ProcessStartInfo stdin both
    # drop the input here, so feed from a temp file via Start-Process.
    try {
        $inFile = [System.IO.Path]::GetTempFileName()
        $outFile = [System.IO.Path]::GetTempFileName()
        $errFile = [System.IO.Path]::GetTempFileName()
        try {
            # Non-interactive: GCM would otherwise pop up UI and fail in background runs.
            $env:GIT_TERMINAL_PROMPT = "0"
            $env:GCM_INTERACTIVE = "never"
            [System.IO.File]::WriteAllText($inFile, "protocol=https`r`nhost=github.com`r`n`r`n", [System.Text.Encoding]::ASCII)
            Start-Process -FilePath "git" -ArgumentList "credential fill" `
                -RedirectStandardInput $inFile -RedirectStandardOutput $outFile `
                -RedirectStandardError $errFile -NoNewWindow -Wait
            $out = [System.IO.File]::ReadAllText($outFile)
            foreach ($line in ($out -split "`r?`n")) {
                if ($line -match '^password=(.+)$') { return $Matches[1].Trim() }
            }
        } finally {
            Remove-Item $inFile, $outFile, $errFile -Force -ErrorAction SilentlyContinue
            Remove-Item Env:\GIT_TERMINAL_PROMPT -ErrorAction SilentlyContinue
            Remove-Item Env:\GCM_INTERACTIVE -ErrorAction SilentlyContinue
        }
    } catch {}

    if (Get-Command gh -ErrorAction SilentlyContinue) {
        try {
            $t = & gh auth token 2>$null
            if ($LASTEXITCODE -eq 0 -and $t) { return $t.Trim() }
        } catch {}
    }
    return $null
}

# Push with retry - GitHub SSH occasionally times out on flaky networks.
function Invoke-GitPush {
    param([string[]] $PushArgs, [int] $Retry = 3)
    for ($i = 1; $i -le $Retry; $i++) {
        & git push @PushArgs
        if ($LASTEXITCODE -eq 0) { return }
        if ($i -lt $Retry) {
            Write-Host "  push failed, retry $i/$($Retry - 1) in 5s ..." -ForegroundColor Yellow
            Start-Sleep -Seconds 5
        }
    }
    throw "git push $($PushArgs -join ' ') failed after $Retry attempts"
}

# Remove build cache and artifacts that do not belong to the current version.
function Invoke-Cleanup {
    param([string] $Version, [string] $NsisDir, [string] $MsiDir, [string] $ReleaseDir)
    Write-Host "==> Cleanup old artifacts" -ForegroundColor Cyan

    # Old installers left in the Tauri bundle output.
    if (Test-Path $NsisDir) {
        Get-ChildItem $NsisDir -File | Where-Object { $_.Name -notlike "*$Version*" } |
            Remove-Item -Force -ErrorAction SilentlyContinue
    }
    if (Test-Path $MsiDir) {
        Get-ChildItem $MsiDir -File | Where-Object { $_.Name -notlike "*$Version*" } |
            Remove-Item -Force -ErrorAction SilentlyContinue
    }

    # Old installers kept in the local release backup directory.
    if (Test-Path $ReleaseDir) {
        Get-ChildItem $ReleaseDir -File -Filter "ClipFlow_*" |
            Where-Object { $_.Name -notlike "*$Version*" } |
            Remove-Item -Force -ErrorAction SilentlyContinue
    }

    # Vite build output (regenerated on every build, bundled into the desktop app).
    $distDir = Join-Path $repoRoot "dist"
    if (Test-Path $distDir) { Remove-Item $distDir -Recurse -Force -ErrorAction SilentlyContinue }

    Write-Host "  OK  old bundles, backups and dist cache removed" -ForegroundColor Green
}

$versionCommitted = $false
$originalPkg = $null
$pkgPath = Join-Path $repoRoot "package.json"

Push-Location $repoRoot
try {
    # ----- 1. preflight -----
    Write-Host "==> Preflight checks" -ForegroundColor Cyan

    $branch = (& git rev-parse --abbrev-ref HEAD).Trim()
    if ($LASTEXITCODE -ne 0) { throw "git not available or not in a repository" }
    if ($branch -ne "main") { throw "current branch is '$branch', switch to main before releasing" }

    $gitStatus = git status --porcelain 2>&1
    if ($LASTEXITCODE -ne 0) { throw "git status failed: $gitStatus" }
    if ($gitStatus) { throw "working tree dirty - commit or stash first: $gitStatus" }
    Write-Host "  OK  branch main, tree clean" -ForegroundColor Green

    if (-not (Test-Path $KeyPath)) { throw "signing key not found: $KeyPath (pass -KeyPath <path>)" }
    Write-Host "  OK  signing key: $KeyPath" -ForegroundColor Green

    # ----- 2. pull latest code -----
    if ($SkipPull) {
        Write-Host "==> SkipPull: using local code as-is" -ForegroundColor Yellow
    } else {
        Write-Host "==> Pull latest code" -ForegroundColor Cyan
        & git pull --ff-only
        if ($LASTEXITCODE -ne 0) { throw "git pull --ff-only failed - resolve divergence first" }
        Write-Host "  OK  up to date" -ForegroundColor Green
    }

    # ----- 3. version -----
    $originalPkg = Get-Content $pkgPath -Raw
    $pkg = $originalPkg | ConvertFrom-Json
    $currentVersion = $pkg.version

    if (-not $Version) {
        $parts = $currentVersion.Split(".")
        if ($parts.Length -ne 3) { throw "unexpected version format: $currentVersion" }
        $parts[2] = [string]([int]$parts[2] + 1)
        $Version = $parts -join "."
    }
    if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "invalid version: $Version (expect x.y.z)" }
    Write-Host "==> Version: $currentVersion -> $Version" -ForegroundColor Cyan

    if ($Version -ne $currentVersion) {
        $pkg.version = $Version
        $json = $pkg | ConvertTo-Json -Depth 20
        [System.IO.File]::WriteAllText($pkgPath, $json + "`n", $utf8NoBom)
        Write-Host "  OK  package.json updated" -ForegroundColor Green
    }

    # ----- 4. build -----
    Write-Host "==> npm install" -ForegroundColor Cyan
    & npm install
    if ($LASTEXITCODE -ne 0) { throw "npm install failed" }

    Write-Host "==> tauri build (sign embedded updater artifacts)" -ForegroundColor Cyan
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

    # ----- 5. verify artifacts -----
    Write-Host "==> Verify artifacts" -ForegroundColor Cyan
    $nsisDir    = Join-Path $repoRoot "src-tauri\target\release\bundle\nsis"
    $msiDir     = Join-Path $repoRoot "src-tauri\target\release\bundle\msi"
    $releaseDir = Join-Path $repoRoot "release"
    $exeName    = "ClipFlow_${Version}_x64-setup.exe"
    $msiName    = "ClipFlow_${Version}_x64_en-US.msi"

    $exePath = Join-Path $nsisDir $exeName
    $sigPath = Join-Path $nsisDir "$exeName.sig"
    $msiPath = Join-Path $msiDir $msiName
    $msiSigPath = Join-Path $msiDir "$msiName.sig"

    foreach ($req in @($exePath, $sigPath, $msiPath, $msiSigPath)) {
        if (-not (Test-Path $req)) { throw "artifact missing: $req" }
        Write-Host "  OK  $(Split-Path $req -Leaf)" -ForegroundColor Green
    }

    # ----- 6. update manifest (latest.json is generated by us in Tauri v2) -----
    Write-Host "==> Generate latest.json" -ForegroundColor Cyan
    if (-not (Test-Path $releaseDir)) { New-Item -ItemType Directory -Path $releaseDir | Out-Null }

    $notes = ""
    $prevTag = Get-GitOutput -GitArgs @("describe", "--tags", "--abbrev=0") -AllowFail
    if ($prevTag) {
        $notes = Get-GitOutput -GitArgs @("log", "$prevTag..HEAD", "--no-merges", "--pretty=format:- %s") -AllowFail
    }
    if (-not $notes) { $notes = "Bug fixes and improvements in v$Version." }

    $signature = (Get-Content $sigPath -Raw).Trim()
    $manifest = [ordered]@{
        version   = $Version
        notes     = $notes
        pub_date  = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
        platforms = [ordered]@{
            "windows-x86_64" = [ordered]@{
                signature = $signature
                url       = "https://github.com/zmler/clip-flow/releases/download/v$Version/$exeName"
            }
        }
    }
    $latestJson = Join-Path $releaseDir "latest.json"
    [System.IO.File]::WriteAllText($latestJson, ($manifest | ConvertTo-Json -Depth 6), $utf8NoBom)
    Write-Host "  OK  latest.json version = $Version" -ForegroundColor Green

    # Keep a local backup copy of the current release artifacts.
    Copy-Item $exePath $releaseDir -Force
    Copy-Item $sigPath $releaseDir -Force
    Copy-Item $msiPath $releaseDir -Force
    Copy-Item $msiSigPath $releaseDir -Force

    $assets = @($exePath, $msiPath, $latestJson)

    # ----- 7. git commit + tag + push -----
    if ($SkipPush) {
        Write-Host "==> SkipPush: git and GitHub steps skipped" -ForegroundColor Yellow
        $versionCommitted = $true
        if (-not $NoCleanup) { Invoke-Cleanup -Version $Version -NsisDir $nsisDir -MsiDir $msiDir -ReleaseDir $releaseDir }
        Write-Host ""
        Write-Host "=== Local build v$Version done ===" -ForegroundColor Green
        Write-Host "Artifacts: $nsisDir" -ForegroundColor Cyan
        return
    }

    Write-Host "==> Commit version and tag v$Version" -ForegroundColor Cyan
    if ($Version -ne $currentVersion) {
        & git add package.json
        if (Test-Path (Join-Path $repoRoot "package-lock.json")) { & git add package-lock.json }
        & git commit -m "chore: release v$Version"
        if ($LASTEXITCODE -ne 0) { throw "git commit failed" }
    }
    # From here on the version is committed - never restore package.json afterwards.
    $versionCommitted = $true
    & git tag -f "v$Version"
    if ($LASTEXITCODE -ne 0) { throw "git tag failed" }
    Invoke-GitPush -PushArgs @("origin", "main")
    Invoke-GitPush -PushArgs @("origin", "v$Version", "--force")
    Write-Host "  OK  commit and tag pushed" -ForegroundColor Green

    # ----- 8. GitHub release -----
    if ($DryRun) {
        Write-Host "==> DryRun: skipping GitHub release" -ForegroundColor Yellow
        if (-not $NoCleanup) { Invoke-Cleanup -Version $Version -NsisDir $nsisDir -MsiDir $msiDir -ReleaseDir $releaseDir }
        Write-Host ""
        Write-Host "=== DryRun v$Version done (tag pushed, no release) ===" -ForegroundColor Green
        return
    }

    Write-Host "==> Upload GitHub release v$Version" -ForegroundColor Cyan
    $ghToken = Get-GitHubToken -Explicit $Token
    if (-not $ghToken) {
        throw "no GitHub token - pass -Token <pat>, set GH_TOKEN, or login via Git Credential Manager / gh"
    }
    $apiHeaders = @{
        Authorization = "Bearer $ghToken"
        Accept        = "application/vnd.github+json"
        "User-Agent"  = "clipflow-release"
    }

    $existing = $null
    try {
        $existing = Invoke-RestMethod -Uri "https://api.github.com/repos/zmler/clip-flow/releases/tags/v$Version" -Headers $apiHeaders -ErrorAction Stop
    } catch {
        $existing = $null
    }
    if ($existing) {
        throw "release v$Version already exists: $($existing.html_url) - bump the version and retry"
    }

    $releaseBody = [ordered]@{
        tag_name         = "v$Version"
        target_commitish = "main"
        name             = "ClipFlow v$Version"
        body             = $notes
        draft            = $false
        prerelease       = $false
    } | ConvertTo-Json -Depth 5

    $release = Invoke-RestMethod -Method Post `
        -Uri "https://api.github.com/repos/zmler/clip-flow/releases" `
        -Headers $apiHeaders `
        -ContentType "application/json; charset=utf-8" `
        -Body ([System.Text.Encoding]::UTF8.GetBytes($releaseBody))
    Write-Host "  OK  release created: $($release.html_url)" -ForegroundColor Green

    $uploadUrl = $release.upload_url -replace '\{.*\}', ''
    foreach ($asset in $assets) {
        $name = [System.IO.Path]::GetFileName($asset)
        Write-Host "    uploading $name ..." -ForegroundColor DarkGray
        $null = Invoke-RestMethod -Method Post `
            -Uri ($uploadUrl + "?name=" + [uri]::EscapeDataString($name)) `
            -Headers $apiHeaders `
            -ContentType "application/octet-stream" `
            -InFile $asset
    }
    Write-Host "  OK  assets uploaded" -ForegroundColor Green

    # ----- 9. online verify -----
    Write-Host "==> Verify release" -ForegroundColor Cyan
    $latest = Invoke-RestMethod -Uri "https://api.github.com/repos/zmler/clip-flow/releases/latest" -Headers $apiHeaders
    if ($latest.tag_name -eq "v$Version") {
        Write-Host "  OK  latest release = v$Version" -ForegroundColor Green
    } else {
        Write-Warning "latest release is $($latest.tag_name), expected v$Version"
    }
    foreach ($asset in $latest.assets) {
        Write-Host "  asset: $($asset.name) ($($asset.size) bytes)" -ForegroundColor DarkGray
    }

    # ----- 10. cleanup -----
    if ($NoCleanup) {
        Write-Host "==> NoCleanup: local artifacts kept" -ForegroundColor Yellow
    } else {
        Invoke-Cleanup -Version $Version -NsisDir $nsisDir -MsiDir $msiDir -ReleaseDir $releaseDir
    }

    Write-Host ""
    Write-Host "=== Release v$Version done ===" -ForegroundColor Green
    Write-Host "Release:     $($release.html_url)" -ForegroundColor Cyan
    Write-Host "Updater URL: https://github.com/zmler/clip-flow/releases/latest/download/latest.json" -ForegroundColor Cyan
} finally {
    # Do not leave a half-bumped version behind when the run failed before committing.
    if (-not $versionCommitted -and $originalPkg -and (Test-Path $pkgPath)) {
        [System.IO.File]::WriteAllText($pkgPath, $originalPkg, $utf8NoBom)
        & git checkout -- package-lock.json 2>$null
        Write-Host "  package.json restored after failure" -ForegroundColor Yellow
    }
    Pop-Location
}
