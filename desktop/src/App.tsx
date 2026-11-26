import * as React from 'react';
import { listen } from '@tauri-apps/api/event';
import { open as openDialog, save as saveDialog } from '@tauri-apps/plugin-dialog';
import { api, errorMessage } from '@/lib/api';
import {
  type ConfigFormInput,
  type ConfigView,
  type LogEntry,
  type LogLevel,
  type ModelOption,
  type PageId,
  type ParamsView,
  type ProviderCatalog,
  type ReleaseInfo,
  type ThemeMode,
  type ThemeState,
  type UpdateProgress,
} from '@/lib/types';
import { formatTimeStamp } from '@/lib/utils';
import { NoticeDialog, type NoticeModalSpec } from '@/components/dialogs/NoticeDialog';
import { Sidebar } from '@/components/layout/Sidebar';
import { StatusBar } from '@/components/layout/StatusBar';
import { TitleBar } from '@/components/layout/TitleBar';
import { AdvancedPage } from '@/pages/AdvancedPage';
import { ApiPage } from '@/pages/ApiPage';
import { DataLogPage } from '@/pages/DataLogPage';
import { GamesPage } from '@/pages/GamesPage';
import { UpdatePage } from '@/pages/UpdatePage';

const EMPTY_PARAMS: ParamsView = {
  batch_size: '8',
  batch_wait_ms: '180',
  request_timeout_seconds: '60',
  retry_cooldown_seconds: '30',
  temperature: '0.1',
  max_output_tokens: '2400',
  enabled: true,
  thinking_enabled: false,
  json_response_format: true,
  system_prompt: '',
  protected_names: '[]',
  skip_patterns: '[]',
};

const DEFAULT_CATALOG: ProviderCatalog = {
  schema_version: 1,
  updated_at: '内置',
  items: [{ id: 'custom', name: '自定义', url: '', model: '', models: [] }],
  source: '内置',
  from_cache: false,
};

function findProviderByUrl(catalog: ProviderCatalog, baseUrl: string) {
  const normalized = baseUrl.trim().replace(/\/+$/, '').toLowerCase();
  if (!normalized) return null;
  return (
    catalog.items.find(
      (p) => p.url.length > 0 && p.url.toLowerCase() === normalized
    ) ?? null
  );
}

