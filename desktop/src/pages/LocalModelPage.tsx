import * as React from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  Cpu,
  Download,
  FlaskConical,
  FolderOpen,
  HardDrive,
  MemoryStick,
  Play,
  RefreshCw,
  Save,
  ScanSearch,
  Square,
  Trash2,
  X,
} from 'lucide-react';
import { GameContextBar } from '@/components/ui/editors';
import {
  Badge,
  Button,
  Card,
  FieldLabel,
  Hint,
  Input,
  PageHeader,
  ProgressBar,
  SectionTitle,
  SelectDropdown,
  SwitchRow,
  type SelectOption,
} from '@/components/ui/primitives';
import type {
  ApiTestResult,
  BasaltKvCache,
  BusyTask,
  DownloadSource,
  LocalDownloadProgress,
  LocalEngineKind,
  LocalModelFormat,
  LocalModelPageSnapshot,
  LocalModelSettings,
  ModelFit,
  RuntimeBackend,
} from '@/lib/types';
import { cn, formatBytes } from '@/lib/utils';

export interface LocalModelPageProps {
  busy: boolean;
  busyTask: BusyTask | null;
  loadedRoot: string;
  pendingRoot: string;
  gameStatus: string;
  gameUsesLocal: boolean;
  snapshot: LocalModelPageSnapshot;
  downloadProgress: LocalDownloadProgress | null;
  lastLocalTest: ApiTestResult | null;
  onNavigateGames: () => void;
  onLoadPendingRoot: () => void;
  onSaveSettings: (next: LocalModelSettings, syncGameMode?: boolean) => void;
  onApplyToCurrentGame: () => void;
  onDetectHardware: () => void;
  onRefreshCatalog: () => void;
  onDownloadRuntime: (backend: RuntimeBackend) => void;
  onBrowseLlamaDir: () => void;
  onBrowseLlamaExe: () => void;
  onApplyLlamaPath: (path: string) => void;
  onClearExternalLlama: () => void;
  onBrowseEngineDir: (engine: LocalEngineKind) => void;
  onBrowseBasaltExe: () => void;
  onBrowseEnginePython: (engine: LocalEngineKind) => void;
  onApplyExternalEngine: (engine: LocalEngineKind, path: string, pythonPath?: string | null) => void;
  onClearExternalEngine: (engine: LocalEngineKind) => void;
  onAutoDetectEngine: (engine: LocalEngineKind) => void;
  onBrowseModelsDir: () => void;
  onDownloadModel: (modelId: string) => void;
  onCancelDownload: () => void;
  onImportGguf: () => void;
  onImportModelByKind: (kind: 'basalt_pack' | 'basalt_config' | 'strata_profile') => void;
  onScanExistingModels: () => void;
  onRemoveModel: (modelId: string, modelName: string, canDeleteFile: boolean, isPreset: boolean) => void;
  onStartServer: () => void;
  onStopServer: () => void;
  onTestLocalTranslation: () => void;
  onRefreshSnapshot: () => void;
  onClearLogs: () => void;
  onOpenDir: (kind: 'models' | 'runtime') => void;
}

const ENGINE_TABS: Array<{ id: LocalEngineKind; title: string; subtitle: string }> = [
  { id: 'llama_cpp', title: 'llama.cpp', subtitle: '通用 GGUF · 托管/已有' },
  { id: 'basalt', title: 'Basalt', subtitle: 'Blackwell · .basalt / 配置' },
  { id: 'strata', title: 'Strata', subtitle: 'MoE 分层 · Profile 配置' },
];

const BASALT_KV_OPTIONS: SelectOption[] = [
  {
    value: 'auto',
    label: '自动（按模型默认）',
    badge: '推荐',
    description: '不传 --kv，避免不同模型族（Qwen / DeepSeek / ERNIE）精度不兼容',
  },
  {
    value: 'int8',
    label: 'int8（省显存 · Qwen / Flash-Next）',
    description: 'KV 缓存减半，适合 Qwen4 / Qwen3.8 / Flash-Next 系列',
  },
  {
    value: 'fp16',
    label: 'fp16（高精度 · 全模型通用）',
    description: '保留未量化 KV 精度，显存占用较高',
  },
  {
    value: 'fp8',
    label: 'fp8（DeepSeek / ERNIE / Hy4）',
    description: '适用于原生支持 FP8 KV 的模型族',
  },
  {
    value: 'nvfp4',
    label: 'nvfp4（极省显存 · Qwen / Inkling）',
    description: '单卡极低 KV 显存占用，仅部分模型族支持',
  },
];

const BACKEND_OPTIONS: SelectOption[] = [
  {
    value: 'vulkan',
    label: 'Vulkan（通用 GPU 加速，推荐）',
    badge: '默认',
    description: '体积极小、通吃 NVIDIA / AMD / Intel 显卡，无需安装 CUDA 驱动套件',
  },
  {
    value: 'cuda',
    label: 'CUDA（NVIDIA 显卡进阶）',
    description: '适合 NVIDIA 独显进阶调优，下载包体积较大',
  },
  {
    value: 'cpu',
    label: '纯 CPU（无独显兼容模式）',
    description: '不依赖显卡，适合核显或无独显机器运行 4B 轻量模型',
  },
];

const DOWNLOAD_SOURCE_OPTIONS: SelectOption[] = [
  {
    value: 'mirror',
    label: '国内镜像（hf-mirror.com）',
    badge: '推荐',
    description: '国内网络直连更稳定、速度更快',
  },
  {
    value: 'official',
    label: 'HuggingFace 官方源',
    description: '使用 huggingface.co 原始下载地址',
  },
];

function fitBadgeTone(fit: ModelFit): 'accent' | 'success' | 'warning' | 'danger' {
  switch (fit) {
    case 'recommended':
      return 'accent';
    case 'fits_vram':
      return 'success';
    case 'tight_offload':
      return 'warning';
    case 'too_large':
      return 'danger';
  }
}

function sourceLabel(source: string): string {
  switch (source) {
    case 'ollama':
      return 'Ollama';
    case 'lmstudio':
      return 'LM Studio';
    case 'llamacpp':
      return 'llama.cpp';
    case 'basalt':
      return 'Basalt';
    case 'strata':
      return 'Strata';
    case 'folder':
      return '模型目录';
    default:
      return '手动选择';
  }
}

function formatLabel(format: LocalModelFormat): string {
  switch (format) {
    case 'basalt_pack':
      return '.basalt 包';
    case 'basalt_config':
      return 'basalt_config.json';
    case 'strata_profile':
      return 'Strata Profile';
    default:
      return 'GGUF';
  }
}

function engineShortName(engine: LocalEngineKind): string {
  switch (engine) {
    case 'basalt':
      return 'Basalt';
    case 'strata':
      return 'Strata';
    default:
      return 'llama.cpp';
  }
}

function formatMatchesEngine(format: LocalModelFormat, engine: LocalEngineKind): boolean {
  if (engine === 'basalt') return format === 'basalt_pack' || format === 'basalt_config';
  if (engine === 'strata') return format === 'strata_profile';
  return format === 'gguf';
}

function formatDurationShort(secs: number): string {
  if (secs < 60) return `${secs} 秒`;
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return s > 0 ? `${m} 分 ${s} 秒` : `${m} 分钟`;
}

