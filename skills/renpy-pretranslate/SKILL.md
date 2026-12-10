---
name: renpy-pretranslate
description: 为 Ren'Py 视觉小说离线提取英文待译文本、高质量无审查英译中并生成可直接导入「Ren'Py 汉化管理器」的独立 JSONL 预译文汉化包副本。
---

# Ren'Py 视觉小说离线预译文工作流

本技能面向本地 AI Agent（如 Claude Code、Codex、Antigravity、Cursor），用于把指定 Ren'Py 游戏的英文文本高质量、增量地预翻译为简体中文，并输出符合 **Ren'Py 汉化管理器** 严格校验标准的独立 `.jsonl` 汉化包副本。

## 安全与产物红线

1. **绝不直接修改或覆盖游戏原目录文件**：所有解包临时文件、待译队列和最终 `.jsonl` 汉化包必须输出到独立目录（例如 `<输出目录>/<游戏名>-pretranslate-pack/`），最终由用户拖入「Ren'Py 汉化管理器」通过带备份事务的安装器写入。
2. **绝不执行不受信任的 Pickle 任意代码**：解析 `.rpa`（RPA-3.0）封包时，仅允许放行 `_codecs.encode` 与 `builtins.bytes` / `__builtin__.bytes`，拒绝其他所有全局对象，并对解压条目做路径越界检查。
3. **严格遵守 JSONL 安装器契约**：
   - 每行一个合法 UTF-8（无 BOM）JSON 对象：`{"source": "<精确英文原文>", "translation": "<非空简体中文译文>"}`。
   - 严禁修改、裁剪或重写 `source` 中的空格、换行 `\n`、标点、Ren'Py 标签或占位符。
   - 整个输出目录（含子目录）的所有 `.jsonl` 文件合并后：**不能有重复 `source`，不能有空 `source` 或空 `translation`**。

---

## 第一步：识别游戏目录与已有上下文

向用户确认或定位目标 Ren'Py 游戏根目录（必须同时包含 `game/` 与 `renpy/` 两个子目录）：

1. 检查 `<游戏根目录>/game/live_translator/config.json`（如果存在）：
   - 读取 `protected_names` 数组（需要保持英文原样的角色人名列表）。
   - 读取 `skip_patterns` 数组（不需要翻译的正则跳过规则）。
2. 检查已存在的译文以实现**增量去重**（避免重复翻译已有内容）：
   - `<游戏根目录>/game/live_translator/pretranslated.jsonl`
   - `<游戏根目录>/game/live_translator/cache.jsonl`
   - 以及用户指定的任何已有 `.jsonl` 草稿或工作区目录（`%LOCALAPPDATA%\RenpyTranslator\pretranslate\<hash>\draft.jsonl`）。

---

## 第二步：提取待译英文原文

按以下优先级获取待译文本，**跳过 `game/zz_live_translator*.rpy`、`game/tl/`、`game/live_translator/`、`game/cache/`、`game/saves/`**：

### 情况 A：存在明文 `.rpy` 或标准 RPA-3.0 `.rpa` 封包
1. 若存在 `.rpa` 封包且磁盘无对应 `.rpy`，先在临时目录只读解包 `.rpy`（禁止写入游戏目录）。若仓库内有 `tools/extract_rpa.py`，可用 `--suffix .rpy` 安全提取到临时目录。
2. 提取优先级顺序：
   - 界面脚本：`options.rpy`、`gui.rpy`、`screens.rpy`、`mainmenu.rpy`、`gamemenu.rpy`、`quickmenu.rpy`、`save.rpy`、`load.rpy`、`about.rpy`
   - 主入口：`script.rpy`
   - 剧情脚本：`day*.rpy` 及其他 `.rpy`
3. 提取类型：
   - 收集 `$ var = Character("Name")` 与 `define var = Character("Name")` 角色映射（记录说话人姓名用于判断语气和称谓）。
   - 对话（`speaker "..."`）、旁白（`"..."`）、分支选项（`"...":` / `"..." if ...:`）、界面文本（`text` / `textbutton` / `label` / `tooltip`）以及显式可译调用 `_("...")` / `_p("...")`。
