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
UninstallAppTitle=卸载
UninstallAppFullTitle=%1 卸载
ConfirmUninstall=是否确实要完全删除 %1 及其所有组件？
UninstallStatusLabel=请稍候，直到从计算机中删除 %1。
UninstalledAll=已成功地从你的计算机移除 %1。
UninstalledMost=%1 卸载已完成。%n%n某些元素无法删除。它们可以手动删除。
UninstalledAndNeedsRestart=要完成 %1 的卸载，必须重新启动你的计算机。%n%n是否立即重新启动？

[Tasks]
; 桌面快捷方式默认勾选，其余快捷方式（开始菜单）始终创建。
Name: "desktopicon"; Description: "创建桌面快捷方式(&D)"; GroupDescription: "附加快捷方式:"

[Files]
; 打包 Publish.ps1 暂存目录的全部发行文件：主程序、独立更新器与内置资源。
; 主程序放在固实压缩包开头，安装前可快速解出并探测 WebView2。
Source: "{#SourceDir}\RenpyTranslator.exe"; DestDir: "{app}"; Flags: ignoreversion
; 不删除旧 Resources。内置译文只读取当前清单声明的分卷。
Source: "{#SourceDir}\RenpyTranslator.Updater.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\Resources\release-files.json"; DestDir: "{app}\Resources"; Flags: ignoreversion
Source: "{#SourceDir}\Resources\*"; Excludes: "\release-files.json"; DestDir: "{app}\Resources"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\RenpyTranslator.exe"
; 仅首次安装按任务选项创建桌面快捷方式；覆盖/升级安装时不触碰桌面，避免重置已有图标位置或重建用户已删除的快捷方式。
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\RenpyTranslator.exe"; Tasks: desktopicon; Check: ShouldCreateDesktopIcon

[Run]
; “完成”页的运行复选框；静默安装（/VERYSILENT）时自动跳过。
Filename: "{app}\RenpyTranslator.exe"; Description: "启动 {#AppName}"; Flags: nowait postinstall skipifsilent

[Code]
const
  // 与 [Setup] 的 AppId 保持一致，用于判断本机是否已安装过旧版本。
  UninstallRegKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{8F7A6B5C-4D3E-4F2A-9B1C-2D3E4F5A6B7C}_is1';
  // 与 desktop/src-tauri/crates/core/src/config.rs 的 default_home_dir 保持一致。
  UserDataDirName = 'RenpyTranslator';
  // 与 desktop/src-tauri/tauri.conf.json 的 identifier 保持一致（Tauri WebView2 界面缓存目录）。
  WebViewDataDirName = 'io.github.zhiqiangme.renpytranslator';
  BN_CLICKED = 0;
  WM_COMMAND = $0111;
  CN_BASE = $BC00;
  CN_COMMAND = CN_BASE + WM_COMMAND;

var
  ExistingInstall: Boolean;
  AutoUpgrade: Boolean;
  AutoInstallPosted: Boolean;
  AutoFinishPosted: Boolean;

function ShouldCreateDesktopIcon: Boolean;
begin
  Result := not ExistingInstall;
end;

function DetectExistingInstall: Boolean;
var
  PrevDir: String;
  DefaultDir: String;
begin
  Result := False;
  PrevDir := '';
  if not RegQueryStringValue(HKA, UninstallRegKey, 'Inno Setup: App Path', PrevDir) then
    RegQueryStringValue(HKA, UninstallRegKey, 'InstallLocation', PrevDir);

  PrevDir := Trim(PrevDir);
  if PrevDir <> '' then
  begin
    Result := FileExists(AddBackslash(PrevDir) + 'RenpyTranslator.exe');
    Exit;
  end;

  // 若未写入过安装器注册表但默认安装目录已有主程序（例如覆盖便携版），同样按覆盖安装处理。
  DefaultDir := ExpandConstant('{localappdata}\Programs\RenpyTranslator');
  Result := FileExists(AddBackslash(DefaultDir) + 'RenpyTranslator.exe');
end;

function InitializeSetup: Boolean;
begin
  Result := True;
  ExistingInstall := DetectExistingInstall;
  // 仅在交互式升级/覆盖安装时自动执行并启动；首次安装以及 /SILENT、/VERYSILENT 静默部署保持原行为。
  AutoUpgrade := (not WizardSilent) and ExistingInstall;
  AutoInstallPosted := False;
  AutoFinishPosted := False;
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := False;
  if AutoUpgrade then
  begin
    case PageID of
      wpWelcome, wpSelectDir, wpSelectProgramGroup, wpSelectTasks:
        Result := True;
    end;
  end;
end;

procedure CurPageChanged(CurPageID: Integer);
var
  ClickParam: Longint;
begin
  if not AutoUpgrade then
    Exit;

  ClickParam := 0 or (BN_CLICKED shl 16);

  // Inno Setup 不允许通过 ShouldSkipPage 跳过 wpReady；异步投递 VCL 控件通知以自动触发安装，
  // 且仅自动触发一次，避免准备阶段报错（如缺少 WebView2）用户点“返回”后死循环。
  if (CurPageID = wpReady) and (not AutoInstallPosted) then
  begin
    AutoInstallPosted := True;
    PostMessage(WizardForm.NextButton.Handle, CN_COMMAND, ClickParam, 0);
  end
  // 安装完成后在无需重启时自动勾选启动并触发“完成”，由 [Run] 启动主程序并关闭向导。
  else if (CurPageID = wpFinished) and (not AutoFinishPosted) and
          (not WizardForm.YesRadio.Visible) then
  begin
    AutoFinishPosted := True;
    if WizardForm.RunList.Items.Count > 0 then
      WizardForm.RunList.Checked[0] := True;
    PostMessage(WizardForm.NextButton.Handle, CN_COMMAND, ClickParam, 0);
  end;
