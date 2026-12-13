param([string]$OutputDirectory = "", [string]$Version = "", [switch]$SkipTests, [switch]$SkipInstaller, [switch]$KeepStage)
$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot
# 版本号唯一来源：packaging/version.txt。手动打包默认取它，CI 打 v* 标签（如 v26.11.26）时由标签覆盖。
# 该值经 RENPY_TRANSLATOR_VERSION 环境变量注入二进制，同时写入 Resources/version.txt，保证必然一致。
$versionFile = Join-Path $PSScriptRoot "version.txt"
if (-not $Version) {
    if (-not (Test-Path -LiteralPath $versionFile)) { throw "缺少版本文件：$versionFile" }
    $Version = (Get-Content -LiteralPath $versionFile -Raw).Trim()
}
if ($env:GITHUB_REF_NAME -like 'v*') { $Version = $env:GITHUB_REF_NAME.Substring(1) }
if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "版本必须为 major.minor.patch（当前：$Version）" }
if (-not $OutputDirectory) { $OutputDirectory = Join-Path $repo "dist" }
$output = [IO.Path]::GetFullPath($OutputDirectory)
# 仅在显式 -KeepStage 时把暂存目录放到输出目录，避免构建中断或句柄延迟释放时在 dist/ 中堆积空目录。
$stageRoot = if ($KeepStage) { $output } else { [IO.Path]::GetTempPath() }
$stagePrefix = if ($KeepStage) { "stage-" } else { "renpytranslator-stage-" }
$stage = Join-Path $stageRoot ($stagePrefix + [guid]::NewGuid().ToString("N"))
$stageCleaned = $true
$desktopDir = Join-Path $repo "desktop"
$cargoManifest = Join-Path $desktopDir "src-tauri/Cargo.toml"
$releaseDir = Join-Path $desktopDir "src-tauri/target/release"

function Remove-DirectoryWithRetry {
    param([string]$Path, [int]$Attempts = 10, [int]$DelayMs = 200)
    for ($i = 0; $i -lt $Attempts; $i++) {
        if (-not (Test-Path -LiteralPath $Path)) { return $true }
        try {
            Remove-Item -LiteralPath $Path -Recurse -Force -ErrorAction Stop
            return $true
        }
        catch {
            if ($i -lt ($Attempts - 1)) {
                Start-Sleep -Milliseconds $DelayMs
            }
        }
    }
    return -not (Test-Path -LiteralPath $Path)
}

