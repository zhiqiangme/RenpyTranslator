# Ren'Py 汉化管理器

Windows x64 桌面程序：用图形界面安装、升级和卸载汉化，配置 OpenAI 兼容模型 API，管理译文缓存并更新软件。

## 运行

两种方式，任选其一。桌面程序基于 **Tauri 2（Rust + Edge WebView2）** 构建，体积小巧，无需安装 Python、PowerShell 7 或 .NET 运行时（Windows 10/11 通常已自带系统级 WebView2）。

- **安装包（推荐）**：下载 `RenpyTranslator-Setup-win-x64.exe` 双击安装。安装到 `%LOCALAPPDATA%\Programs\RenpyTranslator`，无需管理员权限，创建开始菜单快捷方式并可选创建桌面快捷方式；覆盖或升级已有安装时会自动执行并在完成后启动主程序，不改动现有桌面快捷方式。卸载时默认保留 `%LOCALAPPDATA%\RenpyTranslator`（配置、备份、预译文草稿、默认目录中的本地模型与日志）和 `%LOCALAPPDATA%\io.github.zhiqiangme.renpytranslator`（界面缓存），交互卸载完成后会弹窗询问是否一并删除（默认选“否”；静默卸载默认保留，附带 `/DELETEUSERDATA` 参数可一并清理）。
- **绿色版**：下载 `RenpyTranslator-win-x64.zip`，完整解压到当前用户可写的目录，双击 `RenpyTranslator.exe`。保留同目录的 `Resources` 和 `RenpyTranslator.Updater.exe`。

安装包在覆盖旧版之前检查 WebView2。便携版及从旧 WPF 版应用内更新的用户会在启动时得到同样的检查。缺少运行时时可按提示打开微软官方下载页，安装 Evergreen 运行时后重试。

两种方式安装的程序相同，应用内“更新”功能均可用（更新器直接替换安装目录文件，因此安装位置必须当前用户可写）。安装后：

1. 在“游戏管理”中浏览游戏根目录，或选择历史目录后点击“读取 / 检查状态”。目录应包含 `game` 和 `renpy` 文件夹。
2. 选择资源：通用模式不导入游戏专属译文，并保留游戏原确认屏幕；内置专属译文由 `translations/packs.json` 统一声明（当前包含 **Camp Buddy Scoutmaster Season**、**Union Max** 和 **Seven Nexus**）。读取尚未安装汉化的游戏目录时，管理器会按脚本文件、`options.rpy`/`.rpyc`、启动程序名与目录名自动识别并预选匹配的内置专属译文（也可随时手动切换）。切回通用模式或不含专属屏幕的游戏包时，会自动移除原专属确认屏幕及编译缓存，但不会删除游戏已有的预译文。
   - 选择“自定义汉化包”后，点击“选择文件夹”，程序会读取该目录及子目录中的全部 `.jsonl` 文件。每行需包含字符串 `source` 和 `translation`；空包、无效 JSON、空译文或重复原文会在写入前拒绝。
   - 安装时合并为游戏的 `game/live_translator/pretranslated.jsonl`，替换前备份，不修改源文件夹。自定义模式只导入译文，不安装任何游戏专属确认屏幕；可保留或自行配置保护人名。文件夹选择会随游戏安装记录保存，源目录移动后需重新选择。“数据管理”的译文校验在自定义模式下校验所选文件夹，选定某个内置专属译文时校验该游戏包，通用模式下校验全部内置译文包。
3. 新游戏首选 Magpie。在侧边栏“翻译方式”中可点击“一键配置免费模型”自动安装并接入 OpenCode Zen 免费自动路由组，也可在侧边栏“Magpie”配置自有供应商与路由后回到“翻译方式”获取并选定模型或路由组。离线翻译可选择“使用本机模型”。点击“安装 / 升级 / 修复汉化”。只使用预译文时，保留默认的空模型即可安装汉化。
4. 使用 Magpie 时，请保持 Magpie 网关运行：使用独立运行的 Magpie 桌面版或直连云端 API 时，安装完成即可关闭管理器；使用管理器拉起托管的 Magpie CLI 时，关闭窗口会自动缩入系统托盘保持网关运行，右键托盘图标可完全退出并停止 Magpie CLI。启用“本地模型”托管后，关闭窗口同样会缩入系统托盘待机，退出游戏 1 分钟后释放显存与内存，下次开游戏自动唤醒。游戏中的实时翻译由 `game/zz_live_translator.rpy` 执行。F9 开关翻译，F10 查看状态。配置更改后需重新启动游戏。

