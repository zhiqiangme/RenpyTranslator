# Ren'Py 汉化管理器

Windows x64 桌面程序：用图形界面安装、升级和卸载汉化，配置 OpenAI 兼容模型 API，管理译文缓存并更新软件。

## 运行

两种方式，任选其一。桌面程序基于 **Tauri 2（Rust + Edge WebView2）** 构建，体积小巧，无需安装 Python、PowerShell 7 或 .NET 运行时（Windows 10/11 通常已自带系统级 WebView2）。

- **安装包（推荐）**：下载 `RenpyTranslator-Setup-win-x64.exe` 双击安装。安装到 `%LOCALAPPDATA%\Programs\RenpyTranslator`，无需管理员权限，可选开始菜单与桌面快捷方式。卸载不会删除 `%LOCALAPPDATA%\RenpyTranslator` 中的配置、缓存、译文与备份。
- **绿色版**：下载 `RenpyTranslator-win-x64.zip`，完整解压到当前用户可写的目录，双击 `RenpyTranslator.exe`。保留同目录的 `Resources` 和 `RenpyTranslator.Updater.exe`。

安装包在覆盖旧版之前检查 WebView2。便携版及从旧 WPF 版应用内更新的用户会在启动时得到同样的检查。缺少运行时时可按提示打开微软官方下载页，安装 Evergreen 运行时后重试。

两种方式安装的程序相同，应用内“更新”功能均可用（更新器直接替换安装目录文件，因此安装位置必须当前用户可写）。安装后：

1. 在“游戏管理”中浏览游戏根目录，或选择历史目录后点击“读取 / 检查状态”。目录应包含 `game` 和 `renpy` 文件夹。
2. 选择资源：通用模式不导入游戏专属译文，并保留游戏原确认屏幕；内置专属译文与确认屏幕仅适用于 **Camp Buddy Scoutmaster Season**。切回通用模式会移除专属确认屏幕及编译缓存，不会删除游戏已有的预译文。
   - 选择“自定义汉化包”后，点击“选择文件夹”，程序会读取该目录及子目录中的全部 `.jsonl` 文件。每行需包含字符串 `source` 和 `translation`；空包、无效 JSON、空译文或重复原文会在写入前拒绝。
   - 安装时合并为游戏的 `game/live_translator/pretranslated.jsonl`，替换前备份，不修改源文件夹。自定义模式只导入译文，不安装 Camp Buddy 专属确认屏幕；可保留或自行配置保护人名。文件夹选择会随游戏安装记录保存，源目录移动后需重新选择。“数据与日志”的译文校验会使用当前选择的自定义文件夹；其他模式校验内置译文。
3. 新游戏首选 Magpie。在“模型 API”连接 Magpie、获取可用模型并选定模型或路由组。也可以选择 OpenCode 等 API 服务商，或用“使用本机模型”配置离线翻译。点击“安装 / 升级 / 修复汉化”。只使用预译文时，保留默认的空模型即可安装汉化。
4. 使用 Magpie 时，请保持 Magpie 网关运行，安装完成即可关闭管理器。直连云端 API 时也可关闭管理器。启用“本地模型”托管后，关闭窗口会缩入系统托盘待机，退出游戏 1 分钟后释放显存与内存，下次开游戏自动唤醒。游戏中的实时翻译由 `game/zz_live_translator.rpy` 执行。F9 开关翻译，F10 查看状态。配置更改后需重新启动游戏。

管理器不会启动游戏。原模组已有的兼容性范围仍适用；尚未实测的 Ren'Py 版本不能保证兼容。图片内的英文不在文本翻译范围内。

实时翻译遇到整批内容被拦截时，会自动逐句请求。停在当前画面即可看到成功的译文，服务商明确拒绝的单句保留原文。超时或限流会按冷却时间重试，最多再试两次。模型原样返回明显的英文句子时会单独再试一次，旧运行时缓存中的这类记录也会跳过。

按 F10 可以查看处理中的条数，以及有多少句等待重试、被服务商拒绝或仍是原文。按 F9 关闭翻译会取消待处理请求；再次开启后，当前画面可以重新尝试。

## API 与配置

