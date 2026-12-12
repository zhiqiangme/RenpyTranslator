---
name: renpy-translate-batch
description: 在 RenpyTranslator 仓库接续、补译、校订已登记游戏的正式简中汉化包。适用于“继续翻译 Seven Nexus”“下一批”“补完某章”“核对漏译并生成完整版”等请求。按剧情定位缺句，人工翻译，维护公开分卷和本地私有增量，验证覆盖与引擎替换。不用于玩家安装、实时翻译配置或单纯排查显示故障。
---

# 接续正式汉化包

从仓库根目录运行以下 pwsh 命令。先看 `AGENTS.md`、`git status --short --branch`、`translations/packs.json` 和目标包的 `protected-names.json`、可选的 `name-rules.json`。根目录的 `skills/` 面向玩家，开发时以项目源码、实际分卷和校验工具为准。

## 定位批次

1. 按用户指定的游戏、范围和版本处理。“继续”时从对话、最近相关提交、README 进度和实际缺口恢复。核对游戏根目录与包 ID，不能只看目录同名。Seven Nexus 先读 [分卷与术语](references/seven-nexus.md)。
2. 以 `translations/<id>/` 和 `translations-private/<id>/` 两边现有的精确 `source` 并集判断已译。若本机缺少已知存在的私有增量，先核对备份与生成记录，避免把缺失的私有内容当新漏译收入公开包。旧 `.bak`、游戏缓存、已装汉化和生成目录都可能过期。
3. 按剧情顺序找第一个尚未完成的自然段落或分卷。一次可以完成相邻分卷，按分支密度和用户范围决定。先确认是正文、旁白、菜单还是 UI。不要把队列全局编号、文件名字典序或第一个未译 UI 项当作剧情进度。

## 导出候选，核实共用句

使用 Python 3 与已缓存项目依赖的 Cargo。下例路径按实际游戏替换。脚本在 `work/` 临时目录调用项目 Rust 提取器，离线读取完整队列，不依赖旧对话、游戏配置密钥或现有安装的译文。

```powershell
$env:PYTHONUTF8 = '1'
$scripts = '.agents/skills/renpy-translate-batch/scripts'
$pack = 'seven-nexus'
$game = 'D:\Portable\Game\Seven_Nexus'
python "$scripts/batch.py" $pack $game
if ($LASTEXITCODE) { throw '全局提取失败' }
```

全局概览为各文件首次收录的“未译数 / 总数”。**逐卷再查一次**。先确认实际生效的文件，注意散装脚本和补丁覆盖。使用相对 `game/` 的路径及正斜线，散装脚本省略 `--archive`。下例只演示一个分卷。

```powershell
$scope = @('--archive','ch2_scripts.rpa','--script','chapter_2/day_1.rpyc')
$pending = @(python "$scripts/batch.py" $pack $game @scope | ConvertFrom-Json)
if ($LASTEXITCODE) { throw '分卷提取失败' }
$pending | Select-Object -First 60 line, label, speaker_name, speaker, kind, first_file, source | ConvertTo-Json
```

- 分卷模式将单卷提取结果与全局归入该卷的记录合并，按行号输出缺项。逐句保留本卷上下文。`first_file` 不同表示别卷首次收录，仍要补译。空编号表示仅在单卷出现，先查版本、覆盖关系和上下文。新卷开工前重新查询，避免重复收录刚补过的句子。
- 单卷抽取可能缺少别处定义的人名或动态 UI。结合相邻台词、选项回应和已有译文核实，必要时静态查看脚本及用户提供的漏译记录。跳过变量、说话人 ID、资源名、指令。格式、字体或替换故障单列。若提取失败，检查归档配置和警告，不能把空结果算作完成。只读取游戏资料，不反序列化执行游戏脚本。

## 翻译和分版

- 由当前助手直接翻译，按人物口吻、上下文和本包术语校订。遵守项目高质量来源授权要求，不用本机模型或 Magpie 起草，不把游戏材料传给在线服务。保留角色原名和别称，新增身份先核对，再补公开包名单。
- 直接复用提取的 `source`，保留空格、大小写、引号、换行、标点和标签。草稿按精确原文关联，避免按行顺序盲配。译文核对 `{i}`、`{/i}`、字体标签、`[变量]`、格式符和转义顺序。共用短句检查多个场景，选兼容的译法。选择项尽量短，保持立场差异，别提前揭示结果。
- 每条写一行 UTF-8 无 BOM 的 `{"source":"…","translation":"…"}`。沿用现有相对路径、分卷命名和脚本顺序。补译只加缺句，校订原位改，不覆盖他人改动。草稿和原始队列留在被忽略的 `work/`。
- 公开内容进 `translations/<id>/`。直接成人描写进 `translations-private/<id>/`，结合原文及邻句逐条判断，暧昧、亲吻、单纯裸露或普通共用语不整段移走。两边可同名分卷，精确原文只能出现一次。调整归类时移动整条记录。不要手改 `translations-full/`。

## 验证和交付

做完正式译文后运行。只查进度可停在只读检查，不必重新生成。

```powershell
& ./tools/Test-TranslationNames.ps1 -Pack $pack
if (!$?) { throw '公开包校验失败' }
& ./tools/Build-FullTranslations.ps1 -Pack $pack
if (!$?) { throw '完整版生成失败' }
python "$scripts/batch.py" $pack $game @scope --check
if ($LASTEXITCODE) { throw '核对分卷缺项或合并差异' }
python "$scripts/probe.py" $pack $game
if ($LASTEXITCODE) { throw '引擎替换检查失败' }
```

- `--check` 比对生成包与两份源数据的原文和译文，指定分卷时还会对缺项返回非零。逐卷复查本批范围。抽样任务或非展示文本可能有预期余项，列明理由，别为清零填假译文。复读分支衔接、短句和长段，区分队列覆盖数与额外收录的 UI。
- `probe.py` 适用于可信的 Windows Ren’Py 8 引擎和唯一的根目录启动脚本。临时复制引擎、启动脚本和本仓库翻译器，模型关闭，分别验证两包逐条对话及界面替换、原文回退和已配置的存档名保护。不能据此宣称画面或全流程实测。其他环境可用 `tools/test_renpy_engine.py` 做兼容性抽测，明确未验证范围。
- 更新已有的进度说明。按仓库规则只暂存本次公开改动，检查 `git diff --cached --check`、提交范围和忽略状态后本地提交。私有增量、合并包和备份不进 Git。除非另有授权，不安装到游戏、不改存档、不推送或发布。
- 报告本批覆盖、两版条数、验证范围、提交和下一起点。完整包代表现有译文合集，游戏总进度按完整队列中实际命中的原文数计算。
