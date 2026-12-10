import * as React from 'react';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { open as openDialog, save as saveDialog } from '@tauri-apps/plugin-dialog';
import { FolderInput } from 'lucide-react';
import { api, errorMessage } from '@/lib/api';
import {
  CANCELLED_ERR_MSG,
  CUSTOM_FONT_PRESET,
  LOCAL_MODEL_ID,
  LOCAL_PROVIDER_ID,
  MAGPIE_BASE_URL,
  MAGPIE_PROVIDER_ID,
  type ApiKeyDraft,
  type ApiTestResult,
  type BackupEntry,
  type BusyTask,
  type CacheStats,
  type ChunkDetail,
  type ConfigFormInput,
  type ConfigView,
  type ExportPackOptions,
  type ExportPackResult,
  type LoadedGamePayload,
  type LocalDownloadProgress,
  type LocalEngineKind,
  type LocalModelPageSnapshot,
  type LocalModelSettings,
  type LocalRuntimeSnapshot,
  type LogEntry,
  type LogLevel,
  type ModelOption,
  type PageId,
  type ParamsView,
  type ParsePreview,
  type PretranslateBatchProgress,
  type PretranslateSessionView,
  type ProviderCatalog,
  type ReleaseInfo,
  type RuntimeBackend,
  type ThemeMode,
  type ThemeState,
  type ToastItem,
  type ToastTone,
  type UpdateProgress,
} from '@/lib/types';
import {
  copyTextToClipboard,
  findProviderByUrl,
  formatTimeStamp,
  isLocalGatewayUrl,
  samePathIgnoreCase,
  refreshPreviewNames,
  validatePreviewTranslation,
} from '@/lib/utils';
import { BackupRestoreDialog } from '@/components/dialogs/BackupRestoreDialog';
import { NoticeDialog, type NoticeModalSpec } from '@/components/dialogs/NoticeDialog';
import { Sidebar } from '@/components/layout/Sidebar';
import { StatusBar } from '@/components/layout/StatusBar';
import { TitleBar } from '@/components/layout/TitleBar';
import { ToastViewport } from '@/components/ui/editors';
import { AdvancedPage } from '@/pages/AdvancedPage';
import { ApiPage } from '@/pages/ApiPage';
import { DataLogPage } from '@/pages/DataLogPage';
import { GamesPage } from '@/pages/GamesPage';
import { LocalModelPage } from '@/pages/LocalModelPage';
import { PretranslatePage } from '@/pages/PretranslatePage';
import { UpdatePage } from '@/pages/UpdatePage';

const EMPTY_KEY: ApiKeyDraft = { address: '', value: '' };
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
  pending_text: '',
  system_prompt: '',
  protected_names: '[]',
  skip_patterns: '[]',
};

const CLOSE_BLOCKED_MESSAGE = '正在执行任务，请等待当前操作完成后再关闭窗口';

const DEFAULT_CATALOG: ProviderCatalog = {
  schema_version: 1,
  updated_at: '内置',
  items: [{ id: 'custom', name: '自定义', url: '', model: '', models: [] }],
  source: '内置',
  from_cache: false,
};

