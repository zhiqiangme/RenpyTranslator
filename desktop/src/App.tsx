import * as React from 'react';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { open as openDialog, save as saveDialog } from '@tauri-apps/plugin-dialog';
import { FolderInput, Play } from 'lucide-react';
import { api, errorMessage } from '@/lib/api';
import {
  CANCELLED_ERR_MSG,
  CUSTOM_FOLDER_PACK_ID,
  CUSTOM_FONT_PRESET,
  GENERIC_PACK_ID,
  LOCAL_MODEL_ID,
  LOCAL_PROVIDER_ID,
  MAGPIE_BASE_URL,
  MAGPIE_OPENCODE_FREE_MODEL,
  MAGPIE_PROVIDER_ID,
  type ApiKeyDraft,
  type ApiTestResult,
  type BackupEntry,
  type BundledPackInfo,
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
  type MagpieExitAction,
  type MagpieHostEvent,
  type MagpieInstallProgress,
  type MagpieSetupProgress,
  type ModelOption,
  type PageId,
  type ParamsView,
  type ParsePreview,
  type PretranslateBatchProgress,
  type PretranslateSessionView,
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
import { DataPage } from '@/pages/DataPage';
import { GameLibrary } from '@/pages/GameLibrary';
import { GamesPage } from '@/pages/GamesPage';
import { LogsPage } from '@/pages/LogsPage';
import { MagpiePage } from '@/pages/MagpiePage';

const LocalModelPage = React.lazy(() =>
  import('@/pages/LocalModelPage').then((page) => ({ default: page.LocalModelPage }))
);
const PretranslatePage = React.lazy(() =>
  import('@/pages/PretranslatePage').then((page) => ({ default: page.PretranslatePage }))
);
const UpdatePage = React.lazy(() =>
  import('@/pages/UpdatePage').then((page) => ({ default: page.UpdatePage }))
);

function PageContent({ children }: React.PropsWithChildren) {
  return (
    <div className="max-w-[820px] w-full mx-auto px-8 py-7 animate-page-in">
      <React.Suspense
        fallback={<p role="status" className="text-sm text-[var(--text-muted)]">正在加载页面…</p>}
      >
        {children}
      </React.Suspense>
    </div>
  );
}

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
  toggle_key: 'K_F9',
  hud_key: 'K_F10',
  system_prompt: '',
  protected_names: '[]',
  skip_patterns: '[]',
};

const CLOSE_BLOCKED_MESSAGE = '正在执行任务，请等待当前操作完成后再关闭窗口';
const FETCHED_MODELS_STORAGE_KEY = 'renpy-translator:fetched-models:v1';
const PENDING_FREE_SETUP_KEY = 'renpy-translator:pending-free-setup:v1';
const PROVIDER_MEMORY_STORAGE_KEY = 'renpy-translator:provider-memory:v1';

interface ProviderDraftMemory {
  baseUrl: string;
  model: string;
}

function normalizeAddressCacheKey(address: string): string {
  return address.trim().replace(/\/+$/, '').toLowerCase();
}

function normalizeGameScopeKey(root: string): string {
  return root.trim().replace(/[\\/]+$/, '').toLowerCase() || '__default__';
}

function readFetchedModelsCache(): Record<string, string[]> {
  try {
    const raw = window.localStorage.getItem(FETCHED_MODELS_STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    const result: Record<string, string[]> = {};
    for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (Array.isArray(value)) {
        const items = value.filter((item): item is string => typeof item === 'string' && item.trim().length > 0);
        if (items.length > 0) result[key] = items;
      }
    }
    return result;
  } catch {
    return {};
  }
}

function writeFetchedModelsCache(cache: Record<string, string[]>) {
  try {
    const entries = Object.entries(cache).slice(-50);
    window.localStorage.setItem(FETCHED_MODELS_STORAGE_KEY, JSON.stringify(Object.fromEntries(entries)));
  } catch {
    // 忽略受限环境或容量超限时的持久化失败。
  }
}

function readProviderMemoryCache(): Record<string, Record<string, ProviderDraftMemory>> {
  try {
    const raw = window.localStorage.getItem(PROVIDER_MEMORY_STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    const result: Record<string, Record<string, ProviderDraftMemory>> = {};
    for (const [scope, channels] of Object.entries(parsed as Record<string, unknown>)) {
      if (!channels || typeof channels !== 'object' || Array.isArray(channels)) continue;
      const validChannels: Record<string, ProviderDraftMemory> = {};
      for (const [channelId, entry] of Object.entries(channels as Record<string, unknown>)) {
        if (!entry || typeof entry !== 'object' || Array.isArray(entry)) continue;
        const candidate = entry as Record<string, unknown>;
        if (typeof candidate.baseUrl === 'string' && typeof candidate.model === 'string') {
          validChannels[channelId] = { baseUrl: candidate.baseUrl, model: candidate.model };
        }
      }
      if (Object.keys(validChannels).length > 0) result[scope] = validChannels;
    }
    return result;
  } catch {
    return {};
  }
}

function writeProviderMemoryCache(cache: Record<string, Record<string, ProviderDraftMemory>>) {
  try {
    const entries = Object.entries(cache).slice(-100);
    window.localStorage.setItem(PROVIDER_MEMORY_STORAGE_KEY, JSON.stringify(Object.fromEntries(entries)));
  } catch {
    // 忽略持久化异常。
  }
}

// 旧版本将未选游戏时的免费组放在普通渠道草稿中。迁移后用空串标记已经消费。
function initialPendingFreeUrl(legacy?: ProviderDraftMemory): string {
  try {
    const pending = window.localStorage.getItem(PENDING_FREE_SETUP_KEY);
    if (pending !== null) return pending;
  } catch {
    // 当前会话仍可在内存里预选。
  }
  return legacy?.model.toLowerCase() === MAGPIE_OPENCODE_FREE_MODEL ? legacy.baseUrl : '';
}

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
    a.toggle_key === b.toggle_key && a.hud_key === b.hud_key &&
    a.system_prompt === b.system_prompt &&
    a.protected_names === b.protected_names &&
    a.skip_patterns === b.skip_patterns
  );
}

