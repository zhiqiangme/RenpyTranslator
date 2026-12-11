import * as React from 'react';
import { openUrl } from '@tauri-apps/plugin-opener';
import {
  AlertTriangle,
  Download,
  ExternalLink,
  Play,
  RefreshCw,
  Sparkles,
  Square,
} from 'lucide-react';
import { api, errorMessage } from '@/lib/api';
import type { MagpieInstallProgress, MagpieSetupProgress, MagpieStatus } from '@/lib/types';
import { Badge, Button, Card, Hint, ProgressBar, SectionTitle } from './primitives';

const DOWNLOAD_URL = 'https://github.com/yetone/magpie/releases/latest';

export function MagpiePanel({
  address,
  disabled,
  installing,
  settingUpFree,
  startingGateway,
  stoppingGateway,
  installProgress,
  setupProgress,
  installMessage,
  gatewayError,
  probeToken,
  refreshToken,
  onInstallCli,
  onSetupOpencodeFree,
  onStartGateway,
  onStopGateway,
  onAddressChange,
  onOpenConfig,
  onHostedChange,
}: {
  address: string;
  disabled: boolean;
  installing: boolean;
  settingUpFree: boolean;
  startingGateway: boolean;
  stoppingGateway: boolean;
  installProgress: MagpieInstallProgress | null;
  setupProgress: MagpieSetupProgress | null;
  installMessage: string;
  gatewayError: string;
  probeToken: number;
  refreshToken: number;
  onInstallCli: () => void;
  onSetupOpencodeFree: () => void;
  onStartGateway: () => void;
  onStopGateway: () => void;
  onAddressChange: (address: string) => void;
  onOpenConfig: () => void;
  onHostedChange?: (hosted: boolean) => void;
}) {
  const [status, setStatus] = React.useState<MagpieStatus | null>(null);
  const [probeCount, setProbeCount] = React.useState(0);
  const [checking, setChecking] = React.useState(true);
  const [openError, setOpenError] = React.useState('');
  const prevAddressRef = React.useRef(address);
  const busy = disabled || installing || settingUpFree || startingGateway || stoppingGateway;

  React.useEffect(() => {
    let current = true;
    const addressChanged = prevAddressRef.current !== address;
    if (addressChanged) {
      prevAddressRef.current = address;
      setStatus(null);
    }
    setChecking(true);
    const delay = addressChanged ? 300 : 80;
    const timer = window.setTimeout(async () => {
      try {
        const detected = await api.magpieStatus(address);
        if (current) {
          setStatus(detected);
          onHostedChange?.(detected.managed_by_app);
        }
      } catch {
        // 地址编辑中可能暂时无效，检测结束后仍保留手动填写的内容。
        if (current) setStatus(null);
      } finally {
        if (current) setChecking(false);
      }
    }, delay);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [address, onHostedChange, probeCount, probeToken, refreshToken]);

  const detectedAddress = status?.version && status.base_url !== address ? status.base_url : null;
  const canStartGateway = Boolean(
    !installing && !settingUpFree && status && !status.version && status.cli_available
  );
  const canStopGateway = Boolean(!installing && !settingUpFree && status?.managed_by_app);
  const canSetupOpencodeFree =
    settingUpFree ||
    Boolean(!installing && status && (status.cli_available || status.winget_available));
  const showInstallCliButton =
    installing ||
    Boolean(
      !settingUpFree &&
        status &&
        !status.cli_available &&
        !status.web_available &&
        !status.version &&
        status.winget_available
    );
  const activeProgress = settingUpFree ? setupProgress : installing ? installProgress : null;
  const percent =
    activeProgress?.percent !== null && activeProgress?.percent !== undefined
      ? Math.max(0, Math.min(100, Math.round(activeProgress.percent)))
      : null;

  const alertText = openError || gatewayError;

  return (
    <Card>
      <div className="flex items-center justify-between gap-2 mb-3">
        <SectionTitle className="mb-0">Magpie 网关</SectionTitle>
        <Badge
          tone={
            settingUpFree || startingGateway || stoppingGateway || checking
              ? 'accent'
              : status?.version
                ? 'success'
                : 'neutral'
          }
        >
          {settingUpFree
            ? '正在自动配置'
            : startingGateway
              ? '正在启动'
              : stoppingGateway
                ? '正在停止'
                : checking
                  ? '检测中'
                  : status?.version
                    ? status.managed_by_app
                      ? '已连接 · 托管运行'
                      : '已连接'
                    : '未就绪'}
        </Badge>
      </div>
      <Hint className="mb-3">
        {settingUpFree
          ? '正在自动安装 OpenCode Zen 免费插件、创建动态免费路由组并同步至翻译器，请稍候…'
          : startingGateway
            ? '正在拉起本机 Magpie CLI 网关，请稍候…'
            : stoppingGateway
              ? '正在停止管理器托管的 Magpie CLI…'
              : checking && !status
                ? '正在检测本机 Magpie 网关…'
                : status?.version
                  ? status.managed_by_app
                    ? `已由管理器托管运行 Magpie ${status.version} · ${status.base_url}（关闭窗口将自动收进系统托盘）`
                    : `检测到 Magpie ${status.version} · ${status.base_url}`
                  : status?.cli_available
                    ? '网关未启动。可点击「一键配置免费模型」自动完成插件安装与路由组选中，或手动启动网关 / 打开配置页。'
                    : status
                      ? '网关未就绪。可使用「一键配置免费模型」自动安装并配置，或打开 Magpie 配置确认地址。'
                      : '请填写本机 Magpie 网关的 API 地址，例如 http://127.0.0.1:3425/v1。'}
      </Hint>
      <div className="flex flex-wrap items-center gap-2">
        {detectedAddress && (
          <Button
            variant="primary"
            size="sm"
            disabled={busy}
            onClick={() => onAddressChange(detectedAddress)}
          >
            使用检测到的地址
          </Button>
        )}
        {canSetupOpencodeFree && (
          <Button
            variant={detectedAddress ? 'default' : 'primary'}
            size="sm"
            disabled={busy}
            loading={settingUpFree}
            title="自动安装 OpenCode Zen 免费插件、启用免费凭证、创建动态自动路由组并在翻译器中选中"
            onClick={() => {
              setOpenError('');
              onSetupOpencodeFree();
            }}
          >
            <Sparkles className="h-3.5 w-3.5" />
            {settingUpFree ? '正在自动配置免费模型…' : '一键配置免费模型'}
          </Button>
        )}
        {(canStartGateway || startingGateway) && (
          <Button
            variant={detectedAddress || canSetupOpencodeFree ? 'default' : 'primary'}
            size="sm"
            disabled={busy}
            loading={startingGateway}
            onClick={() => {
              setOpenError('');
              onStartGateway();
            }}
          >
            <Play className="h-3.5 w-3.5" />
            {startingGateway ? '正在启动 Magpie 网关…' : '启动 Magpie 网关'}
          </Button>
        )}
        {(status?.cli_available || status?.web_available) && (
          <Button
            variant={
              detectedAddress || canSetupOpencodeFree || canStartGateway || startingGateway
                ? 'default'
                : 'primary'
            }
            size="sm"
            disabled={busy}
            onClick={onOpenConfig}
          >
            <ExternalLink className="h-3.5 w-3.5" />
            在软件内配置 Magpie
          </Button>
        )}
        {(canStopGateway || stoppingGateway) && (
          <Button
            size="sm"
            variant="ghost"
            disabled={busy}
            loading={stoppingGateway}
            onClick={() => {
              setOpenError('');
              onStopGateway();
            }}
          >
            <Square className="h-3.5 w-3.5" />
            {stoppingGateway ? '正在停止…' : '停止托管网关'}
          </Button>
        )}
        {showInstallCliButton && (
          <Button
            variant={detectedAddress || canSetupOpencodeFree ? 'default' : 'primary'}
            size="sm"
            disabled={busy}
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
          variant="ghost"
          disabled={busy || checking}
          onClick={() => setProbeCount((count) => count + 1)}
        >
          <RefreshCw className="h-3.5 w-3.5" />
          重新检测
        </Button>
        {status &&
          !status.cli_available &&
          !status.web_available &&
          !status.version &&
          !installing &&
          !settingUpFree && (
            <Button
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={() => void openUrl(DOWNLOAD_URL).catch((err) => setOpenError(errorMessage(err)))}
            >
              <ExternalLink className="h-3.5 w-3.5" />
              官网下载
            </Button>
          )}
      </div>

      {(installing || settingUpFree) && (
        <div className="mt-3 rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5 space-y-2">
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

      {alertText ? (
        <div
          role="alert"
          className="mt-3 flex items-start gap-2 rounded-lg bg-[var(--danger-subtle)] border border-[var(--danger-border)] px-3 py-2 text-[12px] text-[var(--danger)]"
        >
          <AlertTriangle className="h-3.5 w-3.5 shrink-0 mt-0.5" />
          <span className="leading-relaxed break-words">{alertText}</span>
        </div>
      ) : (
        <Hint className="mt-2.5">
          {installMessage ||
            (status?.managed_by_app
              ? '点击「一键配置免费模型」可跳过手动配置，自动接入 OpenCode Zen 免费路由组（受上游公共限流影响）。当前由管理器托管 Magpie CLI，关闭窗口将收进系统托盘继续服务游戏。'
              : '点击「一键配置免费模型」可跳过手动配置，自动接入 OpenCode Zen 免费路由组（受上游公共限流影响）；也可打开「Magpie 配置」管理自有供应商与密钥。')}
        </Hint>
      )}
    </Card>
  );
}