4. 过滤规则：
   - 跳过不含英文字母的文本、URL（`http://`/`https://`）、资源文件名（`.png`/`.jpg`/`.webp`/`.ogg`/`.mp3`/`.ttf` 等）、长度 <= 4 的纯大写/符号代码。
   - 排除第一步已加载的 `pretranslated.jsonl` / `cache.jsonl` 中的精确匹配 `source`（除非用户明确要求全量重译）。

### 情况 B：游戏仅包含编译后的 `.rpyc` 字节码（无 `.rpy` 源码）
1. 明确告知用户该游戏未附带 `.rpy` 源码。
2. 提供两条可行路径由用户选择：
   - **路径 1（推荐，零风险）**：优先读取游戏游玩后积累的 `game/live_translator/cache.jsonl` 进行高质量精翻润色，或读取用户外部提供的原文清单。
   - **路径 2**：若用户本机已安装开源 Ren'Py 反编译工具（如 `unrpyc`）并明确授权，可在临时副本中反编译 `.rpyc` 到独立目录后再执行情况 A 的提取（绝不改动原游戏目录）。

---

## 第三步：视觉小说英译中质量规范

1. **文风与准确度**：
   - 译为自然、生动、符合中文视觉小说阅读习惯的简体中文。
   - 结合 `<说话人>` 与前后文维持人物口吻、称呼、亲疏关系与情绪张力。
   - 忠实原意，不审查、不淡化、不删减，不添加译者注或解释性括号。
2. **保护人名（Protected Names）**：
   - `config.json` 中 `protected_names` 列表里的所有英文人名必须**保持英文原样**，不得翻译、音译或改写（若无该列表，建议主要人物英文姓名统一保留原名）。
3. **Ren'Py 语法与占位符严禁破坏**：
   - 原样保留所有花括号标签：`{b}`、`{/b}`、`{i}`、`{/i}`、`{color=#...}`、`{/color}`、`{size=...}`、`{w}`、`{w=0.5}`、`{p}`、`{nw}`、`{fast}`、`{cps=...}`、`{a=...}` 等，且开闭标签数量一致。
   - 原样保留所有方括号变量插值：`[player]`、`[name!t]`、`[score]` 等（以及转义 `[[`、`{{`）。
   - 原样保留 printf 占位符：`%s`、`%d`、`%(name)s`、`%%` 等。
   - 原样保留换行符 `\n` 的位置与语义分段。
4. **严禁污染译文**：
   - 绝对不要把说话人名字（如 `Alice:` 或 `<说话人: Alice>`）写进 `translation` 字段中。
   - 避免对普通英文句子做原样复读（纯专有名词除外）。

---

## 第四步：分批翻译、自检与副本输出

1. 按每批 80 ~ 150 条分段翻译，每完成一段立刻持久化写入中间草稿文件，支持断点续翻。
2. 翻译完成后，必须对输出的 `.jsonl` 目录运行严格自检脚本，确认以下 5 项全部通过：
   - 每一行都能被 `json.loads` 解析为对象，且仅使用字符串字段 `source` 与 `translation`。
   - 无空 `source`、无空 `translation`。
   - 全目录所有 `.jsonl` 文件合并后 `source` 严格唯一（如合并原游戏已有 `pretranslated.jsonl` / `cache.jsonl`，以本次新译文覆盖旧条目）。
   - 抽检/全量检查 Ren'Py `{...}` 标签、`[...]` 变量、`%s`/`%(x)s` 占位符及 `protected_names` 完整性，修正所有漏标或错标。
   - 统计原样复读条目并人工/再次复核。
3. 将最终通过校验的 `.jsonl` 放入独立副本文件夹（如 `<输出目录>/<游戏名>-pretranslated/`），并附简短说明（总条数、新增条数、合并条数）。

---

## 第五步：交付用户一键安装

在最终回复中提供生成的独立汉化包文件夹绝对路径，并引导用户：

1. 直接将该文件夹**拖入「Ren'Py 汉化管理器」窗口**（或在「游戏管理」页将资源模式选为「自定义汉化包」并指向该文件夹）；
2. 点击「安装 / 升级 / 修复汉化」，管理器会自动校验并备份原文件后安全写入 `game/live_translator/pretranslated.jsonl`；
3. 重启游戏即可生效（游玩时若遇到少量未覆盖动态文本，可由实时 API 或本地小模型无缝兜底）。

制作本仓库正式游戏包时，不用本机小模型或 Magpie 生成译文。已知人物保留原名，按游戏包的 protected-names.json 逐项核验。
