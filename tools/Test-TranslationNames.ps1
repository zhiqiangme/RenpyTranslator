param(
    [string]$Pack = "",
    [string]$SourceDirectory = "",
    [switch]$PassThru
)

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot

function Test-SourceContainsName {
    param(
        [string]$Text,
        [string[]]$Forms
    )

    foreach ($form in $Forms) {
        if ([string]::IsNullOrWhiteSpace($form)) {
            continue
        }
        # 全大写台词中的名字也要检查，但不把普通的小写同形词当成人名。
        $candidateForms = @($form)
        $uppercaseForm = $form.ToUpperInvariant()
        if ($uppercaseForm -cne $form) {
            $candidateForms += $uppercaseForm
        }

        foreach ($candidateForm in $candidateForms) {
            $pattern = "(?<![A-Za-z])" + [regex]::Escape($candidateForm) + "(?![A-Za-z])"
            if ($Text -cmatch $pattern) {
                return $true
            }
        }
    }
    return $false
}

function Get-RenPyMarkers {
    param([string]$Text)

    return @(
        [regex]::Matches($Text, "\{[^{}]*\}|\[[^\[\]]+\]") |
            ForEach-Object { $_.Value }
    )
}

function Build-EnglishTitlePattern {
    param([string[]]$Exceptions)

    $escapedExceptions = @(
        $Exceptions |
            Where-Object { -not [string]::IsNullOrWhiteSpace($_) } |
            ForEach-Object {
                ([regex]::Escape($_.Trim()) -replace '\\ ', '\s+')
            }
    )
    if ($escapedExceptions.Count -gt 0) {
        $negativeLookahead = "(?!(?:" + ($escapedExceptions -join "|") + ")(?![A-Za-z]))"
        return "(?i)(?<![A-Za-z])(?:sir|mr\.)\s+$negativeLookahead[A-Za-z][A-Za-z'-]*"
    }
    return "(?i)(?<![A-Za-z])(?:sir|mr\.)\s+[A-Za-z][A-Za-z'-]*"
}