function paramsEqual(a: ParamsView, b: ParamsView): boolean {
  return (
    a.batch_size === b.batch_size &&
    a.batch_wait_ms === b.batch_wait_ms &&
    a.request_timeout_seconds === b.request_timeout_seconds &&
    a.retry_cooldown_seconds === b.retry_cooldown_seconds &&
    a.temperature === b.temperature &&
    a.max_output_tokens === b.max_output_tokens &&
    a.enabled === b.enabled &&
    a.thinking_enabled === b.thinking_enabled &&
    a.json_response_format === b.json_response_format &&
    a.pending_text === b.pending_text &&
    a.system_prompt === b.system_prompt &&
    a.protected_names === b.protected_names &&
    a.skip_patterns === b.skip_patterns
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

  const [initializing, setInitializing] = React.useState(true);
  const [busyTask, setBusyTask] = React.useState<BusyTask | null>(null);
  // 同步互斥锁：启动恢复、手动读取和拖放不会同时更改当前游戏。
  const busyRef = React.useRef(true);
  const busy = initializing || busyTask !== null;

  const [statusText, setStatusText] = React.useState('就绪');
  const [statusLevel, setStatusLevel] = React.useState<LogLevel>('info');
  const [logs, setLogs] = React.useState<LogEntry[]>([]);
  const logSeqRef = React.useRef(1);

  // 右下角轻量 Toast 队列
  const [toasts, setToasts] = React.useState<ToastItem[]>([]);
  const toastSeqRef = React.useRef(1);

  // 游戏管理页状态（loadedRoot 严格对应后端已加载的游戏目录）
  const [gameRoot, setGameRoot] = React.useState('');
  const [loadedRoot, setLoadedRoot] = React.useState('');
  const [gamesHistory, setGamesHistory] = React.useState<string[]>([]);
  const [gameStatus, setGameStatus] = React.useState('选择游戏根目录，读取已有配置。');
  const [packIndex, setPackIndex] = React.useState(0);
  const [customPackDir, setCustomPackDir] = React.useState('');
  const [fontPreset, setFontPreset] = React.useState(0);
  const [customFontPath, setCustomFontPath] = React.useState('');
  const [cacheStats, setCacheStats] = React.useState<CacheStats | null>(null);
  const [isDraggingFile, setIsDraggingFile] = React.useState(false);

  // 备份恢复向导状态
  const [restoreDialogOpen, setRestoreDialogOpen] = React.useState(false);
  const [backupList, setBackupList] = React.useState<BackupEntry[]>([]);
  const [restoringBackupId, setRestoringBackupId] = React.useState<string | null>(null);

  // 模型 API 与高级参数状态 + 已保存基准快照（用于计算未保存更改）
  const [savedConfig, setSavedConfig] = React.useState<ConfigView | null>(null);
  const [catalog, setCatalog] = React.useState<ProviderCatalog>(DEFAULT_CATALOG);
  const [selectedProviderId, setSelectedProviderId] = React.useState(MAGPIE_PROVIDER_ID);
  const [baseUrl, setBaseUrl] = React.useState(MAGPIE_BASE_URL);
  const [model, setModel] = React.useState('');
  const [modelOptions, setModelOptions] = React.useState<ModelOption[]>([]);
  const [liveModelsLoaded, setLiveModelsLoaded] = React.useState(false);
  const [modelFetchStatus, setModelFetchStatus] = React.useState('');
  const [modelOpenToken, setModelOpenToken] = React.useState(0);
  const [draftKey, setDraftKey] = React.useState(EMPTY_KEY);
  const newApiKey = draftKey.value;
  const [clearKey, setClearKey] = React.useState(false);
  const [hasEncryptedKey, setHasEncryptedKey] = React.useState(false);
  const [lastTestResult, setLastTestResult] = React.useState<ApiTestResult | null>(null);
  const [params, setParams] = React.useState<ParamsView>(EMPTY_PARAMS);

  // 本地模型托管状态
  const [localSnapshot, setLocalSnapshot] = React.useState<LocalModelPageSnapshot | null>(null);
  const [localDownloadProgress, setLocalDownloadProgress] =
    React.useState<LocalDownloadProgress | null>(null);
  const [lastLocalTest, setLastLocalTest] = React.useState<ApiTestResult | null>(null);
  const localPort = localSnapshot?.settings.port ?? 18321;
  const localPortRef = React.useRef(localPort);
  localPortRef.current = localPort;
  const localEnabled = Boolean(localSnapshot?.settings.enabled);
  const gameUsesLocal = selectedProviderId !== MAGPIE_PROVIDER_ID && isLocalGatewayUrl(baseUrl, localPort);
  const localActiveModelName = React.useMemo(() => {
    if (!localSnapshot) return '';
    const activeId = localSnapshot.settings.active_model_id;
    if (!activeId) return '';
    const preset = localSnapshot.presets.find((p) => p.id === activeId);
    if (preset) return preset.name;
    const custom = localSnapshot.custom_models.find((c) => c.id === activeId);
    return custom?.name ?? activeId;
  }, [localSnapshot]);

  // 更新页状态
  const [release, setRelease] = React.useState<ReleaseInfo | null>(null);
  const [updateStatus, setUpdateStatus] = React.useState('更新来源：zhiqiangme/RenpyTranslator');
  const [updateProgress, setUpdateProgress] = React.useState<UpdateProgress | null>(null);

  // 离线预译文工作台状态
  const [pretranslateSession, setPretranslateSession] =
    React.useState<PretranslateSessionView | null>(null);
  const [pretranslateChunkIndex, setPretranslateChunkIndex] = React.useState(0);
  const [pretranslateChunkDetail, setPretranslateChunkDetail] =
    React.useState<ChunkDetail | null>(null);
  const [pretranslateImportText, setPretranslateImportText] = React.useState('');
  const [pretranslatePreview, setPretranslatePreview] = React.useState<ParsePreview | null>(null);
  const [pretranslateBatchProgress, setPretranslateBatchProgress] =
    React.useState<PretranslateBatchProgress | null>(null);
  const [pretranslateLastPack, setPretranslateLastPack] =
    React.useState<ExportPackResult | null>(null);

  // 统一弹窗
  const [modal, setModal] = React.useState<NoticeModalSpec | null>(null);

  const dismissToast = React.useCallback((id: number) => {
    setToasts((prev) => prev.filter((t) => t.id !== id));
  }, []);

  const pushToast = React.useCallback(
    (message: string, tone: ToastTone = 'info', durationMs = 3400) => {
      const id = toastSeqRef.current++;
      setToasts((prev) => [...prev.slice(-2), { id, tone, message }]);
      window.setTimeout(() => {
        setToasts((prev) => prev.filter((t) => t.id !== id));
      }, durationMs);
    },
    []
  );

  const appendLog = React.useCallback((message: string, level: LogLevel = 'info') => {
    setStatusText(message);
    setStatusLevel(level);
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
    (cfg: ConfigView, activeCatalog: ProviderCatalog, portForLocal?: number) => {
      const effectivePort = portForLocal ?? localPortRef.current;
      const usesLocal = !cfg.use_magpie && isLocalGatewayUrl(cfg.base_url, effectivePort);
      const matched = usesLocal ? null : findProviderByUrl(activeCatalog, cfg.base_url);
      setSavedConfig(cfg);
      setSelectedProviderId(cfg.use_magpie ? MAGPIE_PROVIDER_ID : usesLocal ? LOCAL_PROVIDER_ID : matched?.id ?? 'custom');
      setBaseUrl(cfg.base_url);
      setModel(cfg.model);
      setModelOptions(
        usesLocal
          ? [{ id: LOCAL_MODEL_ID, label: '本机托管' }]
          : matched
            ? matched.models
            : []
      );
      setLiveModelsLoaded(false);
      setModelFetchStatus('');
      setDraftKey(EMPTY_KEY);
      setClearKey(false);
      setHasEncryptedKey(cfg.has_encrypted_key);
      setLastTestResult(null);
      setFontPreset(cfg.font_preset);
      setCustomFontPath(cfg.font_preset === CUSTOM_FONT_PRESET ? cfg.font : '');
      setParams(cfg.params);
    },
    []
  );

  const applyLoadedGame = React.useCallback(
    (
      loaded: LoadedGamePayload,
      activeCatalog: ProviderCatalog,
      { refreshConfig = true, refreshPack = true, portForLocal = localPortRef.current } = {}
    ) => {
      setGameRoot(loaded.root);
      setLoadedRoot(loaded.root);
      setGamesHistory(loaded.games_history);
      setCacheStats(loaded.cache_stats);
      setGameStatus(loaded.installation.status);
      if (refreshPack) {
        setCustomPackDir(loaded.installation.custom_directory);
        setPackIndex(loaded.installation.bundled ? 1 : loaded.installation.custom_pack ? 2 : 0);
      }
      if (refreshConfig) applyConfigToForm(loaded.config, activeCatalog, portForLocal);
      appendLog(loaded.installation.status);
    },
    [appendLog, applyConfigToForm]
  );

  const syncFormToLocalModel = React.useCallback((port: number) => {
    const targetUrl = `http://127.0.0.1:${port}/v1`;
    setSelectedProviderId(LOCAL_PROVIDER_ID);
    setBaseUrl(targetUrl);
    setModel(LOCAL_MODEL_ID);
    setModelOptions([{ id: LOCAL_MODEL_ID, label: '本机托管' }]);
    setLiveModelsLoaded(false);
    setModelFetchStatus('');
    setDraftKey(EMPTY_KEY);
    // 后端保存本机网关地址时会自动忽略密钥；这里绝不能把 clearKey 置 true，否则用户切回云端 API 保存时会永久删除已加密的云端 Key。
    setClearKey(false);
    setLastTestResult(null);
  }, []);

  // 仅当已加载具体游戏目录时才将表单改动视为“未保存配置”
  const apiDirty = React.useMemo(() => {
    if (!loadedRoot || !savedConfig) return false;
    return (
      baseUrl !== savedConfig.base_url ||
      (selectedProviderId === MAGPIE_PROVIDER_ID) !== savedConfig.use_magpie ||
      model !== savedConfig.model ||
      newApiKey.trim().length > 0 ||
      clearKey
    );
  }, [baseUrl, clearKey, loadedRoot, model, newApiKey, savedConfig, selectedProviderId]);

  const advancedDirty = React.useMemo(() => {
    if (!loadedRoot || !savedConfig) return false;
    return !paramsEqual(params, savedConfig.params);
  }, [loadedRoot, params, savedConfig]);

  const anyConfigDirty = apiDirty || advancedDirty;

  const handleDiscardApiChanges = React.useCallback(() => {
    if (!savedConfig) return;
    const usesLocal = !savedConfig.use_magpie && isLocalGatewayUrl(savedConfig.base_url, localPort);
    const matched = usesLocal ? null : findProviderByUrl(catalog, savedConfig.base_url);
    setSelectedProviderId(savedConfig.use_magpie ? MAGPIE_PROVIDER_ID : usesLocal ? LOCAL_PROVIDER_ID : matched?.id ?? 'custom');
    setBaseUrl(savedConfig.base_url);
    setModel(savedConfig.model);
    if (!liveModelsLoaded) {
      setModelOptions(
        usesLocal
          ? [{ id: LOCAL_MODEL_ID, label: '本机托管' }]
          : matched
            ? matched.models
            : []
      );
    }
    setDraftKey(EMPTY_KEY);
    setClearKey(false);
    setLastTestResult(null);
    pushToast('已还原未保存的 API 改动', 'info');
  }, [catalog, liveModelsLoaded, localPort, pushToast, savedConfig]);

  const handleDiscardAdvancedChanges = React.useCallback(() => {
    if (!savedConfig) return;
    setParams(savedConfig.params);
    pushToast('已还原未保存的高级设置改动', 'info');
  }, [pushToast, savedConfig]);

  // 启动初始化 + 后台静默刷新模型清单 + 监听更新进度、本地模型事件和系统深浅色变化
  React.useEffect(() => {
    let mounted = true;
    let unlistenProgress: (() => void) | undefined;
    let unlistenLocalStatus: (() => void) | undefined;
    let unlistenLocalDownload: (() => void) | undefined;
    let unlistenPretranslateBatch: (() => void) | undefined;

    const finishStartup = () => {
      if (!mounted) return;
      busyRef.current = false;
      setInitializing(false);
      // 等待两帧确保主题样式应用完毕后再显示窗口，杜绝深色启动白屏闪屏。
      requestAnimationFrame(() => {
        requestAnimationFrame(() => {
          if (mounted) void api.windowReady();
        });
      });
    };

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
        setLocalSnapshot(data.local_snapshot);
        applyConfigToForm(data.config, data.catalog, data.local_snapshot.settings.port);

        const lastRoot = data.games_history.at(-1);
        if (lastRoot) {
          try {
            const loaded = await api.loadGame(lastRoot);
            if (mounted) {
              applyLoadedGame(loaded, data.catalog, { portForLocal: data.local_snapshot.settings.port });
            }
          } catch (err) {
            if (mounted) appendLog(`无法恢复上次选择的游戏：${errorMessage(err)}`, 'error');
          }
        }
        if (!mounted) return;
        finishStartup();

        // 后台静默刷新模型清单（24h 冷却，失败不打扰用户）。
        try {
          const refreshed = await api.refreshCatalog(false);
          if (mounted && refreshed.updated && refreshed.catalog) {
            const nextCat = refreshed.catalog;
            setCatalog(nextCat);
            const port = data.local_snapshot.settings.port;
            setBaseUrl((curUrl) => {
              const usesLocal = isLocalGatewayUrl(curUrl, port);
              const matched = usesLocal ? null : findProviderByUrl(nextCat, curUrl);
              setSelectedProviderId((current) => current === MAGPIE_PROVIDER_ID
                ? current
                : usesLocal ? LOCAL_PROVIDER_ID : matched?.id ?? 'custom');
              setLiveModelsLoaded((isLive) => {
                if (!isLive && !usesLocal) {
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
        if (mounted) appendLog(errorMessage(err), 'error');
        finishStartup();
      }
    };

    void init();

    let snapshotInFlight = false;
    let snapshotPending = false;
    const scheduleLocalSnapshotRefresh = () => {
      if (snapshotInFlight) {
        snapshotPending = true;
        return;
      }
      snapshotInFlight = true;
      void api
        .localGetSnapshot()
        .then((snap) => {
          if (mounted) setLocalSnapshot(snap);
        })
        .catch(() => {})
        .finally(() => {
          snapshotInFlight = false;
          if (mounted && snapshotPending) {
            snapshotPending = false;
            scheduleLocalSnapshotRefresh();
          }
        });
    };

    listen<UpdateProgress>('update-progress', (event) => {
      if (mounted) setUpdateProgress(event.payload);
    })
      .then((fn) => {
        if (!mounted) fn();
        else unlistenProgress = fn;
      })
      .catch(() => {});

    listen<LocalRuntimeSnapshot>('local-status', (event) => {
      if (!mounted) return;
      setLocalSnapshot((prev) => (prev ? { ...prev, engine: event.payload } : prev));
      // 串行节流拉取最新日志与状态，避免高频事件堆积无序磁盘 I/O。
      scheduleLocalSnapshotRefresh();
    })
      .then((fn) => {
        if (!mounted) fn();
        else unlistenLocalStatus = fn;
      })
      .catch(() => {});

    listen<LocalDownloadProgress>('local-download-progress', (event) => {
      if (mounted) setLocalDownloadProgress(event.payload);
    })
      .then((fn) => {
        if (!mounted) fn();
        else unlistenLocalDownload = fn;
      })
      .catch(() => {});

    listen<PretranslateBatchProgress>('pretranslate-batch-progress', (event) => {
      if (mounted) setPretranslateBatchProgress(event.payload);
    })
      .then((fn) => {
        if (!mounted) fn();
        else unlistenPretranslateBatch = fn;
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
      unlistenLocalStatus?.();
      unlistenLocalDownload?.();
      unlistenPretranslateBatch?.();
      media.removeEventListener('change', onSystemThemeChange);
    };
  }, [appendLog, applyConfigToForm, applyLoadedGame, applyThemeClass]);

  const closePendingRef = React.useRef(false);
  const handleCloseRequest = React.useEffectEvent(async () => {
    if (closePendingRef.current) return;
    if (busy) {
      pushToast(CLOSE_BLOCKED_MESSAGE, 'warning');
      return;
    }
    // 系统快捷键也能请求关闭，避免用退出提示覆盖正在等待回应的弹窗。
    if (modal) return;

    closePendingRef.current = true;
    try {
      // 开启本地模型托管时点关闭直接缩入托盘，不丢失窗口内未保存的编辑态；
      // 仅在真正退出（未开启本地模型）时提醒未保存更改。
      if (!localEnabled && anyConfigDirty) {
        const { confirmed } = await showNotice({
          mode: 'confirm',
          tone: 'info',
          title: '有未保存的配置更改',
          body: '当前游戏的模型 API 或高级设置尚未保存，确认放弃这些更改并退出管理器？',
          confirmText: '放弃并退出',
          cancelText: '继续编辑',
        });
        if (!confirmed) return;
      }
      const res = await api.finishWindowClose();
      if (res.minimized_to_tray) {
        if (res.show_tray_hint) {
          setLocalSnapshot((prev) =>
            prev ? { ...prev, settings: { ...prev.settings, tray_hint_shown: true } } : prev
          );
          appendLog('本地模型已开启，管理器已隐藏至系统托盘（右键托盘图标可完全退出）。');
        }
        return;
      }
      if (!res.closed) {
        pushToast(CLOSE_BLOCKED_MESSAGE, 'warning');
      }
    } catch (err) {
      pushToast(`关闭窗口失败：${errorMessage(err)}`, 'error');
    } finally {
      closePendingRef.current = false;
    }
  });

  React.useEffect(() => {
    const win = getCurrentWindow();
    let disposed = false;
    let unlisten: (() => void) | undefined;
    win
      .onCloseRequested((event) => {
        // 阻止 Tauri 前端自动销毁窗口，最终关闭由 Rust 再检查一次任务状态。
        event.preventDefault();
        if (!disposed) void handleCloseRequest();
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {});

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  const runTask = React.useCallback(
    async (task: BusyTask, work: () => Promise<void>) => {
      if (busyRef.current || closePendingRef.current) return;
      busyRef.current = true;
      setBusyTask(task);
      try {
        await api.setBusy(true);
        await work();
      } catch (err) {
        const message = errorMessage(err);
        if (message === CANCELLED_ERR_MSG || message.startsWith('已取消下载')) {
          appendLog(message, 'info');
          pushToast(message.startsWith('已取消下载') ? '已取消下载（保留续传进度）' : '已取消请求', 'info');
          return;
        }
        appendLog(message, 'error');
        await showNotice({
          mode: 'alert',
          tone: 'error',
          title: '操作未完成',
          body: message,
        });
      } finally {
        busyRef.current = false;
        setBusyTask(null);
        setUpdateProgress(null);
        setLocalDownloadProgress(null);
        void api.setBusy(false);
      }
    },
    [appendLog, pushToast, showNotice]
  );

  const handleCancelNetwork = React.useCallback(() => {
    void api.cancelNetworkTask();
  }, []);

  const buildFormInput = React.useCallback(
    (overrideRoot?: string): ConfigFormInput => ({
      root: overrideRoot ?? (loadedRoot || gameRoot),
      base_url: baseUrl,
      use_magpie: selectedProviderId === MAGPIE_PROVIDER_ID,
      model,
      new_api_key: draftKey,
      clear_key: clearKey,
      ...params,
    }),
    [baseUrl, clearKey, draftKey, gameRoot, loadedRoot, model, params, selectedProviderId]
  );

  const confirmDiscardIfDirty = React.useCallback(async (operation: string): Promise<boolean> => {
    if (!anyConfigDirty) return true;
    const { confirmed } = await showNotice({
      mode: 'confirm',
      tone: 'info',
      title: '放弃未保存更改？',
      body: `${operation}会覆盖当前尚未保存的模型 API 和高级设置。是否放弃这些修改？`,
      confirmText: '放弃修改并继续',
      cancelText: '取消',
    });
    return confirmed;
  }, [anyConfigDirty, showNotice]);

  const handleLoadGame = React.useCallback(
    async (overrideRoot?: string) => {
      if (!(await confirmDiscardIfDirty('读取游戏配置'))) return false;
      const target = overrideRoot ?? gameRoot;
      const loaded = await api.loadGame(target);
      applyLoadedGame(loaded, catalog);
      return true;
    },
    [applyLoadedGame, catalog, confirmDiscardIfDirty, gameRoot]
  );

  const handleReloadOrSelectGame = (overrideRoot?: string) => {
    void runTask('load-game', async () => {
      if (!(await handleLoadGame(overrideRoot))) return;
      pushToast('已读取游戏状态与配置', 'success');
    });
  };

  const handleBrowseGame = () => {
    void runTask('browse-game', async () => {
      const picked = await openDialog({
        directory: true,
        multiple: false,
        title: "选择 Ren'Py 游戏根目录",
      });
      if (typeof picked === 'string' && picked) {
        if (!(await handleLoadGame(picked))) return;
        pushToast('已加载所选游戏目录', 'success');
      }
    });
  };

  const handleBrowseCustomPack = () => {
    void runTask('browse-pack', async () => {
      const picked = await openDialog({
        directory: true,
        multiple: false,
        title: '选择自定义汉化包文件夹（包含 JSONL，可含子目录）',
      });
      if (typeof picked === 'string' && picked) {
        const valid = await api.validateTranslationDir(picked);
        setCustomPackDir(valid);
        pushToast('自定义汉化包目录已就绪', 'success');
      }
    });
  };

  const handleBrowseCustomFont = () => {
    void runTask('browse-font', async () => {
      const picked = await openDialog({
        directory: false,
        multiple: false,
        title: '选择本地中文字体文件（.ttf / .otf / .ttc）',
        filters: [{ name: '字体文件', extensions: ['ttf', 'otf', 'ttc'] }],
      });
      if (typeof picked === 'string' && picked) {
        const valid = await api.validateFontFile(picked, loadedRoot || gameRoot);
        setFontPreset(CUSTOM_FONT_PRESET);
        setCustomFontPath(valid);
        appendLog(`已选择本地字体：${valid}`, 'success');
        pushToast('本地字体已就绪，点击安装即可写入游戏配置', 'success');
      }
    });
  };

  const handleRemoveHistoryGame = (targetPath: string) => {
    void api
      .removeGameHistory(targetPath)
      .then((next) => {
        setGamesHistory(next);
        pushToast('已从历史目录中移除', 'info');
      })
      .catch((err) => appendLog(errorMessage(err), 'error'));
  };

  const chunkDetailSeqRef = React.useRef(0);
  const chunkSizeSeqRef = React.useRef(0);

  const refreshPretranslateChunkDetail = React.useCallback(
    async (root: string, chunkIdx: number, session: PretranslateSessionView | null) => {
      const seq = ++chunkDetailSeqRef.current;
      if (!root || !session?.exists || session.chunks.length === 0) {
        setPretranslateChunkDetail(null);
        return;
      }
      const safeIdx = Math.min(chunkIdx, session.chunks.length - 1);
      if (safeIdx !== chunkIdx) {
        setPretranslateChunkIndex(safeIdx);
      }
      try {
        const detail = await api.pretranslateGetChunkDetail(root, safeIdx);
        if (chunkDetailSeqRef.current === seq) {
          setPretranslateChunkDetail(detail);
        }
      } catch {
        if (chunkDetailSeqRef.current === seq) {
          setPretranslateChunkDetail(null);
        }
      }
    },
    []
  );

  const refreshPretranslateSessionForCurrentGame = React.useCallback(
    async (root: string) => {
      if (!root) return;
      try {
        const session = await api.pretranslateGetSession(root);
        setPretranslateSession(session);
        if (pretranslateSession?.game_root === session.game_root &&
            JSON.stringify(pretranslateSession.protected_names) !== JSON.stringify(session.protected_names)) {
          setPretranslatePreview((prev) => prev && refreshPreviewNames(prev, session.protected_names));
          await refreshPretranslateChunkDetail(root, pretranslateChunkIndex, session);
        }
      } catch {
        // 游戏配置已成功保存，暂时读不到分片时保留正在编辑的预览。
      }
    },
    [pretranslateSession, pretranslateChunkIndex, refreshPretranslateChunkDetail]
  );

  React.useEffect(() => {
    let active = true;
    setPretranslateImportText('');
    setPretranslatePreview(null);
    setPretranslateBatchProgress(null);
    setPretranslateLastPack(null);
    setPretranslateChunkIndex(0);
    setPretranslateChunkDetail(null);
    if (!loadedRoot) {
      setPretranslateSession(null);
      return;
    }
    void api
      .pretranslateGetSession(loadedRoot)
      .then((session) => {
        if (!active) return;
        setPretranslateSession(session);
        if (session.exists && session.chunks.length > 0) {
          void api
            .pretranslateGetChunkDetail(loadedRoot, 0)
            .then((detail) => {
              if (active) setPretranslateChunkDetail(detail);
            })
            .catch(() => {});
        }
      })
      .catch(() => {
        if (active) setPretranslateSession(null);
      });
    return () => {
      active = false;
    };
  }, [loadedRoot]);

  const useExternalLlama = React.useCallback(
    async (picked: string) => {
      const snap = await api.localUseExternalLlama(picked);
      setLocalSnapshot(snap);
      const rt = snap.runtime;
      const msg = `已接入本机 llama.cpp（${rt.backend.toUpperCase()}${
        rt.version && rt.version !== '已有 llama.cpp' ? ` · ${rt.version}` : ''
      }）：${rt.server_path}`;
      appendLog(msg, 'success');
      pushToast('已接入已有 llama.cpp，并自动识别加速后端', 'success');
    },
    [appendLog, pushToast]
  );

  const useExternalEngine = React.useCallback(
    async (engine: LocalEngineKind, picked: string, pythonPath?: string | null) => {
      const snap = await api.localUseExternalEngine(engine, picked, pythonPath);
      setLocalSnapshot(snap);
      const label = engine === 'basalt' ? 'Basalt' : engine === 'strata' ? 'Strata' : 'llama.cpp';
      const rt = snap.runtime;
      if (!rt.python_ready && (engine === 'basalt' || engine === 'strata')) {
        appendLog(`已记录本机 ${label} 路径，但 Python 环境未就绪：${rt.python_note}`, 'error');
        pushToast(`已接入 ${label}，但请检查 Python 环境（见下方日志）`, 'warning');
      } else {
        appendLog(`已接入本机 ${label}：${rt.server_path}`, 'success');
        pushToast(`已接入本机 ${label}`, 'success');
      }
    },
    [appendLog, pushToast]
  );

  const handleDroppedPaths = React.useCallback(
    (paths: string[]) => {
      if (paths.length === 0 || busyRef.current) return;
      const firstPath = paths[0];
      // 在「预译文」页直接拖入 .json / .txt / .jsonl 文件时：
      // 若已有待译队列则解析为译文结果；若为纯 .rpyc 空队列则导入为外部原文清单，避免静默无界面展示。
      if (
        activePage === 'pretranslate' &&
        loadedRoot &&
        pretranslateSession?.exists &&
        /\.(?:json|txt|jsonl)$/i.test(firstPath)
      ) {
        if (pretranslateSession.total_items > 0) {
          void runTask('pretranslate-parse', async () => {
            const preview = await api.pretranslatePreviewImportFile(
              loadedRoot,
              pretranslateChunkIndex,
              firstPath
            );
            setPretranslatePreview(preview);
            const msg = `已解析拖入文件（${preview.detected_format}）：有效 ${preview.valid_count} 条${
              preview.missing_indices.length > 0
                ? `，缺失 ${preview.missing_indices.length} 条`
                : ''
            }。`;
            appendLog(msg, 'success');
            pushToast(msg, preview.warning_count > 0 ? 'warning' : 'success');
          });
          return;
        }
        if (/\.(?:txt|jsonl)$/i.test(firstPath)) {
          void runTask('pretranslate-import-queue', async () => {
            const session = await api.pretranslateImportQueueFile(
              loadedRoot,
              firstPath,
              pretranslateSession.chunk_size || 120
            );
            setPretranslateSession(session);
            setPretranslateChunkIndex(0);
            setPretranslatePreview(null);
            await refreshPretranslateChunkDetail(loadedRoot, 0, session);
            const msg = `已将拖入文件导入为待译队列（${session.total_items} 条，共 ${session.chunks.length} 片）。`;
            appendLog(msg, 'success');
            pushToast(msg, 'success');
          });
          return;
        }
      }

      void runTask('inspect-drop', async () => {
        const item = await api.inspectDroppedPath(firstPath);
        if (item.kind === 'game_root') {
          if (!(await handleLoadGame(item.root))) return;
          setActivePage('games');
          pushToast('已加载拖入的游戏目录', 'success');
        } else if (item.kind === 'font_file') {
          setFontPreset(CUSTOM_FONT_PRESET);
          setCustomFontPath(item.path);
          setActivePage('games');
          appendLog(`已拖入自定义字体：${item.path}`, 'success');
          pushToast(`已选择自定义字体：${item.path}`, 'success');
        } else if (item.kind === 'gguf_model') {
          const snap = await api.localImportModel(item.path, 'gguf', true);
          setLocalSnapshot(snap);
          syncFormToLocalModel(snap.settings.port);
          setActivePage('local');
          appendLog(`已拖入本地 GGUF 模型：${item.path}`, 'success');
          pushToast('已导入本地 GGUF 模型并设为当前模型', 'success');
        } else if (item.kind === 'basalt_model') {
          const snap = await api.localImportModel(item.path, 'basalt_pack', true);
          setLocalSnapshot(snap);
          syncFormToLocalModel(snap.settings.port);
          setActivePage('local');
          appendLog(`已拖入 Basalt 模型包：${item.path}`, 'success');
          pushToast('已导入 .basalt 模型包并切换至 Basalt 引擎', 'success');
        } else if (item.kind === 'basalt_config') {
          const snap = await api.localImportModel(item.path, 'basalt_config', true);
          setLocalSnapshot(snap);
          syncFormToLocalModel(snap.settings.port);
          setActivePage('local');
          appendLog(`已拖入 Basalt 配置文件：${item.path}`, 'success');
          pushToast('已导入 basalt_config.json 并切换至 Basalt 引擎', 'success');
        } else if (item.kind === 'strata_profile') {
          const snap = await api.localImportModel(item.path, 'strata_profile', true);
          setLocalSnapshot(snap);
          syncFormToLocalModel(snap.settings.port);
          setActivePage('local');
          appendLog(`已拖入 Strata Profile：${item.path}`, 'success');
          pushToast('已导入 Strata Profile 并切换至 Strata 引擎', 'success');
        } else if (item.kind === 'llama_cpp') {
          await useExternalLlama(item.path);
          setActivePage('local');
        } else if (item.kind === 'basalt_engine') {
          await useExternalEngine('basalt', item.path);
          setActivePage('local');
        } else if (item.kind === 'strata_engine') {
          await useExternalEngine('strata', item.path);
          setActivePage('local');
        } else if (item.kind === 'translation_pack') {
          const valid = await api.validateTranslationDir(item.directory);
          setPackIndex(2);
          setCustomPackDir(valid);
          setActivePage('games');
          appendLog(`已拖入自定义汉化包目录：${valid}`, 'success');
          pushToast('已载入自定义汉化包文件夹，点击安装即可导入', 'success');
        }
      });
    },
    [
      activePage,
      appendLog,
      handleLoadGame,
      loadedRoot,
      pretranslateChunkIndex,
      pretranslateSession?.chunk_size,
      pretranslateSession?.exists,
      pretranslateSession?.total_items,
      pushToast,
      refreshPretranslateChunkDetail,
      runTask,
      syncFormToLocalModel,
      useExternalEngine,
      useExternalLlama,
    ]
  );

  const dropHandlerRef = React.useRef(handleDroppedPaths);
  dropHandlerRef.current = handleDroppedPaths;

  React.useEffect(() => {
    const win = getCurrentWindow();
    let disposed = false;
    let unlisten: (() => void) | undefined;
    win
      .onDragDropEvent((event) => {
        if (disposed) return;
        const payload = event.payload;
        if (payload.type === 'enter') {
          setIsDraggingFile(true);
        } else if (payload.type === 'leave') {
          setIsDraggingFile(false);
        } else if (payload.type === 'drop') {
          setIsDraggingFile(false);
          dropHandlerRef.current(payload.paths);
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {});

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  const handleInstall = () => {
    void runTask('install', async () => {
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

      if (fontPreset === CUSTOM_FONT_PRESET && !customFontPath.trim()) {
        throw new Error('请先选择本地字体文件（.ttf / .otf / .ttc），或切换回系统预设字体。');
      }

      appendLog('正在校验资源并安装…');
      let result;
      try {
        result = await api.installMod({
          form: buildFormInput(),
          pack_index: packIndex,
          custom_pack_directory: validatedCustomDir,
          font_preset: fontPreset,
          custom_font_path: fontPreset === CUSTOM_FONT_PRESET ? customFontPath : '',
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

      applyLoadedGame(result.loaded, catalog);
      await refreshPretranslateSessionForCurrentGame(result.loaded.root);
      const imported =
        result.imported_count > 0
          ? `已导入 ${result.imported_count} 条译文。`
          : '模组文件已更新。';
      appendLog(`汉化成功。${imported}`, 'success');

      if (noticeInstallSuccess) {
        const usesMagpie = result.loaded.config.use_magpie;
        const usesLocal = !usesMagpie && isLocalGatewayUrl(result.loaded.config.base_url, localPort);
        const { neverAgain } = await showNotice({
          mode: 'alert',
          tone: 'success',
          title: '汉化成功！',
          body: `${imported}\n请重新启动游戏后生效。`,
          tip: usesMagpie && result.loaded.config.model
            ? '实时翻译需要保持 Magpie 网关运行。你可以关闭汉化管理器。'
            : usesLocal
            ? '当前游戏使用本机模型翻译，玩游戏时请保持本管理器在系统托盘运行（退出游戏后将自动释放显存）。'
            : '游戏运行时无需打开本管理器，它只在安装、升级或修复汉化时使用。',
          showNeverAgain: true,
        });
        if (neverAgain) {
          setNoticeInstallSuccess(false);
          await api.setInstallSuccessNotice(false);
        }
      } else {
        pushToast(`汉化成功！${imported}请重启游戏生效`, 'success');
      }
    });
  };

  const handleUninstall = () => {
    void runTask('uninstall', async () => {
      const { confirmed, neverAgain: purgeAll } = await showNotice({
        mode: 'confirm',
        tone: 'danger',
        title: '卸载汉化',
        body: '确认从当前游戏卸载汉化模组？原始游戏文件与游戏存档不会修改，操作前会自动备份。',
        checkboxLabel:
          '同时删除 game/live_translator 内全部文件（含配置、缓存、译文及自行存放的文件）',
        checkboxWarning:
          '勾选后将一并清理已保存的 API 密钥配置、运行时缓存、预译文及您放入 live_translator 的所有文件（清理前仍会生成备份快照）。',
        confirmText: '确认卸载',
      });
      if (!confirmed) return;

      if (purgeAll && !(await confirmDiscardIfDirty('卸载并清除游戏数据'))) return;
      const loaded = await api.uninstallMod(gameRoot, purgeAll);
      applyLoadedGame(loaded, catalog, { refreshConfig: purgeAll });
      appendLog('汉化已卸载，原始游戏文件和存档未修改。', 'success');
      pushToast('汉化已卸载', 'success');
    });
  };

  const handleSaveConfig = () => {
    void runTask('save-config', async () => {
      const updated = await api.saveConfig(buildFormInput());
      applyConfigToForm(updated, catalog);
      if (loadedRoot) {
        void api
          .getCacheStats(loadedRoot)
          .then(setCacheStats)
          .catch(() => {});
        await refreshPretranslateSessionForCurrentGame(loadedRoot);
      }
      appendLog('配置已保存，请重新启动游戏生效。', 'success');
      pushToast('配置已保存，重启游戏后生效', 'success');
    });
  };

  const changeApiAddress = (address: string) => {
    if (address !== baseUrl) setDraftKey(EMPTY_KEY);
    setBaseUrl(address);
  };

  const handleSelectProvider = (providerId: string) => {
    if (providerId === LOCAL_PROVIDER_ID) {
      syncFormToLocalModel(localPort);
      setActivePage('local');
      pushToast('已切换为使用本机模型，请在此页完成配置', 'info');
      return;
    }
    setSelectedProviderId(providerId);
    setClearKey(false);
    const provider = catalog.items.find((p) => p.id === providerId);
    setLiveModelsLoaded(false);
    setModelFetchStatus('');
    setLastTestResult(null);
    if (providerId === MAGPIE_PROVIDER_ID) {
      changeApiAddress(MAGPIE_BASE_URL);
      setModel('');
      setModelOptions([]);
      return;
    }
    if (!provider || !provider.url) {
      setModelOptions([]);
      return;
    }
    changeApiAddress(provider.url);
    setModel(provider.model);
    setModelOptions(provider.models);
  };

  // ─── 本地模型托管交互 ────────────────────────────────────────────────────────

  const handleSaveLocalSettings = (next: LocalModelSettings, syncGameMode = false) => {
    void runTask('local-save', async () => {
      const prevPort = localPort;
      const snap = await api.localSaveSettings(next);
      setLocalSnapshot(snap);
      const currentlyUsingLocal =
        selectedProviderId === LOCAL_PROVIDER_ID ||
        (selectedProviderId !== MAGPIE_PROVIDER_ID && isLocalGatewayUrl(baseUrl, prevPort));
      if (syncGameMode) {
        syncFormToLocalModel(snap.settings.port);
      } else if (currentlyUsingLocal && snap.settings.port !== prevPort) {
        setBaseUrl(`http://127.0.0.1:${snap.settings.port}/v1`);
      }
      const msg = next.enabled
        ? '本地模型设置已保存（关闭窗口将自动进入托盘）。'
        : '本地模型托管已关闭，显存与内存已释放。';
      appendLog(msg, 'success');
      pushToast(msg, 'success');
    });
  };

  const handleApplyLocalToCurrentGame = () => {
    if (!loadedRoot || !localSnapshot) return;
    void runTask('save-config', async () => {
      let currentSnap = localSnapshot;
      if (!currentSnap.settings.enabled) {
        currentSnap = await api.localSaveSettings({
          ...currentSnap.settings,
          enabled: true,
        });
        setLocalSnapshot(currentSnap);
      }
      const localUrl = `http://127.0.0.1:${currentSnap.settings.port}/v1`;
      const updated = await api.saveConfig({
        ...buildFormInput(loadedRoot),
        base_url: localUrl,
        use_magpie: false,
        model: LOCAL_MODEL_ID,
        new_api_key: EMPTY_KEY,
        clear_key: true,
      });
      applyConfigToForm(updated, catalog, currentSnap.settings.port);
      await refreshPretranslateSessionForCurrentGame(loadedRoot);
      appendLog('已将当前游戏切换为使用本机模型并保存配置，重启游戏生效。', 'success');
      pushToast('已应用本机模型到当前游戏并保存', 'success');
    });
  };

  const handleLocalDetectHardware = () => {
    void runTask('local-detect', async () => {
      const snap = await api.localDetectHardware();
      setLocalSnapshot(snap);
      appendLog(snap.recommendation.summary, 'info');
      pushToast('硬件检测已更新', 'success');
    });
  };

  const handleLocalRefreshCatalog = () => {
    void runTask('local-refresh-catalog', async () => {
      const res = await api.localRefreshCatalog(true);
      const snap = await api.localGetSnapshot();
      setLocalSnapshot(snap);
      appendLog(res.message, 'success');
      pushToast(res.message, res.updated ? 'success' : 'info');
    });
  };

  const handleLocalDownloadRuntime = (backend: RuntimeBackend) => {
    void runTask('local-download-runtime', async () => {
      appendLog(`开始下载 llama.cpp 推理引擎（${backend}）…`);
      try {
        const snap = await api.localDownloadRuntime(backend);
        setLocalSnapshot(snap);
        appendLog(`推理引擎已就绪（${snap.runtime.version}）。`, 'success');
        pushToast('推理引擎下载完成', 'success');
      } catch (err) {
        // 取消或失败后仍刷新快照，确保已下载的 .part 续传状态立即同步到界面。
        void api.localGetSnapshot().then(setLocalSnapshot).catch(() => {});
        throw err;
      }
    });
  };

  const handleBrowseLlamaDir = () => {
    void runTask('local-external-llama', async () => {
      const picked = await openDialog({
        directory: true,
        multiple: false,
        title: '选择已有 llama.cpp 所在文件夹（含 llama-server.exe）',
      });
      if (typeof picked === 'string' && picked) await useExternalLlama(picked);
    });
  };

  const handleBrowseLlamaExe = () => {
    void runTask('local-external-llama', async () => {
      const picked = await openDialog({
        directory: false,
        multiple: false,
        title: '选择已有 llama-server.exe',
        filters: [{ name: '可执行文件', extensions: ['exe'] }],
      });
      if (typeof picked === 'string' && picked) await useExternalLlama(picked);
    });
  };

  const handleApplyLlamaPath = (rawPath: string) => {
    const trimmed = rawPath.trim();
    if (!trimmed) return;
    void runTask('local-external-llama', async () => {
      await useExternalLlama(trimmed);
    });
  };

  const handleClearExternalLlama = () => {
    void runTask('local-external-llama', async () => {
      const snap = await api.localClearExternalLlama();
      setLocalSnapshot(snap);
      appendLog('已改用软件托管的推理引擎。', 'info');
      pushToast('已改用托管引擎', 'info');
    });
  };

  const handleBrowseEngineDir = (engine: LocalEngineKind) => {
    const title =
      engine === 'basalt'
        ? '选择本机 Basalt 根目录（含 bin\\basalt.exe 与 serve）'
        : '选择本机 Strata 根目录（含 terminal\\serve\\server.py）';
    void runTask('local-external-engine', async () => {
      const picked = await openDialog({ directory: true, multiple: false, title });
      if (typeof picked === 'string' && picked) {
        await useExternalEngine(engine, picked);
      }
    });
  };

  const handleBrowseBasaltExe = () => {
    void runTask('local-external-engine', async () => {
      const picked = await openDialog({
        directory: false,
        multiple: false,
        title: '选择本机 basalt.exe',
        filters: [{ name: '可执行文件', extensions: ['exe'] }],
      });
      if (typeof picked === 'string' && picked) {
        await useExternalEngine('basalt', picked);
      }
    });
  };

  const handleBrowseEnginePython = (engine: LocalEngineKind) => {
    if (!localSnapshot) return;
    void runTask('local-external-engine', async () => {
      const picked = await openDialog({
        directory: false,
        multiple: false,
        title: `选择 ${engine === 'basalt' ? 'Basalt' : 'Strata'} 使用的 python.exe`,
        filters: [{ name: 'Python 可执行文件', extensions: ['exe'] }],
      });
      if (typeof picked === 'string' && picked) {
        const currentPath =
          engine === 'basalt'
            ? localSnapshot.settings.basalt_server_path
            : localSnapshot.settings.strata_server_path;
        if (currentPath.trim()) {
          await useExternalEngine(engine, currentPath, picked);
        } else {
          const next =
            engine === 'basalt'
              ? { ...localSnapshot.settings, basalt_python_path: picked }
              : { ...localSnapshot.settings, strata_python_path: picked };
          const snap = await api.localSaveSettings(next);
          setLocalSnapshot(snap);
          pushToast('已保存 Python 路径', 'success');
        }
      }
    });
  };

  const handleApplyExternalEngine = (
    engine: LocalEngineKind,
    rawPath: string,
    pythonPath?: string | null
  ) => {
    const trimmed = rawPath.trim();
    if (!trimmed) return;
    void runTask('local-external-engine', async () => {
      await useExternalEngine(engine, trimmed, pythonPath);
    });
  };

  const handleClearExternalEngine = (engine: LocalEngineKind) => {
    void runTask('local-external-engine', async () => {
      const snap = await api.localClearExternalEngine(engine);
      setLocalSnapshot(snap);
      const label = engine === 'basalt' ? 'Basalt' : engine === 'strata' ? 'Strata' : 'llama.cpp';
      appendLog(`已清除 ${label} 路径配置。`, 'info');
      pushToast(`已清除 ${label} 路径`, 'info');
    });
  };

  const handleAutoDetectEngine = (engine: LocalEngineKind) => {
    void runTask('local-detect-engine', async () => {
      const res = await api.localAutoDetectEngine(engine);
      setLocalSnapshot(res.snapshot);
      appendLog(res.message, res.found ? 'success' : 'info');
      pushToast(res.message, res.found ? 'success' : 'info');
    });
  };

  const handleImportModelByKind = (kind: 'basalt_pack' | 'basalt_config' | 'strata_profile') => {
    void runTask('local-import-model', async () => {
      const dialogConfig =
        kind === 'basalt_pack'
          ? {
              title: '选择已有 .basalt 模型包（仅记录路径，不复制大文件）',
              filters: [{ name: 'Basalt 模型包', extensions: ['basalt'] }],
            }
          : kind === 'basalt_config'
            ? {
                title: '选择已有 basalt_config.json（仅读取配置，不修改原文件）',
                filters: [{ name: 'Basalt 配置文件', extensions: ['json'] }],
              }
            : {
                title: '选择已有 Strata Profile（strata-*.json）',
                filters: [{ name: 'Strata Profile JSON', extensions: ['json'] }],
              };
      const picked = await openDialog({
        directory: false,
        multiple: false,
        title: dialogConfig.title,
        filters: dialogConfig.filters,
      });
      if (typeof picked === 'string' && picked) {
        const snap = await api.localImportModel(picked, kind, true);
        setLocalSnapshot(snap);
        syncFormToLocalModel(snap.settings.port);
        appendLog(`已导入并设为当前模型：${picked}`, 'success');
        pushToast('已导入模型路径并同步切换为本机模型', 'success');
      }
    });
  };

  const handleBrowseModelsDir = () => {
    if (!localSnapshot) return;
    void runTask('local-save', async () => {
      const picked = await openDialog({
        directory: true,
        multiple: false,
        title: '选择本地模型下载与存放目录',
      });
      if (typeof picked === 'string' && picked) {
        const snap = await api.localSaveSettings({
          ...localSnapshot.settings,
          models_dir: picked,
        });
        setLocalSnapshot(snap);
        appendLog(`本地模型存放目录已更改为：${picked}`, 'success');
        pushToast('已更新模型存放目录', 'success');
      }
    });
  };

  const handleLocalDownloadModel = (modelId: string) => {
    void runTask('local-download-model', async () => {
      appendLog(`开始下载本地模型（${modelId}）…`);
      try {
        const snap = await api.localDownloadModel(modelId);
        setLocalSnapshot(snap);
        if (snap.settings.active_model_id === modelId) {
          syncFormToLocalModel(snap.settings.port);
        }
        appendLog('本地模型下载并校验完成。', 'success');
        pushToast('模型下载完成', 'success');
      } catch (err) {
        // 取消或中断时立即刷新快照以显示 .part 体积与「继续下载」按钮。
        void api.localGetSnapshot().then(setLocalSnapshot).catch(() => {});
        throw err;
      }
    });
  };

  const handleLocalCancelDownload = () => {
    void api.localCancelDownload();
  };

  const handleLocalImportGguf = () => {
    void runTask('local-import-gguf', async () => {
      const picked = await openDialog({
        directory: false,
        multiple: false,
        title: '选择已有 GGUF 模型文件（不复制文件，仅记录路径）',
        filters: [
          { name: 'GGUF 模型', extensions: ['gguf'] },
          { name: '所有文件（兼容 Ollama blob）', extensions: ['*'] },
        ],
      });
      if (typeof picked === 'string' && picked) {
        const snap = await api.localImportGguf(picked, true);
        setLocalSnapshot(snap);
        syncFormToLocalModel(snap.settings.port);
        appendLog(`已导入已有 GGUF 模型并设为当前模型：${picked}`, 'success');
        pushToast('已导入模型路径并同步切换为本机模型', 'success');
      }
    });
  };

  const handleLocalScanExisting = () => {
    const activeEngine = localSnapshot?.settings.engine ?? 'llama_cpp';
    void runTask('local-scan', async () => {
      const res = await api.localScanExistingModels();
      setLocalSnapshot(res.snapshot);
      const label =
        activeEngine === 'basalt'
          ? 'Basalt 模型/配置'
          : activeEngine === 'strata'
            ? 'Strata Profile'
            : 'GGUF 模型';
      const emptyHint =
        activeEngine === 'basalt'
          ? '未在 Basalt 目录或相邻 models 目录中发现新的 .basalt / basalt_config.json。'
          : activeEngine === 'strata'
            ? '未在 Strata 常见目录中发现新的 strata-*.json Profile。'
            : '未在 Ollama / LM Studio 或模型目录中发现新的 GGUF 模型。';
      const msg =
        res.added_count > 0
          ? `扫描完成：发现 ${res.total_found} 项${label}，新导入 ${res.added_count} 项。`
          : res.total_found > 0
            ? `扫描完成：找到的 ${res.total_found} 项${label}均已在列表中。`
            : emptyHint;
      appendLog(msg, res.added_count > 0 ? 'success' : 'info');
      pushToast(msg, res.added_count > 0 ? 'success' : 'info');
    });
  };

  const handleLocalRemoveModel = (
    modelId: string,
    modelName: string,
    canDeleteFile: boolean,
    isPreset: boolean
  ) => {
    void runTask('local-remove-model', async () => {
      const { confirmed, neverAgain: deleteDisk } = await showNotice({
        mode: 'confirm',
        tone: 'danger',
        title: isPreset ? '删除已下载模型' : '移除模型记录',
        body: isPreset
          ? `确认从磁盘删除已下载的模型「${modelName}」？删除后如需使用可重新下载。`
          : `确认从列表中移除模型「${modelName}」？`,
        checkboxLabel:
          !isPreset && canDeleteFile ? '同时删除软件模型目录内的磁盘文件' : undefined,
        checkboxWarning:
          !isPreset && canDeleteFile
            ? '外部目录（如 Ollama / LM Studio）的文件永远不会被删除。'
            : undefined,
        confirmText: isPreset ? '确认删除' : '确认移除',
      });
      if (!confirmed) return;

      const snap = await api.localRemoveModel(modelId, isPreset || deleteDisk);
      setLocalSnapshot(snap);
      appendLog(`已移除本地模型：${modelName}`, 'info');
      pushToast(`已移除 ${modelName}`, 'info');
    });
  };

  const handleLocalStartServer = () => {
    void runTask('local-start', async () => {
      appendLog('正在将本地模型加载到显存…');
      const snap = await api.localStartServer();
      setLocalSnapshot(snap);
      appendLog('本地模型已加载并就绪。', 'success');
      pushToast('本地模型已就绪', 'success');
    });
  };

  const handleLocalStopServer = () => {
    void runTask('local-stop', async () => {
      const snap = await api.localStopServer();
      setLocalSnapshot(snap);
      appendLog('已释放显存与内存（磁盘模型保留，下次开游戏将自动唤醒）。', 'success');
      pushToast('已释放显存与内存', 'info');
    });
  };

  const handleLocalTestTranslation = () => {
    void runTask('local-test', async () => {
      appendLog('正在向本机模型发送 Hello 英译中测试（若未加载将自动唤醒）…');
      const res = await api.localTestTranslation();
      setLastLocalTest(res);
      const snap = await api.localGetSnapshot();
      setLocalSnapshot(snap);
      appendLog(`本机英译中测试通过（${res.elapsed_ms} ms）：“${res.translation}”`, 'success');
      pushToast(`测试通过（${res.elapsed_ms} ms）：${res.translation}`, 'success');
    });
  };

  const handleLocalRefreshSnapshot = () => {
    void api
      .localGetSnapshot()
      .then(setLocalSnapshot)
      .catch((err) => appendLog(errorMessage(err), 'error'));
  };

  const handleLocalClearLogs = () => {
    void api
      .localClearLogs()
      .then(setLocalSnapshot)
      .catch((err) => appendLog(errorMessage(err), 'error'));
  };

  // ─── 离线预译文工作台交互 ────────────────────────────────────────────────────

  const handlePretranslateExtract = (includeAlreadyTranslated: boolean, chunkSize: number) => {
    if (!loadedRoot) return;
    void runTask('pretranslate-extract', async () => {
      appendLog('正在扫描游戏脚本（.rpy / .rpa）并提取待译原文…');
      const session = await api.pretranslateExtract(
        loadedRoot,
        includeAlreadyTranslated,
        chunkSize
      );
      setPretranslateSession(session);
      setPretranslateChunkIndex(0);
      setPretranslatePreview(null);
      setPretranslateImportText('');
      await refreshPretranslateChunkDetail(loadedRoot, 0, session);
      const msg = session.stats.rpyc_only
        ? `扫描完成：仅检测到 ${session.stats.rpyc_files_found} 个 .rpyc 字节码，未找到明文 .rpy 源码。`
        : `扫描完成：待译 ${session.total_items} 条（已跳过已译 ${session.stats.skipped_existing} 条），共分 ${session.chunks.length} 片。`;
      appendLog(msg, session.stats.rpyc_only ? 'info' : 'success');
      pushToast(msg, session.stats.rpyc_only ? 'warning' : 'success');
    });
  };

  const handlePretranslateImportCacheQueue = (chunkSize: number) => {
    if (!loadedRoot) return;
    void runTask('pretranslate-import-queue', async () => {
      const session = await api.pretranslateImportGameCacheQueue(loadedRoot, chunkSize);
      setPretranslateSession(session);
      setPretranslateChunkIndex(0);
      setPretranslatePreview(null);
      await refreshPretranslateChunkDetail(loadedRoot, 0, session);
      const msg = `已从游戏运行时缓存导入 ${session.total_items} 条原文，共分 ${session.chunks.length} 片。`;
      appendLog(msg, 'success');
      pushToast(msg, 'success');
    });
  };

  const handlePretranslateImportQueueFile = (chunkSize: number) => {
    if (!loadedRoot) return;
    void runTask('pretranslate-import-queue', async () => {
      const picked = await openDialog({
        directory: false,
        multiple: false,
        title: '选择外部提取的原文文件（.jsonl 或逐行 .txt）',
        filters: [{ name: '原文清单', extensions: ['jsonl', 'txt'] }],
      });
      if (typeof picked !== 'string' || !picked) return;
      const session = await api.pretranslateImportQueueFile(loadedRoot, picked, chunkSize);
      setPretranslateSession(session);
      setPretranslateChunkIndex(0);
      setPretranslatePreview(null);
      await refreshPretranslateChunkDetail(loadedRoot, 0, session);
      const msg = `已从外部文件导入 ${session.total_items} 条原文，共分 ${session.chunks.length} 片。`;
      appendLog(msg, 'success');
      pushToast(msg, 'success');
    });
  };

  const confirmDiscardPreviewIfAny = React.useCallback(async (): Promise<boolean> => {
    if (!pretranslatePreview) return true;
    const { confirmed } = await showNotice({
      mode: 'confirm',
      tone: 'info',
      title: '放弃尚未写入草稿的解析结果？',
      body: `当前解析预览中还有 ${pretranslatePreview.entries.length} 条尚未写入草稿的译文，继续操作将清空当前预览与输入框。`,
      confirmText: '放弃并继续',
      cancelText: '留在当前分片',
    });
    return confirmed;
  }, [pretranslatePreview, showNotice]);

  const handlePretranslateChangeChunkSize = (chunkSize: number) => {
    if (!loadedRoot) return;
    void (async () => {
      if (!(await confirmDiscardPreviewIfAny())) return;
      const seq = ++chunkSizeSeqRef.current;
      try {
        const session = await api.pretranslateSetChunkSize(loadedRoot, chunkSize);
        if (chunkSizeSeqRef.current !== seq) return;
        setPretranslateSession(session);
        const safeIdx = Math.min(pretranslateChunkIndex, Math.max(0, session.chunks.length - 1));
        setPretranslateChunkIndex(safeIdx);
        setPretranslatePreview(null);
        setPretranslateImportText('');
        await refreshPretranslateChunkDetail(loadedRoot, safeIdx, session);
        pushToast(`已切换为每片 ${session.chunk_size} 条（共 ${session.chunks.length} 片）`, 'info');
      } catch (err) {
        appendLog(errorMessage(err), 'error');
      }
    })();
  };

  const handlePretranslateResetSession = () => {
    if (!loadedRoot) return;
    void runTask('pretranslate-extract', async () => {
      const { confirmed, neverAgain: clearDraft } = await showNotice({
        mode: 'confirm',
        tone: 'danger',
        title: '重置当前游戏的预译文队列',
        body: '将清空本次扫描提取的待译队列（不影响原游戏文件）。可选择是否一并清空工作区草稿。',
        checkboxLabel: '同时清空工作区已保存的译文草稿（draft.jsonl）',
        checkboxWarning: '勾选后已导入但尚未导出副本的草稿译文将被删除且无法恢复。',
        confirmText: '确认重置',
      });
      if (!confirmed) return;
      const session = await api.pretranslateResetSession(loadedRoot, clearDraft);
      setPretranslateSession(session);
      setPretranslateChunkIndex(0);
      setPretranslateChunkDetail(null);
      setPretranslatePreview(null);
      setPretranslateImportText('');
      appendLog(clearDraft ? '已重置预译文队列并清空草稿。' : '已重置预译文队列（保留草稿）。', 'info');
      pushToast('已重置预译文队列', 'info');
    });
  };

  const handlePretranslateSelectChunk = (chunkIdx: number) => {
    if (chunkIdx === pretranslateChunkIndex) return;
    void (async () => {
      if (!(await confirmDiscardPreviewIfAny())) return;
      setPretranslateChunkIndex(chunkIdx);
      setPretranslatePreview(null);
      setPretranslateImportText('');
      if (loadedRoot) {
        void refreshPretranslateChunkDetail(loadedRoot, chunkIdx, pretranslateSession);
      }
    })();
  };

  const handlePretranslateCopyPrompt = (
    onlyIndices: number[] | null,
    onlyUntranslated: boolean
  ) => {
    if (!loadedRoot) return;
    void api
      .pretranslateBuildPrompt(loadedRoot, pretranslateChunkIndex, onlyIndices, onlyUntranslated)
      .then(async (promptText) => {
        await copyTextToClipboard(promptText);
        const msg = onlyIndices
          ? `已复制 ${onlyIndices.length} 条缺失条目的补翻提示词到剪贴板！`
          : onlyUntranslated
            ? '已复制本片未译条目的提示词与原文到剪贴板！'
            : `已复制第 ${pretranslateChunkIndex + 1} 片的完整提示词与原文，可直接粘贴给网页 AI。`;
        appendLog(msg, 'success');
        pushToast(msg, 'success');
      })
      .catch((err) => {
        const msg = errorMessage(err);
        appendLog(msg, 'error');
        pushToast(msg, 'error');
      });
  };

  const handlePretranslateExportChunks = (
    onlyCurrentChunk: boolean,
    format: 'txt' | 'json'
  ) => {
    if (!loadedRoot) return;
    void runTask('pretranslate-export-chunks', async () => {
      const picked = await openDialog({
        directory: true,
        multiple: false,
        title: `选择导出分片提示词（.${format}）的目标文件夹`,
      });
      if (typeof picked !== 'string' || !picked) return;
      const res = await api.pretranslateExportChunks(
        loadedRoot,
        picked,
        onlyCurrentChunk ? pretranslateChunkIndex : null,
        format
      );
      const msg = `已导出 ${res.exported_chunks} 个分片文件（共 ${res.exported_items} 条）至：${res.output_dir}`;
      appendLog(msg, 'success');
      pushToast(`已导出 ${res.exported_chunks} 个 .${format} 分片文件`, 'success');
    });
  };

  const handlePretranslateParseText = () => {
    if (!loadedRoot || !pretranslateImportText.trim()) return;
    void runTask('pretranslate-parse', async () => {
      const preview = await api.pretranslatePreviewImport(
        loadedRoot,
        pretranslateChunkIndex,
        pretranslateImportText
      );
      setPretranslatePreview(preview);
      const msg = `解析完成（${preview.detected_format}）：有效 ${preview.valid_count} 条，告警 ${preview.warning_count} 条，缺失 ${preview.missing_indices.length} 条。`;
      appendLog(msg, 'success');
      pushToast(msg, preview.warning_count > 0 || preview.missing_indices.length > 0 ? 'warning' : 'success');
    });
  };

  const handlePretranslateImportResultFile = () => {
    if (!loadedRoot) return;
    void runTask('pretranslate-parse', async () => {
      const picked = await openDialog({
        directory: false,
        multiple: false,
        title: '选择外部 AI 导出的结果文件（.json / .txt / .jsonl）',
        filters: [{ name: '译文结果文件', extensions: ['json', 'txt', 'jsonl'] }],
      });
      if (typeof picked !== 'string' || !picked) return;
      const preview = await api.pretranslatePreviewImportFile(
        loadedRoot,
        pretranslateChunkIndex,
        picked
      );
      setPretranslatePreview(preview);
      const msg = `已解析文件（${preview.detected_format}）：有效 ${preview.valid_count} 条，告警 ${preview.warning_count} 条。`;
      appendLog(msg, 'success');
      pushToast(msg, preview.warning_count > 0 ? 'warning' : 'success');
    });
  };

  const handlePretranslateEditPreview = (entryIdx: number, nextTranslation: string) => {
    const protectedNames = pretranslateSession?.protected_names ?? [];
    setPretranslatePreview((prev) => {
      if (!prev) return prev;
      const nextEntries = prev.entries.map((entry, idx) => {
        if (idx !== entryIdx) return entry;
        const nextWarnings = validatePreviewTranslation(
          entry.source,
          nextTranslation,
          protectedNames
        );
        return { ...entry, translation: nextTranslation, warnings: nextWarnings };
      });
      const error_count = nextEntries.filter((e) =>
        e.warnings.some((w) => w.severity === 'error')
      ).length;
      const warning_count = nextEntries.filter(
        (e) =>
          !e.warnings.some((w) => w.severity === 'error') &&
          e.warnings.some((w) => w.severity === 'warning')
      ).length;
      const valid_count = nextEntries.length - error_count;
      return { ...prev, entries: nextEntries, error_count, warning_count, valid_count };
    });
  };

  const handlePretranslateCommitDraft = () => {
    if (!loadedRoot || !pretranslatePreview) return;
    const payload = pretranslatePreview.entries
      .filter((e) => e.translation.trim().length > 0)
      .map((e) => ({ source: e.source, translation: e.translation }));
    if (payload.length === 0) return;

    void runTask('pretranslate-commit', async () => {
      const res = await api.pretranslateCommitDraft(loadedRoot, payload);
      setPretranslateSession(res.session);
      setPretranslatePreview(null);
      setPretranslateImportText('');
      await refreshPretranslateChunkDetail(loadedRoot, pretranslateChunkIndex, res.session);
      const msg = `已写入 ${res.saved_count} 条译文到草稿（累计进度 ${res.session.translated_count}/${res.session.total_items}）。`;
      appendLog(msg, 'success');
      pushToast(msg, 'success');
    });
  };

  const handlePretranslateSaveSingleDraft = (source: string, translation: string) => {
    if (!loadedRoot) return;
    void runTask('pretranslate-commit', async () => {
      const res = await api.pretranslateCommitDraft(loadedRoot, [{ source, translation }]);
      setPretranslateSession(res.session);
      await refreshPretranslateChunkDetail(loadedRoot, pretranslateChunkIndex, res.session);
      pushToast('已保存该条译文修改', 'success');
    });
  };

  const handlePretranslateAutoBatch = (onlyCurrentChunk: boolean) => {
    if (!loadedRoot) return;
    void runTask('pretranslate-auto-batch', async () => {
      const isMagpie = selectedProviderId === MAGPIE_PROVIDER_ID;
      const scopeDesc = onlyCurrentChunk
        ? `当前第 ${pretranslateChunkIndex + 1} 片中的未译条目`
        : '全部未译条目';
      const { confirmed } = await showNotice({
        mode: 'confirm',
        tone: 'info',
        title: '开始自动批翻',
        body: gameUsesLocal
          ? `将使用本机托管模型顺序批翻${scopeDesc}，每批完成后自动写入草稿（可随时暂停续翻）。是否开始？`
          : `将使用${isMagpie ? ' Magpie 中选择的模型' : '当前 API 模型'}（${model || '未填'}）顺序批翻${scopeDesc}。上游模型可能产生费用，译文将按批写入草稿。是否开始？`,
        confirmText: '开始批翻',
      });
      if (!confirmed) return;

      setPretranslateBatchProgress(null);
      appendLog(`正在使用当前模型自动批翻${scopeDesc}…`);
      try {
        const res = await api.pretranslateAutoBatch(
          loadedRoot,
          buildFormInput(loadedRoot),
          onlyCurrentChunk ? pretranslateChunkIndex : null
        );
        setPretranslateSession(res.session);
        await refreshPretranslateChunkDetail(loadedRoot, pretranslateChunkIndex, res.session);
        const msg = res.cancelled
          ? `已暂停自动批翻，本次安全保存 ${res.translated_in_run} 条草稿。`
          : res.last_error
            ? `自动批翻结束：成功 ${res.translated_in_run} 条，失败 ${res.failed_in_run} 条（${res.last_error}）。`
            : `自动批翻完成：新增 ${res.translated_in_run} 条草稿！`;
        appendLog(msg, res.last_error ? 'error' : 'success');
        pushToast(msg, res.last_error ? 'warning' : 'success');
      } finally {
        setPretranslateBatchProgress(null);
      }
    });
  };

  const handlePretranslateCancelAutoBatch = () => {
    void api.pretranslateCancelAutoBatch();
  };

  const handlePretranslateCopySkill = () => {
    void runTask('pretranslate-skill', async () => {
      const content = await api.pretranslateReadSkill();
      await copyTextToClipboard(content);
      appendLog('已复制外置 AI Agent 预译文 Skill（SKILL.md）内容到剪贴板。', 'success');
      pushToast('已复制 Agent Skill 内容，可粘贴或保存为 SKILL.md 交给外部 AI Agent', 'success');
    });
  };

  const handlePretranslateExportSkill = () => {
    void runTask('pretranslate-skill', async () => {
      const picked = await openDialog({
        directory: true,
        multiple: false,
        title: '选择导出 renpy-pretranslate Skill 的目标父目录',
      });
      if (typeof picked !== 'string' || !picked) return;
      const savedDir = await api.pretranslateExportSkill(picked);
      appendLog(`已导出外置 AI Agent Skill 文件夹：${savedDir}`, 'success');
      pushToast(`已导出 Skill 至 ${savedDir}`, 'success');
    });
  };

  const handlePretranslateExportPack = (options: ExportPackOptions) => {
    if (!loadedRoot) return;
    void runTask('pretranslate-export-pack', async () => {
      const res = await api.pretranslateExportPack(loadedRoot, options);
      setPretranslateLastPack(res);
      const msg = `独立预译文副本已生成并通过安装校验（共 ${res.total_entries} 条）：${res.output_dir}`;
      appendLog(msg, 'success');
      pushToast(`副本已生成（共 ${res.total_entries} 条），可一键设为自定义汉化包安装`, 'success');
    });
  };

  const handlePretranslateBrowseExportDir = (
    _currentDir: string,
    onPicked: (dir: string) => void
  ) => {
    void openDialog({
      directory: true,
      multiple: false,
      title: '选择预译文副本输出文件夹',
    })
      .then((picked) => {
        if (typeof picked === 'string' && picked) {
          onPicked(picked);
        }
      })
      .catch(() => {});
  };

  const handlePretranslateApplyPackToInstall = (packDir: string) => {
    if (loadedRoot) {
      setGameRoot(loadedRoot);
    }
    setPackIndex(2);
    setCustomPackDir(packDir);
    setActivePage('games');
    appendLog(`已将预译文副本设为自定义汉化包：${packDir}`, 'success');
    pushToast('已设为自定义汉化包，点击「安装 / 升级」即可带备份事务写入游戏', 'success');
  };

  const handleRefreshCatalog = () => {
    void runTask('refresh-catalog', async () => {
      appendLog('正在刷新远程模型清单…');
      const result = await api.refreshCatalog(true);
      if (result.catalog) {
        const nextCat = result.catalog;
        setCatalog(nextCat);
        const usesMagpie = selectedProviderId === MAGPIE_PROVIDER_ID;
        const usesLocal = !usesMagpie && isLocalGatewayUrl(baseUrl, localPort);
        const matched = usesLocal ? null : findProviderByUrl(nextCat, baseUrl);
        if (!usesMagpie) setSelectedProviderId(usesLocal ? LOCAL_PROVIDER_ID : matched?.id ?? 'custom');
        if (!liveModelsLoaded && !usesLocal) {
          setModelOptions(matched ? matched.models : []);
        }
      }
      appendLog(result.message, 'success');
      pushToast(result.message, result.updated ? 'success' : 'info');
    });
  };

  const handleFetchModels = () => {
    void runTask('fetch-models', async () => {
      appendLog('正在从服务商获取可用模型列表…');
      const fetched = await api.fetchModels({
        base_url: baseUrl,
        use_magpie: selectedProviderId === MAGPIE_PROVIDER_ID,
        new_api_key: draftKey,
        clear_key: clearKey,
        timeout_seconds: params.request_timeout_seconds,
      });
      setModelOptions(fetched);
      if (selectedProviderId !== MAGPIE_PROVIDER_ID && !model.trim() && fetched.length > 0) {
        setModel(fetched[0].id);
      }
      setLiveModelsLoaded(true);
      setModelFetchStatus(
        `已从服务商获取 ${fetched.length} 个可用模型，可在输入框中直接打字过滤或点选。`
      );
      setModelOpenToken((n) => n + 1);
      appendLog(`已从服务商获取 ${fetched.length} 个可用模型。`, 'success');
      pushToast(`获取到 ${fetched.length} 个可用模型`, 'success');
    });
  };

  const handleTestApi = () => {
    void runTask('test-api', async () => {
      const { confirmed } = await showNotice({
        mode: 'confirm',
        tone: 'info',
        title: '测试连接',
        body: gameUsesLocal
          ? '将向本机托管模型发送一条 Hello 翻译请求（如模型处于待机将自动加载），是否继续？'
          : '将向所填接口发送一条 Hello 翻译请求，可能产生少量费用，是否继续？',
        confirmText: '开始测试',
      });
      if (!confirmed) return;

      appendLog('正在发送测试请求…');
      const res = await api.testApi(buildFormInput());
      setLastTestResult(res);
      appendLog(
        `连接成功（${res.elapsed_ms} ms），测试译文：“${res.translation}”。`,
        'success'
      );
      pushToast(`测试成功（${res.elapsed_ms} ms）：${res.translation}`, 'success');
    });
  };

  const handleRestoreDefaults = () => {
    void runTask('restore-defaults', async () => {
      const { confirmed } = await showNotice({
        mode: 'confirm',
        tone: 'danger',
        title: '恢复翻译参数默认值',
        body: '确认将「高级设置」页的全部翻译参数（请求参数、运行开关、翻译提示词、保护人名与跳过规则）恢复为默认值？',
        tip: '恢复默认仅重置当前编辑区内容，点击「保存配置」后才会写入游戏目录。',
        confirmText: '确认恢复默认',
        cancelText: '取消',
      });
      if (!confirmed) return;

      const restored = await api.restoreDefaultParams(
        packIndex === 1,
        packIndex === 2 ? customPackDir.trim() || undefined : undefined,
      );
      setParams(restored);
      appendLog('已载入默认参数，点保存后写入游戏目录。');
      pushToast('已载入默认参数，点击「保存配置」后生效', 'info');
    });
  };

  const handleCheckUpdate = () => {
    void runTask('check-update', async () => {
      setRelease(null);
      setUpdateStatus('正在检查更新…');
      try {
        const info = await api.checkUpdate();
        setRelease(info);
        const display = info.status || info.notes;
        setUpdateStatus(display);
        appendLog(display, info.available ? 'success' : 'info');
        pushToast(display, info.available ? 'success' : 'info');
      } catch (err) {
        if (errorMessage(err) === CANCELLED_ERR_MSG) {
          setUpdateStatus('已取消检查更新。');
        } else {
          setUpdateStatus('检查更新失败，请重试。');
        }
        throw err;
      }
    });
  };

  const handleApplyUpdate = () => {
    void runTask('apply-update', async () => {
      if (!release?.available) return;
      if (anyConfigDirty) {
        const { confirmed } = await showNotice({
          mode: 'confirm',
          tone: 'info',
          title: '有未保存的配置更改',
          body: '更新会重启管理器，当前游戏尚未保存的模型 API 和高级设置修改将丢失。是否继续？',
          confirmText: '放弃修改并更新',
          cancelText: '继续编辑',
        });
        if (!confirmed) return;
      }
      appendLog('正在下载并校验更新…');
      await api.applyUpdate();
    });
  };

  const handleValidateTranslations = () => {
    void runTask('validate-pack', async () => {
      const isCustom = packIndex === 2;
      const count = await api.validateTranslations(isCustom, customPackDir);
      const msg = `${isCustom ? '自定义汉化包' : '内置译文'}校验通过：${count} 条译文，无重复原文。`;
      appendLog(msg, 'success');
      pushToast(msg, 'success');
    });
  };

  const handleExportCache = () => {
    if (!loadedRoot) return;
    void runTask('export-cache', async () => {
      const dest = await saveDialog({
        defaultPath: 'cache-export.jsonl',
        filters: [{ name: 'JSONL', extensions: ['jsonl'] }],
      });
      if (dest) {
        await api.exportCache(loadedRoot, dest);
        appendLog('缓存已导出。', 'success');
        pushToast('运行时缓存已导出', 'success');
      }
    });
  };

  const handleClearCache = () => {
    if (!loadedRoot) return;
    void runTask('clear-cache', async () => {
      const { confirmed } = await showNotice({
        mode: 'confirm',
        tone: 'danger',
        title: '清空缓存',
        body: `备份并清空此游戏的运行时缓存？已有预译文仍会保留。\n\n${loadedRoot}`,
        confirmText: '确认清空',
      });
      if (!confirmed) return;

      const nextStats = await api.clearCache(loadedRoot);
      setCacheStats(nextStats);
      await refreshPretranslateSessionForCurrentGame(loadedRoot);
      appendLog('缓存已备份并清空。', 'success');
      pushToast('运行时缓存已备份并清空', 'success');
    });
  };

  const handleOpenRestoreBackup = () => {
    if (!loadedRoot) return;
    void runTask('list-backups', async () => {
      const list = await api.listBackups(loadedRoot);
      setBackupList(list);
      setRestoreDialogOpen(true);
    });
  };

  const handleRefreshBackups = () => {
    if (!loadedRoot) return;
    void runTask('list-backups', async () => {
      const list = await api.listBackups(loadedRoot);
      setBackupList(list);
    });
  };

  const handleRestoreBackup = (entry: BackupEntry) => {
    if (!loadedRoot) return;
    void runTask('restore-backup', async () => {
      // 缓存快照只影响磁盘上的缓存，保留正在编辑的密钥、提示词和安装选项。
      const affected = [...entry.files, ...entry.absent_files].map((path) => path.toLowerCase());
      const refreshConfig = affected.includes('live_translator/config.json');
      const refreshPack = affected.includes('live_translator/installation.json');
      if (refreshConfig && !(await confirmDiscardIfDirty('恢复快照中的配置'))) return;
      setRestoringBackupId(entry.id);
      try {
        const res = await api.restoreBackup(loadedRoot, entry.id);
        applyLoadedGame(res.loaded, catalog, { refreshConfig, refreshPack });
        await refreshPretranslateSessionForCurrentGame(loadedRoot);
        setRestoreDialogOpen(false);
        const msg = `已从快照（${entry.created_at}）恢复 ${res.restored_files} 个文件的状态。`;
        appendLog(msg, 'success');
        pushToast(msg, 'success');
      } finally {
        setRestoringBackupId(null);
      }
    });
  };

  const handleExportLog = () => {
    void runTask('export-log', async () => {
      const dest = await saveDialog({
        defaultPath: 'translator.log',
        filters: [{ name: '日志', extensions: ['log', 'txt'] }],
      });
      if (dest) {
        const text = logs.map((l) => `[${l.time}] ${l.message}`).join('\n');
        await api.exportLog(dest, text);
        appendLog('操作日志已导出。', 'success');
        pushToast('操作日志已导出', 'success');
      }
    });
  };

  const handleClearLogs = () => {
    setLogs([]);
    setStatusText('就绪');
    setStatusLevel('info');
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
          localPhase={localSnapshot?.engine.phase}
          dirtyPages={{ api: apiDirty, advanced: advancedDirty }}
          disabled={busyTask === 'apply-update'}
        />

        {/* 右侧 DSH 风格左上圆角独立工作区；scroll-pb-20 防止高级页粘性底栏遮挡 Tab 聚焦控件 */}
        <main className="flex-1 min-w-0 bg-[var(--canvas)] rounded-tl-xl border-t border-l border-[var(--border)] overflow-y-auto scroll-pb-20">
          {activePage === 'advanced' ? (
            <AdvancedPage
              busy={busy}
              busyTask={busyTask}
              loadedRoot={loadedRoot}
              pendingRoot={gameRoot}
              gameStatus={gameStatus}
              baseUrl={baseUrl}
              dirty={advancedDirty}
              params={params}
              onNavigateGames={() => setActivePage('games')}
              onLoadPendingRoot={() => handleReloadOrSelectGame()}
              onChange={(k, v) => setParams((prev) => ({ ...prev, [k]: v }))}
              onSave={handleSaveConfig}
              onDiscard={handleDiscardAdvancedChanges}
              onRestoreDefaults={handleRestoreDefaults}
            />
          ) : (
            <div className="max-w-[820px] px-8 py-7">
            {activePage === 'games' && (
              <GamesPage
                busy={busy}
                busyTask={busyTask}
                gameRoot={gameRoot}
                loadedRoot={loadedRoot}
                gamesHistory={gamesHistory}
                gameStatus={gameStatus}
                packIndex={packIndex}
                customPackDir={customPackDir}
                fontPreset={fontPreset}
                customFontPath={customFontPath}
                onGameRootChange={(v) => {
                  setGameRoot(v);
                  if (v.trim() && !samePathIgnoreCase(v, loadedRoot)) {
                    setGameStatus('目录已填写，请按回车或点击「读取 / 检查状态」。');
                  }
                }}
                onSelectHistoryGame={(picked) => {
                  setGameRoot(picked);
                  if (!samePathIgnoreCase(picked, loadedRoot)) {
                    handleReloadOrSelectGame(picked);
                  }
                }}
                onRemoveHistoryGame={handleRemoveHistoryGame}
                onBrowseGame={handleBrowseGame}
                onReloadGame={() => handleReloadOrSelectGame()}
                onOpenGameDir={() =>
                  void runTask('open-dir', () => api.openDirectory('game', gameRoot))
                }
                onPackIndexChange={setPackIndex}
                onBrowseCustomPack={handleBrowseCustomPack}
                onFontPresetChange={setFontPreset}
                onBrowseCustomFont={handleBrowseCustomFont}
                onInstall={handleInstall}
                onUninstall={handleUninstall}
              />
            )}

            {activePage === 'api' && (
              <ApiPage
                busy={busy}
                busyTask={busyTask}
                loadedRoot={loadedRoot}
                pendingRoot={gameRoot}
                gameStatus={gameStatus}
                dirty={apiDirty}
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
                lastTestResult={lastTestResult}
                localPort={localPort}
                localEnabled={localEnabled}
                localActiveModelName={localActiveModelName}
                onNavigateGames={() => setActivePage('games')}
                onNavigateLocal={() => setActivePage('local')}
                onLoadPendingRoot={() => handleReloadOrSelectGame()}
                onSelectProvider={handleSelectProvider}
                onRefreshCatalog={handleRefreshCatalog}
                onBaseUrlChange={(v) => {
                  changeApiAddress(v);
                  setLastTestResult(null);
                  if (selectedProviderId === MAGPIE_PROVIDER_ID) {
                    setLiveModelsLoaded(false);
                    setModelOptions([]);
                    setModelFetchStatus('');
                    return;
                  }
                  const usesLocal = isLocalGatewayUrl(v, localPort);
                  const matched = usesLocal ? null : findProviderByUrl(catalog, v);
                  setSelectedProviderId(usesLocal ? LOCAL_PROVIDER_ID : matched ? matched.id : 'custom');
                  if (!usesLocal) {
                    setClearKey(false);
                  }
                  if (!liveModelsLoaded) {
                    setModelOptions(
                      usesLocal
                        ? [{ id: LOCAL_MODEL_ID, label: '本机托管' }]
                        : matched
                          ? matched.models
                          : []
                    );
                  }
                }}
                onModelChange={(v) => {
                  setModel(v);
                  setLastTestResult(null);
                }}
                onFetchModels={handleFetchModels}
                onNewApiKeyChange={(v) => {
                  setDraftKey({ address: baseUrl, value: v });
                  setLastTestResult(null);
                }}
                onClearKeyChange={(v) => {
                  setClearKey(v);
                  setLastTestResult(null);
                }}
                onSave={handleSaveConfig}
                onDiscard={handleDiscardApiChanges}
                onTestApi={handleTestApi}
                onCancelNetwork={handleCancelNetwork}
              />
            )}

            {activePage === 'local' && localSnapshot && (
              <LocalModelPage
                busy={busy}
                busyTask={busyTask}
                loadedRoot={loadedRoot}
                pendingRoot={gameRoot}
                gameStatus={gameStatus}
                gameUsesLocal={gameUsesLocal}
                snapshot={localSnapshot}
                downloadProgress={localDownloadProgress}
                lastLocalTest={lastLocalTest}
                onNavigateGames={() => setActivePage('games')}
                onLoadPendingRoot={() => handleReloadOrSelectGame()}
                onSaveSettings={handleSaveLocalSettings}
                onApplyToCurrentGame={handleApplyLocalToCurrentGame}
                onDetectHardware={handleLocalDetectHardware}
                onRefreshCatalog={handleLocalRefreshCatalog}
                onDownloadRuntime={handleLocalDownloadRuntime}
                onBrowseLlamaDir={handleBrowseLlamaDir}
                onBrowseLlamaExe={handleBrowseLlamaExe}
                onApplyLlamaPath={handleApplyLlamaPath}
                onClearExternalLlama={handleClearExternalLlama}
                onBrowseEngineDir={handleBrowseEngineDir}
                onBrowseBasaltExe={handleBrowseBasaltExe}
                onBrowseEnginePython={handleBrowseEnginePython}
                onApplyExternalEngine={handleApplyExternalEngine}
                onClearExternalEngine={handleClearExternalEngine}
                onAutoDetectEngine={handleAutoDetectEngine}
                onBrowseModelsDir={handleBrowseModelsDir}
                onDownloadModel={handleLocalDownloadModel}
                onCancelDownload={handleLocalCancelDownload}
                onImportGguf={handleLocalImportGguf}
                onImportModelByKind={handleImportModelByKind}
                onScanExistingModels={handleLocalScanExisting}
                onRemoveModel={handleLocalRemoveModel}
                onStartServer={handleLocalStartServer}
                onStopServer={handleLocalStopServer}
                onTestLocalTranslation={handleLocalTestTranslation}
                onRefreshSnapshot={handleLocalRefreshSnapshot}
                onClearLogs={handleLocalClearLogs}
                onOpenDir={(kind) => void runTask('open-dir', () => api.localOpenDir(kind))}
              />
            )}

            {activePage === 'pretranslate' && (
              <PretranslatePage
                busy={busy}
                busyTask={busyTask}
                loadedRoot={loadedRoot}
                pendingRoot={gameRoot}
                gameStatus={gameStatus}
                activeModelLabel={
                  gameUsesLocal
                    ? `本机模型 · ${localActiveModelName || '未选定模型'}`
                    : model.trim()
                      ? `${selectedProviderId === MAGPIE_PROVIDER_ID ? 'Magpie' : 'API'} · ${model.trim()}`
                      : '未配置模型'
                }
                session={pretranslateSession}
                selectedChunkIndex={pretranslateChunkIndex}
                chunkDetail={pretranslateChunkDetail}
                importText={pretranslateImportText}
                parsePreview={pretranslatePreview}
                batchProgress={pretranslateBatchProgress}
                lastExportResult={pretranslateLastPack}
                onNavigateGames={() => setActivePage('games')}
                onLoadPendingRoot={() => handleReloadOrSelectGame()}
                onExtract={handlePretranslateExtract}
                onImportCacheQueue={handlePretranslateImportCacheQueue}
                onImportQueueFile={handlePretranslateImportQueueFile}
                onChangeChunkSize={handlePretranslateChangeChunkSize}
                onResetSession={handlePretranslateResetSession}
                onSelectChunk={handlePretranslateSelectChunk}
                onCopyPrompt={handlePretranslateCopyPrompt}
                onExportChunks={handlePretranslateExportChunks}
                onImportTextChange={setPretranslateImportText}
                onParseText={handlePretranslateParseText}
                onImportResultFile={handlePretranslateImportResultFile}
                onEditPreviewTranslation={handlePretranslateEditPreview}
                onCommitDraft={handlePretranslateCommitDraft}
                onClearPreview={() => {
                  setPretranslateImportText('');
                  setPretranslatePreview(null);
                }}
                onSaveSingleDraftEdit={handlePretranslateSaveSingleDraft}
                onAutoBatch={handlePretranslateAutoBatch}
                onCancelAutoBatch={handlePretranslateCancelAutoBatch}
                onCopySkill={handlePretranslateCopySkill}
                onExportSkill={handlePretranslateExportSkill}
                onExportPack={handlePretranslateExportPack}
                onBrowseExportDir={handlePretranslateBrowseExportDir}
                onApplyPackToInstall={handlePretranslateApplyPackToInstall}
                onOpenDir={(path) =>
                  void runTask('open-dir', () => api.pretranslateOpenDir(path))
                }
              />
            )}

            {activePage === 'update' && (
              <UpdatePage
                busy={busy}
                busyTask={busyTask}
                managerVersion={managerVersion}
                resourceVersion={resourceVersion}
                release={release}
                updateStatus={updateStatus}
                updateProgress={updateProgress}
                onCheckUpdate={handleCheckUpdate}
                onApplyUpdate={handleApplyUpdate}
                onCancelNetwork={handleCancelNetwork}
              />
            )}

            {activePage === 'data' && (
              <DataLogPage
                busy={busy}
                busyTask={busyTask}
                loadedRoot={loadedRoot}
                pendingRoot={gameRoot}
                gameStatus={gameStatus}
                cacheStats={cacheStats}
                theme={theme}
                noticeInstallSuccess={noticeInstallSuccess}
                logs={logs}
                onNavigateGames={() => setActivePage('games')}
                onLoadPendingRoot={() => handleReloadOrSelectGame()}
                onValidateTranslations={handleValidateTranslations}
                onExportCache={handleExportCache}
                onClearCache={handleClearCache}
                onOpenRestoreBackup={handleOpenRestoreBackup}
                onOpenBackups={() =>
                  void runTask('open-dir', () => api.openDirectory('backups'))
                }
                onExportLog={handleExportLog}
                onClearLogs={handleClearLogs}
                onOpenData={() =>
                  void runTask('open-dir', () => api.openDirectory('data', loadedRoot))
                }
                onChangeTheme={handleChangeTheme}
                onNoticeChange={handleNoticeChange}
              />
            )}
            </div>
          )}
        </main>
      </div>

      <StatusBar
        busy={busy}
        statusText={statusText}
        statusLevel={statusLevel}
        updateProgress={updateProgress}
        onOpenLogs={() => setActivePage('data')}
      />

      {isDraggingFile && !busy && (
        <div className="pointer-events-none fixed inset-2.5 z-40 flex items-center justify-center rounded-2xl border-2 border-dashed border-[var(--accent)] bg-[var(--canvas)]/88 backdrop-blur-[2px]">
          <div className="flex flex-col items-center gap-2.5 rounded-2xl bg-[var(--surface)] border border-[var(--border-strong)] px-8 py-6 text-center shadow-lg">
            <div className="flex h-11 w-11 items-center justify-center rounded-xl bg-[var(--accent-subtle)] text-[var(--accent)]">
              <FolderInput className="h-6 w-6" />
            </div>
            <div className="text-[15px] font-semibold text-[var(--text-primary)]">
              松开鼠标即可识别并导入
            </div>
            <div className="text-[12.5px] text-[var(--text-secondary)] max-w-[360px]">
              {activePage === 'pretranslate'
                ? '松开以解析预译文结果文件（.json / .txt / .jsonl），或导入游戏目录、字体、本地模型与汉化包文件夹'
                : "支持 Ren'Py 游戏目录（或游戏 .exe）、本地中文字体（.ttf / .otf / .ttc）、本地模型（.gguf / .basalt / basalt_config.json / strata-*.json）、推理引擎（llama.cpp / Basalt / Strata）及含 JSONL 的汉化包文件夹"}
            </div>
          </div>
        </div>
      )}

      <BackupRestoreDialog
        open={restoreDialogOpen}
        onOpenChange={setRestoreDialogOpen}
        gameRoot={loadedRoot}
        backups={backupList}
        loading={busyTask === 'list-backups'}
        restoringId={restoringBackupId}
        onRefresh={handleRefreshBackups}
        onOpenBackupsDir={() =>
          void runTask('open-dir', () => api.openDirectory('backups'))
        }
        onRestore={handleRestoreBackup}
      />
      <ToastViewport toasts={toasts} onDismiss={dismissToast} />
      <NoticeDialog spec={modal} />
    </div>
  );
}