end;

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
  if Result <> '' then
    Exit;

  // 在写入前保留与新版同名的自存或已修改资源。任何备份失败均停止覆盖。
  ExtractTemporaryFile('RenpyTranslator.Updater.exe');
  ExtractTemporaryFile('release-files.json');
  Args := '--backup-resources "' + ExpandConstant('{app}') + '" "' +
          ExpandConstant('{tmp}\release-files.json') + '"';
  if not Exec(ExpandConstant('{tmp}\RenpyTranslator.Updater.exe'), Args, ExpandConstant('{tmp}'),
              SW_HIDE, ewWaitUntilTerminated, ExitCode) then
    Result := '无法启动资源备份程序：' + SysErrorMessage(ExitCode)
  else if ExitCode <> 0 then
    Result := '无法安全备份原有资源，请检查安装目录的写入权限、文件占用和目录联接。';
end;

function HasCommandLineSwitch(const SwitchName: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
  begin
    if CompareText(ParamStr(I), SwitchName) = 0 then
    begin
      Result := True;
      Exit;
    end;
  end;
end;

function DeleteDirectoryWithRetry(const Dir: String): Boolean;
var
  Attempt: Integer;
begin
  Result := True;
  if not DirExists(Dir) then
    Exit;

  // Inno Setup 的 DelTree 遇到 NTFS 目录联接/符号链接时只移除链接本身，不递归删除目标目录内容。
  for Attempt := 1 to 3 do
  begin
    DelTree(Dir, True, True, True);
    if not DirExists(Dir) then
    begin
      Result := True;
      Exit;
    end;
    if Attempt < 3 then
      Sleep(250);
  end;

  Result := not DirExists(Dir);
end;

procedure CleanupUserDataOnUninstall;
var
  LocalAppData: String;
  AppDataDir: String;
  WebViewDataDir: String;
  ExistingDirs: String;
  FailedDirs: String;
  PromptText: String;
  ShouldDelete: Boolean;
begin
  LocalAppData := Trim(ExpandConstant('{localappdata}'));
  if LocalAppData = '' then
    Exit;
  LocalAppData := RemoveBackslashUnlessRoot(LocalAppData);

  AppDataDir := AddBackslash(LocalAppData) + UserDataDirName;
  WebViewDataDir := AddBackslash(LocalAppData) + WebViewDataDirName;

  ExistingDirs := '';
  if DirExists(AppDataDir) then
    ExistingDirs := AppDataDir;
  if DirExists(WebViewDataDir) then
  begin
    if ExistingDirs <> '' then
      ExistingDirs := ExistingDirs + #13#10;
    ExistingDirs := ExistingDirs + WebViewDataDir;
  end;

  // 若用户从未运行过管理器或已自行删除数据目录，则不弹出多余确认框。
  if ExistingDirs = '' then
    Exit;

  // 静默卸载默认保留用户数据；仅在显式附带 /DELETEUSERDATA 时自动清理。
  ShouldDelete := HasCommandLineSwitch('/DELETEUSERDATA');
  if (not ShouldDelete) and (not UninstallSilent) then
  begin
    PromptText :=
      '是否同时删除 Ren''Py 汉化管理器 的用户数据？' + #13#10#13#10 +
      '这会清除配置、历史目录、游戏备份、预译文草稿与导出包、默认目录中的本地模型与推理引擎，以及界面缓存（不会影响已安装到各游戏目录中的汉化文件）：' + #13#10#13#10 +
      ExistingDirs + #13#10#13#10 +
      '选择“否”将保留这些数据，重装软件时可直接沿用。';
    // 默认焦点落在“否”（MB_DEFBUTTON2），避免误按回车删除备份、草稿或大体积本地模型。
    ShouldDelete :=
      SuppressibleMsgBox(PromptText, mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES;
  end;

  if not ShouldDelete then
  begin
    Log('Keeping user data directories on uninstall.');
    Exit;
  end;

  if (not UninstallSilent) and (UninstallProgressForm <> nil) then
  begin
    UninstallProgressForm.StatusLabel.Caption := '正在删除用户数据...';
    UninstallProgressForm.Update;
  end;

  FailedDirs := '';
  if DirExists(AppDataDir) and (not DeleteDirectoryWithRetry(AppDataDir)) then
  begin
    Log('Failed to fully delete user data directory: ' + AppDataDir);
    FailedDirs := AppDataDir;
  end;
  if DirExists(WebViewDataDir) and (not DeleteDirectoryWithRetry(WebViewDataDir)) then
  begin
    Log('Failed to fully delete WebView2 data directory: ' + WebViewDataDir);
    if FailedDirs <> '' then
      FailedDirs := FailedDirs + #13#10;
    FailedDirs := FailedDirs + WebViewDataDir;
  end;

  if (FailedDirs <> '') and (not UninstallSilent) then
  begin
    SuppressibleMsgBox(
      '以下用户数据目录未能完全删除（可能仍有文件被占用），请稍后手动清理：' + #13#10#13#10 + FailedDirs,
      mbError, MB_OK, IDOK);
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    CleanupUserDataOnUninstall;
end;
