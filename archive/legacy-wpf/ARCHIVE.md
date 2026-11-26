# 旧版 C# WPF 桌面程序归档

2026-11-26：桌面管理器与更新器从 .NET 10 WPF 迁移至 Tauri 2（Rust + Edge WebView2 + React）时，将旧版 `desktop/Translator`、`desktop/Updater` 与 `desktop/C#_VS_Clean.ps1` 原样归档（不含 `bin/`、`obj/` 构建产物）。`SHA256SUMS.txt` 记录移动前后的 SHA-256，已核对一致。

本目录用于历史参考。`Translator.csproj`、`Updater.csproj` 及代码内的相对仓库路径仍按旧 `desktop/` 布局设计，且原项目依赖 .NET 10 SDK 与 `packaging/` 旧版发布脚本；不要直接从本归档目录构建或发布。现役桌面程序源码位于项目根目录的 `desktop/`（Tauri 2）。

现役模组、译文与打包脚本仍在项目根目录的 `game`、`translations`、`packaging` 中。
