<#
.SYNOPSIS
ClipFlow 一键发版脚本（PowerShell 5，UTF-8 无 BOM）。

.DESCRIPTION
流程：环境检查 → 更新版本 → 签名打包 → 产物校验 → git tag + push → gh release create → 上线验证。
签名私钥密码为空，环境变量 TAURI_SIGNING_PRIVATE_KEY_PASSWORD 需显式设为空字符串。

.PARAMETER Version
    目标版本号，如 "1.2.1"；不传则读取 package.json 的 version。

.PARAMETER KeyPath
    tauri-plugin-updater 签名私钥路径。默认 C:\Users\EDY\clipflow\clipflow-updater.key 。

.PARAMETER DryRun
    只打包 + tag + push，不上传 GitHub Release。

.PARAMETER SkipPush
    跳过 git push 和 Release 创建（仅本地打包验证）。

.EXAMPLE
    .\scripts\release.ps1 -Version 1.2.1

.EXAMPLE
    .\scripts\release.ps1 -DryRun

.EXAMPLE
    .\scripts\release.ps1 -KeyPath "D:\secrets\clipflow-updater.key" -Version 1.2.2
#>
[CmdletBinding()]
param(
    [Parameter()] [string] $Version,
    [Parameter()] [string] $KeyPath = "C:\Users\EDY\clipflow\clipflow-updater.key",
    [Parameter()] [switch] $DryRun,
    [Parameter()] [switch] $SkipPush
)

$ErrorActionPreference = "Stop"
$OutputEncoding = [System.Text.Encoding]::UTF8
try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch {}

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    # ---------- 1. 环境检查 ----------
    Write-Host "==> 环境检查" -ForegroundColor Cyan

    $gitStatus = git status --porcelain 2>&1
    if ($LASTEXITCODE -ne 0) { throw "git 不可用或不在仓库根目录" }
    if ($gitStatus) { throw "工作区有未提交改动，请先 commit 或 stash：$gitStatus" }
    Write-Host "  ✓ git clean" -ForegroundColor Green

    if (!(Get-Command gh -ErrorAction SilentlyContinue)) { throw "gh CLI 未安装。winget install GitHub.cli" }
    $null = gh auth status 2>&1
    if ($LASTEXITCODE -ne 0) { throw "gh 未登录。gh auth login" }
    Write-Host "  ✓ gh CLI 已登录" -ForegroundColor Green

    if (-not (Test-Path $KeyPath)) { throw "签名私钥不存在：$KeyPath" }
    Write-Host "  ✓ 签名私钥：$KeyPath" -ForegroundColor Green

    # ---------- 2. 确定版本号 ----------
    $pkgPath = Join-Path $repoRoot "package.json"
    $pkg = Get-Content $pkgPath -Raw | ConvertFrom-Json
    $currentVersion = $pkg.version

    if (-not $Version) { $Version = $currentVersion }
    Write-Host "==> 版本：$currentVersion  →  $Version" -ForegroundColor Cyan

    if ($Version -ne $currentVersion) {
        # PowerShell Set-Content 默认加 BOM，Tauri 解析 JSON 会失败，用 UTF-8 无 BOM 写回
        $pkg.version = $Version
        $json = $pkg | ConvertTo-Json -Depth 20
        $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
        [System.IO.File]::WriteAllText($pkgPath, $json + [Environment]::NewLine, $utf8NoBom)
        Write-Host "  ✓ package.json 已更新" -ForegroundColor Green
    }

    if ($SkipPush) { Write-Host "  (SkipPush 跳过后续 git/Release 步骤)" -ForegroundColor Yellow }

    # ---------- 3. 安装依赖 + 打包 ----------
    Write-Host "==> 安装依赖" -ForegroundColor Cyan
    & npm install
    if ($LASTEXITCODE -ne 0) { throw "npm install 失败" }

    Write-Host "==> 打包（签名 + NSIS + MSI + latest.json）" -ForegroundColor Cyan
    $env:TAURI_SIGNING_PRIVATE_KEY = $KeyPath
    $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ""
    try {
        & npm run tauri build
        if ($LASTEXITCODE -ne 0) { throw "tauri build 失败" }
    } finally {
        Remove-Item Env:\TAURI_SIGNING_PRIVATE_KEY -ErrorAction SilentlyContinue
        Remove-Item Env:\TAURI_SIGNING_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue
    }
    Write-Host "  ✓ 打包完成" -ForegroundColor Green

    # ---------- 4. 产物校验 ----------
    Write-Host "==> 产物校验" -ForegroundColor Cyan
    $nsisDir = Join-Path $repoRoot "src-tauri\target\release\bundle\nsis"
    $msiDir  = Join-Path $repoRoot "src-tauri\target\release\bundle\msi"
    $latestJson = Join-Path $nsisDir "latest.json"

    foreach ($req in @(
        (Join-Path $nsisDir "ClipFlow_$Version`_x64-setup.exe"),
        (Join-Path $nsisDir "ClipFlow_$Version`_x64-setup.exe.sig"),
        $latestJson,
        (Join-Path $msiDir  "ClipFlow_$Version`_x64_en-US.msi"),
        (Join-Path $msiDir  "ClipFlow_$Version`_x64_en-US.msi.sig")
    )) {
        if (-not (Test-Path $req)) { throw "缺失产物：$req" }
        Write-Host "  ✓ $(Split-Path $req -Leaf)" -ForegroundColor Green
    }

    $updater = Get-Content $latestJson -Raw | ConvertFrom-Json
    if ($updater.version -ne $Version) { throw "latest.json 版本号与目标不一致：$($updater.version)" }
    Write-Host "  ✓ latest.json version = $Version" -ForegroundColor Green

    $assets = @(
        (Join-Path $nsisDir "ClipFlow_$Version`_x64-setup.exe"),
        (Join-Path $nsisDir "ClipFlow_$Version`_x64-setup.exe.sig"),
        $latestJson,
        (Join-Path $msiDir  "ClipFlow_$Version`_x64_en-US.msi"),
        (Join-Path $msiDir  "ClipFlow_$Version`_x64_en-US.msi.sig")
    )

    # ---------- 5. git tag + push ----------
    if ($SkipPush) { return }

    Write-Host "==> git commit + tag" -ForegroundColor Cyan
    if ($Version -ne $currentVersion) {
        git add package.json package-lock.json 2>&1 | Out-Null
        git commit -m "chore: bump version to v$Version" 2>&1 | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "git commit 失败" }
    }
    git tag -f "v$Version"
    if ($LASTEXITCODE -ne 0) { throw "git tag 失败" }
    git push origin "v$Version" --force
    if ($LASTEXITCODE -ne 0) { throw "git push tag 失败" }
    Write-Host "  ✓ 已推送 tag v$Version" -ForegroundColor Green

    # ---------- 6. 上传 Release ----------
    if ($DryRun) {
        Write-Host "==> DryRun：跳过 Release 创建" -ForegroundColor Yellow
        Write-Host "    产物位置：$nsisDir" -ForegroundColor Yellow
        return
    }

    Write-Host "==> 创建 GitHub Release" -ForegroundColor Cyan
    $releaseNote = @"