function Test-PackDirectory {
    param(
        [string]$Label,
        [string]$Directory,
        [bool]$Bundled
    )

    if (-not (Test-Path -LiteralPath $Directory -PathType Container)) {
        throw "未找到分卷目录：$Directory"
    }

    # 递归收集全部 JSONL，兼容 union-max/backend/*.jsonl 这类子目录分卷。
    $translationFiles = @(
        Get-ChildItem -LiteralPath $Directory -Filter "*.jsonl" -File -Recurse |
            Sort-Object FullName
    )
    if ($translationFiles.Count -eq 0) {
        throw "未找到 JSONL 分卷：$Directory"
    }

    $protectedNamesPath = Join-Path $Directory "protected-names.json"
    $namePatterns = @()
    if ($Bundled -and -not (Test-Path -LiteralPath $protectedNamesPath -PathType Leaf)) {
        throw "内置包缺少 protected-names.json：$Directory"
    }
    if (Test-Path -LiteralPath $protectedNamesPath -PathType Leaf) {
        $protectedRaw = Get-Content -LiteralPath $protectedNamesPath -Raw -Encoding utf8
        $protectedParsed = ConvertFrom-Json -InputObject $protectedRaw -NoEnumerate
        if (-not ($protectedParsed -is [System.Array])) {
            throw "protected-names.json 必须是 JSON 字符串数组：$protectedNamesPath"
        }
        foreach ($entry in $protectedParsed) {
            if (-not ($entry -is [string]) -or [string]::IsNullOrWhiteSpace($entry)) {
                throw "protected-names.json 包含非字符串或空项：$protectedNamesPath"
            }
            $namePatterns += [regex]::new("(?<![A-Za-z0-9])" + [regex]::Escape($entry.Trim()) + "(?![A-Za-z0-9])", "IgnoreCase,CultureInvariant")
        }
    }

    $nameRules = @()
    $nameAliasRules = @()
    $fullNameRules = @()
    $checkEnglishTitles = $false
    $titleExceptions = @()

    $rulesPath = Join-Path $Directory "name-rules.json"
    if (Test-Path -LiteralPath $rulesPath -PathType Leaf) {
        $rulesData = Get-Content -LiteralPath $rulesPath -Raw -Encoding utf8 | ConvertFrom-Json
        if ($rulesData.name_rules) { $nameRules = @($rulesData.name_rules) }
        if ($rulesData.name_alias_rules) { $nameAliasRules = @($rulesData.name_alias_rules) }
        if ($rulesData.full_name_rules) { $fullNameRules = @($rulesData.full_name_rules) }
        if ($null -ne $rulesData.check_english_titles) {
            $checkEnglishTitles = [bool]$rulesData.check_english_titles
        }
        if ($rulesData.title_exceptions) { $titleExceptions = @($rulesData.title_exceptions) }
    }

    $englishTitlePattern = if ($checkEnglishTitles) {
        Build-EnglishTitlePattern -Exceptions $titleExceptions
    } else {
        ""
    }

    $seenSources = [System.Collections.Generic.HashSet[string]]::new(
        [System.StringComparer]::Ordinal
    )
    $issues = [System.Collections.Generic.List[string]]::new()
    $recordCount = 0
    $jsonErrorCount = 0
    $duplicateCount = 0
    $markerErrorCount = 0
    $nameErrorCount = 0
    $nameAliasErrorCount = 0
    $fullNameErrorCount = 0
    $titleErrorCount = 0

    foreach ($translationFile in $translationFiles) {
        $relPath = [IO.Path]::GetRelativePath($Directory, $translationFile.FullName).Replace('\', '/')
        $lineNumber = 0
        foreach ($line in [System.IO.File]::ReadLines($translationFile.FullName)) {
            $lineNumber++
            if ([string]::IsNullOrWhiteSpace($line)) {
                continue
            }

            try {
                # 与安装器一样按区分大小写的字段名读取，拒绝注释、数组及非字符串字段。
                $document = [System.Text.Json.JsonDocument]::Parse($line)
                try {
                    $source = $document.RootElement.GetProperty("source").GetString()
                    $translation = $document.RootElement.GetProperty("translation").GetString()
                } finally {
                    $document.Dispose()
                }
            } catch {
                $jsonErrorCount++
                $issues.Add("JSON：${relPath}:${lineNumber}")
                continue
            }

            $recordCount++
            if ([string]::IsNullOrWhiteSpace($source) -or [string]::IsNullOrWhiteSpace($translation)) {
                $issues.Add("空字段：${relPath}:${lineNumber}")
            }
            if (-not $seenSources.Add($source)) {
                $duplicateCount++
                $issues.Add("重复原文：${relPath}:${lineNumber}")
            }

            $sourceMarkers = Get-RenPyMarkers $source
            $translationMarkers = Get-RenPyMarkers $translation
            if (($sourceMarkers -join [char]0) -cne ($translationMarkers -join [char]0)) {
                $markerErrorCount++
                $issues.Add("Ren'Py 标记：${relPath}:${lineNumber}")
            }

            foreach ($pattern in $namePatterns) {
                if ($pattern.IsMatch($source) -and -not $pattern.IsMatch($translation)) {
                    $nameErrorCount++
                    $issues.Add("缺少角色原名：${relPath}:${lineNumber} $source")
                }
            }
            $printf = '%(?:\([A-Za-z_]\w*\))?[#0\-+]?(?:\d+|\*)?(?:\.(?:\d+|\*))?[diouxXeEfFgGcrs%]'
            $srcPrintf = @([regex]::Matches($source, $printf) | ForEach-Object Value | Where-Object { $_ -cne '%%' } | Sort-Object -CaseSensitive)
            $trPrintf = @([regex]::Matches($translation, $printf) | ForEach-Object Value | Where-Object { $_ -cne '%%' } | Sort-Object -CaseSensitive)
            if (($srcPrintf -join [char]0) -cne ($trPrintf -join [char]0)) {
                $markerErrorCount++
                $issues.Add("printf 占位符：${relPath}:${lineNumber}")
            }
            foreach ($rule in $nameRules) {
                $sourceForms = @([string]$rule.source)
                if ($rule.source_variants) {
                    $sourceForms += @($rule.source_variants | ForEach-Object { [string]$_ })
                }
                if (-not (Test-SourceContainsName -Text $source -Forms $sourceForms)) {
                    continue
                }
                $remainingForms = @(
                    @($rule.chinese_forms) | Where-Object { $translation.Contains([string]$_) }
                )
                if ($remainingForms.Count -gt 0) {
                    $nameErrorCount++
                    $issues.Add(
                        "中文人名：${relPath}:${lineNumber} [$($remainingForms -join ',')]"
                    )
                }
            }

            foreach ($rule in $nameAliasRules) {
                $sourceForms = @([string]$rule.source)
                if ($rule.source_variants) {
                    $sourceForms += @($rule.source_variants | ForEach-Object { [string]$_ })
                }
                if (-not (Test-SourceContainsName -Text $source -Forms $sourceForms)) {
                    continue
                }

                foreach ($invalidForm in @($rule.invalid_forms)) {
                    $invalidStr = [string]$invalidForm
                    # 同句原文确实出现正式名字时，不把它误判成昵称扩写。
                    if (
                        -not (Test-SourceContainsName -Text $source -Forms @($invalidStr)) -and
                        (Test-SourceContainsName -Text $translation -Forms @($invalidStr))
                    ) {
                        $nameAliasErrorCount++
                        $issues.Add("昵称扩写：${relPath}:${lineNumber} [$invalidStr]")
                    }
                }
            }

            foreach ($fullName in $fullNameRules) {
                $fullNameStr = [string]$fullName
                if ($source.Contains($fullNameStr) -and -not $translation.Contains($fullNameStr)) {
                    $fullNameErrorCount++
                    $issues.Add("英文全名：${relPath}:${lineNumber} [$fullNameStr]")
                }
            }

            if ($englishTitlePattern -and ($translation -match $englishTitlePattern)) {
                $titleErrorCount++
                $issues.Add("英文敬称：${relPath}:${lineNumber} [$($Matches[0])]")
            }
        }
    }

    $rulesNote = if ($nameRules.Count -gt 0 -or $nameAliasRules.Count -gt 0 -or $fullNameRules.Count -gt 0) {
        "（含 name-rules.json）"
    } else {
        "（基础格式、占位符与已声明的角色名单）"
    }
    Write-Host (
        "[{0}] 已校验 {1} 个分卷、{2} 条{3}：JSON={4}，重复={5}，标记={6}，中文人名={7}，昵称扩写={8}，英文全名={9}，英文敬称={10}" -f
        $Label,
        $translationFiles.Count,
        $recordCount,
        $rulesNote,
        $jsonErrorCount,
        $duplicateCount,
        $markerErrorCount,
        $nameErrorCount,
        $nameAliasErrorCount,
        $fullNameErrorCount,
        $titleErrorCount
    )

    if ($issues.Count -gt 0) {
        $issues | Select-Object -First 100 | Write-Host
        throw "[$Label] 翻译人名校验失败：共 $($issues.Count) 项"
    }
    if ($PassThru) { return $recordCount }
}

$targets = @()
if (-not [string]::IsNullOrWhiteSpace($SourceDirectory)) {
    $resolved = [IO.Path]::GetFullPath($SourceDirectory)
    $targets += [pscustomobject]@{
        Label = Split-Path -Leaf $resolved
        Bundled = $false
        Directory = $resolved
    }
} else {
    $manifestPath = Join-Path $repo "translations/packs.json"
    if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) {
        throw "缺少内置译文清单：$manifestPath"
    }
    $manifest = Get-Content -LiteralPath $manifestPath -Raw -Encoding utf8 | ConvertFrom-Json
    $packs = @($manifest.packs)
    if ($packs.Count -eq 0) {
        throw "内置译文清单为空：$manifestPath"
    }
    if (-not [string]::IsNullOrWhiteSpace($Pack)) {
        $matched = @($packs | Where-Object { $_.id -eq $Pack.Trim() })
        if ($matched.Count -eq 0) {
            throw "未在 translations/packs.json 中找到指定包：$Pack"
        }
        $packs = $matched
    }
    foreach ($item in $packs) {
        $targets += [pscustomobject]@{
            Label = [string]$item.id
            Bundled = $true
            Directory = Join-Path $repo ("translations/" + [string]$item.id)
        }
    }
}

foreach ($target in $targets) {
    Test-PackDirectory -Label $target.Label -Directory $target.Directory -Bundled $target.Bundled
}
