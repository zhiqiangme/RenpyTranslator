; Ren'Py 汉化管理器单文件安装包脚本。
; 由 packaging/Publish.ps1 调用 ISCC 编译；Version / SourceDir / OutputDir 均以 /D 开关注入，
; 版本号唯一来源保持为 packaging/version.txt。
; 注意：本文件必须保存为 UTF-8（含 BOM）。官方 Inno Setup 不附带简体中文语言文件，
; 本机与 CI 的默认语言也不一致，故在此用 [Messages] 覆盖向导主要文案，保证各处构建产物一致。

#define AppName "Ren'Py 汉化管理器"

[Setup]
; AppId 保持固定，升级安装与卸载信息都挂在同一个注册表项下。
AppId={{8F7A6B5C-4D3E-4F2A-9B1C-2D3E4F5A6B7C}
AppName={#AppName}
AppVersion={#Version}
AppVerName={#AppName} {#Version}
VersionInfoVersion={#Version}
AppPublisher=zhiqiangme
AppUpdatesURL=https://github.com/zhiqiangme/RenpyTranslator
; 应用内更新器以普通权限直接替换安装目录下的文件（见 desktop/src-tauri/crates/core/src/updates.rs），
; 因此必须安装到用户可写目录（等同 VS Code 用户版安装模式），全程无需管理员权限。
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\RenpyTranslator
; 对应管理器单实例互斥体 Local\RenpyTranslator.Desktop：安装/卸载前要求先退出程序。
AppMutex=RenpyTranslator.Desktop
SetupIconFile=..\desktop\src-tauri\icons\icon.ico
OutputDir={#OutputDir}
OutputBaseFilename=RenpyTranslator-Setup-win-x64
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\RenpyTranslator.exe
; 发行包为 win-x64，仅允许 64 位 Windows 安装。
ArchitecturesAllowed=x64
WizardStyle=modern
DisableProgramGroupPage=yes
Compression=lzma2/max
SolidCompression=yes

[Messages]
; 文案取自 Inno Setup 官方简体中文翻译，仅覆盖用户会看到的页面。
WelcomeLabel1=欢迎使用 [name] 安装向导
WelcomeLabel2=这将在你的计算机上安装 [name/ver]。%n%n建议你先关闭所有其他应用程序，然后再继续。
ButtonNext=下一步(&N) >
ButtonInstall=安装(&I)
ButtonFinish=完成(&F)
WizardSelectDir=选择目标位置
SelectDirDesc=[name] 应该安装在哪里？
SelectDirLabel3=安装程序会将 [name] 安装到以下文件夹中。
SelectDirBrowseLabel=若要继续，请单击“下一步”。如果要选择其他文件夹，请单击“浏览”。
DiskSpaceMBLabel=至少需要 [mb] MB 的可用磁盘空间。
WizardSelectTasks=选择“其他任务”
SelectTasksDesc=应执行哪些附加任务？
SelectTasksLabel2=选择你希望安装程序在安装 [name] 时执行的其他任务，然后单击下一步。
WizardReady=准备安装
ReadyLabel1=安装程序现在已准备好开始在计算机上安装 [name]。
ReadyLabel2a=单击“安装”继续安装，如果要查看或更改任何设置，请单击“返回”。
ReadyLabel2b=单击“安装”继续安装。
WizardInstalling=安装
InstallingLabel=安装程序在计算机上安装 [name] 时，请稍候。
FinishedHeadingLabel=结束 [name] 安装向导
FinishedLabelNoIcons=安装程序在计算机上已完成 [name] 的安装。
ExitSetupMessage=安装未完成。如果现在退出，则不会安装该程序。%n%n你可以在其他时间再次运行安装程序以完成安装。%n%n退出安装程序？
ConfirmUninstall=是否确实要完全删除 %1 及其所有组件？
UninstallStatusLabel=请稍候，直到从计算机中删除 %1。

[Tasks]
; 桌面快捷方式默认勾选，其余快捷方式（开始菜单）始终创建。
Name: "desktopicon"; Description: "创建桌面快捷方式(&D)"; GroupDescription: "附加快捷方式:"

[InstallDelete]
; 覆盖安装前清空内置资源目录：安装包只新增和覆盖文件，不会删除新版已不包含的旧资源。
; 残留的旧 JSONL 会被内置译文安装一起合并，造成重复原文校验失败或混入过期译文。
; 该目录只存放随包资源，用户配置与缓存位于 %LOCALAPPDATA%\RenpyTranslator 和游戏目录，不受影响；
; 应用内更新器对同一目录有相同的清理（见 desktop/src-tauri/crates/updater/src/main.rs）。
Type: filesandordirs; Name: "{app}\Resources"

[Files]
; 打包 Publish.ps1 暂存目录的全部发行文件：主程序、独立更新器与内置资源。
; 主程序放在固实压缩包开头，安装前可快速解出并探测 WebView2。
Source: "{#SourceDir}\RenpyTranslator.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\*"; Excludes: "\RenpyTranslator.exe"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\RenpyTranslator.exe"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\RenpyTranslator.exe"; Tasks: desktopicon

[Run]
; “完成”页的运行复选框；静默安装（/VERYSILENT）时自动跳过。
Filename: "{app}\RenpyTranslator.exe"; Description: "启动 {#AppName}"; Flags: nowait postinstall skipifsilent

[Code]
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Args: String;
  ExitCode: Integer;
begin
  ExtractTemporaryFile('RenpyTranslator.exe');
  Args := '--check-webview2';
  if not WizardSilent then
    Args := Args + ' --interactive';
  if not Exec(ExpandConstant('{tmp}\RenpyTranslator.exe'), Args, ExpandConstant('{tmp}'),
              SW_HIDE, ewWaitUntilTerminated, ExitCode) then
    Result := '无法检测 WebView2 运行时：' + SysErrorMessage(ExitCode)
  else if ExitCode = 2 then
    Result := '请先安装 Microsoft Edge WebView2 Evergreen 运行时，然后重试安装。' + #13#10 +
              'https://developer.microsoft.com/microsoft-edge/webview2/#download'
  else if ExitCode <> 0 then
    Result := Format('WebView2 运行时检测失败（退出码 %d）。', [ExitCode]);
end;
