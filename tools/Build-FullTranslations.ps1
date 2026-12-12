#requires -Version 7.2
param([string]$Pack = "")

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot
$publicRoot = Join-Path $repo "translations"
$privateRoot = Join-Path $repo "translations-private"
$outputRoot = Join-Path $repo "translations-full"
$backupRoot = Join-Path $repo "backups/translations-private"
$utf8 = [Text.UTF8Encoding]::new($false, $true)

function Assert-PlainPath([string]$Path) {
    if ((Test-Path -LiteralPath $Path) -and
        ((Get-Item -LiteralPath $Path -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "不处理链接或目录联接：$Path"
    }
}

function Add-TranslationParts([string]$Source, [string]$Stage) {
    $count = 0
    foreach ($item in Get-ChildItem -LiteralPath $Source -Recurse -Force) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "译文目录中存在链接：$($item.FullName)"
        }
        if ($item.PSIsContainer -or $item.Extension -ine ".jsonl") { continue }
        $relative = [IO.Path]::GetRelativePath($Source, $item.FullName)
        $dest = Join-Path $Stage $relative
        [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest)) | Out-Null
        # 逐行写入，避免无末尾换行的公开分卷与同名增量粘在一行。
        $writer = [IO.StreamWriter]::new($dest, $true, $utf8)
        try {
            foreach ($line in [IO.File]::ReadLines($item.FullName, $utf8)) {
                if ([string]::IsNullOrWhiteSpace($line)) { continue }
                $writer.WriteLine($line)
                $count++
            }
        } finally {
            $writer.Dispose()
        }
    }
    return $count
}

function Backup-PrivateParts([string]$Id, [string]$Source, [string]$Temp) {
    [IO.Directory]::CreateDirectory($backupRoot) | Out-Null
    $zip = Join-Path $Temp "private.zip"
    [IO.Compression.ZipFile]::CreateFromDirectory($Source, $zip)
    # 源文件未变时复用同一份快照。快照不参与后续合并。
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
    $dest = Join-Path $backupRoot "$Id-$hash.zip"
    if (Test-Path -LiteralPath $dest) {
        if ((Get-FileHash -LiteralPath $dest).Hash -ne $hash) { throw "增量备份已损坏：$dest" }
    } else {
        [IO.File]::Move($zip, $dest)
    }
}

function Build-TranslationPack([string]$Id) {
    $public = Join-Path $publicRoot $Id
    $private = Join-Path $privateRoot $Id
    $output = Join-Path $outputRoot $Id
    foreach ($path in $public, $private, $output) { Assert-PlainPath $path }
    $previous = $null
    if (Test-Path -LiteralPath $output) {
        $marker = Join-Path $output ".generated.json"
        Assert-PlainPath $marker
        if (Test-Path -LiteralPath $marker -PathType Leaf) {
            $previous = Get-Content -LiteralPath $marker -Raw | ConvertFrom-Json
        }
        if ($previous.pack -cne $Id) { throw "拒绝覆盖非本工具生成的目录：$output" }
    }

    $temp = Join-Path $outputRoot (".build-" + [guid]::NewGuid().ToString("N"))
    $stage = Join-Path $temp $Id
    $old = Join-Path $temp ".previous-output"
    [IO.Directory]::CreateDirectory($stage) | Out-Null
    $canClean = $true
    try {
        $baseCount = Add-TranslationParts $public $stage
        if ($baseCount -eq 0) { throw "公开包为空：$Id" }
        $privateCount = 0
        if (Test-Path -LiteralPath $private -PathType Container) {
            $privateCount = Add-TranslationParts $private $stage
        }
        if ($previous.privateCount -gt 0 -and $privateCount -eq 0) {
            throw "[$Id] 上次存在私有增量，本次未读取到，请检查 $private"
        }
        Copy-Item -LiteralPath (Join-Path $public "protected-names.json") -Destination $stage
        $rules = Join-Path $public "name-rules.json"
        if (Test-Path -LiteralPath $rules -PathType Leaf) {
            Copy-Item -LiteralPath $rules -Destination $stage
        }
        $total = & "$PSScriptRoot/Test-TranslationNames.ps1" -SourceDirectory $stage -PassThru
        if ($total -ne ($baseCount + $privateCount)) { throw "[$Id] 合并条数不一致" }
        if ($privateCount) { Backup-PrivateParts $Id $private $temp }
        @{ pack = $Id; publicCount = $baseCount; privateCount = $privateCount } |
            ConvertTo-Json | Set-Content -LiteralPath (Join-Path $stage ".generated.json") -Encoding utf8NoBOM

        # 同卷换目录，清除过期分卷。回滚也失败时保留原目录供恢复。
        if ($previous) { [IO.Directory]::Move($output, $old) }
        try {
            [IO.Directory]::Move($stage, $output)
        } catch {
            if ($previous) {
                $canClean = $false
                [IO.Directory]::Move($old, $output)
                $canClean = $true
            }
            throw
        }
        Write-Host "[$Id] 公开 $baseCount + 私有 $privateCount = $total 条  $output"
    } finally {
        if ($canClean -and [IO.Path]::GetDirectoryName($temp) -eq $outputRoot) {
            Assert-PlainPath $outputRoot
            Assert-PlainPath $temp
            Remove-Item -LiteralPath $temp -Force -Recurse
        }
    }
}

foreach ($path in $publicRoot, $privateRoot, $outputRoot, (Join-Path $repo "backups"), $backupRoot) {
    Assert-PlainPath $path
}
$manifest = Get-Content -LiteralPath (Join-Path $publicRoot "packs.json") -Raw | ConvertFrom-Json
$ids = @($manifest.packs | ForEach-Object { $_.id } | Where-Object { !$Pack -or $_ -ceq $Pack })
if (!$ids.Count) { throw "没有匹配的内置译文包：$Pack" }
foreach ($id in $ids) {
    if ($id -isnot [string] -or $id -cnotmatch '\A[a-z0-9_-]+\z') { throw "非法包名：$id" }
    Build-TranslationPack $id
}