**Seven Nexus** 已译完七章剧情，包含各章尾声和七重试炼的不同结局。第五章涵盖漫画家 Colin 备赛、参展的两条剧情路线，以及 Haelo 和 Horne 各自的剧情分支。第六章涵盖 Grey 与 Hue 相遇、找回家庭记忆的故事，以及 Haelo 和 Horne 各自的抉择。第七章涵盖 Grey 与 Rhett 重逢的故事，以及最终裁决后的多条结局路线。另含常用菜单、角色资料、章节简介、分支回顾、结局选择、回放页、画廊标题、曲目名、制作人员名单和存读档提示。成就名称和说明按游戏脚本收录，不改变 Steam 客户端的显示语言。公开包省略部分成人描写，包括相关的分支回顾、画廊和成就文字。只想使用预译文时，请将模型留空，未收录的文本会保留原文。

工作台可读取教官季 1.7 的主线和 DLC 定制封包。资源包的 `extraction.archive_layouts` 可按文件头标记声明索引编码，同一游戏的标准 RPA 仍按自己的文件头读取。命令行工具 `tools/extract_rpa.py` 的 `--pack <id>` 选项使用同一份声明。

“游戏管理”页和汉化成功弹窗均提供“启动游戏”按钮，会按根目录与 `.py`/`.sh` 配套的 Ren'Py 启动程序拉起游戏（存在多入口或游戏已在运行时会提示手动处理）。原模组已有的兼容性范围仍适用；尚未实测的 Ren'Py 版本不能保证兼容。图片内的英文不在文本翻译范围内。

实时翻译遇到整批内容被拦截时，会自动逐句请求。停在当前画面即可看到成功的译文，服务商明确拒绝的单句保留原文。超时或限流会按冷却时间重试，最多再试两次。模型原样返回明显的英文句子时会单独再试一次，旧运行时缓存中的这类记录也会跳过。

使用 Magpie 时，游戏会在每批请求前通过本机网关的 `/api/hello` 核对服务名称和版本。只有同一条连接通过检查后才会发送正文。检查失败时，请核对网关和端口，已有预译文与缓存仍可用。

按 F10 可以查看处理中的条数，以及有多少句等待重试、被服务商拒绝或仍是原文。按 F9 关闭翻译会取消待处理请求；再次开启后，当前画面可以重新尝试。

## 多游戏管理与角色原名

- “游戏管理”中的“游戏总览与默认设置”可查看历史目录的安装状态。批量升级会沿用各自的资源模式和配置，逐个备份。运行中的游戏、已有文件损坏或配置缺失的游戏会跳过并需要单独处理（已有安装残留但配置丢失时，也不会自动套用默认模板或免费路由）。
- 可从已保存的游戏配置创建默认模板，或将模板应用到当前游戏。模板排除密钥、角色名单与游戏内相对字体路径。游戏搬家后可关联旧工作区，程序会把草稿复制到新位置，并保留旧稿。
- 已有内置包的游戏使用各自的 `protected-names.json`。即使选择通用模式或外置汉化包，识别出的游戏角色仍保留原名。玩家可追加人名。自定义包也可携带名单，工作台导出的副本会附上名单。没有名单的游戏只能根据提示词尽量保留人名，可手动补充漏识别的名字。
- 人工预译文优先于短词过滤。默认短代码规则会放行 `OK`、`YES`、`NO` 等常用菜单选项。玩家另设的跳过规则仍然生效。记录中漏掉角色原名的译文会被拒绝或跳过。高级设置允许分别修改本游戏的翻译开关和状态面板快捷键，默认是 F9 和 F10。

### 新增一个内置游戏包

