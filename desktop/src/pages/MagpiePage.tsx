import * as React from 'react';
import { openUrl } from '@tauri-apps/plugin-opener';
import { Download, ExternalLink, RefreshCw } from 'lucide-react';
import { api, errorMessage } from '@/lib/api';
import {
  MAGPIE_BASE_URL,
  type MagpieInstallProgress,
  type MagpieStatus,
} from '@/lib/types';
import { Badge, Button, Card, Hint, SectionTitle } from '@/components/ui/primitives';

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
  installing,
  installProgress,
  installMessage,
  probeToken,
  onInstallCli,
  onBack,
}: {
  paused: boolean;
  baseUrl: string;
  installing: boolean;
  installProgress: MagpieInstallProgress | null;
  installMessage: string;
  probeToken: number;
  onInstallCli: () => void;
  onBack: () => void;
}) {
  const area = React.useRef<HTMLDivElement>(null);
  const [ready, setReady] = React.useState(false);
  const [attempt, setAttempt] = React.useState(0);
  const [error, setError] = React.useState('');
  const [status, setStatus] = React.useState<MagpieStatus | null>(null);
  const [openError, setOpenError] = React.useState('');

  React.useEffect(() => {
    if (installing) return;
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
  }, [attempt, baseUrl, installing, probeToken]);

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
  const showInstallGuide = installing || notInstalled;
  const percent =
    installProgress?.percent !== null && installProgress?.percent !== undefined
      ? Math.max(0, Math.min(100, Math.round(installProgress.percent)))
      : null;

  return (
    <div className="h-full min-h-0 flex flex-col overflow-hidden">
      <div className="shrink-0 flex flex-wrap items-center justify-between gap-2 px-4 py-2.5 border-b border-[var(--border)]">
        <h1 className="font-semibold text-sm">Magpie 配置</h1>
        <Button size="sm" onClick={onBack}>返回模型 API</Button>
      </div>
      <div ref={area} className="flex-1 min-h-0 overflow-y-auto">
        {!ready && (
          <div className="p-6 max-w-[640px]">
            {showInstallGuide ? (
              <Card>
                <div className="flex items-center justify-between gap-2 mb-3">
                  <SectionTitle className="mb-0">尚未安装 Magpie</SectionTitle>
                  <Badge tone="neutral">{installing ? '正在安装' : '未安装'}</Badge>
                </div>
                <div role={error ? 'alert' : 'status'}>
                  <Hint className="mb-3">
                    未检测到本机 Magpie CLI 或已开启浏览器访问的 Magpie 应用。请先安装 Magpie
                    CLI 以在软件内管理供应商、API Key 与路由组，或前往官网下载 Magpie 桌面版。
                  </Hint>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  {(installing || status?.winget_available) && (
                    <Button
                      variant="primary"
                      size="sm"
                      disabled={installing}
                      loading={installing}
                      onClick={() => {
                        setOpenError('');
                        onInstallCli();
                      }}
                    >
                      <Download className="h-3.5 w-3.5" />
                      {installing ? '正在通过 WinGet 安装 CLI…' : '通过 WinGet 安装 CLI'}
                    </Button>
                  )}
                  <Button
                    size="sm"
                    disabled={installing}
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
                    disabled={installing}
                    onClick={() => setAttempt((value) => value + 1)}
                  >
                    <RefreshCw className="h-3.5 w-3.5" />
                    重新检测
                  </Button>
                </div>

                {installing && (
                  <div className="mt-3 rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5 space-y-2">
                    <div className="flex items-center justify-between gap-2 text-[12px]">
                      <span className="text-[var(--text-primary)] truncate">
                        {installProgress?.message || '正在通过 WinGet 安装 Magpie CLI…'}
                      </span>
                      <span className="font-mono text-[var(--text-secondary)] shrink-0">
                        {percent !== null
                          ? `${percent}%${installProgress?.detail ? ` · ${installProgress.detail}` : ''}`
                          : installProgress?.detail || ''}
                      </span>
                    </div>
                    <div className="h-1.5 w-full overflow-hidden rounded-full bg-[var(--border-strong)]">
                      {percent !== null ? (
                        <div
                          className="h-full rounded-full bg-[var(--accent)] transition-[width] duration-150"
                          style={{ width: `${percent}%` }}
                        />
                      ) : (
                        <div className="h-full w-1/3 rounded-full bg-[var(--accent)] animate-indeterminate" />
                      )}
                    </div>
                  </div>
                )}

                <Hint className="mt-2.5">
                  {openError ||
                    installMessage ||
                    '安装完成后将自动连接并打开 Magpie 配置页。'}
                </Hint>
              </Card>
            ) : error ? (
              <Card>
                <SectionTitle>无法连接 Magpie 配置页</SectionTitle>
                <div role="alert">
                  <Hint className="mb-3">{error}</Hint>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <Button size="sm" onClick={() => setAttempt((value) => value + 1)}>
                    <RefreshCw className="h-3.5 w-3.5" />
                    重试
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
                {openError && <Hint className="mt-2.5">{openError}</Hint>}
              </Card>
            ) : (
              <div role="status">
                <Hint>正在连接 Magpie 网页…</Hint>
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
