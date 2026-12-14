# Ren'Py 汉化管理器

在 Windows x64 上为 Ren'Py 游戏安装、更新和卸载汉化。支持导入现成译文，也能用在线或本地模型实时补译。

**[下载安装包](https://github.com/zhiqiangme/RenpyTranslator/releases/latest/download/RenpyTranslator-Setup-win-x64.exe)** · [便携版 ZIP](https://github.com/zhiqiangme/RenpyTranslator/releases/latest/download/RenpyTranslator-win-x64.zip) · [更新记录](https://github.com/zhiqiangme/RenpyTranslator/releases)

便携版请完整解压后运行 `RenpyTranslator.exe`。若提示缺少 WebView2，按提示安装后重试。

| 游戏管理 | 翻译方式 | 数据管理 |
| :---: | :---: | :---: |
| [![自动识别 Seven Nexus 专属译文](docs/screenshots/games.png)](docs/screenshots/games.png) | [![配置 Magpie 网关和模型](docs/screenshots/translation.png)](docs/screenshots/translation.png) | [![查看译文缓存和恢复备份](docs/screenshots/data.png)](docs/screenshots/data.png) |

## 安装汉化

1. 关闭游戏，将包含 `game` 和 `renpy` 文件夹的游戏根目录拖入「游戏管理」。
2. 在「汉化资源」确认自动匹配的专属译文，或选择「通用实时翻译」「自定义汉化包」。
3. 只用现成译文时，将模型名称留空。需要实时补译时，先在「翻译方式」配置模型。
4. 回到「游戏管理」，点击「安装 / 升级 / 修复汉化」，完成后点击「启动游戏」。

游戏中按 **F9** 开关翻译，按 **F10** 查看状态。修改配置后需重启游戏。

## 译文与实时补译

内置 **Camp Buddy Scoutmaster Season**、**Union Max** 和 **Seven Nexus** 的专属译文。公开包省略部分成人内容。未开启实时补译时，未收录的文字保留原文。图片内的文字不参与翻译。

- **自定义汉化包**　选择包含 `.jsonl` 文件的文件夹，每行一条译文，如 `{"source":"Start","translation":"开始"}`。也可在「预译文」中提取文本、校对并导出汉化包。
- **在线补译**　点击「一键配置免费模型」，或在「Magpie」中配置自己的供应商和密钥。游戏期间需保持网关运行。待译文本会发送给所选服务商，可能产生费用。
- **离线补译**　选择「使用本机模型」，在「本地模型」下载或导入模型。

## 更新与恢复

- 管理器更新后，在「游戏管理」再次点击「安装 / 升级 / 修复汉化」，将新版模组和译文应用到游戏。
- 安装专属译文或自定义包会先备份再替换已有预译文。需要回退时，关闭游戏，在「数据管理」选择「从备份恢复」。
- 卸载汉化默认保留配置、缓存和译文。勾选清理选项会删除 `game/live_translator` 下的全部文件。

<details>
<summary>开发与构建</summary>

需要 Windows、MSVC Build Tools、Rust、Node.js 和 pnpm。打包安装程序还需要 PowerShell 7 和 Inno Setup 6。

```powershell
pnpm --dir desktop install
pnpm --dir desktop tauri dev
cargo test --manifest-path desktop/src-tauri/Cargo.toml --workspace
./packaging/Publish.ps1
```

[内置译文清单](translations/packs.json) · [译文校验脚本](tools/Test-TranslationNames.ps1)

</details>

[MIT 许可证](LICENSE) · 本项目与游戏开发商无关。译文仅供学习交流，请支持正版。再分发或商用的责任由使用者承担。版权方可联系作者移除相关内容。