- **Magpie 网关**。如果已有桌面版或 CLI，直接使用其运行中的网关。也可在“模型 API”通过 WinGet 安装 `yetone.Magpie.CLI`，再选择“打开 Magpie 配置”，或从终端运行 `magpie web`。在浏览器中添加供应商后，回到管理器获取模型和路由组，选择后测试并保存。默认 API 地址是 `http://127.0.0.1:3425/v1`，可修改端口，本机 API Key 可留空。已有游戏继续使用各自保存的配置。[Magpie 接入文档](https://usemagpie.ai/docs/integrate)
- **OpenCode Console（原 Zen）**。使用 OpenCode Console API Key，通过 `https://opencode.ai/inference/openai/v1` 调用支持外部客户端的文本模型。模型列表可在输入密钥前获取，测试和翻译需填写密钥。[OpenCode Console 模型](https://opencode.ai/docs/console/models/#endpoints)
- 支持自定义 OpenAI 兼容 `/chat/completions` 接口，地址可填写到端点或其上一级。
- 服务商预设沿用旧版，模型名、端点与账户可用性需以服务商实际支持为准；订阅端点也可手动填写。
- API 地址相同时，API Key 留空会保留已保存的密钥。更换地址请填写新地址的密钥，或勾选清除已保存的密钥。密钥通过 Windows DPAPI CurrentUser 加密，与旧 PowerShell 配置兼容，跨用户或跨机器需重新填写。
- “测试连接 / 翻译”发送一条 Hello 请求，可能产生少量费用；不会保存测试译文到游戏缓存。
- 支持 Anthropic Claude：选择“Anthropic Claude”预设即使用 `https://api.anthropic.com/v1` 与默认模型 `claude-haiku-5-5`（Claude Haiku 5.5），按 Messages API（`/v1/messages`、`x-api-key` 鉴权）请求。Claude 不发送温度参数（当前模型拒绝非默认值）；未启用思考模式时以 `effort: low` 降低思考开销，开启后使用模型默认深度；“请求 JSON 格式”对应结构化输出，保证返回 `translations` 数组。仅识别官方地址，第三方中转请使用其 OpenAI 兼容地址。
- 思考模式开关只对 DeepSeek、智谱、豆包等已确认支持的服务商显式发送；其他兼容接口仅在勾选启用时发送 `thinking` 字段，避免严格接口拒绝未知参数。OpenAI 官方地址自动改用 `max_completion_tokens`，且不发送 `temperature` 与 `thinking` 字段以兼容各代模型。
- 高级设置支持批量大小、等待、超时、冷却、输出 token、温度、提示词、人名和跳过规则。恢复默认值仅修改编辑区，点击保存后才写入游戏。
- 每个游戏独立保存配置。未知配置字段会保留。地址要求 HTTPS，本机回环服务可用 HTTP。
- 读取配置时会显示并保留自定义字体路径；安装时只有主动选择其他字体才会替换它。相对路径以游戏的 `game` 目录为基准。
- 跳过规则限定为管理器与游戏共同支持的基础正则语法：文字、字符类、常用转义、锚点、分支、普通组、非捕获组和次数限定。不支持命名组、反向引用、前后查找、内联选项及扩展转义；例如可用 `^(?:Hello|World)\s+\d{2,}$`。
- 关闭翻译后，确认框保留原文，尚未发送的批次不会发出；已发送的请求允许完成。重新开启后，未翻译文本可再次排队。

## 本地模型（离线翻译备选）

- 侧边栏常驻“本地模型”页；在“模型 API”选择“使用本机模型”会自动跳转至该页，在“本地模型”页开启或选定模型时也会同步联动“模型 API”。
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
- **零 Python 依赖提取**：纯 Rust 读取游戏目录中的 `.rpy` 与标准 `RPA-3.0` 封包（只读解包，绝不修改游戏文件），自动识别角色说话人并默认增量排除已有 `pretranslated.jsonl` / `cache.jsonl`。对于仅含 `.rpyc` 字节码的游戏，提供从游戏缓存 `cache.jsonl`、外部原文文件或配套 Agent Skill 处理的兜底引导。
- **短编号防翻车提示词**：按可调分片大小（默认 120 条/片，支持 `50 ~ 300`）生成带保护人名、说话人提示与 Ren'Py 占位符规则的编号提示词，支持一键复制给网页版强 AI 或导出为 `.txt` / `.json` 文件，同时内置“复制 / 导出外置 AI Agent Skill（`skills/renpy-pretranslate/SKILL.md`）”，也可用当前选择的 Magpie、直连 API 或本机模型自动批翻。
- **高容错导回与护栏校验**：支持粘贴回复或直接选择/拖入 `.json` / `.txt` / `.jsonl` 文件，自动剥离 Markdown 代码块并兼容编号 JSON、对象数组、`[1]` 编号行与标准 JSONL；入库前自动检查缺失编号（支持一键复制补翻提示词）、Ren'Py `{tag}` / `[var]` / printf 占位符一致性和保护人名完整性。
- **独立副本一键安装**：输出到独立目录（默认 `%LOCALAPPDATA%\RenpyTranslator\pretranslate_packs\<游戏名>-<时间>\`，可自选目录，绝不覆盖原游戏或已有包），可选合并原游戏已有预译文与缓存，通过安装器严格校验后可一键“设为自定义汉化包并前往安装”。

## 安装、卸载与数据

安装前校验译文格式及重复原文，写入前备份被覆盖文件，失败后恢复原始字节。安装目录中的配置、运行时缓存和用户其他文件不会被软件自更新覆盖。

安装记录损坏或缺少必要校验项时，会显示可修复状态，仍可读取有效配置并直接安装 / 修复。记录中有效的资源模式会保留；无法识别模式时默认选择通用模式，请在修复前确认。配置文件自身损坏、文件权限或链接错误仍需先处理。

默认卸载只删除通用与专属模组 `.rpy`、`.rpyc` 和桌面安装记录，保留配置、缓存、译文及字体。勾选“卸载时删除 game/live_translator 内全部文件”后，会递归删除该目录内的全部文件，包括配置、缓存、译文、字体和自行存放的文件，操作前仍会备份。原游戏文件、存档和其他目录不属于清理范围。

管理器数据位于 `%LOCALAPPDATA%/RenpyTranslator`：

| 位置 | 内容 |
| --- | --- |
| `games.json` | 已添加游戏目录 |
| `settings.json` | 外观主题（跟随系统 / 浅色 / 深色）与界面提示开关 |
| `providers.cache.json` | 远程同步的服务商与模型清单缓存 |
| `local_model.json` | 本地模型托管开关、端口、路径、已导入 GGUF 与自动释放显存设置 |
| `local-models.cache.json` | 远程同步的本地推荐模型清单缓存 |
| `models/`、`runtime/` | 默认本地模型与 `llama-server` 存放目录（模型目录可在界面中改到其他磁盘） |
| `pretranslate/<游戏哈希>/` | 预译文工作台持久化的待译队列（`queue.json`）、会话元数据与译文草稿（`draft.jsonl`） |
| `pretranslate_packs/` | 预译文工作台默认生成的独立 `.jsonl` 汉化包副本目录 |
| `backups/<操作编号>/` | 修改前文件，`target.txt` 标明游戏根目录 |
| `updates/<操作编号>/previous/` | 软件更新前版本备份 |
| `tests/<编号>/` | 自检生成的模拟游戏目录及其备份（不占用 `backups`），保留最近 4 份 |
| `self-test.log`、`updater-test.log` | 自动验证结果 |

“数据与日志”页面可导出缓存、备份并清空缓存、打开备份目录和导出本次操作日志。恢复备份前先关闭游戏。管理器按相对路径恢复 `target.txt` 对应游戏的 `game` 文件夹，新快照也会移除记录为原本不存在的文件。旧快照可恢复已备份的文件，并按安装记录处理可以确认应移除的专属资源。每个游戏保留最近 10 份备份和最早的一份（通常最接近安装汉化前的状态）。自检模拟目录保留最近 4 份，超出部分在下次操作或自检时自动清理。

软件更新目录在管理器启动及准备更新时清理：保留最近 2 份，额外跳过创建不足一天或正在使用的目录；其余旧目录连同下载包、解包文件和 `previous` 备份一并回收。清理失败会留到下次重试。

## 更新

“更新”页面检测 `zhiqiangme/RenpyTranslator` 的最新 GitHub Release。

仅版本号高于当前版本时提供下载；相同或更旧的版本显示“已是最新版本”，不展示旧发布说明。新版本说明使用 Markdown 排版，支持标题、列表、代码、表格与网页链接。

可用桌面版本必须包含：

- `RenpyTranslator-win-x64.zip`
- `RenpyTranslator-win-x64.zip.sha256`
- 版本标签 `v26.9.11`（三段数字版本）

下载后校验 SHA-256，由独立更新器等待管理器退出、备份旧文件、替换发行文件并重启管理器；替换失败会尝试恢复旧文件。旧发行版的多余内置资源会移除，避免旧译文混入。校验文件用于检测下载损坏，不等同于代码签名。

软件与内置资源随同一个发行包分发，管理器版本和资源版本分别显示。更新后，在游戏管理页面对需要更新的游戏点击“安装 / 升级”，即可应用新模组和译文，无需运行脚本。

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

输出在 `dist`，包括便携 ZIP、安装包 `RenpyTranslator-Setup-win-x64.exe` 与各自的 SHA-256 校验文件。安装包由 Inno Setup 6 编译（脚本 `packaging/installer.iss`，本机与 GitHub Actions 的 windows-latest 均已预装），安装到用户目录、无需管理员权限。构建用的暂存目录会在结束时自动回收，加 `-KeepStage` 可保留。单元测试使用临时目录与本机回环模拟 HTTP 服务，不打开游戏、不调用真实模型。

默认版本来源是 `packaging/version.txt`，开发构建也读取该文件。发布脚本通过 `RENPY_TRANSLATOR_VERSION` 环境变量注入二进制，并同步发行暂存目录的资源版本；参数或 `v*` 标签覆盖版本时，不改仓库内的默认版本文件。推送 `v*` 标签会自动构建、测试并发布 Release。本地提交不会自动发布，需另行推送标签。

发布说明分为「新增功能」「问题修复」「其他变更」，默认展开「新增功能」，展开一组会收起同版本内的其他组。每条附有可点击的提交哈希。正文提供安装包和便携版下载链接，SHA-256 校验文件随发行附件提供。要添加版本摘要，请用附注标签，第一段写标签标题，空一行后写摘要。

## 旧版归档

- `archive/legacy-scripts`：旧版 PowerShell 入口及中英文说明，原样归档并附 `SHA256SUMS.txt`；旧脚本依赖原根目录布局，不应直接在归档目录运行。
- `archive/legacy-wpf`：旧版 .NET 10 WPF 桌面管理器、更新器（`Translator`、`Updater`）及清理脚本，原样归档（不含 `bin/`、`obj/`）并附 `SHA256SUMS.txt`；工程相对路径仍按旧 `desktop/` 布局设计，仅作历史参考。

`game`、`translations` 继续作为新版资源使用；`tools` 保留开发用途。旧版实现只保留在 `archive/` 目录，不再另设译文备份目录；`backups` 保存历史快照与归档包，被 `.gitignore` 排除，不进入版本控制。`dist` 只保留发行产物，发布脚本每次运行结束会自动回收自己的暂存目录。

现有 Camp Buddy Scoutmaster Season 译文统一位于 `translations/camp-buddy-scoutmaster/`，管理器的专属安装与译文校验只读取该游戏目录。后续其他游戏的译文应使用各自子目录。

根目录的 `config.default.json` 提供通用默认参数。安装 Camp Buddy 专属译文或选中该资源时恢复默认参数，会读取 `translations/camp-buddy-scoutmaster/protected-names.json`。

自定义汉化包也可以在根目录提供 `protected-names.json`，格式为 JSON 字符串数组。安装、升级或修复时会把其中的人名加入当前游戏的保护名单。在选中该包时恢复默认参数，编辑区会载入包内名单。

## 许可证

沿用项目 [LICENSE](LICENSE)。本项目是第三方翻译模组，与游戏开发商无关，请支持正版游戏。

桌面框架与前端界面使用 [Tauri 2](https://v2.tauri.app/)（MIT / Apache-2.0）、React、Tailwind CSS、Radix UI 与 [react-markdown](https://github.com/remarkjs/react-markdown)（MIT）等开源项目。

## 免责声明

本项目为第三方爱好者制作的翻译模组，与游戏开发商无关。译文仅供学习交流，请支持正版。任何再分发、销售或商业化行为均由使用者自行承担全部法律责任，原作者不承担任何连带责任。如版权方要求，原作者将配合移除相关内容。

This project is a translation mod created by third-party fans and is not affiliated with the game developer. The translations are provided for learning and communication purposes only. Please support the official release. Any redistribution, sale, or commercial use is solely the responsibility of the user; the original author assumes no joint or several liability. If requested by the copyright holder, the original author will cooperate in removing the relevant content.
