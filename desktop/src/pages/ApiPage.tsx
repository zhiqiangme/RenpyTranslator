import * as React from 'react';
import {
  CheckCircle2,
  Eye,
  EyeOff,
  FlaskConical,
  HardDrive,
  ListFilter,
  Save,
  X,
} from 'lucide-react';
import { GameContextBar, UnsavedChangesHint } from '@/components/ui/editors';
import { MagpiePanel } from '@/components/ui/MagpiePanel';
import {
  Badge,
  Button,
  Card,
  Checkbox,
  EditableCombobox,
  FieldLabel,
  Hint,
  Input,
  PageHeader,
  SectionTitle,
  SelectDropdown,
  type SelectOption,
} from '@/components/ui/primitives';
import {
  LOCAL_PROVIDER_ID,
  MAGPIE_BASE_URL,
  MAGPIE_PROVIDER_ID,
  type ApiTestResult,
  type BusyTask,
  type MagpieInstallProgress,
  type MagpieSetupProgress,
  type ModelOption,
} from '@/lib/types';

export interface ApiPageProps {
  busy: boolean;
  busyTask: BusyTask | null;
  loadedRoot: string;
  pendingRoot: string;
  gameStatus: string;
  dirty: boolean;
  hasLegacyApi: boolean;
  selectedProviderId: string;
  baseUrl: string;
  model: string;
  modelOptions: ModelOption[];
  modelFetchStatus: string;
  modelOpenToken: number;
  newApiKey: string;
  clearKey: boolean;
  hasEncryptedKey: boolean;
  lastTestResult: ApiTestResult | null;
  localPort: number;
  localEnabled: boolean;
  localActiveModelName: string;
  magpieInstalling: boolean;
  magpieSettingUpFree: boolean;
  magpieStartingGateway: boolean;
  magpieStoppingGateway: boolean;
  magpieInstallProgress: MagpieInstallProgress | null;
  magpieSetupProgress: MagpieSetupProgress | null;
  magpieInstallMessage: string;
  magpieGatewayError: string;
  magpieProbeToken: number;
  magpiePanelRefreshToken: number;
  onInstallMagpieCli: () => void;
  onSetupMagpieOpencodeFree: () => void;
  onStartMagpieGateway: () => void;
  onStopMagpieGateway: () => void;
  onMagpieHostedChange: (hosted: boolean) => void;
  onNavigateGames: () => void;
  onNavigateLocal: () => void;
  onNavigateMagpie: () => void;
  onLoadPendingRoot: () => void;
  onSelectProvider: (providerId: string) => void;
  onBaseUrlChange: (value: string) => void;
  onModelChange: (value: string) => void;
  onFetchModels: () => void;
  onNewApiKeyChange: (value: string) => void;
  onClearKeyChange: (checked: boolean) => void;
  onSave: () => void;
  onDiscard: () => void;
  onTestApi: () => void;
  onCancelNetwork: () => void;
}

