param(
    [Parameter(Mandatory)]
    [ValidatePattern('^v[0-9]+\.[0-9]+\.[0-9]+$')]
    [string]$Tag,
    [Parameter(Mandatory)]
    [ValidatePattern('^[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+$')]
    [string]$Repository,
    [AllowEmptyCollection()]
    [string[]]$PublishedTags,
    [string]$Summary
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$repoRoot = Split-Path -Parent $PSScriptRoot
$tagRef = "refs/tags/$Tag"
$version = [version]$Tag.Substring(1)

# 仅比较可达的旧版本。CI 传入已发布标签，避免构建失败留下的标签截断更新记录。
$reachableTags = git -C $repoRoot tag --merged $tagRef --sort=-version:refname
$previousTag = $reachableTags | Where-Object {
    $_ -cmatch '^v[0-9]+\.[0-9]+\.[0-9]+$' -and
    ([version]$_.Substring(1)) -lt $version -and
    (-not $PSBoundParameters.ContainsKey('PublishedTags') -or $_ -cin $PublishedTags)
} | Select-Object -First 1
$range = $tagRef
if ($previousTag) { $range = "refs/tags/$previousTag..$tagRef" }

if (-not $PSBoundParameters.ContainsKey('Summary')) {
    # 附注标签首段用作标签标题，从第二段起才是发布说明摘要。
    $Summary = (git -C $repoRoot for-each-ref --format='%(contents:body)' $tagRef | Out-String).Trim()
}

$repoUrl = "https://github.com/$Repository"
$groups = [ordered]@{
    '新增功能' = [System.Collections.Generic.List[string]]::new()
    '问题修复' = [System.Collections.Generic.List[string]]::new()
    '其他变更' = [System.Collections.Generic.List[string]]::new()
}
$commits = @(git -C $repoRoot log --no-color --encoding=UTF-8 --format='%H%x09%s' $range --)
# 同一游戏的分批翻译只展示一次。用标签中的包名及变更路径识别，避免提交标题省略游戏名或误匹配。
$packByCommit = @{}
$translationGroups = @{}
$translationPattern = '^(翻译|校订|新增|功能)[(（]translations[)）][：:]'
if (git -C $repoRoot ls-tree --name-only $tagRef -- translations/packs.json) {
    $manifest = git -C $repoRoot show "${tagRef}:translations/packs.json" | Out-String | ConvertFrom-Json
    foreach ($pack in $manifest.packs) {
        foreach ($sha in (git -C $repoRoot log --format='%H' $range -- "translations/$($pack.id)/")) {
            # 跨包提交保留原说明。
            $packByCommit[$sha] = if ($packByCommit.ContainsKey($sha)) { $null } else { $pack.name }
        }
    }
    foreach ($commit in $commits) {
        $sha, $subject = $commit -split "`t", 2
        $name = $packByCommit[$sha]
        if ($name -and $subject -match $translationPattern) {
            if (!$translationGroups.ContainsKey($name)) {
                $translationGroups[$name] = @{ Latest = $sha; Total = 0; New = $false }
            }
            $translationGroups[$name].Total++
            if ($Matches[1] -in '新增', '功能') { $translationGroups[$name].New = $true }
        }
    }
}
foreach ($commit in $commits) {
    $sha, $subject = $commit -split "`t", 2
    $group = '其他变更'
    if ($subject -match '^(?<type>\p{L}+)(?:[(（][^()（）]+[)）])?[：:]\s*(?<description>\S.*)$') {
        $type = $Matches.type
        $name = $packByCommit[$sha]
        $description = $Matches.description
        if ($name -and $subject -match $translationPattern) {
            $batch = $translationGroups[$name]
            if ($batch.Latest -ne $sha) { continue }
            if ($batch.Total -gt 1) {
                $type = if ($batch.New) { '新增' } else { '更新' }
                $description = "$type $name 专属译文（合并 $($batch.Total) 次提交）"
            }
        }
        $subject = $description
        switch ($type) {
            '功能' { $group = '新增功能' }
            '新增' { $group = '新增功能' }
            '修复' { $group = '问题修复' }
        }
    }
    $text = $subject -replace '([\\`*_\[\]<>~&])', '\$1'
    $shortSha = $sha.Substring(0, 7)
    $groups[$group].Add(('- {0} ([`{1}`]({2}/commit/{3}))' -f $text, $shortSha, $repoUrl, $sha))
}

$lines = [System.Collections.Generic.List[string]]::new()
$lines.Add("## Ren'Py 汉化管理器 $Tag")
$lines.Add('')
if ($Summary) {
    $lines.Add($Summary.Trim())
    $lines.Add('')
}

foreach ($group in $groups.Keys) {
    if ($groups[$group].Count -eq 0) { continue }
    $open = if ($group -eq '新增功能') { ' open' } else { '' }
    $lines.Add(('<details name="renpytranslator-{0}"{1}>' -f $Tag, $open))
    $lines.Add("<summary><strong>$group</strong></summary>")
    $lines.Add('')
    $lines.AddRange($groups[$group])
    $lines.Add('')
    $lines.Add('</details>')
    $lines.Add('')
}

if ($previousTag) {
    $lines.Add("[完整改动记录（$previousTag…$Tag）]($repoUrl/compare/$previousTag...$Tag)")
    $lines.Add('')
}

$downloadUrl = "$repoUrl/releases/download/$Tag"
$lines.AddRange([string[]]@(
    '## 下载地址',
    '',
    '### Windows 64 位',
    '',
    "- [安装包（RenpyTranslator-Setup-win-x64.exe）]($downloadUrl/RenpyTranslator-Setup-win-x64.exe)",
    "- [便携版（RenpyTranslator-win-x64.zip）]($downloadUrl/RenpyTranslator-win-x64.zip)",
    '',
    '更新管理器后，在游戏管理页点击「安装 / 升级 / 修复汉化」，即可将新版模组应用到所选游戏。'
))

$lines -join "`n"