export function App() {
  const [activePage, setActivePage] = React.useState<PageId>('games');
  const [sidebarCollapsed, setSidebarCollapsed] = React.useState(false);

  const [managerVersion, setManagerVersion] = React.useState('—');
  const [resourceVersion, setResourceVersion] = React.useState('—');
  const [theme, setTheme] = React.useState<ThemeState>({
    mode: 'system',
    display_name: '跟随系统',
    is_dark: false,
    system_prefers_dark: false,
  });
  const [noticeInstallSuccess, setNoticeInstallSuccess] = React.useState(true);

  const [busy, setBusy] = React.useState(false);
  const [statusText, setStatusText] = React.useState('就绪');
  const [logs, setLogs] = React.useState<LogEntry[]>([]);
  const logSeqRef = React.useRef(1);

  // 游戏管理页状态
  const [gameRoot, setGameRoot] = React.useState('');
  const [gamesHistory, setGamesHistory] = React.useState<string[]>([]);
  const [gameStatus, setGameStatus] = React.useState('选择游戏根目录，读取已有配置。');
  const [packIndex, setPackIndex] = React.useState(0);
  const [customPackDir, setCustomPackDir] = React.useState('');
  const [fontPreset, setFontPreset] = React.useState(0);
  const [customFontPath, setCustomFontPath] = React.useState('');
  const [removeData, setRemoveData] = React.useState(false);

  // 模型 API 与高级参数状态
  const [catalog, setCatalog] = React.useState<ProviderCatalog>(DEFAULT_CATALOG);
  const [selectedProviderId, setSelectedProviderId] = React.useState('custom');
  const [baseUrl, setBaseUrl] = React.useState('');
  const [model, setModel] = React.useState('');
  const [modelOptions, setModelOptions] = React.useState<ModelOption[]>([]);
  const [liveModelsLoaded, setLiveModelsLoaded] = React.useState(false);
  const [modelFetchStatus, setModelFetchStatus] = React.useState('');
  const [modelOpenToken, setModelOpenToken] = React.useState(0);
  const [newApiKey, setNewApiKey] = React.useState('');
  const [clearKey, setClearKey] = React.useState(false);
  const [hasEncryptedKey, setHasEncryptedKey] = React.useState(false);
  const [params, setParams] = React.useState<ParamsView>(EMPTY_PARAMS);

  // 更新页状态
  const [release, setRelease] = React.useState<ReleaseInfo | null>(null);
  const [updateStatus, setUpdateStatus] = React.useState('更新来源：zhiqiangme/RenpyTranslator');
  const [updateProgress, setUpdateProgress] = React.useState<UpdateProgress | null>(null);

  // 统一弹窗
  const [modal, setModal] = React.useState<NoticeModalSpec | null>(null);

  const appendLog = React.useCallback((message: string, level: LogLevel = 'info') => {
    setStatusText(message);
    const id = logSeqRef.current++;
    setLogs((prev) => [...prev, { id, time: formatTimeStamp(), message, level }]);
  }, []);

  const showNotice = React.useCallback(
    (opts: Omit<NoticeModalSpec, 'onResolve'>): Promise<{ confirmed: boolean; neverAgain: boolean }> =>
      new Promise((resolve) => {
        setModal({
          ...opts,
          onResolve: (confirmed, neverAgain) => {
            setModal(null);
            resolve({ confirmed, neverAgain });
          },
        });
      }),
    []
  );

  const applyThemeClass = React.useCallback((next: ThemeState) => {
    setTheme(next);
    document.documentElement.classList.toggle('dark', next.is_dark);
  }, []);

  const applyConfigToForm = React.useCallback(
    (cfg: ConfigView, activeCatalog: ProviderCatalog) => {
      const matched = findProviderByUrl(activeCatalog, cfg.base_url);
      setSelectedProviderId(matched ? matched.id : 'custom');
      setBaseUrl(cfg.base_url);
      setModel(cfg.model);
      setModelOptions(matched ? matched.models : []);
      setLiveModelsLoaded(false);
      setModelFetchStatus('');
      setNewApiKey('');
      setClearKey(false);
      setHasEncryptedKey(cfg.has_encrypted_key);
      setFontPreset(cfg.font_preset);
      setCustomFontPath(cfg.font);
      setParams(cfg.params);
    },
    []
  );

  // 启动初始化 + 后台静默刷新模型清单 + 监听更新进度与系统深浅色变化
  React.useEffect(() => {
    let mounted = true;
    let unlistenProgress: (() => void) | undefined;

    const init = async () => {
      try {
        const data = await api.bootstrap();
        if (!mounted) return;
        setManagerVersion(data.manager_version);
        setResourceVersion(data.resource_version);
        applyThemeClass(data.theme);
        setNoticeInstallSuccess(data.notice_install_success);
        setGamesHistory(data.games_history);
        setCatalog(data.catalog);
        applyConfigToForm(data.config, data.catalog);

        // 等待两帧确保主题样式应用完毕后再显示窗口，杜绝深色启动白屏闪屏。
        requestAnimationFrame(() => {
          requestAnimationFrame(() => {
            void api.windowReady();
          });
        });

        // 后台静默刷新模型清单（24h 冷却，失败不打扰用户）。
        try {
          const refreshed = await api.refreshCatalog(false);
          if (mounted && refreshed.updated && refreshed.catalog) {
            const nextCat = refreshed.catalog;
            setCatalog(nextCat);
            setBaseUrl((curUrl) => {
              const matched = findProviderByUrl(nextCat, curUrl);
              setSelectedProviderId(matched ? matched.id : 'custom');
              setLiveModelsLoaded((isLive) => {
                if (!isLive) {
                  setModelOptions(matched ? matched.models : []);
                }
                return isLive;
              });
              return curUrl;
            });
            appendLog(refreshed.message);
          }
        } catch {
          // 后台静默失败忽略
        }
      } catch (err) {
        appendLog(errorMessage(err), 'error');
        void api.windowReady();
      }
    };

    void init();

    listen<UpdateProgress>('update-progress', (event) => {
      if (mounted) setUpdateProgress(event.payload);
    })
      .then((fn) => {
        unlistenProgress = fn;
      })
      .catch(() => {});

    const media = window.matchMedia('(prefers-color-scheme: dark)');
    const onSystemThemeChange = () => {
      void api
        .refreshSystemTheme()
        .then((next) => {
          if (mounted) applyThemeClass(next);
        })
        .catch(() => {});
    };
    media.addEventListener('change', onSystemThemeChange);

    return () => {
      mounted = false;
      unlistenProgress?.();
      media.removeEventListener('change', onSystemThemeChange);
    };
  }, [appendLog, applyConfigToForm, applyThemeClass]);

  const runTask = React.useCallback(
    async (work: () => Promise<void>) => {
      if (busy) return;
      setBusy(true);
      void api.setBusy(true);
      try {
        await work();
      } catch (err) {
        const message = errorMessage(err);
        appendLog(message, 'error');
        await showNotice({
          mode: 'alert',
          tone: 'error',
          title: '操作未完成',
          body: message,
        });
      } finally {
        setBusy(false);
        setUpdateProgress(null);
        void api.setBusy(false);
      }
    },
    [appendLog, busy, showNotice]
  );

  const buildFormInput = React.useCallback((): ConfigFormInput => ({
    root: gameRoot,
    base_url: baseUrl,
    model,
    new_api_key: newApiKey,
    clear_key: clearKey,
    ...params,
  }), [baseUrl, clearKey, gameRoot, model, newApiKey, params]);

  const applyLoadedGame = React.useCallback(
    (loaded: Awaited<ReturnType<typeof api.loadGame>>) => {
      setGameRoot(loaded.root);
      setGamesHistory(loaded.games_history);
      setGameStatus(loaded.installation.status);
      setCustomPackDir(loaded.installation.custom_directory);
      setPackIndex(
        loaded.installation.bundled ? 1 : loaded.installation.custom_pack ? 2 : 0
      );
      applyConfigToForm(loaded.config, catalog);
      appendLog(loaded.installation.status);
    },
    [appendLog, applyConfigToForm, catalog]
  );

  const handleLoadGame = React.useCallback(
    async (overrideRoot?: string) => {
      const target = overrideRoot ?? gameRoot;
      const loaded = await api.loadGame(target);
      applyLoadedGame(loaded);
    },
    [applyLoadedGame, gameRoot]
  );

  const handleBrowseGame = () => {
    void runTask(async () => {
      const picked = await openDialog({
        directory: true,
        multiple: false,
        title: "选择 Ren'Py 游戏根目录",
      });
      if (typeof picked === 'string' && picked) {
        setGameRoot(picked);
        await handleLoadGame(picked);
      }
    });
  };

  const handleBrowseCustomPack = () => {
    void runTask(async () => {
      const picked = await openDialog({
        directory: true,
        multiple: false,
        title: '选择自定义汉化包文件夹（包含 JSONL，可含子目录）',
      });
      if (typeof picked === 'string' && picked) {
        const valid = await api.validateTranslationDir(picked);
        setCustomPackDir(valid);
      }
    });
  };

  const handleInstall = () => {
    void runTask(async () => {
      const bundled = packIndex === 1;
      const customMode = packIndex === 2;

      if (bundled) {
        const { confirmed } = await showNotice({
          mode: 'confirm',
          tone: 'info',
          title: '安装专属译文',
          body: '确认所选游戏是 Camp Buddy Scoutmaster Season？专属译文将覆盖已有预译文，并保存备份。',
          confirmText: '继续安装',
        });
        if (!confirmed) return;
      }

      let validatedCustomDir = '';
      if (customMode) {
        validatedCustomDir = await api.validateTranslationDir(customPackDir);
        setCustomPackDir(validatedCustomDir);
        const { confirmed } = await showNotice({
          mode: 'confirm',
          tone: 'info',
          title: '安装自定义汉化包',
          body: `将导入所选文件夹及子目录中的全部 JSONL，替换游戏已有预译文并保存备份。确认这些译文适用于当前游戏？\n\n${validatedCustomDir}`,
          confirmText: '继续安装',
        });
        if (!confirmed) return;
      }

      appendLog('正在校验资源并安装…');
      let result;
      try {
        result = await api.installMod({
          form: buildFormInput(),
          pack_index: packIndex,
          custom_pack_directory: validatedCustomDir,
          font_preset: fontPreset,
        });
      } catch (err) {
        const reason = errorMessage(err);
        appendLog(`汉化失败：${reason}`, 'error');
        await showNotice({
          mode: 'alert',
          tone: 'error',
          title: '汉化失败',
          body: `${reason}\n\n写入前已备份，失败时会自动恢复原文件；可修正后重试。`,
        });
        return;
      }

      applyLoadedGame(result.loaded);
      const imported =
        result.imported_count > 0
          ? `已导入 ${result.imported_count} 条译文。`
          : '模组文件已更新。';
      appendLog(`汉化成功。${imported}`, 'success');

      if (noticeInstallSuccess) {
        const { neverAgain } = await showNotice({
          mode: 'alert',
          tone: 'success',
          title: '汉化成功！',
          body: `${imported}\n请重新启动游戏后生效。`,
          tip: '游戏运行时无需打开本管理器，它只在安装、升级或修复汉化时使用。',
          showNeverAgain: true,
        });
        if (neverAgain) {
          setNoticeInstallSuccess(false);
          await api.setInstallSuccessNotice(false);
        }
      }
    });
  };

  const handleUninstall = () => {
    void runTask(async () => {
      const { confirmed } = await showNotice({
        mode: 'confirm',
        tone: 'danger',
        title: '卸载汉化',
        body: removeData
          ? '卸载汉化并删除 game/live_translator 内的全部文件？包括配置、缓存、译文、字体及自行存放的文件。操作前会备份。'
          : '卸载汉化？配置和缓存将保留。',
        confirmText: '确认卸载',
      });
      if (!confirmed) return;

      const loaded = await api.uninstallMod(gameRoot, removeData);
      applyLoadedGame(loaded);
      appendLog('汉化已卸载，原始游戏文件和存档未修改。', 'success');
    });
  };

  const handleSaveConfig = () => {
    void runTask(async () => {
      const updated = await api.saveConfig(buildFormInput());
      applyConfigToForm(updated, catalog);
      appendLog('配置已保存，请重新启动游戏生效。', 'success');
    });
  };

  const handleSelectProvider = (providerId: string) => {
    setSelectedProviderId(providerId);
    const provider = catalog.items.find((p) => p.id === providerId);
    setLiveModelsLoaded(false);
    setModelFetchStatus('');
    if (!provider || !provider.url) {
      setModelOptions([]);
      return;
    }
    setBaseUrl(provider.url);
    setModel(provider.model);
    setModelOptions(provider.models);
  };

  const handleRefreshCatalog = () => {
    void runTask(async () => {
      appendLog('正在刷新远程模型清单…');
      const result = await api.refreshCatalog(true);
      if (result.catalog) {
        const nextCat = result.catalog;
        setCatalog(nextCat);
        const matched = findProviderByUrl(nextCat, baseUrl);
        setSelectedProviderId(matched ? matched.id : 'custom');
        if (!liveModelsLoaded) {
          setModelOptions(matched ? matched.models : []);
        }
      }
      appendLog(result.message, 'success');
    });
  };

  const handleFetchModels = () => {
    void runTask(async () => {
      appendLog('正在从服务商获取可用模型列表…');
      const fetched = await api.fetchModels({
        base_url: baseUrl,
        new_api_key: newApiKey,
        clear_key: clearKey,
        timeout_seconds: params.request_timeout_seconds,
      });
      setModelOptions(fetched);
      if (!model.trim() && fetched.length > 0) {
        setModel(fetched[0].id);
      }
      setLiveModelsLoaded(true);
      setModelFetchStatus(
        `已从服务商获取 ${fetched.length} 个可用模型，可在下拉框中搜索选择或继续手动输入。`
      );
      setModelOpenToken((n) => n + 1);
      appendLog(`已从服务商获取 ${fetched.length} 个可用模型。`, 'success');
    });
  };

  const handleTestApi = () => {
    void runTask(async () => {
      const { confirmed } = await showNotice({
        mode: 'confirm',
        tone: 'info',
        title: '测试连接',
        body: '将向所填接口发送一条 Hello 翻译请求，可能产生少量费用，是否继续？',
        confirmText: '开始测试',
      });
      if (!confirmed) return;

      appendLog('正在发送测试请求…');
      await api.testApi(buildFormInput());
      appendLog('连接成功，翻译响应格式有效。', 'success');
    });
  };

  const handleRestoreDefaults = () => {
    void runTask(async () => {
      const restored = await api.restoreDefaultParams(packIndex === 1);
      setParams(restored);
      appendLog('已载入默认参数，点保存后写入游戏目录。');
    });
  };

  const handleCheckUpdate = () => {
    void runTask(async () => {
      setRelease(null);
      setUpdateStatus('正在检查更新…');
      try {
        const info = await api.checkUpdate();
        setRelease(info);
        const display = info.status || info.notes;
        setUpdateStatus(display);
        appendLog(display, info.available ? 'success' : 'info');
      } catch (err) {
        setUpdateStatus('检查更新失败，请重试。');
        throw err;
      }
    });
  };

  const handleApplyUpdate = () => {
    void runTask(async () => {
      if (!release?.available) return;
      appendLog('正在下载并校验更新…');
      await api.applyUpdate();
    });
  };

  const handleValidateTranslations = () => {
    void runTask(async () => {
      const isCustom = packIndex === 2;
      const count = await api.validateTranslations(isCustom, customPackDir);
      appendLog(
        `${isCustom ? '自定义汉化包' : '内置译文'}校验通过：${count} 条译文，无重复原文。`,
        'success'
      );
    });
  };

  const handleExportCache = () => {
    void runTask(async () => {
      const dest = await saveDialog({
        defaultPath: 'cache-export.jsonl',
        filters: [{ name: 'JSONL', extensions: ['jsonl'] }],
      });
      if (dest) {
        await api.exportCache(gameRoot, dest);
        appendLog('缓存已导出。', 'success');
      }
    });
  };

  const handleClearCache = () => {
    void runTask(async () => {
      const { confirmed } = await showNotice({
        mode: 'confirm',
        tone: 'danger',
        title: '清空缓存',
        body: '备份并清空运行时缓存？已有预译文仍会保留。',
        confirmText: '确认清空',
      });
      if (!confirmed) return;

      await api.clearCache(gameRoot);
      appendLog('缓存已备份并清空。', 'success');
    });
  };

  const handleExportLog = () => {
    void runTask(async () => {
      const dest = await saveDialog({
        defaultPath: 'translator.log',
        filters: [{ name: '日志', extensions: ['log', 'txt'] }],
      });
      if (dest) {
        const text = logs.map((l) => `[${l.time}] ${l.message}`).join('\n');
        await api.exportLog(dest, text);
        appendLog('操作日志已导出。', 'success');
      }
    });
  };

  const handleChangeTheme = (mode: ThemeMode) => {
    void api
      .setThemeMode(mode)
      .then((next) => {
        applyThemeClass(next);
        appendLog(`外观主题已切换为：${next.display_name}。`);
      })
      .catch((err) => appendLog(errorMessage(err), 'error'));
  };

  const handleNoticeChange = (enabled: boolean) => {
    setNoticeInstallSuccess(enabled);
    void api
      .setInstallSuccessNotice(enabled)
      .then(() => {
        appendLog(
          enabled
            ? '汉化成功提示已开启。'
            : '汉化成功提示已关闭；报错提示仍会弹出。'
        );
      })
      .catch((err) => appendLog(errorMessage(err), 'error'));
  };

  return (
    <div className="h-screen w-screen flex flex-col bg-[var(--chrome)] text-[var(--text-primary)] overflow-hidden">
      <TitleBar
        sidebarCollapsed={sidebarCollapsed}
        onToggleSidebar={() => setSidebarCollapsed((c) => !c)}
        theme={theme}
        onChangeTheme={handleChangeTheme}
      />

      <div className="flex-1 min-h-0 flex">
        <Sidebar
          activePage={activePage}
          onSelectPage={setActivePage}
          collapsed={sidebarCollapsed}
          hasUpdate={Boolean(release?.available)}
          disabled={busy}
        />

        {/* 右侧 DSH 风格左上圆角独立工作区 */}
        <main className="flex-1 min-w-0 bg-[var(--canvas)] rounded-tl-xl border-t border-l border-[var(--border)] overflow-y-auto">
          <div className="max-w-[760px] px-8 py-7">
            {activePage === 'games' && (
              <GamesPage
                busy={busy}
                gameRoot={gameRoot}
                gamesHistory={gamesHistory}
                gameStatus={gameStatus}
                packIndex={packIndex}
                customPackDir={customPackDir}
                fontPreset={fontPreset}
                customFontPath={customFontPath}
                removeData={removeData}
                onGameRootChange={(v) => {
                  setGameRoot(v);
                  if (v.trim()) setGameStatus('目录已选择，请点击读取 / 检查状态。');
                }}
                onBrowseGame={handleBrowseGame}
                onReloadGame={() => void runTask(() => handleLoadGame())}
                onOpenGameDir={() =>
                  void runTask(() => api.openDirectory('game', gameRoot))
                }
                onPackIndexChange={setPackIndex}
                onBrowseCustomPack={handleBrowseCustomPack}
                onFontPresetChange={setFontPreset}
                onRemoveDataChange={setRemoveData}
                onInstall={handleInstall}
                onUninstall={handleUninstall}
              />
            )}

            {activePage === 'api' && (
              <ApiPage
                busy={busy}
                catalog={catalog}
                selectedProviderId={selectedProviderId}
                baseUrl={baseUrl}
                model={model}
                modelOptions={modelOptions}
                modelFetchStatus={modelFetchStatus}
                modelOpenToken={modelOpenToken}
                newApiKey={newApiKey}
                clearKey={clearKey}
                hasEncryptedKey={hasEncryptedKey}
                onSelectProvider={handleSelectProvider}
                onRefreshCatalog={handleRefreshCatalog}
                onBaseUrlChange={(v) => {
                  setBaseUrl(v);
                  const matched = findProviderByUrl(catalog, v);
                  setSelectedProviderId(matched ? matched.id : 'custom');
                }}
                onModelChange={setModel}
                onFetchModels={handleFetchModels}
                onNewApiKeyChange={setNewApiKey}
                onClearKeyChange={setClearKey}
                onSave={handleSaveConfig}
                onTestApi={handleTestApi}
              />
            )}

            {activePage === 'advanced' && (
              <AdvancedPage
                busy={busy}
                params={params}
                onChange={(k, v) => setParams((prev) => ({ ...prev, [k]: v }))}
                onSave={handleSaveConfig}
                onRestoreDefaults={handleRestoreDefaults}
              />
            )}

            {activePage === 'update' && (
              <UpdatePage
                busy={busy}
                managerVersion={managerVersion}
                resourceVersion={resourceVersion}
                release={release}
                updateStatus={updateStatus}
                updateProgress={updateProgress}
                onCheckUpdate={handleCheckUpdate}
                onApplyUpdate={handleApplyUpdate}
              />
            )}

            {activePage === 'data' && (
              <DataLogPage
                busy={busy}
                theme={theme}
                noticeInstallSuccess={noticeInstallSuccess}
                logs={logs}
                onValidateTranslations={handleValidateTranslations}
                onExportCache={handleExportCache}
                onClearCache={handleClearCache}
                onOpenBackups={() => void runTask(() => api.openDirectory('backups'))}
                onExportLog={handleExportLog}
                onOpenData={() =>
                  void runTask(() => api.openDirectory('data', gameRoot))
                }
                onChangeTheme={handleChangeTheme}
                onNoticeChange={handleNoticeChange}
              />
            )}
          </div>
        </main>
      </div>

      <StatusBar
        busy={busy}
        statusText={statusText}
        updateProgress={updateProgress}
      />

      <NoticeDialog spec={modal} />
    </div>
  );
}
