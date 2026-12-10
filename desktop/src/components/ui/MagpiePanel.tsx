import * as React from 'react';
import { openUrl } from '@tauri-apps/plugin-opener';
import { ExternalLink, RefreshCw } from 'lucide-react';
import { api, errorMessage } from '@/lib/api';
import type { MagpieStatus } from '@/lib/types';
import { Button, Card, Hint, SectionTitle } from './primitives';

const DOWNLOAD_URL = 'https://github.com/yetone/magpie/releases/latest';

export function MagpiePanel({
  address,
  disabled,
  onAddressChange,
}: {
  address: string;
  disabled: boolean;
  onAddressChange: (address: string) => void;
}) {
  const [status, setStatus] = React.useState<MagpieStatus | null>(null);
  const [action, setAction] = React.useState<'install' | 'open' | null>(null);
  const [probeCount, setProbeCount] = React.useState(0);
  const [checking, setChecking] = React.useState(true);
  const [message, setMessage] = React.useState('');
  const busy = disabled || Boolean(action);

  React.useEffect(() => {
    let current = true;
    setStatus(null);
    setChecking(true);
    const timer = window.setTimeout(async () => {
      try {
        const detected = await api.magpieStatus(address);
        if (current) setStatus(detected);
      } catch {
        // 地址编辑中可能暂时无效，检测结束后仍保留手动填写的内容。
      } finally {
        if (current) setChecking(false);
      }
    }, 300);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [address, probeCount]);

  async function handleAction(kind: 'install' | 'open') {
    setAction(kind);
    setMessage('');
    try {
      if (kind === 'install') {
        await api.magpieInstallCli();
        setMessage('Magpie CLI 已安装，可以打开网页配置。');
      } else {
        await api.magpieOpenConfig();
        setMessage('请在浏览器的 Magpie 页面配置供应商，然后回来获取模型。');
      }
    } catch (err) {
      setMessage(errorMessage(err));
    } finally {
      setAction(null);
      setProbeCount((count) => count + 1);
    }
  }

  const detectedAddress = status?.version && status.base_url !== address ? status.base_url : null;

  return (
    <Card>
      <SectionTitle>Magpie 网关</SectionTitle>
      <Hint className="mb-3">
        {checking
          ? '正在检测本机 Magpie 网关…'
          : status?.version
            ? `检测到 Magpie ${status.version} · ${status.base_url}`
            : status
              ? '网关未就绪。请打开 Magpie 配置，或确认所填 API 地址是网关地址。'
              : '请填写本机 Magpie 网关的 API 地址，例如 http://127.0.0.1:3425/v1。'}
      </Hint>
      <div className="flex flex-wrap items-center gap-2">
        {detectedAddress && (
          <Button variant="primary" size="sm" disabled={busy} onClick={() => onAddressChange(detectedAddress)}>
            使用检测到的地址
          </Button>
        )}
        {(status?.cli_available || status?.web_available) && (
          <Button size="sm" disabled={busy} loading={action === 'open'} onClick={() => void handleAction('open')}>
            <ExternalLink className="h-3.5 w-3.5" />
            打开 Magpie 配置
          </Button>
        )}
        {status && !status.cli_available && !status.web_available && !status.version && status.winget_available && (
          <Button size="sm" disabled={busy} loading={action === 'install'} onClick={() => void handleAction('install')}>
            通过 WinGet 安装 CLI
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
        {status && !status.cli_available && !status.web_available && !status.version && (
          <Button
            size="sm"
            variant="ghost"
            disabled={busy}
            onClick={() => void openUrl(DOWNLOAD_URL).catch((err) => setMessage(errorMessage(err)))}
          >
            官网下载
          </Button>
        )}
      </div>
      <Hint className="mt-2">
        {message || '供应商账号在 Magpie 中配置。使用实时翻译时，请保持 Magpie 网关运行。'}
      </Hint>
    </Card>
  );
}