export function LocalModelPage({
  busy,
  busyTask,
  loadedRoot,
  pendingRoot,
  gameStatus,
  gameUsesLocal,
  snapshot,
  downloadProgress,
  lastLocalTest,
  onNavigateGames,
  onLoadPendingRoot,
  onSaveSettings,
  onApplyToCurrentGame,
  onDetectHardware,
  onRefreshCatalog,
  onDownloadRuntime,
  onBrowseLlamaDir,
  onBrowseLlamaExe,
  onApplyLlamaPath,
  onClearExternalLlama,
  onBrowseEngineDir,
  onBrowseBasaltExe,
  onBrowseEnginePython,
  onApplyExternalEngine,
  onClearExternalEngine,
  onAutoDetectEngine,
  onBrowseModelsDir,
  onDownloadModel,
  onCancelDownload,
  onImportGguf,
  onImportModelByKind,
  onScanExistingModels,
  onRemoveModel,
  onStartServer,
  onStopServer,
  onTestLocalTranslation,
  onRefreshSnapshot,
  onClearLogs,
  onOpenDir,
}: LocalModelPageProps) {
  const { settings, engine, runtime, hardware, recommendation, presets, custom_models, logs } =
    snapshot;
  const activeEngine: LocalEngineKind = settings.engine ?? 'llama_cpp';

  const [portText, setPortText] = React.useState(String(settings.port));
  const [exitSecsText, setExitSecsText] = React.useState(
    String(settings.unload_after_game_exit_secs)
  );
  const [idleMinsText, setIdleMinsText] = React.useState(String(settings.idle_unload_minutes));
  const [ctxText, setCtxText] = React.useState(String(settings.ctx_size));
  const [gpuLayersText, setGpuLayersText] = React.useState(String(settings.gpu_layers));
  const [llamaPathDraft, setLlamaPathDraft] = React.useState(settings.custom_server_path);
  const [basaltPathDraft, setBasaltPathDraft] = React.useState(settings.basalt_server_path);
  const [basaltPythonDraft, setBasaltPythonDraft] = React.useState(settings.basalt_python_path);
  const [strataPathDraft, setStrataPathDraft] = React.useState(settings.strata_server_path);
  const [strataPythonDraft, setStrataPythonDraft] = React.useState(settings.strata_python_path);
  const [pendingDownloadModelId, setPendingDownloadModelId] = React.useState<string | null>(null);
  const [showHardware, setShowHardware] = React.useState(true);
  const [showLogs, setShowLogs] = React.useState(() => engine.phase === 'error' || logs.length > 0);

  React.useEffect(() => {
    if (engine.phase === 'error') {
      setShowLogs(true);
    }
  }, [engine.phase]);

  // 拆分各草稿同步依赖，避免外部路径或某一字段更新时冲掉用户正在编辑的其他输入框。
  React.useEffect(() => {
    setPortText(String(settings.port));
  }, [settings.port]);
  React.useEffect(() => {
    setExitSecsText(String(settings.unload_after_game_exit_secs));
  }, [settings.unload_after_game_exit_secs]);
  React.useEffect(() => {
    setIdleMinsText(String(settings.idle_unload_minutes));
  }, [settings.idle_unload_minutes]);
  React.useEffect(() => {
    setCtxText(String(settings.ctx_size));
  }, [settings.ctx_size]);
  React.useEffect(() => {
    setGpuLayersText(String(settings.gpu_layers));
  }, [settings.gpu_layers]);
  React.useEffect(() => {
    setLlamaPathDraft(settings.custom_server_path);
  }, [settings.custom_server_path]);
  React.useEffect(() => {
    setBasaltPathDraft(settings.basalt_server_path);
  }, [settings.basalt_server_path]);
  React.useEffect(() => {
    setBasaltPythonDraft(settings.basalt_python_path);
  }, [settings.basalt_python_path]);
  React.useEffect(() => {
    setStrataPathDraft(settings.strata_server_path);
  }, [settings.strata_server_path]);
  React.useEffect(() => {
    setStrataPythonDraft(settings.strata_python_path);
  }, [settings.strata_python_path]);

  const numericDirty =
    portText.trim() !== String(settings.port) ||
    exitSecsText.trim() !== String(settings.unload_after_game_exit_secs) ||
    idleMinsText.trim() !== String(settings.idle_unload_minutes) ||
    (activeEngine !== 'strata' && ctxText.trim() !== String(settings.ctx_size)) ||
    (activeEngine === 'llama_cpp' && gpuLayersText.trim() !== String(settings.gpu_layers));

  const isDownloadingRuntime = busyTask === 'local-download-runtime';
  const isDownloadingModel = busyTask === 'local-download-model';
  const isRunning = engine.phase === 'running';
  const isStarting = engine.phase === 'starting';

  React.useEffect(() => {
    if (!isDownloadingModel) {
      setPendingDownloadModelId(null);
    }
  }, [isDownloadingModel]);

  const engineCustomModels = React.useMemo(
    () => custom_models.filter((item) => formatMatchesEngine(item.format ?? 'gguf', activeEngine)),
    [activeEngine, custom_models]
  );

  const hasCompatibleActiveModel = React.useMemo(() => {
    if (!settings.active_model_id) return false;
    if (activeEngine === 'llama_cpp') {
      return (
        presets.some((p) => p.id === settings.active_model_id && p.downloaded) ||
        engineCustomModels.some((c) => c.id === settings.active_model_id && c.exists)
      );
    }
    return engineCustomModels.some((c) => c.id === settings.active_model_id && c.exists);
  }, [activeEngine, engineCustomModels, presets, settings.active_model_id]);

  const runtimeReadyForStart =
    runtime.installed && (activeEngine === 'llama_cpp' || runtime.python_ready ||
      (activeEngine === 'strata' && Boolean(runtime.python_path)));

  const activeModelDisplay = React.useMemo(() => {
    if (!settings.active_model_id) return '未选择模型';
    const preset = presets.find((p) => p.id === settings.active_model_id);
    if (preset) return preset.name;
    const custom = custom_models.find((c) => c.id === settings.active_model_id);
    if (custom) return custom.name;
    return settings.active_model_id;
  }, [custom_models, presets, settings.active_model_id]);

  const phaseBadge = React.useMemo(() => {
    switch (engine.phase) {
      case 'running':
        return <Badge tone="success">推理服务运行中</Badge>;
      case 'starting':
        return <Badge tone="accent">正在加载模型…</Badge>;
      case 'standby':
        return <Badge tone="accent">待机中 · 0 显存（开游戏自动唤醒）</Badge>;
      case 'error':
        return <Badge tone="danger">异常（请查看下方日志）</Badge>;
      default:
        return <Badge tone="neutral">未启用</Badge>;
    }
  }, [engine.phase]);

  const handleSaveNumericParams = () => {
    const rawPort = Number.parseInt(portText.trim(), 10);
    const rawExitSecs = Number.parseInt(exitSecsText.trim(), 10);
    const rawIdleMins = Number.parseInt(idleMinsText.trim(), 10);
    const rawCtxSize = Number.parseInt(ctxText.trim(), 10);
    const rawGpuLayers = Number.parseInt(gpuLayersText.trim(), 10);

    // 端口必须钳制在合法非特权端口 1024..=65535，避免负数或超界值触发 Rust u16 原生英文 serde 报错。
    const port = Number.isFinite(rawPort)
      ? Math.max(1024, Math.min(65535, rawPort))
      : settings.port;
    const exitSecs = Number.isFinite(rawExitSecs)
      ? Math.max(10, Math.min(3600, rawExitSecs))
      : settings.unload_after_game_exit_secs;
    const idleMins = Number.isFinite(rawIdleMins)
      ? Math.max(1, Math.min(720, rawIdleMins))
      : settings.idle_unload_minutes;
    const ctxSize = Number.isFinite(rawCtxSize)
      ? Math.max(1024, Math.min(262144, rawCtxSize))
      : settings.ctx_size;
    const gpuLayers = Number.isFinite(rawGpuLayers)
      ? Math.max(-1, Math.min(200, rawGpuLayers))
      : settings.gpu_layers;

    setPortText(String(port));
    setExitSecsText(String(exitSecs));
    setIdleMinsText(String(idleMins));
    setCtxText(String(ctxSize));
    setGpuLayersText(String(gpuLayers));

    onSaveSettings(
      {
        ...settings,
        port,
        unload_after_game_exit_secs: exitSecs,
        idle_unload_minutes: idleMins,
        ctx_size: ctxSize,
        gpu_layers: gpuLayers,
      },
      false
    );
  };

  const selectActiveModel = (modelId: string) => {
    onSaveSettings(
      {
        ...settings,
        enabled: true,
        active_model_id: modelId,
      },
      true
    );
  };

  const downloadPct =
    downloadProgress && downloadProgress.total && downloadProgress.total > 0
      ? Math.min(100, Math.round((downloadProgress.downloaded / downloadProgress.total) * 100))
      : null;

  return (
    <div className="space-y-5">
      <PageHeader
        title="本地模型"
        subtitle="离线翻译备选，可在本机托管英译中模型，退出游戏后自动释放显存"
      />

      <GameContextBar
        loadedRoot={loadedRoot}
        pendingRoot={pendingRoot}
        gameStatus={gameStatus}
        busy={busy}
        loadingGame={busyTask === 'load-game'}
        onNavigateGames={onNavigateGames}
        onLoadPendingRoot={onLoadPendingRoot}
      />

      {/* 1. 总开关与运行状态 */}
      <Card>
        <div className="flex items-center justify-between gap-3 mb-2">
          <SectionTitle className="mb-0">托管状态与总开关</SectionTitle>
          {phaseBadge}
        </div>

        <SwitchRow
          checked={settings.enabled}
          disabled={busy}
          onCheckedChange={(checked) =>
            onSaveSettings({ ...settings, enabled: checked }, checked)
          }
          title="启用本机模型托管"
          description={
            settings.enabled
              ? `本地网关已开启（http://127.0.0.1:${settings.port}/v1）。点击窗口关闭按钮会自动进入系统托盘，方便随时打开查看状态与日志；可在托盘右键彻底退出。`
              : '未开启时不会占用显存或后台驻留（若未同时托管 Magpie CLI，点击窗口关闭按钮直接退出）。开启后同步将当前游戏的「模型 API」切为使用本机模型。'
          }
        />

        <div className="mt-3 rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5 text-[12.5px] space-y-1.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2 min-w-0">
              <Badge tone="neutral">{engineShortName(activeEngine)}</Badge>
              <span className="text-[var(--text-secondary)] truncate">
                当前模型：<strong className="text-[var(--text-primary)]">{activeModelDisplay}</strong>
              </span>
            </div>
            <span className="font-mono text-[12px] text-[var(--text-muted)]">
              http://127.0.0.1:{settings.port}/v1
            </span>
          </div>

          <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[12px] text-[var(--text-muted)]">
            <span>累计请求：{engine.total_requests} 次</span>
            {engine.last_tokens_per_sec !== null && (
              <span>最近速度：{engine.last_tokens_per_sec.toFixed(1)} tok/s</span>
            )}
            {engine.last_latency_ms !== null && <span>耗时：{engine.last_latency_ms} ms</span>}
            {engine.active_game_pids.length > 0 && (
              <span className="text-[var(--success)]">
                活跃游戏进程：{engine.active_game_pids.join(', ')}
              </span>
            )}
            {engine.exit_unload_countdown_secs !== null && (
              <span className="text-[var(--warning)]">
                游戏已退出，{formatDurationShort(engine.exit_unload_countdown_secs)}后自动释放显存
              </span>
            )}
            {engine.exit_unload_countdown_secs === null &&
              engine.idle_unload_countdown_secs !== null && (
                <span>
                  空闲休眠倒计时：{formatDurationShort(engine.idle_unload_countdown_secs)}
                </span>
              )}
          </div>
        </div>

        {engine.last_error && (
          <div className="mt-3 flex items-start gap-2 rounded-lg bg-[var(--danger-subtle)] border border-[var(--danger-border)] px-3.5 py-2.5 text-[12.5px] text-[var(--danger)]">
            <AlertTriangle className="h-4 w-4 shrink-0 mt-0.5" />
            <span className="selectable leading-relaxed">{engine.last_error}</span>
          </div>
        )}

        {lastLocalTest && (
          <div className="mt-3 flex items-center justify-between gap-3 rounded-lg bg-[var(--success-subtle)] border border-[var(--success-border)] px-3.5 py-2.5 text-[12.5px] text-[var(--success)]">
            <div className="flex items-center gap-2 min-w-0">
              <CheckCircle2 className="h-4 w-4 shrink-0" />
              <span className="truncate selectable">
                本机英译中验证通过：“Hello” → “{lastLocalTest.translation}”
              </span>
            </div>
            <span className="shrink-0 font-mono text-[12px]">{lastLocalTest.elapsed_ms} ms</span>
          </div>
        )}

        <div className="mt-4 flex flex-wrap items-center gap-2">
          {!isRunning && !isStarting ? (
            <Button
              variant="primary"
              disabled={busy || !settings.enabled || !runtimeReadyForStart || !hasCompatibleActiveModel}
              loading={busyTask === 'local-start'}
              onClick={onStartServer}
            >
              <Play className="h-3.5 w-3.5" />
              立即加载到显存
            </Button>
          ) : (
            <Button
              variant="danger"
              disabled={busy}
              loading={busyTask === 'local-stop'}
              onClick={onStopServer}
            >
              <Square className="h-3.5 w-3.5" />
              立即释放显存
            </Button>
          )}

          <Button
            disabled={busy || !settings.enabled || !runtimeReadyForStart || !hasCompatibleActiveModel}
            loading={busyTask === 'local-test'}
            onClick={onTestLocalTranslation}
          >
            <FlaskConical className="h-3.5 w-3.5" />
            测试英译中
          </Button>

          {loadedRoot && (
            <Button
              variant={
                !gameUsesLocal &&
                (isRunning || isStarting || !settings.enabled || !runtimeReadyForStart || !hasCompatibleActiveModel)
                  ? 'primary'
                  : 'default'
              }
              disabled={busy}
              loading={busyTask === 'save-config'}
              onClick={onApplyToCurrentGame}
            >
              <Save className="h-3.5 w-3.5" />
              {gameUsesLocal ? '同步保存当前游戏配置' : '应用到当前游戏并保存'}
            </Button>
          )}
        </div>
      </Card>

      {/* 2. 硬件检测与智能推荐 */}
      <Card>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <button
            type="button"
            onClick={() => setShowHardware((v) => !v)}
            aria-expanded={showHardware}
            className="inline-flex items-center gap-2 text-left cursor-pointer group focus:outline-none"
          >
            <SectionTitle className="mb-0 group-hover:text-[var(--accent)] transition-colors">
              本机配置与推荐模型（英译中 · 无审查）
            </SectionTitle>
            <ChevronDown
              className={cn(
                'h-4 w-4 text-[var(--text-muted)] transition-transform duration-150',
                showHardware && 'rotate-180'
              )}
            />
          </button>
          <Button
            size="sm"
            disabled={busy}
            loading={busyTask === 'local-detect'}
            onClick={onDetectHardware}
          >
            <RefreshCw className="h-3.5 w-3.5" />
            重新检测
          </Button>
        </div>

        {showHardware && (
          <div className="mt-3">
            <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5 text-[12.5px]">
              <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3 py-2.5">
                <div className="text-[11.5px] text-[var(--text-muted)] flex items-center gap-1.5">
                  <HardDrive className="h-3.5 w-3.5" />
                  主力显卡（DXGI 实测）
                </div>
                <div className="mt-1 font-medium text-[var(--text-primary)] truncate" title={hardware.primary_gpu?.name}>
                  {hardware.primary_gpu ? hardware.primary_gpu.name : '未检测到独立显卡'}
                </div>
                <div className="text-[11.5px] text-[var(--text-secondary)] mt-0.5 tabular-nums">
                  {hardware.primary_gpu
                    ? `独立显存 ${(hardware.primary_gpu.vram_mb / 1024).toFixed(1)} GB · ${hardware.primary_gpu.vendor}`
                    : '将使用 CPU 模式运行'}
                </div>
              </div>

              <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3 py-2.5">
                <div className="text-[11.5px] text-[var(--text-muted)] flex items-center gap-1.5">
                  <MemoryStick className="h-3.5 w-3.5" />
                  系统内存
                </div>
                <div className="mt-1 font-medium text-[var(--text-primary)] tabular-nums">
                  {(hardware.total_ram_mb / 1024).toFixed(1)} GB
                </div>
                <div className="text-[11.5px] text-[var(--text-secondary)] mt-0.5 tabular-nums">
                  当前可用 {(hardware.avail_ram_mb / 1024).toFixed(1)} GB
                </div>
              </div>

              <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3 py-2.5">
                <div className="text-[11.5px] text-[var(--text-muted)] flex items-center gap-1.5">
                  <Cpu className="h-3.5 w-3.5" />
                  处理器
                </div>
                <div className="mt-1 font-medium text-[var(--text-primary)] truncate" title={hardware.cpu_name}>
                  {hardware.cpu_name}
                </div>
                <div className="text-[11.5px] text-[var(--text-secondary)] mt-0.5 tabular-nums">
                  {hardware.cpu_threads} 逻辑线程
                </div>
              </div>
            </div>

            <div className="mt-3 rounded-lg bg-[var(--accent-subtle)] border border-[var(--accent-border)] px-3.5 py-2.5 text-[12.5px] text-[var(--text-primary)] leading-relaxed">
              {recommendation.summary}
            </div>
          </div>
        )}
      </Card>

      {/* 3. 推理引擎（llama.cpp / Basalt / Strata） */}
      <Card>
        <div className="flex items-center justify-between gap-2 mb-3">
          <SectionTitle className="mb-0">
            推理引擎（{engineShortName(activeEngine)}）
          </SectionTitle>
          {runtime.installed ? (
            activeEngine !== 'llama_cpp' && !runtime.python_ready ? (
              <Badge tone="warning">Python 环境待检查</Badge>
            ) : (
              <Badge tone="success">
                已就绪 · {runtime.version}
                {runtime.is_custom_path && activeEngine === 'llama_cpp' ? '（自定义）' : ''}
              </Badge>
            )
          ) : (
            <Badge tone={activeEngine === 'llama_cpp' ? 'warning' : 'neutral'}>
              {activeEngine === 'llama_cpp' ? '未安装' : '未接入（仅探测）'}
            </Badge>
          )}
        </div>

        {/* 三引擎切换栏 */}
        <div className="grid grid-cols-1 sm:grid-cols-3 gap-2 mb-3.5">
          {ENGINE_TABS.map((tab) => {
            const selected = activeEngine === tab.id;
            return (
              <button
                key={tab.id}
                type="button"
                disabled={busy}
                onClick={() => {
                  if (!selected) {
                    onSaveSettings({ ...settings, engine: tab.id }, false);
                  }
                }}
                className={cn(
                  'rounded-lg border px-3 py-2 text-left transition-colors cursor-pointer disabled:opacity-50 disabled:pointer-events-none',
                  'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--accent)]/40',
                  selected
                    ? 'bg-[var(--accent-subtle)] border-[var(--accent-border)] text-[var(--text-primary)]'
                    : 'bg-[var(--surface-sunken)] border-[var(--border)] text-[var(--text-secondary)] hover:bg-[var(--hover)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]'
                )}
              >
                <div className="text-[13px] font-medium flex items-center justify-between gap-1.5">
                  <span>{tab.title}</span>
                  {selected && <Badge tone="accent">当前</Badge>}
                </div>
                <div className="text-[11.5px] text-[var(--text-muted)] mt-0.5 truncate">
                  {tab.subtitle}
                </div>
              </button>
            );
          })}
        </div>

        {activeEngine === 'llama_cpp' && (
          <>
            <div className="grid grid-cols-1 sm:grid-cols-[1fr_auto] gap-2.5 items-end">
              <div>
                <FieldLabel htmlFor="local-backend-select">
                  {runtime.is_custom_path
                    ? '加速模式（外部 llama.cpp 已自动识别，可手动覆盖）'
                    : '加速后端'}
                </FieldLabel>
                <SelectDropdown
                  id="local-backend-select"
                  value={settings.backend}
                  options={BACKEND_OPTIONS}
                  disabled={busy}
                  onChange={(val) =>
                    // 使用外部 llama.cpp 时保留其路径，仅调整卸载策略（纯 CPU 会把 -ngl 置 0）。
                    onSaveSettings(
                      {
                        ...settings,
                        backend: val as RuntimeBackend,
                        custom_server_path: runtime.is_custom_path
                          ? settings.custom_server_path
                          : '',
                      },
                      false
                    )
                  }
                />
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  variant={runtime.installed ? 'default' : 'primary'}
                  disabled={busy}
                  loading={isDownloadingRuntime}
                  onClick={() => onDownloadRuntime(settings.backend)}
                  title={runtime.is_custom_path ? '下载由本软件托管的引擎，并改用它' : undefined}
                >
                  <Download className="h-3.5 w-3.5" />
                  {runtime.is_custom_path
                    ? '下载托管引擎'
                    : runtime.installed
                      ? '更新引擎'
                      : '下载引擎'}
                </Button>
                {isDownloadingRuntime && (
                  <Button variant="ghost" onClick={onCancelDownload}>
                    <X className="h-3.5 w-3.5" />
                    取消
                  </Button>
                )}
                <Button
                  variant="ghost"
                  size="icon"
                  disabled={busy}
                  title="打开推理引擎目录"
                  aria-label="打开推理引擎目录"
                  className="h-[34px] w-[34px]"
                  onClick={() => onOpenDir('runtime')}
                >
                  <FolderOpen className="h-3.5 w-3.5" />
                </Button>
              </div>
            </div>

            {/* 已有 llama.cpp：文件夹 / llama-server.exe 均可，自动识别后端与版本 */}
            <div className="mt-3 rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-3 space-y-2.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="text-[12.5px] font-medium text-[var(--text-primary)]">
                  使用已有 llama.cpp（便携版 / 自行编译版）
                </div>
                {runtime.is_custom_path && (
                  <Badge tone={runtime.installed ? 'success' : 'danger'}>
                    {runtime.installed ? '正在使用' : '路径失效'}
                  </Badge>
                )}
              </div>
              <div className="flex items-center gap-2">
                <Input
                  value={llamaPathDraft}
                  disabled={busy}
                  onChange={(e) => setLlamaPathDraft(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && llamaPathDraft.trim()) {
                      e.preventDefault();
                      onApplyLlamaPath(llamaPathDraft.trim());
                    }
                  }}
                  placeholder="输入或粘贴 llama.cpp 文件夹或 llama-server.exe 路径（如 D:\Tools\llama.cpp）"
                  className="font-mono text-[12px] h-[30px]"
                />
                <Button
                  size="sm"
                  disabled={
                    busy ||
                    !llamaPathDraft.trim() ||
                    llamaPathDraft.trim() === settings.custom_server_path
                  }
                  loading={busyTask === 'local-external-llama'}
                  onClick={() => onApplyLlamaPath(llamaPathDraft.trim())}
                >
                  应用路径
                </Button>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  variant="primary"
                  size="sm"
                  disabled={busy}
                  loading={busyTask === 'local-external-llama'}
                  onClick={onBrowseLlamaDir}
                >
                  <FolderOpen className="h-3.5 w-3.5" />
                  选择 llama.cpp 文件夹
                </Button>
                <Button size="sm" disabled={busy} onClick={onBrowseLlamaExe}>
                  选择 llama-server.exe
                </Button>
                {runtime.is_custom_path && (
                  <Button size="sm" variant="ghost" disabled={busy} onClick={onClearExternalLlama}>
                    改用托管引擎
                  </Button>
                )}
              </div>
              <Hint>
                支持直接粘贴或选择 llama.cpp 文件夹（如{' '}
                <span className="font-mono">D:\Tools\llama.cpp</span>，自动查找 build/bin 等子目录）或直接拖入窗口；软件会按同目录的
                ggml-cuda / ggml-vulkan DLL 自动识别加速后端并读取版本，不复制、不修改原有文件。
              </Hint>
            </div>
          </>
        )}

        {activeEngine === 'basalt' && (
          <div className="space-y-3">
            {!snapshot.has_blackwell_gpu && (
              <div className="flex items-start gap-2 rounded-lg bg-[var(--warning-subtle)] border border-[var(--warning-border)] px-3.5 py-2.5 text-[12px] text-[var(--text-primary)]">
                <AlertTriangle className="h-4 w-4 shrink-0 mt-0.5 text-[var(--warning)]" />
                <span className="leading-relaxed">
                  未检测到 NVIDIA Blackwell 架构显卡（如 RTX 50 系列）：Basalt 原生内核需要
                  sm_120+ 与 CUDA 13，旧架构显卡建议使用 llama.cpp 或 Strata。
                </span>
              </div>
            )}

            <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-3 space-y-2.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="text-[12.5px] font-medium text-[var(--text-primary)]">
                  接入本机已有 Basalt（仅探测，不主动安装）
                </div>
                {settings.basalt_server_path && (
                  <Badge tone={runtime.installed ? 'success' : 'danger'}>
                    {runtime.installed ? '已定位' : '路径失效'}
                  </Badge>
                )}
              </div>
              <div className="flex items-center gap-2">
                <Input
                  value={basaltPathDraft}
                  disabled={busy}
                  onChange={(e) => setBasaltPathDraft(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && basaltPathDraft.trim()) {
                      e.preventDefault();
                      onApplyExternalEngine('basalt', basaltPathDraft.trim(), basaltPythonDraft.trim());
                    }
                  }}
                  placeholder="输入或粘贴 Basalt 根目录或 bin\basalt.exe（如 D:\Portable\LLM\basalt）"
                  className="font-mono text-[12px] h-[30px]"
                />
                <Button
                  size="sm"
                  disabled={
                    busy ||
                    !basaltPathDraft.trim() ||
                    (basaltPathDraft.trim() === settings.basalt_server_path &&
                      basaltPythonDraft.trim() === settings.basalt_python_path)
                  }
                  loading={busyTask === 'local-external-engine'}
                  onClick={() =>
                    onApplyExternalEngine('basalt', basaltPathDraft.trim(), basaltPythonDraft.trim())
                  }
                >
                  应用路径
                </Button>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  variant="primary"
                  size="sm"
                  disabled={busy}
                  loading={busyTask === 'local-external-engine'}
                  onClick={() => onBrowseEngineDir('basalt')}
                >
                  <FolderOpen className="h-3.5 w-3.5" />
                  选择 Basalt 文件夹
                </Button>
                <Button size="sm" disabled={busy} onClick={onBrowseBasaltExe}>
                  选择 basalt.exe
                </Button>
                <Button
                  size="sm"
                  disabled={busy}
                  loading={busyTask === 'local-detect-engine'}
                  onClick={() => onAutoDetectEngine('basalt')}
                >
                  <ScanSearch className="h-3.5 w-3.5" />
                  自动探测本机 Basalt
                </Button>
                {settings.basalt_server_path && (
                  <>
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={busy}
                      onClick={() => onClearExternalEngine('basalt')}
                    >
                      清除路径
                    </Button>
                    <Button
                      variant="ghost"
                      size="icon"
                      disabled={busy}
                      title="打开 Basalt 目录"
                      aria-label="打开 Basalt 目录"
                      onClick={() => onOpenDir('runtime')}
                    >
                      <FolderOpen className="h-3.5 w-3.5" />
                    </Button>
                  </>
                )}
              </div>

              {/* 可选 Python 路径覆盖（默认自动复用目录内 .venv） */}
              <div className="pt-2 border-t border-[var(--border)] space-y-1.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-[12px] text-[var(--text-secondary)]">
                    Python 解释器（可选，留空自动使用 Basalt 目录下的 .venv）
                  </span>
                  {runtime.installed && (
                    <Badge tone={runtime.python_ready ? 'success' : 'warning'}>
                      {runtime.python_note || (runtime.python_ready ? 'Python 就绪' : '未找到 Python')}
                    </Badge>
                  )}
                </div>
                <div className="flex items-center gap-2">
                  <Input
                    value={basaltPythonDraft}
                    disabled={busy}
                    onChange={(e) => setBasaltPythonDraft(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter' && basaltPathDraft.trim()) {
                        e.preventDefault();
                        onApplyExternalEngine('basalt', basaltPathDraft.trim(), basaltPythonDraft.trim());
                      }
                    }}
                    placeholder={
                      runtime.python_path || '留空自动查找 .venv\\Scripts\\python.exe 或系统 Python 3.12+'
                    }
                    className="font-mono text-[12px] h-[30px]"
                  />
                  <Button size="sm" disabled={busy} onClick={() => onBrowseEnginePython('basalt')}>
                    选择 python.exe
                  </Button>
                </div>
              </div>

              <Hint>
                需要本机已有包含 <span className="font-mono">bin\basalt.exe</span> 与{' '}
                <span className="font-mono">serve\server.py</span> 的 Basalt 目录（可直接把文件夹拖入窗口），本软件只引用路径并在退出游戏后自动终止整个进程树释放显存。
              </Hint>
            </div>
          </div>
        )}

        {activeEngine === 'strata' && (
          <div className="space-y-3">
            <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-3 space-y-2.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="text-[12.5px] font-medium text-[var(--text-primary)]">
                  接入本机已有 Strata（仅探测，不主动安装）
                </div>
                {settings.strata_server_path && (
                  <Badge tone={runtime.installed ? 'success' : 'danger'}>
                    {runtime.installed ? '已定位' : '路径失效'}
                  </Badge>
                )}
              </div>
              <div className="flex items-center gap-2">
                <Input
                  value={strataPathDraft}
                  disabled={busy}
                  onChange={(e) => setStrataPathDraft(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && strataPathDraft.trim()) {
                      e.preventDefault();
                      onApplyExternalEngine('strata', strataPathDraft.trim(), strataPythonDraft.trim());
                    }
                  }}
                  placeholder="输入或粘贴 Strata 根目录（含 terminal\serve\server.py）"
                  className="font-mono text-[12px] h-[30px]"
                />
                <Button
                  size="sm"
                  disabled={
                    busy ||
                    !strataPathDraft.trim() ||
                    (strataPathDraft.trim() === settings.strata_server_path &&
                      strataPythonDraft.trim() === settings.strata_python_path)
                  }
                  loading={busyTask === 'local-external-engine'}
                  onClick={() =>
                    onApplyExternalEngine('strata', strataPathDraft.trim(), strataPythonDraft.trim())
                  }
                >
                  应用路径
                </Button>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  variant="primary"
                  size="sm"
                  disabled={busy}
                  loading={busyTask === 'local-external-engine'}
                  onClick={() => onBrowseEngineDir('strata')}
                >
                  <FolderOpen className="h-3.5 w-3.5" />
                  选择 Strata 文件夹
                </Button>
                <Button
                  size="sm"
                  disabled={busy}
                  loading={busyTask === 'local-detect-engine'}
                  onClick={() => onAutoDetectEngine('strata')}
                >
                  <ScanSearch className="h-3.5 w-3.5" />
                  自动探测本机 Strata
                </Button>
                {settings.strata_server_path && (
                  <>
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={busy}
                      onClick={() => onClearExternalEngine('strata')}
                    >
                      清除路径
                    </Button>
                    <Button
                      variant="ghost"
                      size="icon"
                      disabled={busy}
                      title="打开 Strata 目录"
                      aria-label="打开 Strata 目录"
                      onClick={() => onOpenDir('runtime')}
                    >
                      <FolderOpen className="h-3.5 w-3.5" />
                    </Button>
                  </>
                )}
              </div>

              <div className="pt-2 border-t border-[var(--border)] space-y-1.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-[12px] text-[var(--text-secondary)]">
                    Python 解释器（可选，留空自动使用 Strata 的 terminal\.venv）
                  </span>
                  {runtime.installed && (
                    <Badge tone={runtime.python_ready ? 'success' : 'warning'}>
                      {runtime.python_note || (runtime.python_ready ? 'Python 就绪' : '未找到 Python')}
                    </Badge>
                  )}
                </div>
                <div className="flex items-center gap-2">
                  <Input
                    value={strataPythonDraft}
                    disabled={busy}
                    onChange={(e) => setStrataPythonDraft(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter' && strataPathDraft.trim()) {
                        e.preventDefault();
                        onApplyExternalEngine('strata', strataPathDraft.trim(), strataPythonDraft.trim());
                      }
                    }}
                    placeholder={
                      runtime.python_path || '留空自动查找 terminal\\.venv\\Scripts\\python.exe 或系统 Python'
                    }
                    className="font-mono text-[12px] h-[30px]"
                  />
                  <Button size="sm" disabled={busy} onClick={() => onBrowseEnginePython('strata')}>
                    选择 python.exe
                  </Button>
                </div>
              </div>

              <Hint>
                Strata 侧以托管已有 <span className="font-mono">strata-*.json</span> Profile 为主（裸{' '}
                <span className="font-mono">.gguf</span> 建议切回 llama.cpp）；支持把 Strata 目录或 Profile 文件直接拖入窗口。
              </Hint>
            </div>
          </div>
        )}

        {runtime.server_path && (
          <Hint className="mt-2 font-mono text-[11.5px] truncate">
            当前路径：{runtime.server_path}
          </Hint>
        )}

        {activeEngine === 'llama_cpp' && isDownloadingRuntime && downloadProgress && (
          <div className="mt-3 rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5 space-y-1.5">
            <div className="flex items-center justify-between text-[12px]">
              <span className="text-[var(--text-primary)] truncate">{downloadProgress.message}</span>
              <span className="font-mono text-[var(--text-secondary)] shrink-0 ml-2">
                {downloadPct !== null ? `${downloadPct}%` : downloadProgress.stage}
                {downloadProgress.speed_bps > 0
                  ? ` · ${formatBytes(downloadProgress.speed_bps)}/s`
                  : ''}
              </span>
            </div>
            <ProgressBar percent={downloadPct} />
          </div>
        )}
      </Card>

      {/* 4. 模型管理：按当前引擎展示对应模型与配置 */}
      <Card>
        {activeEngine === 'llama_cpp' ? (
          <>
            <div className="flex items-center justify-between gap-2 mb-3">
              <SectionTitle className="mb-0">模型管理（下载与已有 GGUF）</SectionTitle>
              <div className="flex items-center gap-2">
                <Badge tone="neutral">清单 {snapshot.catalog.updated_at}</Badge>
                <Button
                  size="sm"
                  disabled={busy}
                  loading={busyTask === 'local-refresh-catalog'}
                  onClick={onRefreshCatalog}
                >
                  <RefreshCw className="h-3.5 w-3.5" />
                  刷新清单
                </Button>
              </div>
            </div>

            {/* 存储目录与下载源 */}
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3 mb-4">
              <div>
                <div className="flex items-center justify-between mb-1.5">
                  <FieldLabel className="mb-0">模型存放目录</FieldLabel>
                  {snapshot.models_dir_free_bytes !== null && (
                    <span className="text-[11.5px] text-[var(--text-muted)]">
                      剩余 {formatBytes(snapshot.models_dir_free_bytes)}
                    </span>
                  )}
                </div>
                <div className="flex items-center gap-1.5">
                  <Input
                    value={settings.models_dir}
                    readOnly
                    title={settings.models_dir}
                    className="font-mono text-[12px]"
                  />
                  <Button disabled={busy} onClick={onBrowseModelsDir}>
                    更改
                  </Button>
                  <Button
                    size="icon"
                    variant="ghost"
                    disabled={busy}
                    title="打开模型目录"
                    aria-label="打开模型目录"
                    className="h-[34px] w-[34px] shrink-0"
                    onClick={() => onOpenDir('models')}
                  >
                    <FolderOpen className="h-3.5 w-3.5" />
                  </Button>
                </div>
              </div>

              <div>
                <FieldLabel htmlFor="local-dl-source">下载线路</FieldLabel>
                <SelectDropdown
                  id="local-dl-source"
                  value={settings.download_source}
                  options={DOWNLOAD_SOURCE_OPTIONS}
                  disabled={busy}
                  onChange={(val) =>
                    onSaveSettings({ ...settings, download_source: val as DownloadSource }, false)
                  }
                />
              </div>
            </div>

            {/* 推荐无审查英译中模型 */}
            <div className="text-[12.5px] font-medium text-[var(--text-secondary)] mb-2">
              推荐无审查模型（英译中）
            </div>
            <div className="space-y-2">
              {presets.map((item) => {
                const isActive = settings.active_model_id === item.id;
                const downloadingThis =
                  isDownloadingModel &&
                  (downloadProgress?.target_id === item.id || pendingDownloadModelId === item.id);
                const itemPct =
                  downloadingThis && downloadProgress?.total && downloadProgress.total > 0
                    ? Math.min(
                        100,
                        Math.round((downloadProgress.downloaded / downloadProgress.total) * 100)
                      )
                    : null;
                const hasPartial = !item.downloaded && item.part_bytes > 0;

                return (
                  <div
                    key={item.id}
                    className={cn(
                      'rounded-lg border px-3.5 py-3 transition-colors',
                      isActive
                        ? 'bg-[var(--accent-subtle)]/50 border-[var(--accent-border)]'
                        : 'bg-[var(--surface-sunken)] border-[var(--border)]'
                    )}
                  >
                    <div className="flex flex-wrap items-start justify-between gap-3">
                      <div className="min-w-0 flex-1 space-y-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="text-[13px] font-medium text-[var(--text-primary)]">
                            {item.name}
                          </span>
                          <Badge tone={fitBadgeTone(item.fit)}>{item.fit_label}</Badge>
                          {item.uncensored && <Badge tone="neutral">无审查</Badge>}
                          <Badge tone="neutral">{formatBytes(item.size_bytes)}</Badge>
                        </div>
                        <p className="text-[12px] text-[var(--text-secondary)] leading-relaxed">
                          {item.description}
                        </p>
                        {hasPartial && !downloadingThis && (
                          <p className="text-[11.5px] text-[var(--accent)]">
                            已下载 {formatBytes(item.part_bytes)}，支持断点续传
                          </p>
                        )}
                      </div>

                      <div className="flex items-center gap-1.5 shrink-0">
                        {item.downloaded ? (
                          <>
                            {isActive ? (
                              <Badge tone="accent">当前使用</Badge>
                            ) : (
                              <Button
                                size="sm"
                                variant="primary"
                                disabled={busy}
                                onClick={() => selectActiveModel(item.id)}
                              >
                                设为当前
                              </Button>
                            )}
                            {item.can_delete_file ? (
                              <Button
                                size="icon"
                                variant="ghost"
                                disabled={busy}
                                title="删除已下载的模型文件"
                                aria-label={`删除模型 ${item.name}`}
                                className="hover:bg-[var(--danger-subtle)] hover:text-[var(--danger)]"
                                onClick={() => onRemoveModel(item.id, item.name, true, true)}
                              >
                                <Trash2 className="h-3.5 w-3.5" />
                              </Button>
                            ) : (
                              <Badge tone="neutral">引用已有文件</Badge>
                            )}
                          </>
                        ) : downloadingThis ? (
                          <Button size="sm" variant="ghost" onClick={onCancelDownload}>
                            <X className="h-3.5 w-3.5" />
                            取消
                          </Button>
                        ) : (
                          <Button
                            size="sm"
                            variant={item.is_recommended ? 'primary' : 'default'}
                            disabled={busy}
                            onClick={() => {
                              setPendingDownloadModelId(item.id);
                              onDownloadModel(item.id);
                            }}
                          >
                            <Download className="h-3.5 w-3.5" />
                            {hasPartial ? '继续下载' : '下载'}
                          </Button>
                        )}
                      </div>
                    </div>

                    {downloadingThis && downloadProgress && (
                      <div className="mt-2.5 space-y-1">
                        <div className="flex items-center justify-between text-[11.5px] text-[var(--text-secondary)]">
                          <span>{downloadProgress.message}</span>
                          <span className="font-mono">
                            {formatBytes(downloadProgress.downloaded)}
                            {downloadProgress.total
                              ? ` / ${formatBytes(downloadProgress.total)}`
                              : ''}
                            {itemPct !== null ? ` (${itemPct}%)` : ''}
                            {downloadProgress.speed_bps > 0
                              ? ` · ${formatBytes(downloadProgress.speed_bps)}/s`
                              : ''}
                          </span>
                        </div>
                        <ProgressBar percent={itemPct} />
                      </div>
                    )}
                  </div>
                );
              })}
            </div>

            {/* 已有 GGUF 模型（外部路径直用） */}
            <div className="mt-5 pt-4 border-t border-[var(--border)]">
              <div className="flex flex-wrap items-center justify-between gap-2 mb-2.5">
                <div>
                  <div className="text-[12.5px] font-medium text-[var(--text-secondary)]">
                    已有 GGUF 模型（直接引用路径，不复制文件）
                  </div>
                  <Hint className="mt-0.5">
                    可直接选择手动下载或 LM Studio 的 .gguf，也可一键扫描 Ollama / LM Studio 已下载模型（无需打开 Ollama）。
                  </Hint>
                </div>
                <div className="flex items-center gap-2">
                  <Button
                    size="sm"
                    disabled={busy}
                    loading={busyTask === 'local-import-gguf'}
                    onClick={onImportGguf}
                  >
                    <FolderOpen className="h-3.5 w-3.5" />
                    选择已有 GGUF
                  </Button>
                  <Button
                    size="sm"
                    disabled={busy}
                    loading={busyTask === 'local-scan'}
                    onClick={onScanExistingModels}
                  >
                    <ScanSearch className="h-3.5 w-3.5" />
                    扫描 Ollama / LM Studio
                  </Button>
                </div>
              </div>

              {engineCustomModels.length === 0 ? (
                <div className="rounded-lg border border-dashed border-[var(--border-strong)] px-4 py-4 text-center text-[12.5px] text-[var(--text-muted)]">
                  尚未导入外部 GGUF 模型。也可直接把 .gguf 文件拖入本窗口。
                </div>
              ) : (
                <div className="space-y-2">
                  {engineCustomModels.map((item) => {
                    const isActive = settings.active_model_id === item.id;
                    return (
                      <div
                        key={item.id}
                        className={cn(
                          'rounded-lg border px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-3',
                          isActive
                            ? 'bg-[var(--accent-subtle)]/50 border-[var(--accent-border)]'
                            : 'bg-[var(--surface-sunken)] border-[var(--border)]'
                        )}
                      >
                        <div className="min-w-0 flex-1">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="text-[13px] font-medium text-[var(--text-primary)] truncate">
                              {item.name}
                            </span>
                            <Badge tone="neutral">{sourceLabel(item.source)}</Badge>
                            <Badge tone={fitBadgeTone(item.fit)}>{item.fit_label}</Badge>
                            <Badge tone="neutral">{formatBytes(item.size_bytes)}</Badge>
                            {!item.exists && <Badge tone="danger">文件不存在</Badge>}
                          </div>
                          <div
                            className="mt-1 font-mono text-[11.5px] text-[var(--text-muted)] truncate"
                            title={item.path}
                          >
                            {item.path}
                          </div>
                        </div>

                        <div className="flex items-center gap-1.5 shrink-0">
                          {isActive ? (
                            <Badge tone="accent">当前使用</Badge>
                          ) : (
                            <Button
                              size="sm"
                              variant="primary"
                              disabled={busy || !item.exists}
                              onClick={() => selectActiveModel(item.id)}
                            >
                              设为当前
                            </Button>
                          )}
                          <Button
                            size="icon"
                            variant="ghost"
                            disabled={busy}
                            title={item.can_delete_file ? '移除或删除模型' : '仅从列表移除（不删外部文件）'}
                            aria-label={`移除模型 ${item.name}`}
                            className="hover:bg-[var(--danger-subtle)] hover:text-[var(--danger)]"
                            onClick={() =>
                              onRemoveModel(item.id, item.name, item.can_delete_file, false)
                            }
                          >
                            <Trash2 className="h-3.5 w-3.5" />
                          </Button>
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          </>
        ) : activeEngine === 'basalt' ? (
          <>
            <div className="flex flex-wrap items-center justify-between gap-2 mb-2.5">
              <div>
                <SectionTitle className="mb-0">模型管理（Basalt 模型包与配置文件）</SectionTitle>
                <Hint className="mt-1">
                  支持直接加载 <span className="font-mono">.basalt</span> 模型包，或导入你深度调优好的{' '}
                  <span className="font-mono">basalt_config.json</span>（仅读取引用，绝不修改原文件）。
                </Hint>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  size="sm"
                  variant="primary"
                  disabled={busy}
                  loading={busyTask === 'local-import-model'}
                  onClick={() => onImportModelByKind('basalt_pack')}
                >
                  <FolderOpen className="h-3.5 w-3.5" />
                  选择 .basalt 模型
                </Button>
                <Button
                  size="sm"
                  disabled={busy}
                  loading={busyTask === 'local-import-model'}
                  onClick={() => onImportModelByKind('basalt_config')}
                >
                  导入 basalt_config.json
                </Button>
                <Button
                  size="sm"
                  disabled={busy}
                  loading={busyTask === 'local-scan'}
                  onClick={onScanExistingModels}
                >
                  <ScanSearch className="h-3.5 w-3.5" />
                  扫描已有模型
                </Button>
              </div>
            </div>

            {engineCustomModels.length === 0 ? (
              <div className="rounded-lg border border-dashed border-[var(--border-strong)] px-4 py-5 text-center text-[12.5px] text-[var(--text-muted)]">
                尚未导入 Basalt 模型。可直接把 <span className="font-mono">.basalt</span> 文件或{' '}
                <span className="font-mono">basalt_config.json</span> 拖入本窗口，或点击上方「扫描已有模型」自动发现相邻{' '}
                <span className="font-mono">models</span> 目录。
              </div>
            ) : (
              <div className="space-y-2">
                {engineCustomModels.map((item) => {
                  const isActive = settings.active_model_id === item.id;
                  return (
                    <div
                      key={item.id}
                      className={cn(
                        'rounded-lg border px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-3',
                        isActive
                          ? 'bg-[var(--accent-subtle)]/50 border-[var(--accent-border)]'
                          : 'bg-[var(--surface-sunken)] border-[var(--border)]'
                      )}
                    >
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="text-[13px] font-medium text-[var(--text-primary)] truncate">
                            {item.name}
                          </span>
                          <Badge tone="neutral">{formatLabel(item.format)}</Badge>
                          {item.size_bytes > 0 && (
                            <Badge tone="neutral">{formatBytes(item.size_bytes)}</Badge>
                          )}
                          {!item.exists && <Badge tone="danger">文件不存在</Badge>}
                        </div>
                        <div
                          className="mt-1 font-mono text-[11.5px] text-[var(--text-muted)] truncate"
                          title={item.path}
                        >
                          {item.path}
                        </div>
                      </div>

                      <div className="flex items-center gap-1.5 shrink-0">
                        {isActive ? (
                          <Badge tone="accent">当前使用</Badge>
                        ) : (
                          <Button
                            size="sm"
                            variant="primary"
                            disabled={busy || !item.exists}
                            onClick={() => selectActiveModel(item.id)}
                          >
                            设为当前
                          </Button>
                        )}
                        <Button
                          size="icon"
                          variant="ghost"
                          disabled={busy}
                          title="仅从列表移除（不删外部文件）"
                          aria-label={`移除模型 ${item.name}`}
                          className="hover:bg-[var(--danger-subtle)] hover:text-[var(--danger)]"
                          onClick={() => onRemoveModel(item.id, item.name, false, false)}
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </Button>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </>
        ) : (
          <>
            <div className="flex flex-wrap items-center justify-between gap-2 mb-2.5">
              <div>
                <SectionTitle className="mb-0">模型管理（Strata Profile）</SectionTitle>
                <Hint className="mt-1">
                  托管已有 <span className="font-mono">strata-*.json</span> 运行配置 Profile，保留你在 Strata 中配好的分层卸载参数；普通裸{' '}
                  <span className="font-mono">.gguf</span> 建议切回 llama.cpp。
                </Hint>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  size="sm"
                  variant="primary"
                  disabled={busy}
                  loading={busyTask === 'local-import-model'}
                  onClick={() => onImportModelByKind('strata_profile')}
                >
                  <FolderOpen className="h-3.5 w-3.5" />
                  选择 strata-*.json
                </Button>
                <Button
                  size="sm"
                  disabled={busy}
                  loading={busyTask === 'local-scan'}
                  onClick={onScanExistingModels}
                >
                  <ScanSearch className="h-3.5 w-3.5" />
                  扫描本机 Profile
                </Button>
              </div>
            </div>

            {engineCustomModels.length === 0 ? (
              <div className="rounded-lg border border-dashed border-[var(--border-strong)] px-4 py-5 text-center text-[12.5px] text-[var(--text-muted)]">
                尚未导入 Strata Profile。可直接把 <span className="font-mono">strata-*.json</span> 拖入本窗口，或点击上方「扫描本机 Profile」自动发现{' '}
                <span className="font-mono">%LOCALAPPDATA%\Strata</span> 等目录中的已有配置。
              </div>
            ) : (
              <div className="space-y-2">
                {engineCustomModels.map((item) => {
                  const isActive = settings.active_model_id === item.id;
                  return (
                    <div
                      key={item.id}
                      className={cn(
                        'rounded-lg border px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-3',
                        isActive
                          ? 'bg-[var(--accent-subtle)]/50 border-[var(--accent-border)]'
                          : 'bg-[var(--surface-sunken)] border-[var(--border)]'
                      )}
                    >
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="text-[13px] font-medium text-[var(--text-primary)] truncate">
                            {item.name}
                          </span>
                          <Badge tone="neutral">{formatLabel(item.format)}</Badge>
                          {item.size_bytes > 0 && (
                            <Badge tone="neutral">{formatBytes(item.size_bytes)}</Badge>
                          )}
                          {!item.exists && <Badge tone="danger">文件不存在</Badge>}
                        </div>
                        <div
                          className="mt-1 font-mono text-[11.5px] text-[var(--text-muted)] truncate"
                          title={item.path}
                        >
                          {item.path}
                        </div>
                      </div>

                      <div className="flex items-center gap-1.5 shrink-0">
                        {isActive ? (
                          <Badge tone="accent">当前使用</Badge>
                        ) : (
                          <Button
                            size="sm"
                            variant="primary"
                            disabled={busy || !item.exists}
                            onClick={() => selectActiveModel(item.id)}
                          >
                            设为当前
                          </Button>
                        )}
                        <Button
                          size="icon"
                          variant="ghost"
                          disabled={busy}
                          title="仅从列表移除（不删外部文件）"
                          aria-label={`移除模型 ${item.name}`}
                          className="hover:bg-[var(--danger-subtle)] hover:text-[var(--danger)]"
                          onClick={() => onRemoveModel(item.id, item.name, false, false)}
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </Button>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </>
        )}
      </Card>

      {/* 5. 自动显存释放与运行参数 */}
      <Card>
        <SectionTitle>自动显存释放与运行参数</SectionTitle>

        <div className="space-y-3">
          <SwitchRow
            checked={settings.unload_after_game_exit_enabled}
            disabled={busy}
            onCheckedChange={(checked) =>
              onSaveSettings(
                { ...settings, unload_after_game_exit_enabled: checked },
                false
              )
            }
            title="退出游戏后自动释放显存与内存"
            badge={<Badge tone="accent">默认开启</Badge>}
            description="仅卸载显存与内存中的推理进程，绝不删除磁盘里的模型文件；下次启动游戏时自动重新加载。"
          />

          {settings.unload_after_game_exit_enabled && (
            <div className="pl-1 max-w-[240px]">
              <FieldLabel htmlFor="local-exit-secs">退出游戏后等待释放（秒）</FieldLabel>
              <Input
                id="local-exit-secs"
                inputMode="numeric"
                value={exitSecsText}
                disabled={busy}
                onChange={(e) => setExitSecsText(e.target.value)}
              />
            </div>
          )}

          <div className="pt-2 border-t border-[var(--border)]">
            <SwitchRow
              checked={settings.idle_unload_enabled}
              disabled={busy}
              onCheckedChange={(checked) =>
                onSaveSettings({ ...settings, idle_unload_enabled: checked }, false)
              }
              title="长时间无翻译请求自动休眠（兜底释放显存）"
              description="防止游戏挂在后台忘记关闭时长期占着显存；收到新翻译请求时会自动唤醒。"
            />

            {settings.idle_unload_enabled && (
              <div className="pl-1 mt-1.5 max-w-[240px]">
                <FieldLabel htmlFor="local-idle-mins">空闲休眠时间（分钟）</FieldLabel>
                <Input
                  id="local-idle-mins"
                  inputMode="numeric"
                  value={idleMinsText}
                  disabled={busy}
                  onChange={(e) => setIdleMinsText(e.target.value)}
                />
              </div>
            )}
          </div>

          <div className="pt-2 border-t border-[var(--border)]">
            <SwitchRow
              checked={settings.disable_thinking}
              disabled={busy}
              onCheckedChange={(checked) =>
                onSaveSettings({ ...settings, disable_thinking: checked }, false)
              }
              title="关闭模型思考输出（推荐）"
              description="对 Qwen3 / Qwen3.5 等推理模型自动禁用 <think> 思考过程，大幅降低实时翻译延迟并稳定 JSON 格式。"
            />
          </div>

          <div className="pt-2 border-t border-[var(--border)] grid grid-cols-1 sm:grid-cols-3 gap-3">
            <div>
              <FieldLabel htmlFor="local-port">本地网关端口</FieldLabel>
              <Input
                id="local-port"
                inputMode="numeric"
                value={portText}
                disabled={busy}
                onChange={(e) => setPortText(e.target.value)}
              />
            </div>

            {activeEngine !== 'strata' && (
              <div>
                <FieldLabel htmlFor="local-ctx">上下文长度（Token）</FieldLabel>
                <Input
                  id="local-ctx"
                  inputMode="numeric"
                  value={ctxText}
                  disabled={busy}
                  onChange={(e) => setCtxText(e.target.value)}
                />
              </div>
            )}

            {activeEngine === 'llama_cpp' && (
              <div>
                <FieldLabel htmlFor="local-ngl">GPU 卸载层数（-1=全部）</FieldLabel>
                <Input
                  id="local-ngl"
                  inputMode="numeric"
                  value={gpuLayersText}
                  disabled={busy || settings.backend === 'cpu'}
                  onChange={(e) => setGpuLayersText(e.target.value)}
                />
              </div>
            )}

            {activeEngine === 'basalt' && (
              <div>
                <FieldLabel htmlFor="local-basalt-kv">KV 缓存精度（.basalt 单文件）</FieldLabel>
                <SelectDropdown
                  id="local-basalt-kv"
                  value={settings.basalt_kv_cache ?? 'auto'}
                  options={BASALT_KV_OPTIONS}
                  disabled={busy}
                  onChange={(val) =>
                    onSaveSettings(
                      { ...settings, basalt_kv_cache: val as BasaltKvCache },
                      false
                    )
                  }
                />
              </div>
            )}
          </div>

          {activeEngine === 'basalt' && (
            <Hint>
              上下文长度与 KV 缓存精度仅用于直接启动 <span className="font-mono">.basalt</span> 模型包；若当前选中你自行编写的{' '}
              <span className="font-mono">basalt_config.json</span>，深度调优参数完全以配置文件为准（仅接管本机端口）。
            </Hint>
          )}

          {activeEngine === 'strata' && (
            <Hint>
              Strata 的上下文长度与硬件分层卸载参数由选中的 <span className="font-mono">strata-*.json</span> Profile 控制；本软件统一接管网关端口、退出游戏自动释放显存与关闭思考输出。
            </Hint>
          )}

          {numericDirty && (
            <div className="flex items-center gap-2 pt-1">
              <Button
                variant="primary"
                size="sm"
                disabled={busy}
                loading={busyTask === 'local-save'}
                onClick={handleSaveNumericParams}
              >
                <Save className="h-3.5 w-3.5" />
                保存运行参数
              </Button>
              <Button
                variant="ghost"
                size="sm"
                disabled={busy}
                onClick={() => {
                  setPortText(String(settings.port));
                  setExitSecsText(String(settings.unload_after_game_exit_secs));
                  setIdleMinsText(String(settings.idle_unload_minutes));
                  setCtxText(String(settings.ctx_size));
                  setGpuLayersText(String(settings.gpu_layers));
                }}
              >
                还原
              </Button>
            </div>
          )}
        </div>
      </Card>

      {/* 6. 引擎与网关实时日志 */}
      <Card>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <button
            type="button"
            onClick={() => setShowLogs((v) => !v)}
            aria-expanded={showLogs}
            className="inline-flex items-center gap-2 text-left cursor-pointer group focus:outline-none"
          >
            <SectionTitle className="mb-0 group-hover:text-[var(--accent)] transition-colors">
              引擎日志与错误诊断
            </SectionTitle>
            {logs.length > 0 && <Badge tone="neutral">{logs.length} 条</Badge>}
            <ChevronDown
              className={cn(
                'h-4 w-4 text-[var(--text-muted)] transition-transform duration-150',
                showLogs && 'rotate-180'
              )}
            />
          </button>
          <div className="flex items-center gap-1.5">
            <Button
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={() => {
                setShowLogs(true);
                onRefreshSnapshot();
              }}
            >
              <RefreshCw className="h-3.5 w-3.5" />
              刷新
            </Button>
            <Button
              size="sm"
              variant="ghost"
              disabled={busy || logs.length === 0}
              onClick={onClearLogs}
            >
              清空
            </Button>
          </div>
        </div>

        {showLogs && (
          <div className="mt-3 max-h-[220px] overflow-y-auto rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] p-3 font-mono text-[11.5px] space-y-1 selectable">
            {logs.length === 0 ? (
              <div className="text-[var(--text-muted)] text-center py-4">
                暂无本地模型运行日志。开启本机模型托管或测试翻译后，状态、速度和报错会实时显示在这里。
              </div>
            ) : (
              logs.map((entry) => (
                <div
                  key={entry.id}
                  className={cn(
                    'leading-relaxed break-all',
                    entry.level === 'error'
                      ? 'text-[var(--danger)]'
                      : entry.level === 'warning'
                        ? 'text-[var(--warning)]'
                        : entry.level === 'success'
                          ? 'text-[var(--success)]'
                          : 'text-[var(--text-secondary)]'
                  )}
                >
                  <span className="text-[var(--text-muted)] mr-2">[{entry.time}]</span>
                  {entry.message}
                </div>
              ))
            )}
          </div>
        )}
      </Card>
    </div>
  );
}