try {
    if (-not $SkipTests) { & (Join-Path $repo "tools/Test-TranslationNames.ps1") }

    # 1. 构建 React + Vite 前端产物至 desktop/dist（供 Tauri 嵌入二进制）
    $tscScript = Join-Path $desktopDir "node_modules/typescript/bin/tsc"
    $viteScript = Join-Path $desktopDir "node_modules/vite/bin/vite.js"
    if (-not (Test-Path -LiteralPath $viteScript)) {
        throw "未找到前端依赖，请先在 desktop 目录执行 pnpm install"
    }
    Push-Location $desktopDir
    try {
        & node $tscScript --noEmit
        if ($LASTEXITCODE -ne 0) { throw "前端 TypeScript 类型检查失败" }
        & node $viteScript build
        if ($LASTEXITCODE -ne 0) { throw "前端构建失败" }
    }
    finally {
        Pop-Location
    }

    # 2. 构建 Tauri 2 主程序与独立轻量更新器（均编译为单文件原生 exe）
    $prevVersion = $env:RENPY_TRANSLATOR_VERSION
    $prevTauriConfig = $env:TAURI_CONFIG
    $env:RENPY_TRANSLATOR_VERSION = $Version
    $env:TAURI_CONFIG = '{"version":"' + $Version + '"}'
    try {
        if (-not $SkipTests) {
            & cargo test --manifest-path $cargoManifest --workspace
            if ($LASTEXITCODE -ne 0) { throw "Rust 核心与更新器单元测试失败" }
        }
        # 主程序必须启用 custom-protocol 特性以将 desktop/dist 内嵌为自定义协议资源（而非 devUrl）。
        & cargo build --manifest-path $cargoManifest --release -p renpy-translator-app --features custom-protocol
        if ($LASTEXITCODE -ne 0) { throw "管理器构建失败" }
        & cargo build --manifest-path $cargoManifest --release -p renpy-translator-updater
        if ($LASTEXITCODE -ne 0) { throw "更新器构建失败" }
    }
    finally {
        if ($null -eq $prevVersion) { Remove-Item Env:RENPY_TRANSLATOR_VERSION -ErrorAction SilentlyContinue }
        else { $env:RENPY_TRANSLATOR_VERSION = $prevVersion }
        if ($null -eq $prevTauriConfig) { Remove-Item Env:TAURI_CONFIG -ErrorAction SilentlyContinue }
        else { $env:TAURI_CONFIG = $prevTauriConfig }
    }

    # 3. 组装发行暂存目录（延迟到前后端编译通过后再建目录，避免前期失败留下空目录；与旧版 WPF 发行结构严格一致）
    New-Item -ItemType Directory -Path $stage -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $releaseDir "RenpyTranslator.exe") -Destination $stage -Force
    Copy-Item -LiteralPath (Join-Path $releaseDir "renpy-translator-updater.exe") -Destination (Join-Path $stage "RenpyTranslator.Updater.exe") -Force

    $resRoot = Join-Path $stage "Resources"
    $resGame = Join-Path $resRoot "game"
    $resTranslations = Join-Path $resRoot "translations"
    $resSkill = Join-Path $resRoot "skills/renpy-pretranslate"
    New-Item -ItemType Directory -Path $resGame, $resTranslations, $resSkill -Force | Out-Null

    Get-ChildItem -LiteralPath (Join-Path $repo "game") -Filter "*.rpy" -Recurse | ForEach-Object {
        $rel = [IO.Path]::GetRelativePath((Join-Path $repo "game"), $_.FullName)
        $dest = Join-Path $resGame $rel
        New-Item -ItemType Directory -Path (Split-Path -Parent $dest) -Force | Out-Null
        Copy-Item -LiteralPath $_.FullName -Destination $dest -Force
    }
    # 仅发布 translations/packs.json 中显式声明的内置游戏译文，绝不盲目递归收集私人汉化包。
    $packsManifestPath = Join-Path $repo "translations/packs.json"
    if (-not (Test-Path -LiteralPath $packsManifestPath -PathType Leaf)) {
        throw "缺少内置译文清单：$packsManifestPath"
    }
    $packsManifest = Get-Content -LiteralPath $packsManifestPath -Raw -Encoding utf8 | ConvertFrom-Json
    $bundledPacks = @($packsManifest.packs)
    if ($bundledPacks.Count -eq 0) {
        throw "内置译文清单为空：$packsManifestPath"
    }
    Copy-Item -LiteralPath $packsManifestPath -Destination (Join-Path $resTranslations "packs.json") -Force
    foreach ($pack in $bundledPacks) {
        $packId = [string]$pack.id
        if (-not $packId -or $packId -notmatch '^[a-z0-9_-]+$') {
            throw "内置译文清单包含无效 pack id：$packId"
        }
        $srcPackDir = Join-Path $repo "translations/$packId"
        if (-not (Test-Path -LiteralPath $srcPackDir -PathType Container)) {
            throw "内置译文目录不存在：$srcPackDir"
        }
        $destPackDir = Join-Path $resTranslations $packId
        New-Item -ItemType Directory -Path $destPackDir -Force | Out-Null

        $jsonlFiles = @(Get-ChildItem -LiteralPath $srcPackDir -Filter "*.jsonl" -File -Recurse)
        if ($jsonlFiles.Count -eq 0) {
            throw "内置译文目录缺少 JSONL 文件：$srcPackDir"
        }
        foreach ($jsonl in $jsonlFiles) {
            $rel = [IO.Path]::GetRelativePath($srcPackDir, $jsonl.FullName)
            $dest = Join-Path $destPackDir $rel
            New-Item -ItemType Directory -Path (Split-Path -Parent $dest) -Force | Out-Null
            Copy-Item -LiteralPath $jsonl.FullName -Destination $dest -Force
        }

        $namesFile = Join-Path $srcPackDir "protected-names.json"
        if (-not (Test-Path -LiteralPath $namesFile -PathType Leaf)) {
            throw "内置译文目录缺少 protected-names.json：$srcPackDir"
        }
        Copy-Item -LiteralPath $namesFile -Destination (Join-Path $destPackDir "protected-names.json") -Force
    }
    Copy-Item -LiteralPath (Join-Path $repo "skills/renpy-pretranslate/SKILL.md") -Destination $resSkill -Force
    foreach ($file in @("config.default.json", "local-models.json", "LICENSE")) {
        Copy-Item -LiteralPath (Join-Path $repo $file) -Destination $resRoot -Force
    }
    [IO.File]::WriteAllText((Join-Path $resRoot "version.txt"), "$Version`n", [Text.UTF8Encoding]::new($false))

    # ZIP 校验和只能确认下载完整。逐文件清单还用于检查缺失的分卷和区分用户自存文件。
    $releaseFiles = [ordered]@{}
    foreach ($file in Get-ChildItem -LiteralPath $stage -File -Recurse | Sort-Object FullName) {
        $relative = [IO.Path]::GetRelativePath($stage, $file.FullName).Replace('\', '/')
        $releaseFiles[$relative] = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    $releaseFiles | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $resRoot 'release-files.json') -Encoding utf8NoBOM

    # 4. 对打包好的发行产物执行烟雾自检与更新器自检
    if (-not $SkipTests) {
        $test = Start-Process -FilePath (Join-Path $stage "RenpyTranslator.exe") -ArgumentList "--self-test" -PassThru -Wait -WindowStyle Hidden
        if ($test.ExitCode -ne 0) { throw "管理器自检失败，请查看 LocalAppData/RenpyTranslator/self-test.log" }
        $updaterTest = Start-Process -FilePath (Join-Path $stage "RenpyTranslator.Updater.exe") -ArgumentList "--self-test" -PassThru -Wait -WindowStyle Hidden
        if ($updaterTest.ExitCode -ne 0) { throw "更新器自检失败，请查看 LocalAppData/RenpyTranslator/updater-test.log" }
    }

    # 5. 打包便携 ZIP + SHA-256（应用内更新器的下载源）
    New-Item -ItemType Directory -Path $output -Force | Out-Null
    $zip = Join-Path $output "RenpyTranslator-win-x64.zip"
    Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip -Force
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText("$zip.sha256", "$hash  RenpyTranslator-win-x64.zip`n", [Text.UTF8Encoding]::new($false))
    Write-Output "Release: $zip"

    # 6. 编译单文件 Inno Setup 安装程序
    if (-not $SkipInstaller) {
        $iscc = $env:ISCC
        if (-not $iscc) { $iscc = (Get-Command iscc.exe -ErrorAction SilentlyContinue).Source }
        if (-not $iscc) {
            $iscc = @("C:\Program Files\Inno Setup 6\ISCC.exe", "C:\Program Files (x86)\Inno Setup 6\ISCC.exe") |
                Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
        }
        if (-not $iscc -or -not (Test-Path -LiteralPath $iscc)) { throw "未找到 Inno Setup ISCC.exe（可设 ISCC 环境变量指定路径，或加 -SkipInstaller 跳过安装包）" }
        Write-Output "ISCC: $iscc"
        & $iscc "/DVersion=$Version" "/DSourceDir=$stage" "/DOutputDir=$output" (Join-Path $PSScriptRoot "installer.iss") | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "安装包编译失败" }
        $setup = Join-Path $output "RenpyTranslator-Setup-win-x64.exe"
        $setupHash = (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash.ToLowerInvariant()
        [IO.File]::WriteAllText("$setup.sha256", "$setupHash  RenpyTranslator-Setup-win-x64.exe`n", [Text.UTF8Encoding]::new($false))
        Write-Output "Installer: $setup"
    }
}
finally {
    if ($stage -and (Test-Path -LiteralPath $stage)) {
        $isEmptyStage = @(Get-ChildItem -LiteralPath $stage -Force -ErrorAction SilentlyContinue).Count -eq 0
        if (-not $KeepStage -or $isEmptyStage) {
            # 自检进程或 ISCC 刚退出时 Windows/防毒软件可能短暂占用目录句柄，重试避免静默残留空目录。
            $stageCleaned = Remove-DirectoryWithRetry -Path $stage
            if (-not $stageCleaned) {
                Write-Warning "暂存目录未能完全回收（可能仍被进程占用）：$stage"
            }
        }
    }
    if (Test-Path -LiteralPath $output) {
        # 顺手清理历史遗留的空 stage-<guid> 目录，不动非空目录（如用户通过 -KeepStage 主动保留的产物）。
        Get-ChildItem -LiteralPath $output -Directory -Force -ErrorAction SilentlyContinue |
            Where-Object {
                $_.Name -match '^stage-[0-9a-f]{32}$' -and
                ($_.FullName -ne $stage -or -not $KeepStage) -and
                @(Get-ChildItem -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue).Count -eq 0
            } |
            ForEach-Object {
                Remove-DirectoryWithRetry -Path $_.FullName -Attempts 3 -DelayMs 100 | Out-Null
            }
    }
}
if ($KeepStage) { Write-Output "EXE: $stage\RenpyTranslator.exe" }
elseif ($stageCleaned) { Write-Output "暂存目录已回收（需要保留时加 -KeepStage）" }