1. 在 `translations/<id>/` 放置译文分卷和 `protected-names.json`。纯旁白游戏可以使用空名单。含人物的游戏应列全角色名与剧情中使用的简称。
2. 在 `translations/packs.json` 声明包和识别特征。有近似版本时可以用 `detect.required_stems` 指定必须存在的剧本名。多个包同时符合剧本特征时，管理器会留给玩家选择。
3. 小游戏动态文本可用 `extraction` 声明。特殊字体、输入屏幕以及存档名列表可用 `runtime` 配置。需要专属脚本时使用 `zz_live_translator_<标识>.rpy`，安装记录会跟踪所属文件。提取器可从编译语句读取旁白、角色对话、菜单和可识别的界面文字。无可译文本的脚本也计入已读取数，无法解析的文件会逐个报告。
4. 本机开发和制作正式包时不用本地小模型或 Magpie 生成译文。玩家的实时翻译选项保持可用。打包前运行 `pwsh -File tools/Test-TranslationNames.ps1`，检查所有正式分卷的格式、重复项、占位符和角色名单。

### 维护公开译文与本地增量

每条原文只维护一次。公开译文放在 `translations/<id>/`，仅限本地的译文放在 `translations-private/<id>/`。两边都按剧本保存 JSONL 分卷，可以使用相同的相对路径。调整归类时把整条记录移动到另一边，重复原文会导致校验失败。角色名单和可选的 `name-rules.json` 只维护在公开包。

双击 `tools/Build-FullTranslations.cmd` 生成所有游戏的本地全量包。也可以用 PowerShell 7 单独生成一个游戏。

```powershell
pwsh -File tools/Build-FullTranslations.ps1 -Pack seven-nexus
```

- 脚本按游戏合并并校验条数、原文唯一性、非空字段、标记、占位符和人名。首次生成时没有增量就只包含公开译文。上次有增量而本次为零时会停止，保留上次的输出。
- 在管理器中选择“自定义汉化包”，指向 `translations-full/<id>/`。该目录会在重新生成时被替换，修改译文请回到源分卷。全量表示两组现有译文的合集，可能还有未译剧情。自定义包沿用游戏原确认屏幕。
- 每次成功校验后，脚本将非空私有增量单独存档到 `backups/translations-private/`，相同 ZIP 复用已有备份。旧的 `translations/*.bak/` 仅作历史快照，不参与合并。私有增量、全量输出及备份均不进 Git，换电脑时请单独备份私有增量。
- 公开发行仍只读取 `translations/packs.json` 登记的公开目录。请勿把私有分卷或全量输出放进公开目录。

## API 与配置