## v$Version

修复与优化：
- 微信双击聊天记录被误判为复制 → 250ms 事件合并窗口 + 连发未变化跳过
- 微信「复制图片」闪退 → 图片读取恢复 arboard 主路径 + CF_DIB/CF_BITMAP 三级兜底，扩展 BI_BITFIELDS + 16 位 RGB565
- 新增「日志」侧栏标签页：崩溃日志、运行 WARN/ERROR 查看、一键清理
- 启动时自动检查更新，侧栏版本号旁显示更新按钮，保留手动更新入口
"@

    & gh release create "v$Version" `
        --title "v$Version" `
        --notes $releaseNote `
        ($assets -join " ")
    if ($LASTEXITCODE -ne 0) { throw "gh release create 失败" }
    Write-Host "  ✓ Release v$Version 已创建" -ForegroundColor Green

    # ---------- 7. 上线验证 ----------
    Write-Host "==> 验证 latest.json 可下载" -ForegroundColor Cyan
    Start-Sleep -Seconds 3
    try {
        $online = Invoke-RestMethod -Uri "https://github.com/zmler/clip-flow/releases/latest/download/latest.json" -TimeoutSec 15
        if ($online.version -ne $Version) { Write-Warning "上线版本不匹配：在线=$($online.version) 目标=$Version" }
        else { Write-Host "  ✓ 在线 latest.json version = $Version" -ForegroundColor Green }
    } catch {
        Write-Warning "上线验证失败（可能是 CDN 同步延迟）：$($_.Exception.Message)"
    }

    Write-Host ""
    Write-Host "=== 发版完成 v$Version ===" -ForegroundColor Green
    Write-Host "Release URL: https://github.com/zmler/clip-flow/releases/tag/v$Version" -ForegroundColor Cyan
    Write-Host "latest.json: https://github.com/zmler/clip-flow/releases/latest/download/latest.json" -ForegroundColor Cyan
} finally {
    Pop-Location
}
