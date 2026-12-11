import * as React from 'react';
import { openUrl } from '@tauri-apps/plugin-opener';
import {
  AlertTriangle,
  ArrowLeft,
  Download,
  ExternalLink,
  Loader2,
  Network,
  RefreshCw,
  Sparkles,
} from 'lucide-react';
import { api, errorMessage } from '@/lib/api';
import {
  MAGPIE_BASE_URL,
  type MagpieInstallProgress,
  type MagpieSetupProgress,
  type MagpieStatus,
} from '@/lib/types';
import { Badge, Button, Card, Hint, ProgressBar, SectionTitle } from '@/components/ui/primitives';

const DOWNLOAD_URL = 'https://github.com/yetone/magpie/releases/latest';

// 先隐藏上一个页面的原生 WebView，再处理下一次页面切换或尺寸更新。
let webviewQueue: Promise<void> = Promise.resolve();
function queueWebview(action: () => Promise<void>) {
  const task = webviewQueue.then(action);
  webviewQueue = task.catch(() => {});
  return task;
}

export function MagpiePage({
  paused,
  baseUrl,
  hosted,
  installing,
  settingUpFree,
  installProgress,
  setupProgress,
  installMessage,
  probeToken,
  onInstallCli,
  onSetupOpencodeFree,
  onBack,
}: {
  paused: boolean;
  baseUrl: string;
  hosted: boolean;
  installing: boolean;
  settingUpFree: boolean;
  installProgress: MagpieInstallProgress | null;
  setupProgress: MagpieSetupProgress | null;
  installMessage: string;
  probeToken: number;
  onInstallCli: () => void;
  onSetupOpencodeFree: () => void;
  onBack: () => void;
}) {
  const area = React.useRef<HTMLDivElement>(null);
  const [ready, setReady] = React.useState(false);
  const [attempt, setAttempt] = React.useState(0);
  const [error, setError] = React.useState('');
  const [status, setStatus] = React.useState<MagpieStatus | null>(null);
  const [openError, setOpenError] = React.useState('');
  const prevHostedRef = React.useRef(hosted);

  React.useEffect(() => {
    const wasHosted = prevHostedRef.current;
    prevHostedRef.current = hosted;
    if (wasHosted && !hosted && ready) {
      setReady(false);
      setError('托管的 Magpie CLI 已停止运行，可点击「重试连接」重新启动。');
    }
  }, [hosted, ready]);

  React.useEffect(() => {
    if (installing || settingUpFree) return;
    let active = true;
    setReady(false);
    setError('');
    void api
      .magpiePrepareEmbed()
      .then(() => {
        if (active) {
          setStatus(null);
          setReady(true);
        }
      })
      .catch(async (err) => {
        if (!active) return;
        setError(errorMessage(err));
        const probeAddress = baseUrl.trim() || MAGPIE_BASE_URL;
        try {
          const detected = await api.magpieStatus(probeAddress);
          if (active) setStatus(detected);
        } catch {
          try {
            const fallback = await api.magpieStatus(MAGPIE_BASE_URL);
            if (active) setStatus(fallback);
          } catch {
            if (active) setStatus(null);
          }
        }
      });
    return () => {
      active = false;
    };
  }, [attempt, baseUrl, installing, probeToken, settingUpFree]);

  React.useLayoutEffect(() => {
    if (!ready || paused || !area.current) return;
    const target = area.current;
    let active = true;
    let pending = false;
    let previous = '';
    const syncBounds = () => {
      if (pending) return;
      pending = true;
      void queueWebview(async () => {
        pending = false;
        if (!active) return;
        const { x, y, width, height } = target.getBoundingClientRect();
        if (width <= 0 || height <= 0) return;
        const bounds = { x, y, width, height };
        const signature = JSON.stringify(bounds);
        if (signature === previous) return;
        previous = signature;
        await api.magpieShowEmbed(bounds);
      }).catch((err) => {
        if (active) {
          setError(errorMessage(err));
          setReady(false);
        }
      });
    };
    const observer = new ResizeObserver(syncBounds);
    observer.observe(target);
    window.addEventListener('resize', syncBounds);
    syncBounds();
    return () => {
      active = false;
      observer.disconnect();
      window.removeEventListener('resize', syncBounds);
      void queueWebview(api.magpieHideEmbed).catch(() => {});
    };
  }, [paused, ready]);

  const notInstalled = Boolean(
    status && !status.cli_available && !status.web_available && !status.version
  );
  const showInstallGuide = installing || settingUpFree || notInstalled;
  const activeProgress = settingUpFree ? setupProgress : installing ? installProgress : null;
  const percent =
    activeProgress?.percent !== null && activeProgress?.percent !== undefined
      ? Math.max(0, Math.min(100, Math.round(activeProgress.percent)))
      : null;

  const headerBadge = ready ? (
    <Badge tone="success">{hosted ? '托管运行中' : '已连接'}</Badge>
  ) : settingUpFree ? (
    <Badge tone="accent">正在自动配置</Badge>
  ) : installing ? (
    <Badge tone="accent">正在安装</Badge>
  ) : notInstalled ? (
    <Badge tone="neutral">未安装</Badge>
  ) : error ? (
    <Badge tone="danger">连接失败</Badge>
  ) : (
    <Badge tone="accent">连接中</Badge>
  );

  return (
    <div className="h-full min-h-0 flex flex-col overflow-hidden">
      <div className="shrink-0 flex flex-wrap items-center justify-between gap-3 px-6 py-3 bg-[var(--surface)]/75 border-b border-[var(--border)]">
        <div className="flex items-center gap-2.5 min-w-0">
          <div className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg bg-[var(--accent-subtle)] text-[var(--accent)]">
            <Network className="h-4 w-4" />
          </div>
          <div className="flex items-center gap-2 min-w-0">
            <h1 className="text-[15px] font-semibold tracking-tight text-[var(--text-primary)] truncate">
              Magpie 配置
            </h1>
            {headerBadge}
            {ready && hosted && (
              <span className="hidden md:inline text-[12px] text-[var(--text-muted)] truncate">
                关闭窗口将自动收进系统托盘，保持实时翻译可用
              </span>
            )}
          </div>
        </div>
        <Button size="sm" onClick={onBack}>
          <ArrowLeft className="h-3.5 w-3.5" />
          返回模型 API
        </Button>
      </div>

      <div ref={area} className="flex-1 min-h-0 overflow-y-auto">
        {!ready && (
          <div className="max-w-[820px] mx-auto px-8 py-7 animate-page-in">
            {showInstallGuide ? (
              <Card>
                <div className="flex items-center justify-between gap-2 mb-3">
                  <SectionTitle className="mb-0">
                    {settingUpFree ? '正在自动配置 Magpie' : '尚未安装 Magpie'}
                  </SectionTitle>
                  <Badge tone={installing || settingUpFree ? 'accent' : 'neutral'}>
                    {settingUpFree ? '正在自动配置' : installing ? '正在安装' : '未安装'}
                  </Badge>
                </div>
                <div role={error ? 'alert' : 'status'}>
                  <Hint className="mb-4">
                    未检测到本机 Magpie CLI 或已开启浏览器访问的 Magpie 应用。可直接点击「一键安装并配置免费模型」自动完成
                    CLI 安装、OpenCode Zen 免费插件接入与自动路由组选中，或仅安装 CLI 后手动管理供应商。
                  </Hint>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  {(settingUpFree || (!installing && status?.winget_available)) && (
                    <Button
                      variant="primary"
                      size="sm"
                      disabled={installing || settingUpFree}
                      loading={settingUpFree}
                      onClick={() => {
                        setOpenError('');
                        onSetupOpencodeFree();
                      }}
                    >
                      <Sparkles className="h-3.5 w-3.5" />
                      {settingUpFree ? '正在自动配置免费模型…' : '一键安装并配置免费模型'}
                    </Button>
                  )}
                  {(installing || (!settingUpFree && status?.winget_available)) && (
                    <Button
                      variant="default"
                      size="sm"
                      disabled={installing || settingUpFree}
                      loading={installing}
                      onClick={() => {
                        setOpenError('');
                        onInstallCli();
                      }}
                    >
                      <Download className="h-3.5 w-3.5" />
                      {installing ? '正在通过 WinGet 安装 CLI…' : '仅安装 Magpie CLI'}
                    </Button>
                  )}
                  <Button
                    size="sm"
                    disabled={installing || settingUpFree}
                    onClick={() =>
                      void openUrl(DOWNLOAD_URL).catch((err) => setOpenError(errorMessage(err)))
                    }
                  >
                    <ExternalLink className="h-3.5 w-3.5" />
                    官网下载
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={installing || settingUpFree}
                    onClick={() => setAttempt((value) => value + 1)}
                  >
                    <RefreshCw className="h-3.5 w-3.5" />
                    重新检测
                  </Button>
                </div>

                {(installing || settingUpFree) && (
                  <div className="mt-3.5 rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5 space-y-2">
                    <div className="flex items-center justify-between gap-2 text-[12px]">
                      <span className="text-[var(--text-primary)] truncate">
                        {activeProgress?.message ||
                          (settingUpFree
                            ? '正在自动配置 OpenCode Zen 免费模型…'
                            : '正在通过 WinGet 安装 Magpie CLI…')}
                      </span>
                      <span className="font-mono text-[var(--text-secondary)] shrink-0">
                        {percent !== null
                          ? `${percent}%${activeProgress?.detail ? ` · ${activeProgress.detail}` : ''}`
                          : activeProgress?.detail || ''}
                      </span>
                    </div>
                    <ProgressBar percent={percent} />
                  </div>
                )}

                {openError ? (
                  <div
                    role="alert"
                    className="mt-3 flex items-start gap-2 rounded-lg bg-[var(--danger-subtle)] border border-[var(--danger-border)] px-3 py-2 text-[12px] text-[var(--danger)]"
                  >
                    <AlertTriangle className="h-3.5 w-3.5 shrink-0 mt-0.5" />
                    <span className="leading-relaxed break-words">{openError}</span>
                  </div>
                ) : (
                  <Hint className="mt-3">
                    {installMessage ||
                      '自动配置完成后将返回「翻译方式」并直接选中 OpenCode Zen 免费自动路由组。'}
                  </Hint>
                )}
              </Card>
            ) : error ? (
              <Card>
                <div className="flex items-center justify-between gap-2 mb-3">
                  <SectionTitle className="mb-0">无法连接 Magpie 配置页</SectionTitle>
                  <Badge tone="danger">连接失败</Badge>
                </div>
                <div
                  role="alert"
                  className="mb-4 flex items-start gap-2 rounded-lg bg-[var(--danger-subtle)] border border-[var(--danger-border)] px-3.5 py-2.5 text-[12.5px] text-[var(--danger)]"
                >
                  <AlertTriangle className="h-4 w-4 shrink-0 mt-0.5" />
                  <span className="leading-relaxed break-words selectable">{error}</span>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <Button
                    variant="primary"
                    size="sm"
                    onClick={() => setAttempt((value) => value + 1)}
                  >
                    <RefreshCw className="h-3.5 w-3.5" />
                    重试连接
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() =>
                      void openUrl(DOWNLOAD_URL).catch((err) => setOpenError(errorMessage(err)))
                    }
                  >
                    <ExternalLink className="h-3.5 w-3.5" />
                    官网下载
                  </Button>
                </div>
                {openError && (
                  <div
                    role="alert"
                    className="mt-3 flex items-start gap-2 rounded-lg bg-[var(--danger-subtle)] border border-[var(--danger-border)] px-3 py-2 text-[12px] text-[var(--danger)]"
                  >
                    <AlertTriangle className="h-3.5 w-3.5 shrink-0 mt-0.5" />
                    <span className="leading-relaxed break-words">{openError}</span>
                  </div>
                )}
              </Card>
            ) : (
              <Card className="py-10">
                <div
                  role="status"
                  className="flex flex-col items-center justify-center gap-2.5 text-center"
                >
                  <div className="flex h-10 w-10 items-center justify-center rounded-xl bg-[var(--accent-subtle)] text-[var(--accent)]">
                    <Loader2 className="h-5 w-5 animate-spin" />
                  </div>
                  <div className="text-[14px] font-medium text-[var(--text-primary)]">
                    正在连接 Magpie 配置页…
                  </div>
                  <Hint>正在探测或启动本机 Magpie Web 服务，请稍候。</Hint>
                </div>
              </Card>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