export function ApiPage({
  busy,
  busyTask,
  loadedRoot,
  pendingRoot,
  gameStatus,
  dirty,
  hasLegacyApi,
  selectedProviderId,
  baseUrl,
  model,
  modelOptions,
  modelFetchStatus,
  modelOpenToken,
  newApiKey,
  clearKey,
  hasEncryptedKey,
  lastTestResult,
  localPort,
  localEnabled,
  localActiveModelName,
  magpieInstalling,
  magpieSettingUpFree,
  magpieStartingGateway,
  magpieStoppingGateway,
  magpieInstallProgress,
  magpieSetupProgress,
  magpieInstallMessage,
  magpieGatewayError,
  magpieProbeToken,
  magpiePanelRefreshToken,
  onInstallMagpieCli,
  onSetupMagpieOpencodeFree,
  onStartMagpieGateway,
  onStopMagpieGateway,
  onMagpieHostedChange,
  onNavigateGames,
  onNavigateLocal,
  onNavigateMagpie,
  onLoadPendingRoot,
  onSelectProvider,
  onBaseUrlChange,
  onModelChange,
  onFetchModels,
  onNewApiKeyChange,
  onClearKeyChange,
  onSave,
  onDiscard,
  onTestApi,
  onCancelNetwork,
}: ApiPageProps) {
  const [showKey, setShowKey] = React.useState(false);

  const isLocalSelected = selectedProviderId === LOCAL_PROVIDER_ID;
  const isMagpieSelected = selectedProviderId === MAGPIE_PROVIDER_ID;

  const providerSelectOptions: SelectOption[] = [
    {
      value: MAGPIE_PROVIDER_ID,
      label: 'Magpie 网关',
      badge: '首选',
      description: MAGPIE_BASE_URL,
    },
    {
      value: LOCAL_PROVIDER_ID,
      label: '使用本机模型',
      badge: localEnabled ? '已启用' : '离线备选',
      description: `http://127.0.0.1:${localPort}/v1${localActiveModelName ? ` · ${localActiveModelName}` : ''}`,
    },
  ];
  if (hasLegacyApi || selectedProviderId === 'custom') {
    providerSelectOptions.push({ value: 'custom', label: '旧配置直连' });
  }

  const modelSelectOptions: SelectOption[] = modelOptions.map((m) => ({
    value: m.id,
    label: m.id,
    badge: m.label && m.label !== m.id ? m.label : undefined,
  }));

  const hasGame = Boolean(loadedRoot);
  const canAutoFetchModels = React.useMemo(() => {
    if (busy || isLocalSelected || !baseUrl.trim()) return false;
    if (isMagpieSelected) return true;
    const trimmed = baseUrl.trim();
    const isLoopback = /^https?:\/\/(127\.0\.0\.1|localhost|\[::1\])(?::\d+)?(?:\/|$)/i.test(trimmed);
    return isLoopback || newApiKey.trim().length > 0 || (hasEncryptedKey && !clearKey);
  }, [baseUrl, busy, clearKey, hasEncryptedKey, isLocalSelected, isMagpieSelected, newApiKey]);

  return (
    <div className="space-y-5">
      <PageHeader
        title="模型 API"
        subtitle="为当前游戏选择实时翻译和自动批翻使用的模型"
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

      <Card>
        <SectionTitle>翻译渠道</SectionTitle>
        <SelectDropdown
          id="api-provider-select"
          value={selectedProviderId}
          options={providerSelectOptions}
          disabled={busy}
          placeholder="选择翻译渠道"
          onChange={onSelectProvider}
        />
        <Hint className="mt-2.5">
          供应商、API Key 和路由组在 Magpie 中配置。需要离线翻译时可使用本机模型。
        </Hint>
      </Card>

      {isMagpieSelected && (
        <MagpiePanel
          address={baseUrl}
          disabled={busy}
          installing={magpieInstalling}
          settingUpFree={magpieSettingUpFree}
          startingGateway={magpieStartingGateway}
          stoppingGateway={magpieStoppingGateway}
          installProgress={magpieInstallProgress}
          setupProgress={magpieSetupProgress}
          installMessage={magpieInstallMessage}
          gatewayError={magpieGatewayError}
          probeToken={magpieProbeToken}
          refreshToken={magpiePanelRefreshToken}
          onInstallCli={onInstallMagpieCli}
          onSetupOpencodeFree={onSetupMagpieOpencodeFree}
          onStartGateway={onStartMagpieGateway}
          onStopGateway={onStopMagpieGateway}
          onAddressChange={onBaseUrlChange}
          onOpenConfig={onNavigateMagpie}
          onHostedChange={onMagpieHostedChange}
        />
      )}

      {isLocalSelected && (
        <Card>
          <div className="flex items-center justify-between gap-2 mb-3">
            <SectionTitle className="mb-0">本机模型网关</SectionTitle>
            <Badge tone={localEnabled ? 'success' : 'neutral'}>
              {localEnabled ? '已启用' : '未开启'}
            </Badge>
          </div>
          <Hint className="mb-3">
            {localEnabled
              ? `本地模型托管已启用 · http://127.0.0.1:${localPort}/v1${localActiveModelName ? ` · ${localActiveModelName}` : ''}`
              : '本地托管总开关尚未开启。请打开本地模型设置开启并选择模型。'}
          </Hint>
          <div className="flex flex-wrap items-center gap-2">
            <Button variant="primary" size="sm" disabled={busy} onClick={onNavigateLocal}>
              <HardDrive className="h-3.5 w-3.5" />
              在软件内配置本机模型
            </Button>
          </div>
          <Hint className="mt-2.5">
            本机托管地址无需填写 API Key。使用离线翻译时，请保持管理器在托盘运行，退出游戏后将自动释放显存。
          </Hint>
        </Card>
      )}

      <Card>
        <SectionTitle>接口参数</SectionTitle>

        <div className="space-y-4">
          <div>
            <FieldLabel htmlFor="api-base-url">
              {isMagpieSelected || isLocalSelected ? '网关地址' : 'API 地址'}
            </FieldLabel>
            <Input
              id="api-base-url"
              value={baseUrl}
              disabled={busy}
              placeholder={isMagpieSelected ? MAGPIE_BASE_URL : 'https://api.deepseek.com'}
              onChange={(e) => onBaseUrlChange(e.target.value)}
            />
          </div>

          <div>
            <FieldLabel htmlFor="api-model-input">模型名称</FieldLabel>
            <div className="flex items-center gap-2">
              <div className="flex-1 min-w-0">
                <EditableCombobox
                  id="api-model-input"
                  value={model}
                  onChange={onModelChange}
                  options={modelSelectOptions}
                  disabled={busy}
                  forceOpenToken={modelOpenToken}
                  onBeforeOpen={() => {
                    if (modelOptions.length === 0 && canAutoFetchModels) {
                      onFetchModels();
                      return true;
                    }
                    return false;
                  }}
                  placeholder="输入或从列表中选择模型 ID"
                  emptyHint="当前无预设模型，可直接输入模型名称或点击「获取可用模型」"
                />
              </div>
              <Button
                disabled={busy || !baseUrl.trim()}
                loading={busyTask === 'fetch-models'}
                onClick={onFetchModels}
              >
                <ListFilter className="h-3.5 w-3.5" />
                获取可用模型
              </Button>
              {busyTask === 'fetch-models' && (
                <Button variant="ghost" onClick={onCancelNetwork}>
                  <X className="h-3.5 w-3.5" />
                  取消
                </Button>
              )}
            </div>
            {modelFetchStatus && (
              <Hint className="mt-2 text-[var(--accent)]">{modelFetchStatus}</Hint>
            )}
          </div>

          {selectedProviderId === 'custom' && <div>
            <FieldLabel htmlFor="api-key-input">API Key</FieldLabel>
            <div className="relative">
              <Input
                id="api-key-input"
                type={showKey ? 'text' : 'password'}
                value={newApiKey}
                disabled={busy || clearKey}
                autoComplete="off"
                placeholder={hasEncryptedKey ? '••••••••••••••••（地址相同时可留空）' : '请输入 API Key'}
                className="pr-9"
                onChange={(e) => onNewApiKeyChange(e.target.value)}
              />
              <button
                type="button"
                tabIndex={-1}
                disabled={busy || clearKey}
                onClick={() => setShowKey((s) => !s)}
                title={showKey ? '隐藏密钥' : '显示密钥'}
                className="absolute right-1.5 top-1/2 -translate-y-1/2 h-[26px] w-[26px] inline-flex items-center justify-center rounded-md text-[var(--text-muted)] hover:bg-[var(--hover)] hover:text-[var(--text-primary)] transition-colors cursor-pointer disabled:pointer-events-none"
              >
                {showKey ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
              </button>
            </div>

            <div className="mt-3 flex items-center justify-between gap-4">
              <Checkbox
                checked={clearKey}
                disabled={busy}
                onCheckedChange={onClearKeyChange}
                label="清除已保存的密钥"
              />
              <span className="text-[12px] text-[var(--text-muted)]">
                {clearKey
                  ? '保存后将清除密钥'
                  : newApiKey.trim().length > 0
                    ? '已输入新密钥，保存后加密写入'
                    : hasEncryptedKey
                      ? '更换 API 地址时，请填写新密钥或清除旧密钥'
                      : '尚未保存密钥'}
              </span>
            </div>
          </div>}

          {lastTestResult && (
            <div className="flex items-center justify-between gap-3 rounded-lg bg-[var(--success-subtle)] border border-[var(--success-border)] px-3.5 py-2.5 text-[12.5px] text-[var(--success)]">
              <div className="flex items-center gap-2 min-w-0">
                <CheckCircle2 className="h-4 w-4 shrink-0" />
                <span className="truncate selectable">
                  连接与 JSON 格式验证通过 · 测试译文：“Hello” → “{lastTestResult.translation}”
                </span>
              </div>
              <span className="shrink-0 font-mono text-[12px]">
                {lastTestResult.elapsed_ms} ms
              </span>
            </div>
          )}
        </div>
      </Card>

      <Card className="bg-[var(--surface-alt)]">
        <div className="flex flex-wrap items-center justify-between gap-2.5">
          <div className="flex flex-wrap items-center gap-2.5">
            <Button
              variant="primary"
              disabled={busy || !hasGame}
              loading={busyTask === 'save-config'}
              title={!hasGame ? '请先在「游戏管理」读取目标游戏目录' : undefined}
              onClick={onSave}
            >
              <Save className="h-3.5 w-3.5" />
              保存配置
            </Button>
            <Button
              disabled={busy || !hasGame || !model.trim()}
              loading={busyTask === 'test-api'}
              title={!hasGame ? '请先在「游戏管理」读取目标游戏目录' : !model.trim() ? '请先选择模型' : undefined}
              onClick={onTestApi}
            >
              <FlaskConical className="h-3.5 w-3.5" />
              测试连接 / 翻译
            </Button>
            {busyTask === 'test-api' && (
              <Button variant="ghost" onClick={onCancelNetwork}>
                <X className="h-3.5 w-3.5" />
                取消测试
              </Button>
            )}
          </div>
          <UnsavedChangesHint dirty={dirty} disabled={busy} onDiscard={onDiscard} />
        </div>
        <Hint className="mt-3">
          {isLocalSelected
            ? '测试会向本机托管网关发送一条 Hello 翻译请求（完全本地运行，不产生云端费用）。保存后请重新启动游戏生效。'
            : selectedProviderId === 'custom'
              ? '测试会向所填地址发送一条 Hello 翻译请求，可能产生少量费用。密钥使用当前 Windows 用户的 DPAPI 加密存储，解密仅在本地后端完成。'
              : '测试会通过 Magpie 网关向所选模型发送一条 Hello 翻译请求，可能产生少量费用。供应商与密钥由 Magpie 统一管理。'}
        </Hint>
      </Card>
    </div>
  );
}