- **Magpie 网关**。在侧边栏“翻译方式”（页内标题“模型 API”）中可点击“一键配置免费模型”，自动通过 WinGet 安装 `yetone.Magpie.CLI`（如未安装）、接入 OpenCode Zen 免费插件（`@magpie-community/opencode-zen-free-auth`）并创建且选中动态免费路由组 `group/renpy-opencode-free`（受上游公共限流影响）；也可仅安装 CLI、点击“启动 Magpie 网关”拉起后台托管，或在侧边栏“Magpie”打开内嵌配置页添加自有供应商、填写 API Key 并配置路由组。由管理器拉起托管的 Magpie CLI 运行期间，关闭主窗口会自动收进系统托盘以保持游戏实时翻译，右键托盘可完全退出并一并停止 Magpie CLI（独立运行的 Magpie 桌面版不受影响）。需要供应商登录时，外部登录页面通过系统浏览器打开。“翻译方式”直接从 Magpie 获取可用模型和路由组。默认网关地址为 `http://127.0.0.1:3425/v1`，可修改端口。[Magpie 接入文档](https://usemagpie.ai/docs/integrate)
- **旧配置直连**。已有游戏保留保存过的 API 地址、模型和密钥，可在“翻译方式”切换到 Magpie。旧版发行包仍可读取仓库里的历史供应商清单快照。
- API 地址相同时，API Key 留空会保留已保存的密钥。更换地址请填写新地址的密钥，或勾选清除已保存的密钥。密钥通过 Windows DPAPI CurrentUser 加密，与旧 PowerShell 配置兼容，跨用户或跨机器需重新填写。
- “测试连接 / 翻译”发送一条 Hello 请求，可能产生少量费用；不会保存测试译文到游戏缓存。
- 旧配置若使用 Anthropic 官方地址，仍按 Messages API 请求。直连 Claude 会省略温度，关闭思考时使用 `effort: low`，开启 JSON 格式时请求结构化的 `translations` 数组。
- 思考模式开关只对 DeepSeek、智谱、豆包等已确认支持的服务商显式发送；其他兼容接口仅在勾选启用时发送 `thinking` 字段，避免严格接口拒绝未知参数。OpenAI 官方地址自动改用 `max_completion_tokens`，且不发送 `temperature` 与 `thinking` 字段以兼容各代模型。
- 高级设置支持批量大小、等待、超时、冷却、输出 token、温度、提示词、人名和跳过规则。恢复默认值仅修改编辑区，点击保存后才写入游戏。
- 每个游戏独立保存配置。未知配置字段会保留。地址要求 HTTPS，本机回环服务可用 HTTP。
- 读取配置时会显示并保留自定义字体路径；安装时只有主动选择其他字体才会替换它。相对路径以游戏的 `game` 目录为基准。
- 跳过规则限定为管理器与游戏共同支持的基础正则语法：文字、字符类、常用转义、锚点、分支、普通组、非捕获组和次数限定。不支持命名组、反向引用、前后查找、内联选项及扩展转义；例如可用 `^(?:Hello|World)\s+\d{2,}$`。
- 关闭翻译后，确认框保留原文，尚未发送的批次不会发出；已发送的请求允许完成。重新开启后，未翻译文本可再次排队。

## 本地模型（离线翻译备选）

- 侧边栏常驻“本地模型”页；在“翻译方式”选择“使用本机模型”后可点击卡片中的“在软件内配置本机模型”跳转至该页，在“本地模型”页开启或选定模型时也会同步联动“翻译方式”。
- 通过 Windows DXGI 检测真实独立显存与系统内存，按硬件余量自动推荐适合本机的英译中无审查 GGUF 小模型（默认采用轻量的 Vulkan 后端 `llama-server`，可选 CUDA 或纯 CPU）。
- 支持应用内按需下载引擎与推荐模型（支持国内镜像 `hf-mirror.com`、断点续传与自定义存储目录），也支持直接选择已有 `.gguf` 文件或一键扫描 Ollama / LM Studio 已下载模型（仅引用路径，不复制大文件）。
- 已有 llama.cpp（官方便携包或自行编译）可直接接入：在“推理引擎”中选择或粘贴 llama.cpp 文件夹（如 `D:\Tools\llama.cpp`，会自动查找 `build/bin` 等常见子目录）或 `llama-server.exe`，也可把文件夹拖入窗口。软件按同目录的 `ggml-cuda.dll` / `ggml-vulkan.dll` 自动识别 CUDA / Vulkan / CPU 并读取版本，仅引用路径、不复制不修改；点击“一键扫描已有模型”时也会一并扫描 `%LOCALAPPDATA%\llama.cpp` 与该目录旁的 GGUF 模型；点击“改用托管引擎”即可切回软件下载的版本。
- 支持接入本机已有 **Basalt**（`jesdga95/basalt`）与 **Strata**（`Niko1221/Strata`）推理引擎（仅探测本机已有安装，不主动下载或安装）：
  - **Basalt**：选择或拖入 Basalt 文件夹（含 `bin\basalt.exe` 与 `serve\server.py`，默认自动复用同目录 `.venv` Python），支持直接加载 `.basalt` 模型包（界面提供上下文长度与 KV 缓存精度精简设置）或导入自行编写的 v2 `basalt_config.json`（深度调优参数完全保留原配置，仅接管监听端口）；一键扫描自动覆盖相邻 `models` 目录。
  - **Strata**：选择或自动探测本机 Strata 目录（含 `terminal\serve\server.py`），以托管已有 `strata-*.json` Profile 为主（裸 `.gguf` 建议走 `llama.cpp`），一键扫描自动覆盖 `%LOCALAPPDATA%\Strata` 等常见目录。
  - 三个引擎共用同一个本地网关（`127.0.0.1:18321/v1`），游戏模组无需任何改动；网关按引擎自动适配模型名路由、关闭思考输出、`repetition_penalty` 与 JSON Schema 约束，并在退出游戏或长时空闲后通过 Windows Job Object 终止整棵进程树彻底释放显存。
- 开启本机模型托管后，本地网关在 `127.0.0.1:18321` 待机（待机不占显存），游戏发出翻译请求时自动唤醒加载；默认开启“退出游戏 1 分钟后自动释放显存与内存”以及可自定义时间的“长时无请求自动休眠”，均不删除磁盘模型文件。

## 预译文工作台（离线强 AI 协作）

- 侧边栏常驻“预译文”页，用于把整部游戏的未译英文提取出来，借助外部强 AI 或当前模型一次性生成高质量、无审查的独立 `.jsonl` 预译文副本。
- **零 Python 依赖提取**。直接读取散装和 RPA 内的 `.rpy`，以及 zlib / RPC2 封装的 `.rpyc` 原始语句树。同一文件优先散装、其次按归档优先级，在同一层优先源码。工作台保留文件、行号与说话人信息，不运行游戏脚本。运行时才能生成的文字仍可通过游戏缓存补充。
- **分片协作**　每片默认 120 条，可调为 50 到 300 条。复制提示词，或导出为 `.txt` 或 `.json` 任务文件。每次导出都会在目标文件夹下按游戏名和队列标识新建目录，重名时自动编号。提示词包含说话人、保护人名和占位符规则，也可以复制或导出 `skills/renpy-pretranslate/SKILL.md`。
- **导回校验**　粘贴回复或导入 `.json`、`.txt`、`.jsonl` 文件。新版编号回复应原样带回 `queue_id`，并将编号与译文放在 `translations` 对象中。队列不匹配时会停止导入。旧版纯编号回复和字符串数组仍可使用，写入前请核对原文。标准原文对照 JSONL 仍按原文匹配。
- **补翻与草稿**　复制缺失编号的提示词后，下一份补翻结果会合并到当前预览。已有草稿不计入缺失项。空译文、漏掉的角色原名以及不匹配的标签、变量和 printf 占位符会阻止写入。预览后同一条草稿有改动时，请重新解析并核对后再提交。如果 `draft.jsonl` 有坏行，工作台会停止覆盖并提示行号。请保留原文件副本后再修复。
- **自动批翻**　可使用当前选择的 Magpie、直连接口或本机模型。每批保存有效译文，漏掉角色原名或明显照抄英文句子的条目仍待翻译。连续三批没有有效结果时停止，结束时分别报告保存、失败和未处理数量。
- **导出副本**　默认存放在 `%LOCALAPPDATA%\RenpyTranslator\pretranslate_packs`。自选目录时也会为每次导出创建独立子目录，请选择已有包之外的位置。可合并游戏原有预译文与缓存，生成后可直接设为自定义包并前往安装。

## 安装、卸载与数据

安装汉化前校验译文格式及重复原文，写入前备份被覆盖文件，失败后恢复原始字节。软件自更新不会覆盖游戏目录中的配置和缓存。游戏读取缓存和预译文时，会跳过编码或 JSON 损坏的行，在日志中记录数量和首个坏行的行号。

安装记录损坏或缺少必要校验项时，仍可读取有效配置并直接安装或修复。记录中有效的资源模式会保留。无法识别模式时默认选择通用模式，请在修复前确认。

如果 `game/live_translator/config.json` 已损坏，请先关闭游戏，在“游戏管理”中读取目录。可从该游戏的快照恢复，或选择“备份并重建配置”。重建会保留缓存和译文，模型与密钥留空。也可直接卸载汉化。文件权限或目录联接错误需先处理。

默认卸载只删除通用与专属模组 `.rpy`、`.rpyc` 和桌面安装记录，保留配置、缓存、译文及字体。勾选“卸载时删除 game/live_translator 内全部文件”后，会递归删除该目录内的全部文件，包括配置、缓存、译文、字体和自行存放的文件，操作前仍会备份。原游戏文件、存档和其他目录不属于清理范围。

管理器数据位于 `%LOCALAPPDATA%/RenpyTranslator`：

| 位置 | 内容 |
| --- | --- |
| `games.json` | 已添加游戏目录 |
| `game-defaults.json` | 新游戏默认设置共享模板（不含 API Key 与角色保护名单） |
| `settings.json` | 外观主题（跟随系统 / 浅色 / 深色）与界面提示开关 |
| `magpie-web.json`、`magpie-webview/` | 内嵌网页的本机端口、DPAPI 加密的网页登录密钥和独立 WebView 数据 |
| `local_model.json` | 本地模型托管开关、端口、引擎与目录路径、已导入模型配置（GGUF / Basalt / Strata）及自动释放显存设置 |
| `local-models.cache.json` | 远程同步的本地推荐模型清单缓存 |
| `models/`、`runtime/` | 默认本地模型与 `llama-server` 存放目录（模型目录可在界面中改到其他磁盘） |
| `pretranslate/<游戏哈希>/` | 预译文工作台持久化的待译队列（`queue.json`）、会话元数据与译文草稿（`draft.jsonl`） |
| `pretranslate_packs/` | 预译文工作台默认生成的独立 `.jsonl` 汉化包副本目录 |
| `backups/<操作编号>/` | 修改前文件，`target.txt` 标明游戏根目录 |
| `updates/<操作编号>/previous/` | 软件更新前版本备份 |
| `tests/updater-<编号>/` | 更新器自检生成的模拟更新目录，保留最近 4 份 |
| `self-test.log`、`updater-test.log`、`error.log` | 自动验证结果与未处理异常日志 |

“数据管理”页面可导出缓存、备份并清空缓存和打开备份目录；“操作日志”页面可筛选、复制与导出本次操作日志。恢复备份前先关闭游戏。管理器按相对路径恢复 `target.txt` 对应游戏的 `game` 文件夹，新快照也会移除记录为原本不存在的文件。旧快照可恢复已备份的文件，并按安装记录处理可以确认应移除的专属资源。每个游戏保留最近 10 份备份和最早的一份（通常最接近安装汉化前的状态）。更新器自检生成的模拟目录保留最近 4 份，超出部分在下次更新器自检时自动清理。

软件更新目录在管理器启动及准备更新时清理：保留最近 2 份，额外跳过创建不足一天或正在使用的目录；其余旧目录连同下载包、解包文件和 `previous` 备份一并回收。清理失败会留到下次重试。

## 更新

“更新”页面检测 `zhiqiangme/RenpyTranslator` 的最新 GitHub Release。

仅版本号高于当前版本时提供下载；相同或更旧的版本显示“已是最新版本”，不展示旧发布说明。新版本说明使用 Markdown 排版，支持标题、列表、代码、表格与网页链接。

可用桌面版本必须包含：

- `RenpyTranslator-win-x64.zip`
- `RenpyTranslator-win-x64.zip.sha256`
- 版本标签 `v26.9.11`（三段数字版本）

重启更新前会确认未保存配置及未提交的预译文草稿，Magpie 安装、配置或启停任务进行期间会暂停更新入口。下载后先校验 ZIP 的 SHA-256，再核对版本、逐文件清单、配置、脚本、角色名单和译文分卷。独立更新器等管理器退出后复查，备份并替换发行文件，再重启管理器；替换失败时会尝试恢复旧文件，替换完成后仅重启失败则保留新文件并提示备份位置。这些检查用于发现缺件和损坏，不能替代代码签名。

新版安装器和更新器都保留 `Resources` 下的自存文件。与新资源同名且内容有改动的文件会先复制到程序目录的 `ResourceBackups/<操作编号>/Resources/`，该目录不会随更新缓存自动清理。应用内更新只移除旧清单中校验值仍匹配的过期资源。内置译文只合并新清单列出的分卷。

从没有这项保护的旧版首次升级时，旧版内置更新器仍会使用原有清理逻辑。如果在 `Resources` 里存过个人文件，请先备份，再使用新版安装包覆盖安装或将便携版解压到新目录。

软件与内置资源随同一个发行包分发，管理器版本和资源版本分别显示。更新后，在游戏管理页面对需要更新的游戏点击“安装 / 升级 / 修复汉化”，即可应用新模组和译文，无需运行脚本。

## 开发与发布

需要 Windows、Rust 工具链（`x86_64-pc-windows-msvc`）、MSVC Build Tools 与 Node.js / pnpm。开发运行与构建：

```powershell
pnpm --dir desktop install
pnpm --dir desktop tauri dev
# 仅运行 Rust 核心与更新器单元测试
cargo test --manifest-path desktop/src-tauri/Cargo.toml --workspace
```

应用图标由 `packaging/make-icon.py` 从 `desktop/src-tauri/icons/app-icon.png` 生成 `icon.ico` 及 Tauri 所需的 PNG 档位（纯标准库，自行解码 PNG，四角裁圆角并按 16-256 七档尺寸独立抗锯齿）。替换素材后重新运行该脚本即可，无需改动工程文件；第三个可选参数为圆角比例（0-0.5，默认 0.2，传 0 恢复直角）。

生成发行包并执行隔离测试：

```powershell
./packaging/Publish.ps1
# 指定版本（省略时取 packaging/version.txt 的值）
./packaging/Publish.ps1 -Version 26.11.27
# 需要保留解包后的 EXE 时
./packaging/Publish.ps1 -KeepStage
# 只出 ZIP、不编译安装包时
./packaging/Publish.ps1 -SkipInstaller
```

输出在 `dist`，包括便携 ZIP、安装包 `RenpyTranslator-Setup-win-x64.exe` 与各自的 SHA-256 校验文件。安装包由 Inno Setup 6 编译（脚本 `packaging/installer.iss`，本机需安装 Inno Setup 6，GitHub Actions 工作流中通过 Chocolatey 自动安装），安装到用户目录、无需管理员权限。构建用的暂存目录会在结束时自动回收，加 `-KeepStage` 可保留。单元测试使用临时目录与本机回环模拟 HTTP 服务，不打开游戏、不调用真实模型。

默认版本来源是 `packaging/version.txt`，开发构建也读取该文件。发布脚本通过 `RENPY_TRANSLATOR_VERSION` 环境变量注入二进制，并同步发行暂存目录的资源版本；参数或 `v*` 标签覆盖版本时，不改仓库内的默认版本文件。推送 `v*` 标签会自动构建、测试并发布 Release。本地提交不会自动发布，需另行推送标签。

发布说明分为「新增功能」「问题修复」「其他变更」，默认展开「新增功能」，展开一组会收起同版本内的其他组。每条附有可点击的提交哈希。正文提供安装包和便携版下载链接，SHA-256 校验文件随发行附件提供。要添加版本摘要，请用附注标签，第一段写标签标题，空一行后写摘要。

## 旧版归档

- `archive/legacy-scripts`：旧版 PowerShell 入口及中英文说明，原样归档并附 `SHA256SUMS.txt`；旧脚本依赖原根目录布局，不应直接在归档目录运行。
- `archive/legacy-wpf`：旧版 .NET 10 WPF 桌面管理器、更新器（`Translator`、`Updater`）及清理脚本，原样归档（不含 `bin/`、`obj/`）并附 `SHA256SUMS.txt`；工程相对路径仍按旧 `desktop/` 布局设计，仅作历史参考。
- `archive/translation`：独立 Python/Tkinter JSONL 译文对照校对查看器（`translation_viewer.py`、`启动查看器.bat` 及说明文档），用于离线浏览与搜索 `.jsonl` 译文分卷。

`game`、`translations` 继续作为新版资源使用；`tools` 保留开发用途。旧版实现只保留在 `archive/` 目录，不再另设译文备份目录；`backups` 保存历史快照与归档包，被 `.gitignore` 排除，不进入版本控制。`dist` 只保留发行产物，发布脚本每次运行结束会自动回收自己的暂存目录。

内置专属译文由 `translations/packs.json` 声明并放在各自子目录（如 `translations/camp-buddy-scoutmaster/`、`translations/union-max/`、`translations/seven-nexus/`），支持子目录分卷与各自独立的 `protected-names.json`。发布脚本与管理器的专属安装、自动识别与译文校验均按该清单工作；后续新增内置游戏只需添加子目录并在清单登记即可。

根目录的 `config.default.json` 提供通用默认参数。安装对应内置专属译文或选中该资源时恢复默认参数，会读取该游戏目录中的 `protected-names.json`。

自定义汉化包也可以在根目录提供 `protected-names.json`，格式为 JSON 字符串数组。安装、升级或修复时会把其中的人名加入当前游戏的保护名单。在选中该包时恢复默认参数，编辑区会载入包内名单。

## 许可证

沿用项目 [LICENSE](LICENSE)。本项目是第三方翻译模组，与游戏开发商无关，请支持正版游戏。

桌面框架与前端界面使用 [Tauri 2](https://v2.tauri.app/)（MIT / Apache-2.0）、React、Tailwind CSS、Radix UI 与 [react-markdown](https://github.com/remarkjs/react-markdown)（MIT）等开源项目。

## 免责声明

本项目为第三方爱好者制作的翻译模组，与游戏开发商无关。译文仅供学习交流，请支持正版。任何再分发、销售或商业化行为均由使用者自行承担全部法律责任，原作者不承担任何连带责任。如版权方要求，原作者将配合移除相关内容。

This project is a translation mod created by third-party fans and is not affiliated with the game developer. The translations are provided for learning and communication purposes only. Please support the official release. Any redistribution, sale, or commercial use is solely the responsibility of the user; the original author assumes no joint or several liability. If requested by the copyright holder, the original author will cooperate in removing the relevant content.