export function App() {
  const [activePage, setActivePage] = React.useState<PageId>('games');
  const [sidebarCollapsed, setSidebarCollapsed] = React.useState(false);
  const [themeMenuOpen, setThemeMenuOpen] = React.useState(false);
  const mainScrollRef = React.useRef<HTMLElement>(null);

  React.useEffect(() => {
    mainScrollRef.current?.scrollTo({ top: 0 });
  }, [activePage]);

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
  const [recoveryRoot, setRecoveryRoot] = React.useState('');
  const [installed, setInstalled] = React.useState(false);
  const selectedRoot = recoveryRoot || loadedRoot;
  const [gamesHistory, setGamesHistory] = React.useState<string[]>([]);
  const [gameStatus, setGameStatus] = React.useState('选择游戏根目录，读取已有配置。');
  const [configMissing, setConfigMissing] = React.useState(false);
  const [bundledPacks, setBundledPacks] = React.useState<BundledPackInfo[]>([]);
  const bundledPacksRef = React.useRef<BundledPackInfo[]>([]);
  bundledPacksRef.current = bundledPacks;
  const [selectedPack, setSelectedPack] = React.useState<string>(GENERIC_PACK_ID);
  const [detectedPackId, setDetectedPackId] = React.useState<string | null>(null);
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
  const [selectedProviderId, setSelectedProviderId] = React.useState(MAGPIE_PROVIDER_ID);
  const [baseUrl, setBaseUrl] = React.useState(MAGPIE_BASE_URL);
  const [model, setModel] = React.useState('');
  const [modelOptions, setModelOptions] = React.useState<ModelOption[]>([]);
  const [modelFetchStatus, setModelFetchStatus] = React.useState('');
  const [modelOpenToken, setModelOpenToken] = React.useState(0);
  const [draftKey, setDraftKey] = React.useState(EMPTY_KEY);
  const newApiKey = draftKey.value;
  const [clearKey, setClearKey] = React.useState(false);
  const [hasEncryptedKey, setHasEncryptedKey] = React.useState(false);
  const [lastTestResult, setLastTestResult] = React.useState<ApiTestResult | null>(null);
  const [params, setParams] = React.useState<ParamsView>(EMPTY_PARAMS);

  // 跨页面保留 Magpie CLI 安装、免费模型自动配置进度与网关托管状态，避免切换页签后状态丢失
  const [magpieHosted, setMagpieHosted] = React.useState(false);
  const [magpieInstalling, setMagpieInstalling] = React.useState(false);
  const magpieInstallingRef = React.useRef(false);
  const [magpieSettingUpFree, setMagpieSettingUpFree] = React.useState(false);
  const magpieSettingUpFreeRef = React.useRef(false);
  const [magpieGatewayBusy, setMagpieGatewayBusy] = React.useState<'starting' | 'stopping' | null>(
    null
  );
  const magpieGatewayBusyRef = React.useRef(false);
  const magpieTaskActive = magpieInstalling || magpieSettingUpFree || magpieGatewayBusy !== null;
  const [magpieInstallProgress, setMagpieInstallProgress] =
    React.useState<MagpieInstallProgress | null>(null);
  const [magpieSetupProgress, setMagpieSetupProgress] =
    React.useState<MagpieSetupProgress | null>(null);
  const [magpieInstallMessage, setMagpieInstallMessage] = React.useState('');
  const [magpieGatewayError, setMagpieGatewayError] = React.useState('');
  const [magpieProbeToken, setMagpieProbeToken] = React.useState(0);
  const [magpiePanelRefreshToken, setMagpiePanelRefreshToken] = React.useState(0);

  // 按地址记住最近一次获取的可用模型列表；按游戏 + 渠道记住切换前的模型与地址
  const fetchedModelsCacheRef = React.useRef<Record<string, string[]>>(readFetchedModelsCache());
  const providerMemoryCacheRef = React.useRef<
    Record<string, Record<string, ProviderDraftMemory>>
  >(readProviderMemoryCache());
  const pendingFreeUrlRef = React.useRef<string | null>(null);
  if (pendingFreeUrlRef.current === null) {
    const legacy = providerMemoryCacheRef.current[normalizeGameScopeKey('')]?.[MAGPIE_PROVIDER_ID];
    pendingFreeUrlRef.current = initialPendingFreeUrl(legacy);
  }
  const rememberPendingFreeUrl = React.useCallback((url: string) => {
    pendingFreeUrlRef.current = url;
    try {
      window.localStorage.setItem(PENDING_FREE_SETUP_KEY, url);
    } catch {
      // 存储不可用时，同次运行仍可向首个未配置的游戏传递预选。
    }
  }, []);
  React.useEffect(() => {
    rememberPendingFreeUrl(pendingFreeUrlRef.current ?? '');
  }, [rememberPendingFreeUrl]);
  const apiFormRevision = React.useRef(0);
  const loadedRootRef = React.useRef(loadedRoot);
  loadedRootRef.current = loadedRoot;
  const selectedProviderIdRef = React.useRef(selectedProviderId);
  selectedProviderIdRef.current = selectedProviderId;
  const baseUrlRef = React.useRef(baseUrl);
  baseUrlRef.current = baseUrl;
  const modelRef = React.useRef(model);
  modelRef.current = model;

  // 本地模型托管状态
  const [localSnapshot, setLocalSnapshot] = React.useState<LocalModelPageSnapshot | null>(null);
  const [localDownloadProgress, setLocalDownloadProgress] =
    React.useState<LocalDownloadProgress | null>(null);
  const [lastLocalTest, setLastLocalTest] = React.useState<ApiTestResult | null>(null);
  const localPort = localSnapshot?.settings.port ?? 18321;
  const localPortRef = React.useRef(localPort);
  localPortRef.current = localPort;
  const invalidateApiSelection = React.useCallback(() => {
    apiFormRevision.current++;
    if (!loadedRootRef.current && pendingFreeUrlRef.current) rememberPendingFreeUrl('');
  }, [rememberPendingFreeUrl]);
  const localEnabled = Boolean(localSnapshot?.settings.enabled);
  const hasLegacyApi = Boolean(
    savedConfig && !savedConfig.use_magpie && !isLocalGatewayUrl(savedConfig.base_url, localPort)
  );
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
  const retryPreview = React.useRef<ParsePreview | null>(null);
  const clearImport = React.useCallback(() => {
    retryPreview.current = null;
    setPretranslatePreview(null);
    setPretranslateImportText('');
  }, []);
  const receivePreview = React.useCallback((next: ParsePreview) => {
    const previous = retryPreview.current;
    if (previous) {
      const expected = new Set(previous.missing_indices);
      if (previous.queue_id !== next.queue_id || next.entries.some(row => !expected.has(row.index))) {
        throw new Error('补翻结果包含其他队列或非缺失编号。请核对回复，或清空后重新导入。');
      }
      const filled = new Set(next.entries.map(row => row.index));
      next = {
        ...next,
        entries: [...previous.entries, ...next.entries].sort((a, b) => a.index - b.index),
        missing_indices: previous.missing_indices.filter(index => !filled.has(index)),
        error_count: previous.error_count + next.error_count,
        valid_count: previous.valid_count + next.valid_count,
        warning_count: previous.warning_count + next.warning_count,
        overwrite_count: previous.overwrite_count + next.overwrite_count,
        format_note: previous.format_note || next.format_note,
      };
    }
    retryPreview.current = null;
    setPretranslatePreview(next);
    return next;
  }, []);
  const [pretranslateBatchProgress, setPretranslateBatchProgress] =
    React.useState<PretranslateBatchProgress | null>(null);
  const [pretranslateLastPack, setPretranslateLastPack] =
    React.useState<ExportPackResult | null>(null);

  // 统一弹窗
  const [modal, setModal] = React.useState<NoticeModalSpec | null>(null);
  const toastTimersRef = React.useRef<
    Map<number, { remaining: number; startedAt: number | null; timeoutId: number | null }>
  >(new Map());
  const toastHoverRef = React.useRef(false);

  const clearToastTimer = React.useCallback((id: number) => {
    const entry = toastTimersRef.current.get(id);
    if (entry?.timeoutId !== null && entry?.timeoutId !== undefined) {
      window.clearTimeout(entry.timeoutId);
    }
    toastTimersRef.current.delete(id);
  }, []);

  const scheduleToastTimer = React.useCallback((id: number, delay: number) => {
    const timeoutId = window.setTimeout(() => {
      toastTimersRef.current.delete(id);
      setToasts((prev) => prev.filter((t) => t.id !== id));
    }, delay);
    toastTimersRef.current.set(id, {
      remaining: delay,
      startedAt: Date.now(),
      timeoutId,
    });
  }, []);

  const handleToastHoverChange = React.useCallback(
    (hovered: boolean) => {
      if (toastHoverRef.current === hovered) return;
      toastHoverRef.current = hovered;
      const now = Date.now();
      if (hovered) {
        for (const entry of toastTimersRef.current.values()) {
          if (entry.timeoutId !== null) {
            window.clearTimeout(entry.timeoutId);
            entry.timeoutId = null;
          }
          if (entry.startedAt !== null) {
            entry.remaining = Math.max(900, entry.remaining - (now - entry.startedAt));
            entry.startedAt = null;
          }
        }
      } else {
        for (const [id, entry] of toastTimersRef.current.entries()) {
          if (entry.timeoutId === null) {
            scheduleToastTimer(id, entry.remaining);
          }
        }
      }
    },
    [scheduleToastTimer]
  );

  React.useEffect(() => {
    const activeIds = new Set(toasts.map((t) => t.id));
    for (const id of toastTimersRef.current.keys()) {
      if (!activeIds.has(id)) clearToastTimer(id);
    }
  }, [clearToastTimer, toasts]);

  React.useEffect(() => {
    return () => {
      for (const entry of toastTimersRef.current.values()) {
        if (entry.timeoutId !== null) window.clearTimeout(entry.timeoutId);
      }
      toastTimersRef.current.clear();
    };
  }, []);

  const dismissToast = React.useCallback(
    (id: number) => {
      clearToastTimer(id);
      setToasts((prev) => prev.filter((t) => t.id !== id));
    },
    [clearToastTimer]
  );

  const pushToast = React.useCallback(
    (message: string, tone: ToastTone = 'info', durationMs = 3400) => {
      const id = toastSeqRef.current++;
      setToasts((prev) => [...prev.slice(-2), { id, tone, message }]);
      if (toastHoverRef.current) {
        toastTimersRef.current.set(id, {
          remaining: durationMs,
          startedAt: null,
          timeoutId: null,
        });
      } else {
        scheduleToastTimer(id, durationMs);
      }
    },
    [scheduleToastTimer]
  );

  const appendLog = React.useCallback((message: string, level: LogLevel = 'info') => {
    setStatusText(message);
    setStatusLevel(level);
    const id = logSeqRef.current++;
    setLogs((prev) => [...prev, { id, time: formatTimeStamp(), message, level }]);
  }, []);

  const showNotice = React.useCallback(
    (
      opts: Omit<NoticeModalSpec, 'onResolve'>
    ): Promise<{ confirmed: boolean; secondary: boolean; neverAgain: boolean }> =>
      new Promise((resolve) => {
        setModal({
          ...opts,
          onResolve: (action, neverAgain) => {
            setModal(null);
            resolve({ confirmed: action === 'confirm', secondary: action === 'secondary', neverAgain });
          },
        });
      }),
    []
  );

  const applyThemeClass = React.useCallback((next: ThemeState) => {
    setTheme(next);
    document.documentElement.classList.toggle('dark', next.is_dark);
  }, []);

  const formatModelOption = React.useCallback((id: string): ModelOption => {
    return {
      id,
      label: id.toLowerCase() === MAGPIE_OPENCODE_FREE_MODEL ? 'OpenCode 免费路由' : '',
    };
  }, []);

  const cachedModelsForUrl = React.useCallback(
    (url: string, usesLocal: boolean): ModelOption[] => {
      if (usesLocal) return [{ id: LOCAL_MODEL_ID, label: '本机托管' }];
      const key = normalizeAddressCacheKey(url);
      if (!key) return [];
      const list = fetchedModelsCacheRef.current[key] ?? [];
      return list.map(formatModelOption);
    },
    [formatModelOption]
  );

  const rememberProviderDraft = React.useCallback(
    (root: string, providerId: string, draft: ProviderDraftMemory) => {
      if (providerId === LOCAL_PROVIDER_ID) return;
      const scope = normalizeGameScopeKey(root);
      const nextScope = {
        ...(providerMemoryCacheRef.current[scope] ?? {}),
        [providerId]: draft,
      };
      providerMemoryCacheRef.current = {
        ...providerMemoryCacheRef.current,
        [scope]: nextScope,
      };
      writeProviderMemoryCache(providerMemoryCacheRef.current);
    },
    []
  );

  const getProviderMemory = React.useCallback(
    (root: string, providerId: string): ProviderDraftMemory | null => {
      const scope = normalizeGameScopeKey(root);
      return providerMemoryCacheRef.current[scope]?.[providerId] ?? null;
    },
    []
  );

  const applyConfigToForm = React.useCallback(
    (cfg: ConfigView, portForLocal?: number, rootOverride?: string, newGame = false) => {
      apiFormRevision.current++;
      const effectivePort = portForLocal ?? localPortRef.current;
      const usesLocal = !cfg.use_magpie && isLocalGatewayUrl(cfg.base_url, effectivePort);
      const providerId = cfg.use_magpie
        ? MAGPIE_PROVIDER_ID
        : usesLocal
          ? LOCAL_PROVIDER_ID
          : 'custom';
      const scopeRoot = rootOverride ?? loadedRootRef.current;
      const pendingUrl = pendingFreeUrlRef.current;
      const configAddress = normalizeAddressCacheKey(cfg.base_url);
      const canPreselect =
        providerId === MAGPIE_PROVIDER_ID &&
        !cfg.model.trim() &&
        (!scopeRoot || newGame) &&
        (configAddress === normalizeAddressCacheKey(MAGPIE_BASE_URL) ||
          configAddress === normalizeAddressCacheKey(pendingUrl ?? ''));
      const preselectedUrl = canPreselect ? pendingUrl : '';
      const effectiveBaseUrl = preselectedUrl || cfg.base_url;
      const effectiveModel = preselectedUrl ? MAGPIE_OPENCODE_FREE_MODEL : cfg.model;
      if (preselectedUrl && newGame) rememberPendingFreeUrl('');

      if (providerId !== LOCAL_PROVIDER_ID) {
        rememberProviderDraft(scopeRoot, providerId, {
          baseUrl: effectiveBaseUrl,
          model: effectiveModel,
        });
      }
      setSavedConfig(cfg);
      setSelectedProviderId(providerId);
      setBaseUrl(effectiveBaseUrl);
      setModel(effectiveModel);
      setModelOptions(cachedModelsForUrl(effectiveBaseUrl, usesLocal));
      setModelFetchStatus(
        preselectedUrl && newGame
          ? `已自动沿用刚配置的免费自动路由组（${effectiveModel}），点击「保存配置」写入当前游戏。`
          : ''
      );
      setDraftKey(EMPTY_KEY);
      setClearKey(false);
      setHasEncryptedKey(cfg.has_encrypted_key);
      setLastTestResult(null);
      setFontPreset(cfg.font_preset);
      setCustomFontPath(cfg.font_preset === CUSTOM_FONT_PRESET ? cfg.font : '');
      setParams(cfg.params);
    },
    [cachedModelsForUrl, rememberPendingFreeUrl, rememberProviderDraft]
  );

  const applyLoadedGame = React.useCallback(
    (
      loaded: LoadedGamePayload,
      {
        refreshConfig = true,
        refreshPack = true,
        portForLocal = localPortRef.current,
        packsOverride,
      }: {
        refreshConfig?: boolean;
        refreshPack?: boolean;
        portForLocal?: number;
        packsOverride?: BundledPackInfo[];
      } = {}
    ) => {
      const packs = packsOverride ?? bundledPacksRef.current;
      const switchedGame = loadedRootRef.current !== loaded.root;
      const recovery = loaded.installation.config_corrupt;
      const writableRoot = recovery ? '' : loaded.root;
      setGameRoot(loaded.root);
      setInstalled(loaded.installation.installed);
      setRecoveryRoot(recovery ? loaded.root : '');
      setLoadedRoot(writableRoot);
      loadedRootRef.current = writableRoot;
      setGamesHistory(loaded.games_history);
      setCacheStats(loaded.cache_stats);
      setGameStatus(loaded.installation.status);
      setConfigMissing(loaded.installation.config_missing);
      setDetectedPackId(loaded.installation.detected_pack_id);
      if (recovery) {
        applyConfigToForm(loaded.config, portForLocal, loaded.root);
        setSavedConfig(null);
        setSelectedPack(GENERIC_PACK_ID);
        setCustomPackDir('');
        setActivePage('games');
        appendLog(loaded.installation.status, 'error');
        return;
      }
      if (refreshPack) {
        setCustomPackDir(loaded.installation.custom_directory);
        const nextPack = loaded.installation.bundled_pack_id
          ? loaded.installation.bundled_pack_id
          : loaded.installation.custom_pack
            ? CUSTOM_FOLDER_PACK_ID
            : loaded.installation.detected_pack_id
              ? loaded.installation.detected_pack_id
              : GENERIC_PACK_ID;
        setSelectedPack(nextPack);
      }
      if (refreshConfig) {
        const newGame = switchedGame && loaded.has_saved_config === false && !loaded.installation.config_missing;
        applyConfigToForm(loaded.config, portForLocal, loaded.root, newGame);
      }
      appendLog(loaded.installation.status);
      if (
        refreshPack &&
        !loaded.installation.bundled_pack_id &&
        !loaded.installation.custom_pack &&
        loaded.installation.detected_pack_id
      ) {
        const matched = packs.find((p) => p.id === loaded.installation.detected_pack_id);
        const label = matched ? `${matched.name} 专属译文` : loaded.installation.detected_pack_id;
        appendLog(`已根据游戏特征自动匹配：${label}（${loaded.installation.detection_reason || "游戏特征"}）`, 'success');
      }
    },
    [appendLog, applyConfigToForm]
  );

  const syncFormToLocalModel = React.useCallback(
    (port: number) => {
      invalidateApiSelection();
      // 切往本机模型前保留当前非本机渠道（如 Magpie）的模型和地址，切回时自动恢复。
      if (selectedProviderIdRef.current !== LOCAL_PROVIDER_ID) {
        rememberProviderDraft(loadedRootRef.current, selectedProviderIdRef.current, {
          baseUrl: baseUrlRef.current,
          model: modelRef.current,
        });
      }
      const targetUrl = `http://127.0.0.1:${port}/v1`;
      setSelectedProviderId(LOCAL_PROVIDER_ID);
      setBaseUrl(targetUrl);
      setModel(LOCAL_MODEL_ID);
      setModelOptions([{ id: LOCAL_MODEL_ID, label: '本机托管' }]);
      setModelFetchStatus('');
      setDraftKey(EMPTY_KEY);
      // 后端保存本机网关地址时会自动忽略密钥；这里绝不能把 clearKey 置 true，否则用户切回云端 API 保存时会永久删除已加密的云端 Key。
      setClearKey(false);
      setLastTestResult(null);
    },
    [invalidateApiSelection, rememberProviderDraft]
  );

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
    invalidateApiSelection();
    const usesLocal = !savedConfig.use_magpie && isLocalGatewayUrl(savedConfig.base_url, localPort);
    const providerId = savedConfig.use_magpie
      ? MAGPIE_PROVIDER_ID
      : usesLocal
        ? LOCAL_PROVIDER_ID
        : 'custom';
    if (providerId !== LOCAL_PROVIDER_ID) {
      rememberProviderDraft(loadedRootRef.current, providerId, {
        baseUrl: savedConfig.base_url,
        model: savedConfig.model,
      });
    }
    setSelectedProviderId(providerId);
    setBaseUrl(savedConfig.base_url);
    setModel(savedConfig.model);
    setModelOptions(cachedModelsForUrl(savedConfig.base_url, usesLocal));
    setModelFetchStatus('');
    setDraftKey(EMPTY_KEY);
    setClearKey(false);
    setLastTestResult(null);
    pushToast('已还原未保存的 API 改动', 'info');
  }, [cachedModelsForUrl, invalidateApiSelection, localPort, pushToast, rememberProviderDraft, savedConfig]);

  const handleDiscardAdvancedChanges = React.useCallback(() => {
    if (!savedConfig) return;
    setParams(savedConfig.params);
    pushToast('已还原未保存的高级设置改动', 'info');
  }, [pushToast, savedConfig]);

  // 启动初始化并监听更新进度、本地模型事件和系统深浅色变化。
  React.useEffect(() => {
    let mounted = true;
    let unlistenProgress: (() => void) | undefined;
    let unlistenLocalStatus: (() => void) | undefined;
    let unlistenLocalDownload: (() => void) | undefined;
    let unlistenPretranslateBatch: (() => void) | undefined;
    let unlistenMagpieInstall: (() => void) | undefined;
    let unlistenMagpieSetup: (() => void) | undefined;
    let unlistenMagpieHost: (() => void) | undefined;
    let unlistenNavigatePage: (() => void) | undefined;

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
        bundledPacksRef.current = data.bundled_packs;
        setBundledPacks(data.bundled_packs);
        if (data.pack_warning) { appendLog(data.pack_warning, "error"); pushToast(data.pack_warning, "warning"); }
        setLocalSnapshot(data.local_snapshot);
        applyConfigToForm(data.config, data.local_snapshot.settings.port);

        const lastRoot = data.games_history.at(-1);
        if (lastRoot) {
          try {
            const loaded = await api.loadGame(lastRoot);
            if (mounted) {
              applyLoadedGame(loaded, {
                portForLocal: data.local_snapshot.settings.port,
                packsOverride: data.bundled_packs,
              });
            }
          } catch (err) {
            if (mounted) appendLog(`无法恢复上次选择的游戏：${errorMessage(err)}`, 'error');
          }
        }
        if (!mounted) return;
        finishStartup();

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

    listen<MagpieInstallProgress>('magpie-install-progress', (event) => {
      if (mounted) setMagpieInstallProgress(event.payload);
    })
      .then((fn) => {
        if (!mounted) fn();
        else unlistenMagpieInstall = fn;
      })
      .catch(() => {});

    listen<MagpieSetupProgress>('magpie-setup-progress', (event) => {
      if (mounted) setMagpieSetupProgress(event.payload);
    })
      .then((fn) => {
        if (!mounted) fn();
        else unlistenMagpieSetup = fn;
      })
      .catch(() => {});

    listen<MagpieHostEvent>('magpie-status-changed', (event) => {
      if (!mounted) return;
      setMagpieHosted(event.payload.hosted);
      setMagpiePanelRefreshToken((token) => token + 1);
    })
      .then((fn) => {
        if (!mounted) fn();
        else unlistenMagpieHost = fn;
      })
      .catch(() => {});

    listen<PageId>('navigate-page', (event) => {
      if (mounted) setActivePage(event.payload);
    })
      .then((fn) => {
        if (!mounted) fn();
        else unlistenNavigatePage = fn;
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
      unlistenMagpieInstall?.();
      unlistenMagpieSetup?.();
      unlistenMagpieHost?.();
      unlistenNavigatePage?.();
      media.removeEventListener('change', onSystemThemeChange);
    };
  }, [appendLog, applyConfigToForm, applyLoadedGame, applyThemeClass]);

  const closePendingRef = React.useRef(false);
  const askMagpieExitDecision = async (
    precheckedAction?: MagpieExitAction
  ): Promise<boolean | undefined> => {
    const action = precheckedAction ?? (await api.magpieExitAction());
    if (action !== 'prompt_orphan') return undefined;
    const { confirmed } = await showNotice({
      mode: 'confirm',
      tone: 'info',
      title: '关闭 Magpie CLI（无界面版）',
      body: '检测到上次异常退出后仍在运行的托管实例。是否停止该实例？',
      confirmText: '是',
      cancelText: '否（保持运行）',
    });
    return confirmed;
  };

  // 更新器也会直接退出主进程，必须先保护粘贴框、补翻预览及配置编辑。
  const confirmExitEdits = async (updating = false) => {
    if (!anyConfigDirty && !pretranslatePreview && !retryPreview.current && !pretranslateImportText.trim()) return true;
    const { confirmed } = await showNotice({
      mode: 'confirm',
      tone: 'info',
      title: '有未保存的更改',
      body: updating
        ? '更新将重启管理器，尚未保存的配置、预译文输入和预览都会丢失。确定继续？'
        : '退出后将丢失尚未保存的配置、预译文输入或预览。确定退出？',
      confirmText: updating ? '放弃修改并更新' : '放弃并退出',
      cancelText: '继续编辑',
    });
    return confirmed;
  };

  const handleCloseRequest = React.useEffectEvent(async () => {
    if (closePendingRef.current) return;
    if (busy || magpieTaskActive) {
      pushToast(CLOSE_BLOCKED_MESSAGE, 'warning');
      return;
    }
    // 系统快捷键也能请求关闭，避免用退出提示覆盖正在等待回应的弹窗。
    if (modal) return;

    closePendingRef.current = true;
    try {
      // 开启本地模型托管或托管运行 Magpie CLI 时，点关闭直接缩入系统托盘，不丢失窗口内未保存的编辑态；
      // 仅在真正退出时提醒未保存更改与上次崩溃遗留的 Magpie CLI。
      const magpieAction = await api.magpieExitAction();
      const willMinimizeToTray = localEnabled || magpieAction === 'auto_stop';
      let stopMagpieCli: boolean | undefined;
      if (!willMinimizeToTray) {
        if (!(await confirmExitEdits())) return;
        stopMagpieCli = await askMagpieExitDecision(magpieAction);
      }
      const res = await api.finishWindowClose(stopMagpieCli);
      if (res.minimized_to_tray) {
        if (res.show_tray_hint) {
          if (res.tray_reason === 'local' || res.tray_reason === 'both') {
            setLocalSnapshot((prev) =>
              prev ? { ...prev, settings: { ...prev.settings, tray_hint_shown: true } } : prev
            );
          }
          const hint =
            res.tray_reason === 'both'
              ? '本地模型与 Magpie 网关正在后台托管运行，管理器已隐藏至系统托盘（右键托盘图标可完全退出）。'
              : res.tray_reason === 'magpie'
                ? 'Magpie 网关正在后台运行，管理器已隐藏至系统托盘。右键托盘图标可完全退出管理器，退出时会保留与 Magpie 桌面客户端共用的网关。'
                : '本地模型已开启，管理器已隐藏至系统托盘（右键托盘图标可完全退出）。';
          appendLog(hint);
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

  const handleTrayExitRequest = React.useEffectEvent(async () => {
    if (closePendingRef.current) return;
    if (busy || magpieTaskActive) {
      pushToast(CLOSE_BLOCKED_MESSAGE, 'warning');
      return;
    }
    if (modal) return;

    closePendingRef.current = true;
    try {
      if (!(await confirmExitEdits())) return;
      const stopMagpieCli = await askMagpieExitDecision();
      await api.localExitApp(stopMagpieCli);
    } catch (err) {
      pushToast(`退出管理器失败：${errorMessage(err)}`, 'error');
    } finally {
      closePendingRef.current = false;
    }
  });

  React.useEffect(() => {
    const win = getCurrentWindow();
    let disposed = false;
    let unlisten: (() => void) | undefined;
    let unlistenTrayExit: (() => void) | undefined;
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

    listen('request-app-exit', () => {
      if (!disposed) void handleTrayExitRequest();
    })
      .then((fn) => {
        if (disposed) fn();
        else unlistenTrayExit = fn;
      })
      .catch(() => {});

    return () => {
      disposed = true;
      unlisten?.();
      unlistenTrayExit?.();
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

  const describeAutoDetectedPack = React.useCallback((loaded: LoadedGamePayload): string | null => {
    const id = loaded.installation.detected_pack_id;
    if (!id || loaded.installation.bundled_pack_id || loaded.installation.custom_pack) {
      return null;
    }
    const found = bundledPacksRef.current.find((p) => p.id === id);
    return found ? `${found.name} 专属译文` : id;
  }, []);

  const confirmDiscardPreviewIfAny = React.useCallback(async () => {
    if (!pretranslatePreview && !pretranslateImportText.trim() && !retryPreview.current) return true;
    const { confirmed } = await showNotice({
      mode: 'confirm', tone: 'info', title: '放弃未提交的预译文？',
      body: '继续将清空粘贴框和未写入草稿的预览。', confirmText: '放弃并继续', cancelText: '取消',
    });
    return confirmed;
  }, [pretranslatePreview, pretranslateImportText, showNotice]);

  const handleLoadGame = React.useCallback(
    async (overrideRoot?: string): Promise<LoadedGamePayload | null> => {
      if (!(await confirmDiscardIfDirty('读取游戏配置'))) return null;
      const target = overrideRoot ?? gameRoot;
      if (!samePathIgnoreCase(target, selectedRoot) && !(await confirmDiscardPreviewIfAny())) return null;
      const loaded = await api.loadGame(target);
      applyLoadedGame(loaded);
      return loaded.installation.config_corrupt ? null : loaded;
    },
    [applyLoadedGame, confirmDiscardIfDirty, confirmDiscardPreviewIfAny, gameRoot, selectedRoot]
  );

  const handleReloadOrSelectGame = (overrideRoot?: string) => {
    void runTask('load-game', async () => {
      const loaded = await handleLoadGame(overrideRoot);
      if (!loaded) return;
      const detected = describeAutoDetectedPack(loaded);
      pushToast(
        detected ? `已读取游戏，已自动匹配：${detected}` : '已读取游戏状态与配置',
        'success'
      );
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
        const loaded = await handleLoadGame(picked);
        if (!loaded) return;
        const detected = describeAutoDetectedPack(loaded);
        pushToast(
          detected ? `已加载游戏目录，已自动匹配：${detected}` : '已加载所选游戏目录',
          'success'
        );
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
        if (chunkDetailSeqRef.current === seq && root === loadedRootRef.current &&
            session.queue_id === detail.queue_id) {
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
        if (root !== loadedRootRef.current) return;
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

  // 同一目录进入或退出恢复模式时，保留未提交的预览。
  React.useEffect(() => {
    clearImport();
  }, [selectedRoot, clearImport]);

  React.useEffect(() => {
    let active = true;
    ++chunkDetailSeqRef.current;
    ++chunkSizeSeqRef.current;
    setPretranslateSession(null);
    setPretranslateBatchProgress(null);
    setPretranslateLastPack(null);
    setPretranslateChunkIndex(0);
    setPretranslateChunkDetail(null);
    if (!loadedRoot) return;
    void api
      .pretranslateGetSession(loadedRoot)
      .then((session) => {
        if (!active) return;
        setPretranslateSession(session);
        void refreshPretranslateChunkDetail(loadedRoot, 0, session);
      })
      .catch(() => {
        if (active) setPretranslateSession(null);
      });
    return () => {
      active = false;
    };
  }, [loadedRoot, refreshPretranslateChunkDetail]);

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
            const preview = receivePreview(await api.pretranslatePreviewImportFile(
              loadedRoot,
              pretranslateChunkIndex,
              firstPath
            ));
            const msg = `已解析拖入文件（${preview.detected_format}）：有效 ${preview.valid_count} 条${
              preview.missing_indices.length > 0
                ? `，缺失 ${preview.missing_indices.length} 条`
                : ''
            }。`;
            appendLog(msg, 'success');
            pushToast(msg, preview.error_count > 0 || preview.warning_count > 0 ? 'warning' : 'success');
          });
          return;
        }
        if (/\.(?:txt|jsonl)$/i.test(firstPath)) {
          void runTask('pretranslate-import-queue', async () => {
            if (!(await confirmDiscardPreviewIfAny())) return;
            const session = await api.pretranslateImportQueueFile(
              loadedRoot,
              firstPath,
              pretranslateSession.chunk_size || 120
            );
            setPretranslateSession(session);
            setPretranslateChunkIndex(0);
            clearImport();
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
          const loaded = await handleLoadGame(item.root);
          if (!loaded) return;
          setActivePage('games');
          const detected = describeAutoDetectedPack(loaded);
          pushToast(
            detected ? `已加载拖入的游戏目录，已自动匹配：${detected}` : '已加载拖入的游戏目录',
            'success'
          );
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
          setSelectedPack(CUSTOM_FOLDER_PACK_ID);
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
      describeAutoDetectedPack,
      handleLoadGame,
      loadedRoot,
      pretranslateChunkIndex,
      pretranslateSession?.chunk_size,
      pretranslateSession?.exists,
      pretranslateSession?.total_items,
      clearImport,
      confirmDiscardPreviewIfAny,
      receivePreview,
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

  const launchGame = async (root: string) => {
    await api.launchGame(root);
    appendLog(`已启动游戏：${root}`, 'success');
  };

  const handleInstall = () => {
    void runTask('install', async () => {
      const activeBundledPack = bundledPacks.find((p) => p.id === selectedPack) ?? null;
      const customMode = selectedPack === CUSTOM_FOLDER_PACK_ID;

      if (activeBundledPack) {
        const { confirmed } = await showNotice({
          mode: 'confirm',
          tone: 'info',
          title: '安装专属译文',
          body: `确认所选游戏是 ${activeBundledPack.name}？专属译文将覆盖已有预译文，并保存备份。`,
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
          pack: selectedPack,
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

      applyLoadedGame(result.loaded);
      await refreshPretranslateSessionForCurrentGame(result.loaded.root);
      const imported =
        result.imported_count > 0
          ? `已导入 ${result.imported_count} 条译文。`
          : '模组文件已更新。';
      appendLog(`汉化成功。${imported}`, 'success');

      if (noticeInstallSuccess) {
        const usesMagpie = result.loaded.config.use_magpie;
        const usesLocal = !usesMagpie && isLocalGatewayUrl(result.loaded.config.base_url, localPort);
        const { neverAgain, secondary: shouldLaunch } = await showNotice({
          mode: 'alert',
          tone: 'success',
          title: '汉化成功！',
          body: `${imported}\n请重新启动游戏后生效。`,
          tip: usesMagpie && result.loaded.config.model
            ? magpieHosted
              ? '当前由管理器托管 Magpie CLI，关闭窗口将自动收进系统托盘以保持游戏实时翻译；右键托盘图标可完全退出。'
              : '实时翻译需要保持 Magpie 网关运行；由管理器拉起 CLI 后，关闭窗口会自动收进系统托盘。'
            : usesLocal
            ? '当前游戏使用本机模型翻译，玩游戏时请保持本管理器在系统托盘运行（退出游戏后将自动释放显存）。'
            : undefined,
          showNeverAgain: true,
          secondaryAction: (
            <>
              <Play className="h-3.5 w-3.5" />
              启动游戏
            </>
          ),
        });
        if (neverAgain) {
          try {
            await api.setInstallSuccessNotice(false);
            setNoticeInstallSuccess(false);
          } catch (err) {
            appendLog(`未能保存成功提示设置：${errorMessage(err)}`, 'error');
            pushToast('未能保存成功提示设置', 'warning');
          }
        }
        if (shouldLaunch) await launchGame(result.loaded.root);
      } else {
        pushToast(`汉化成功！${imported}请重启游戏生效`, 'success');
      }
    });
  };

  const handleResetDamagedConfig = () => {
    if (!recoveryRoot || !samePathIgnoreCase(gameRoot, recoveryRoot)) return;
    void runTask('save-config', async () => {
      const { confirmed } = await showNotice({
        mode: 'confirm', tone: 'danger', title: '备份并重建损坏的配置？',
        body: '将原文件保留在备份快照中，并用默认参数重建 config.json。模型和密钥留空，缓存、预译文和存档保持不变。\n\n' + recoveryRoot,
        confirmText: '备份并重建',
      });
      if (!confirmed) return;
      applyLoadedGame(await api.resetDamagedConfig(recoveryRoot));
      pushToast('已重建配置，使用实时翻译前请重新设置模型。', 'success');
    });
  };

  const handleUninstall = () => {
    if (!selectedRoot || !samePathIgnoreCase(gameRoot, selectedRoot)) return;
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
      const loaded = await api.uninstallMod(selectedRoot, purgeAll);
      applyLoadedGame(loaded, { refreshConfig: purgeAll });
      appendLog('汉化已卸载，原始游戏文件和存档未修改。', 'success');
      pushToast('汉化已卸载', 'success');
    });
  };

  const refreshAfterConfigSave = async () => {
    if (!loadedRoot) return;
    if (configMissing) {
      // 配置补齐后重新判断可升级状态，同时保留尚未安装的资源选择。
      applyLoadedGame(await api.loadGame(loadedRoot), { refreshConfig: false, refreshPack: false });
    } else {
      void api.getCacheStats(loadedRoot).then(setCacheStats).catch(() => {});
    }
    await refreshPretranslateSessionForCurrentGame(loadedRoot);
  };

  const handleSaveConfig = () => {
    void runTask('save-config', async () => {
      const updated = await api.saveConfig(buildFormInput());
      applyConfigToForm(updated);
      await refreshAfterConfigSave();
      appendLog('配置已保存，请重新启动游戏生效。', 'success');
      pushToast('配置已保存，重启游戏后生效', 'success');
    });
  };

  const changeApiAddress = (address: string) => {
    if (address !== baseUrl) {
      invalidateApiSelection();
      setDraftKey(EMPTY_KEY);
    }
    setMagpieGatewayError('');
    setBaseUrl(address);
  };

  const handleInstallMagpieCli = React.useCallback(async () => {
    if (magpieInstallingRef.current || magpieSettingUpFreeRef.current) return;
    magpieInstallingRef.current = true;
    setMagpieInstalling(true);
    setMagpieInstallMessage('');
    setMagpieGatewayError('');
    setMagpieInstallProgress({
      stage: 'preparing',
      message: '正在通过 WinGet 查找 Magpie CLI…',
      detail: '',
      percent: null,
    });
    appendLog('正在通过 WinGet 安装 Magpie CLI…');
    try {
      await api.magpieInstallCli();
      setMagpieInstallMessage('Magpie CLI 已安装，可以直接启动网关或在软件内配置。');
      appendLog('Magpie CLI 已通过 WinGet 安装完成。', 'success');
      pushToast('Magpie CLI 安装完成', 'success');
    } catch (err) {
      const reason = errorMessage(err);
      setMagpieInstallMessage(reason);
      appendLog(reason, 'error');
    } finally {
      magpieInstallingRef.current = false;
      setMagpieInstalling(false);
      setMagpieInstallProgress(null);
      setMagpieProbeToken((token) => token + 1);
    }
  }, [appendLog, pushToast]);

  const handleSetupMagpieOpencodeFree = React.useCallback(
    async (returnToApi = false) => {
      if (
        magpieSettingUpFreeRef.current ||
        magpieInstallingRef.current ||
        magpieGatewayBusyRef.current
      ) {
        return;
      }
      magpieSettingUpFreeRef.current = true;
      setMagpieSettingUpFree(true);
      setMagpieGatewayError('');
      setMagpieInstallMessage('');
      setMagpieSetupProgress({
        stage: 'checking',
        message: '正在检查本机 Magpie 环境…',
        detail: '',
        percent: 5,
      });
      const originRoot = loadedRootRef.current;
      const originProvider = selectedProviderIdRef.current;
      const originAddress = baseUrlRef.current;
      const originModel = modelRef.current;
      const revision = apiFormRevision.current;
      const sameForm = () =>
        revision === apiFormRevision.current &&
        originRoot === loadedRootRef.current &&
        originProvider === selectedProviderIdRef.current &&
        originAddress === baseUrlRef.current &&
        originModel === modelRef.current;
      const targetAddress =
        originProvider === MAGPIE_PROVIDER_ID && originAddress.trim() ? originAddress.trim() : MAGPIE_BASE_URL;
      appendLog('正在自动配置 Magpie（OpenCode Zen 免费插件与自动路由组）…');
      try {
        const result = await api.magpieSetupOpencodeFree(targetAddress);
        const resolvedUrl = result.status.base_url;
        setMagpieHosted(result.status.managed_by_app);
        const cacheKey = normalizeAddressCacheKey(resolvedUrl);
        if (cacheKey) {
          fetchedModelsCacheRef.current = {
            ...fetchedModelsCacheRef.current,
            [cacheKey]: result.models,
          };
          writeFetchedModelsCache(fetchedModelsCacheRef.current);
        }
        // 安装期间可以切换游戏或编辑表单，模型目录可缓存，选中操作只属于发起时的表单。
        if (!sameForm()) {
          const message = 'Magpie 免费路由组已就绪。你已切换游戏或翻译设置，可在「翻译方式」中选择该组。';
          appendLog(message, 'success');
          pushToast(message, 'info');
          return;
        }
        setSelectedProviderId(MAGPIE_PROVIDER_ID);
        setClearKey(false);
        setDraftKey(EMPTY_KEY);
        setBaseUrl(resolvedUrl);
        setModel(result.model);
        setLastTestResult(null);

        setModelOptions(result.models.map(formatModelOption));
        rememberProviderDraft(originRoot, MAGPIE_PROVIDER_ID, { baseUrl: resolvedUrl, model: result.model });
        if (!originRoot) rememberPendingFreeUrl(resolvedUrl);

        const steps: string[] = [];
        if (result.installed_cli) steps.push('已安装 Magpie CLI');
        if (result.installed_plugin) steps.push('已安装 OpenCode Zen 免费插件');
        if (result.signed_in) steps.push('已启用免费公共凭证');
        steps.push(result.group_created ? '已创建免费自动路由组' : '已同步免费自动路由组');
        const stepSummary = steps.join('、');

        const nextHint = originRoot
          ? `已自动配置并选中 ${result.model}（共 ${result.models.length} 项可用），点击「保存配置」或「测试连接 / 翻译」即可使用。`
          : `已预选 ${result.model}。读取尚无配置且使用默认 Magpie 地址的游戏时会自动选中，保存后生效。`;
        setModelFetchStatus(nextHint);
        setMagpieInstallMessage(
          `${stepSummary}，已在翻译器中自动选中 ${result.model}。`
        );
        appendLog(`${stepSummary}，已自动选中 ${result.model}。`, 'success');
        pushToast(
          originRoot
            ? `已自动配置并选中 ${result.model}，记得保存配置`
            : `已自动配置并预选 ${result.model}`,
          'success'
        );
        if (returnToApi) {
          setActivePage((page) => page === 'magpie' ? 'api' : page);
        }
      } catch (err) {
        const reason = errorMessage(err);
        if (sameForm()) {
          setMagpieGatewayError(reason);
          setMagpieInstallMessage(reason);
        }
        appendLog(`自动配置 Magpie 免费模型失败：${reason}`, 'error');
        pushToast(`自动配置失败：${reason}`, 'error');
      } finally {
        magpieSettingUpFreeRef.current = false;
        setMagpieSettingUpFree(false);
        setMagpieSetupProgress(null);
        setMagpieProbeToken((token) => token + 1);
        setMagpiePanelRefreshToken((token) => token + 1);
      }
    },
    [appendLog, formatModelOption, pushToast, rememberPendingFreeUrl, rememberProviderDraft]
  );

  const handleStartMagpieGateway = React.useCallback(async () => {
    if (
      magpieGatewayBusyRef.current ||
      magpieInstallingRef.current ||
      magpieSettingUpFreeRef.current
    ) {
      return;
    }
    magpieGatewayBusyRef.current = true;
    setMagpieGatewayBusy('starting');
    setMagpieGatewayError('');
    const targetAddress = baseUrlRef.current.trim() || MAGPIE_BASE_URL;
    appendLog('正在启动 Magpie CLI 网关…');
    try {
      const status = await api.magpieStartGateway(targetAddress);
      setMagpieHosted(status.managed_by_app);
      if (status.version) {
        const msg = status.managed_by_app
          ? `Magpie 网关已启动并由管理器托管（${status.base_url}），关闭窗口将自动收进系统托盘。`
          : `已检测到运行中的 Magpie 网关（${status.base_url}）。`;
        appendLog(msg, 'success');
        pushToast(
          status.managed_by_app ? 'Magpie 网关已启动（关闭窗口将进托盘）' : '已连接 Magpie 网关',
          'success'
        );
      } else {
        const msg = 'Magpie 进程已启动，但当前网关地址尚未响应，请检查端口或点击「重新检测」。';
        appendLog(msg, 'info');
        pushToast(msg, 'warning');
      }
    } catch (err) {
      const reason = errorMessage(err);
      setMagpieGatewayError(reason);
      appendLog(`启动 Magpie 网关失败：${reason}`, 'error');
      pushToast(`启动 Magpie 网关失败：${reason}`, 'error');
    } finally {
      magpieGatewayBusyRef.current = false;
      setMagpieGatewayBusy(null);
      setMagpiePanelRefreshToken((token) => token + 1);
    }
  }, [appendLog, pushToast]);

  const handleStopMagpieGateway = React.useCallback(async () => {
    if (
      magpieGatewayBusyRef.current ||
      magpieInstallingRef.current ||
      magpieSettingUpFreeRef.current
    ) {
      return;
    }
    magpieGatewayBusyRef.current = true;
    setMagpieGatewayBusy('stopping');
    setMagpieGatewayError('');
    try {
      const stopped = await api.magpieStopGateway();
      setMagpieHosted(false);
      if (stopped) {
        appendLog('已停止管理器托管的 Magpie CLI 网关。');
        pushToast('已停止托管的 Magpie 网关', 'info');
      }
    } catch (err) {
      const reason = errorMessage(err);
      setMagpieGatewayError(reason);
      appendLog(`停止 Magpie 网关失败：${reason}`, 'error');
      pushToast(`停止 Magpie 网关失败：${reason}`, 'error');
    } finally {
      magpieGatewayBusyRef.current = false;
      setMagpieGatewayBusy(null);
      setMagpiePanelRefreshToken((token) => token + 1);
    }
  }, [appendLog, pushToast]);

  const handleSelectProvider = (providerId: string) => {
    // 重复点击当前已选中的渠道时不做任何变更，避免误清空模型与下拉列表。
    if (providerId === selectedProviderId) return;
    invalidateApiSelection();
    if (selectedProviderId !== LOCAL_PROVIDER_ID) {
      rememberProviderDraft(loadedRootRef.current, selectedProviderId, {
        baseUrl,
        model,
      });
    }
    if (providerId === LOCAL_PROVIDER_ID) {
      syncFormToLocalModel(localPort);
      return;
    }
    setSelectedProviderId(providerId);
    setClearKey(false);
    setModelFetchStatus('');
    setLastTestResult(null);
    if (providerId === MAGPIE_PROVIDER_ID) {
      const remembered = getProviderMemory(loadedRootRef.current, MAGPIE_PROVIDER_ID);
      const nextUrl =
        remembered?.baseUrl.trim() ||
        (savedConfig?.use_magpie && savedConfig.base_url.trim()
          ? savedConfig.base_url
          : MAGPIE_BASE_URL);
      const nextModel =
        remembered !== null
          ? remembered.model
          : savedConfig?.use_magpie
            ? savedConfig.model
            : '';
      changeApiAddress(nextUrl);
      setModel(nextModel);
      setModelOptions(cachedModelsForUrl(nextUrl, false));
      return;
    }
    const remembered = getProviderMemory(loadedRootRef.current, 'custom');
    const nextUrl =
      remembered?.baseUrl.trim() ||
      (savedConfig && hasLegacyApi ? savedConfig.base_url : baseUrl);
    const nextModel =
      remembered !== null
        ? remembered.model
        : savedConfig && hasLegacyApi
          ? savedConfig.model
          : '';
    changeApiAddress(nextUrl);
    setModel(nextModel);
    setModelOptions(cachedModelsForUrl(nextUrl, false));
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
      if (selectedProviderIdRef.current !== LOCAL_PROVIDER_ID) {
        rememberProviderDraft(loadedRoot, selectedProviderIdRef.current, {
          baseUrl: baseUrlRef.current,
          model: modelRef.current,
        });
      }
      const updated = await api.saveConfig({
        ...buildFormInput(loadedRoot),
        base_url: localUrl,
        use_magpie: false,
        model: LOCAL_MODEL_ID,
        new_api_key: EMPTY_KEY,
        clear_key: true,
      });
      applyConfigToForm(updated, currentSnap.settings.port);
      await refreshAfterConfigSave();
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
      if (!(await confirmDiscardPreviewIfAny())) return;
      appendLog('正在扫描游戏脚本（.rpy / .rpa）并提取待译原文…');
      const session = await api.pretranslateExtract(
        loadedRoot,
        includeAlreadyTranslated,
        chunkSize
      );
      setPretranslateSession(session);
      setPretranslateChunkIndex(0);
      clearImport();
      await refreshPretranslateChunkDetail(loadedRoot, 0, session);
      const msg = session.stats.rpyc_only
        ? `扫描完成：发现 ${session.stats.rpyc_files_found} 个编译文件，未能读取，请查看警告。`
        : `扫描完成：待译 ${session.total_items} 条（已跳过已译 ${session.stats.skipped_existing} 条），共分 ${session.chunks.length} 片。`;
      appendLog(msg, session.stats.rpyc_only ? 'info' : 'success');
      pushToast(msg, session.stats.rpyc_only ? 'warning' : 'success');
    });
  };

  const handlePretranslateImportCacheQueue = (chunkSize: number) => {
    if (!loadedRoot) return;
    void runTask('pretranslate-import-queue', async () => {
      if (!(await confirmDiscardPreviewIfAny())) return;
      const session = await api.pretranslateImportGameCacheQueue(loadedRoot, chunkSize);
      setPretranslateSession(session);
      setPretranslateChunkIndex(0);
      clearImport();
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
      if (!(await confirmDiscardPreviewIfAny())) return;
      const session = await api.pretranslateImportQueueFile(loadedRoot, picked, chunkSize);
      setPretranslateSession(session);
      setPretranslateChunkIndex(0);
      clearImport();
      await refreshPretranslateChunkDetail(loadedRoot, 0, session);
      const msg = `已从外部文件导入 ${session.total_items} 条原文，共分 ${session.chunks.length} 片。`;
      appendLog(msg, 'success');
      pushToast(msg, 'success');
    });
  };

  const handlePretranslateChangeChunkSize = (chunkSize: number) => {
    if (!loadedRoot) return;
    void (async () => {
      if (!(await confirmDiscardPreviewIfAny())) return;
      const seq = ++chunkSizeSeqRef.current;
      try {
        const session = await api.pretranslateSetChunkSize(loadedRoot, chunkSize);
        if (chunkSizeSeqRef.current !== seq || loadedRootRef.current !== loadedRoot) return;
        setPretranslateSession(session);
        const safeIdx = Math.min(pretranslateChunkIndex, Math.max(0, session.chunks.length - 1));
        setPretranslateChunkIndex(safeIdx);
        clearImport();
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
      clearImport();
      appendLog(clearDraft ? '已重置预译文队列并清空草稿。' : '已重置预译文队列（保留草稿）。', 'info');
      pushToast('已重置预译文队列', 'info');
    });
  };

  const handlePretranslateSelectChunk = (chunkIdx: number) => {
    if (chunkIdx === pretranslateChunkIndex) return;
    void (async () => {
      if (!(await confirmDiscardPreviewIfAny())) return;
      setPretranslateChunkIndex(chunkIdx);
      clearImport();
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
        if (onlyIndices && pretranslatePreview && loadedRootRef.current === loadedRoot) {
          retryPreview.current = pretranslatePreview;
          setPretranslateImportText('');
        }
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
      const preview = receivePreview(await api.pretranslatePreviewImport(
        loadedRoot,
        pretranslateChunkIndex,
        pretranslateImportText
      ));
      const msg = `解析完成（${preview.detected_format}）：有效 ${preview.valid_count} 条，告警 ${preview.warning_count} 条，缺失 ${preview.missing_indices.length} 条。`;
      appendLog(msg, 'success');
      pushToast(msg, preview.error_count > 0 || preview.warning_count > 0 || preview.missing_indices.length > 0 ? 'warning' : 'success');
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
      const preview = receivePreview(await api.pretranslatePreviewImportFile(
        loadedRoot,
        pretranslateChunkIndex,
        picked
      ));
      const msg = `已解析文件（${preview.detected_format}）：有效 ${preview.valid_count} 条，告警 ${preview.warning_count} 条。`;
      appendLog(msg, 'success');
      pushToast(msg, preview.error_count > 0 || preview.warning_count > 0 ? 'warning' : 'success');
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
    if (!loadedRoot || !pretranslatePreview || pretranslatePreview.error_count) return;
    const payload = pretranslatePreview.entries
      .filter((e) => e.translation.trim().length > 0)
      .map(({ source, translation, draft_revision }) => ({ source, translation, draft_revision }));
    if (payload.length === 0) return;

    void runTask('pretranslate-commit', async () => {
      const note = pretranslatePreview.format_note;
      const count = pretranslatePreview.overwrite_count;
      if (note || count) {
        const { confirmed } = await showNotice({
          mode: 'confirm', tone: 'info', title: '核对待写入的译文',
          body: [note, count ? '将覆盖已有草稿 ' + count + ' 条。' : ''].filter(Boolean).join('\n'),
          confirmText: '已核对，继续写入', cancelText: '返回检查',
        });
        if (!confirmed) return;
      }
      const res = await api.pretranslateCommitDraft(loadedRoot, payload, pretranslatePreview.queue_id);
      setPretranslateSession(res.session);
      clearImport();
      await refreshPretranslateChunkDetail(loadedRoot, pretranslateChunkIndex, res.session);
      const msg = `已写入 ${res.saved_count} 条译文到草稿（累计进度 ${res.session.translated_count}/${res.session.total_items}）。`;
      appendLog(msg, 'success');
      pushToast(msg, 'success');
    });
  };

  const handlePretranslateSaveSingleDraft = async (
    source: string, translation: string, draftRevision: string, queueId: string
  ) => {
    if (!loadedRoot) return false;
    let saved = false;
    await runTask('pretranslate-commit', async () => {
      const res = await api.pretranslateCommitDraft(loadedRoot, [{ source, translation, draft_revision: draftRevision }], queueId);
      saved = true;
      setPretranslateSession(res.session);
      await refreshPretranslateChunkDetail(loadedRoot, pretranslateChunkIndex, res.session);
      pushToast('已保存该条译文修改', 'success');
    });
    return saved;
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
        const failed = Boolean(res.last_error || res.failed_in_run);
        const msg = (res.cancelled ? '批翻已暂停' : '批翻结束') +
          '，已保存 ' + res.translated_in_run + ' 条，失败 ' + res.failed_in_run +
          ' 条，未处理 ' + res.unprocessed + ' 条。' + res.last_error;
        appendLog(msg, failed ? 'error' : res.cancelled ? 'info' : 'success');
        pushToast(msg, failed ? 'warning' : res.cancelled ? 'info' : 'success');
      } finally {
        setPretranslateBatchProgress(null);
      }
    });
  };

  const handlePretranslateCancelAutoBatch = () => {
    void api.pretranslateCancelAutoBatch().then(accepted => {
      if (!accepted) pushToast('当前没有可暂停的批翻任务。', 'info');
    }).catch(err => pushToast(errorMessage(err), 'error'));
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
    setSelectedPack(CUSTOM_FOLDER_PACK_ID);
    setCustomPackDir(packDir);
    setActivePage('games');
    appendLog(`已将预译文副本设为自定义汉化包：${packDir}`, 'success');
    pushToast('已设为自定义汉化包，点击「安装 / 升级」即可带备份事务写入游戏', 'success');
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
      const cacheKey = normalizeAddressCacheKey(baseUrl);
      if (cacheKey) {
        fetchedModelsCacheRef.current = {
          ...fetchedModelsCacheRef.current,
          [cacheKey]: fetched,
        };
        writeFetchedModelsCache(fetchedModelsCacheRef.current);
      }
      setModelOptions(fetched.map(formatModelOption));
      if (selectedProviderId !== MAGPIE_PROVIDER_ID && !model.trim() && fetched.length > 0) {
        setModel(fetched[0]);
      }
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
        selectedPack,
        selectedPack === CUSTOM_FOLDER_PACK_ID ? customPackDir.trim() || undefined : undefined,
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
    if (magpieTaskActive) {
      pushToast('请等待 Magpie 操作完成后再更新。', 'warning');
      return;
    }
    void runTask('apply-update', async () => {
      if (!release?.available || !(await confirmExitEdits(true))) return;
      appendLog('正在下载并校验更新…');
      await api.applyUpdate();
    });
  };

  const handleValidateTranslations = () => {
    void runTask('validate-pack', async () => {
      const res = await api.validateTranslations(selectedPack, customPackDir, params.protected_names);
      const msg = `${res.label}校验通过：${res.count} 条译文，无重复原文。`;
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
    if (!selectedRoot) return;
    void runTask('list-backups', async () => {
      const list = await api.listBackups(selectedRoot);
      // 缓存等局部快照不能修复损坏的配置。
      setBackupList(recoveryRoot ? list.filter((entry) =>
        [...entry.files, ...entry.absent_files].some((p) => p.toLowerCase() === 'live_translator/config.json')
      ) : list);
      setRestoreDialogOpen(true);
    });
  };

  const handleRestoreBackup = (entry: BackupEntry) => {
    if (!selectedRoot) return;
    void runTask('restore-backup', async () => {
      // 缓存快照只影响磁盘上的缓存，保留正在编辑的密钥、提示词和安装选项。
      const affected = [...entry.files, ...entry.absent_files].map((path) => path.toLowerCase());
      const refreshConfig = affected.includes('live_translator/config.json');
      const refreshPack = affected.includes('live_translator/installation.json');
      if (refreshConfig && !(await confirmDiscardIfDirty('恢复快照中的配置'))) return;
      setRestoringBackupId(entry.id);
      try {
        const res = await api.restoreBackup(selectedRoot, entry.id);
        applyLoadedGame(res.loaded, { refreshConfig, refreshPack: refreshPack || Boolean(recoveryRoot) });
        if (loadedRoot) await refreshPretranslateSessionForCurrentGame(loadedRoot);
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
        onThemeMenuOpenChange={setThemeMenuOpen}
      />

      <div className="flex-1 min-h-0 flex">
        <Sidebar
          activePage={activePage}
          onSelectPage={setActivePage}
          collapsed={sidebarCollapsed}
          hasUpdate={Boolean(release?.available)}
          localPhase={localSnapshot?.engine.phase}
          dirtyPages={{ api: apiDirty, advanced: advancedDirty }}
          managerVersion={managerVersion}
          disabled={busyTask === 'apply-update'}
        />

        {/* 右侧 DSH 风格左上圆角独立工作区；scroll-pb-20 防止高级页粘性底栏遮挡 Tab 聚焦控件 */}
        <main
          ref={mainScrollRef}
          className="flex-1 min-w-0 bg-[var(--canvas)] rounded-tl-xl border-t border-l border-[var(--border)] overflow-y-auto scroll-pb-20"
        >
          {activePage === 'magpie' ? (
            <MagpiePage
              paused={modal !== null || restoreDialogOpen || isDraggingFile || themeMenuOpen}
              baseUrl={baseUrl}
              hosted={magpieHosted}
              installing={magpieInstalling}
              settingUpFree={magpieSettingUpFree}
              installProgress={magpieInstallProgress}
              setupProgress={magpieSetupProgress}
              installMessage={magpieInstallMessage}
              probeToken={magpieProbeToken}
              onInstallCli={handleInstallMagpieCli}
              onSetupOpencodeFree={() => void handleSetupMagpieOpencodeFree(true)}
              onBack={() => setActivePage('api')}
            />
          ) : activePage === 'advanced' ? (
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
          ) : activePage === 'logs' ? (
            <LogsPage
              busy={busy}
              busyTask={busyTask}
              logs={logs}
              onExportLog={handleExportLog}
              onClearLogs={handleClearLogs}
            />
          ) : (
            <PageContent key={activePage}>
            {activePage === 'games' && (<div className="space-y-5">
              <GamesPage
                gameTitle={pretranslateSession?.game_root === loadedRoot ? pretranslateSession.game_name : undefined}
                busy={busy}
                busyTask={busyTask}
                gameRoot={gameRoot}
                loadedRoot={loadedRoot}
                recoveryRoot={recoveryRoot}
                installed={installed}
                onRestore={handleOpenRestoreBackup}
                onResetConfig={handleResetDamagedConfig}
                gamesHistory={gamesHistory}
                gameStatus={gameStatus}
                bundledPacks={bundledPacks}
                selectedPack={selectedPack}
                detectedPackId={detectedPackId}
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
                onLaunchGame={() => void runTask('launch-game', () => launchGame(loadedRoot))}
                onPackChange={setSelectedPack}
                onBrowseCustomPack={handleBrowseCustomPack}
                onFontPresetChange={setFontPreset}
                onBrowseCustomFont={handleBrowseCustomFont}
                onInstall={handleInstall}
                onUninstall={handleUninstall}
              />
              <GameLibrary
                root={loadedRoot}
                history={gamesHistory}
                bundledPacks={bundledPacks}
                busy={busy}
                dirty={anyConfigDirty}
                run={(work) => void runTask('load-game', work)}
                log={(message) => appendLog(message)}
                confirm={async (title, body) => (await showNotice({ mode: 'confirm', tone: 'info', title, body })).confirmed}
                select={handleReloadOrSelectGame}
                refreshCurrent={async () => {
                  if (loadedRoot && !anyConfigDirty) {
                    applyLoadedGame(await api.loadGame(loadedRoot));
                    const session = await api.pretranslateGetSession(loadedRoot);
                    setPretranslateSession(session);
                    await refreshPretranslateChunkDetail(loadedRoot, pretranslateChunkIndex, session);
                  }
                }}
              /></div>
            )}

            {activePage === 'api' && (
              <ApiPage
                busy={busy}
                busyTask={busyTask}
                loadedRoot={loadedRoot}
                pendingRoot={gameRoot}
                gameStatus={gameStatus}
                dirty={apiDirty}
                hasLegacyApi={hasLegacyApi}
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
                magpieInstalling={magpieInstalling}
                magpieSettingUpFree={magpieSettingUpFree}
                magpieStartingGateway={magpieGatewayBusy === 'starting'}
                magpieStoppingGateway={magpieGatewayBusy === 'stopping'}
                magpieInstallProgress={magpieInstallProgress}
                magpieSetupProgress={magpieSetupProgress}
                magpieInstallMessage={magpieInstallMessage}
                magpieGatewayError={magpieGatewayError}
                magpieProbeToken={magpieProbeToken}
                magpiePanelRefreshToken={magpiePanelRefreshToken}
                onInstallMagpieCli={handleInstallMagpieCli}
                onSetupMagpieOpencodeFree={() => void handleSetupMagpieOpencodeFree(false)}
                onStartMagpieGateway={handleStartMagpieGateway}
                onStopMagpieGateway={handleStopMagpieGateway}
                onMagpieHostedChange={setMagpieHosted}
                onNavigateGames={() => setActivePage('games')}
                onNavigateLocal={() => setActivePage('local')}
                onNavigateMagpie={() => setActivePage('magpie')}
                onLoadPendingRoot={() => handleReloadOrSelectGame()}
                onSelectProvider={handleSelectProvider}
                onBaseUrlChange={(v) => {
                  changeApiAddress(v);
                  if (selectedProviderId !== LOCAL_PROVIDER_ID) {
                    rememberProviderDraft(loadedRootRef.current, selectedProviderId, {
                      baseUrl: v,
                      model,
                    });
                  }
                  setLastTestResult(null);
                  setModelOptions(cachedModelsForUrl(v, selectedProviderId === LOCAL_PROVIDER_ID));
                  setModelFetchStatus('');
                }}
                onModelChange={(v) => {
                  invalidateApiSelection();
                  setModel(v);
                  if (selectedProviderId !== LOCAL_PROVIDER_ID) {
                    rememberProviderDraft(loadedRootRef.current, selectedProviderId, {
                      baseUrl,
                      model: v,
                    });
                  }
                  setLastTestResult(null);
                }}
                onFetchModels={handleFetchModels}
                onNewApiKeyChange={(v) => {
                  invalidateApiSelection();
                  setDraftKey({ address: baseUrl, value: v });
                  setLastTestResult(null);
                }}
                onClearKeyChange={(v) => {
                  invalidateApiSelection();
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
                onImportTextChange={(text) => {
                  if (retryPreview.current && pretranslatePreview) retryPreview.current = pretranslatePreview;
                  setPretranslateImportText(text);
                  setPretranslatePreview(text.trim() ? null : retryPreview.current);
                }}
                onParseText={handlePretranslateParseText}
                onImportResultFile={handlePretranslateImportResultFile}
                onEditPreviewTranslation={handlePretranslateEditPreview}
                onCommitDraft={handlePretranslateCommitDraft}
                onClearPreview={clearImport}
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
                magpieTaskActive={magpieTaskActive}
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
              <DataPage
                busy={busy}
                busyTask={busyTask}
                loadedRoot={loadedRoot}
                pendingRoot={gameRoot}
                gameStatus={gameStatus}
                cacheStats={cacheStats}
                theme={theme}
                noticeInstallSuccess={noticeInstallSuccess}
                onNavigateGames={() => setActivePage('games')}
                onLoadPendingRoot={() => handleReloadOrSelectGame()}
                onValidateTranslations={handleValidateTranslations}
                onExportCache={handleExportCache}
                onClearCache={handleClearCache}
                onOpenRestoreBackup={handleOpenRestoreBackup}
                onOpenBackups={() =>
                  void runTask('open-dir', () => api.openDirectory('backups'))
                }
                onOpenData={() =>
                  void runTask('open-dir', () => api.openDirectory('data', loadedRoot))
                }
                onChangeTheme={handleChangeTheme}
                onNoticeChange={handleNoticeChange}
              />
            )}
            </PageContent>
          )}
        </main>
      </div>

      <StatusBar
        toggleKeyLabel={(savedConfig?.params.toggle_key ?? 'K_F9').slice(2)}
        hudKeyLabel={(savedConfig?.params.hud_key ?? 'K_F10').slice(2)}
        busy={busy}
        statusText={statusText}
        statusLevel={statusLevel}
        updateProgress={updateProgress}
        onOpenLogs={() => setActivePage('logs')}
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
        gameRoot={selectedRoot}
        backups={backupList}
        loading={busyTask === 'list-backups'}
        restoringId={restoringBackupId}
        onRefresh={handleOpenRestoreBackup}
        onOpenBackupsDir={() =>
          void runTask('open-dir', () => api.openDirectory('backups'))
        }
        onRestore={handleRestoreBackup}
      />
      <ToastViewport
        toasts={toasts}
        onDismiss={dismissToast}
        onHoverChange={handleToastHoverChange}
      />
      <NoticeDialog spec={modal} />
    </div>
  );
}
