import * as React from 'react';
import {
  CheckCircle2,
  Eye,
  EyeOff,
  FlaskConical,
  HardDrive,
  ListFilter,
  RefreshCw,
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
  type ModelOption,
  type ProviderCatalog,
} from '@/lib/types';

export interface ApiPageProps {
  busy: boolean;
  busyTask: BusyTask | null;
  loadedRoot: string;
  pendingRoot: string;
  gameStatus: string;
  dirty: boolean;
  catalog: ProviderCatalog;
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
  onNavigateGames: () => void;
  onNavigateLocal: () => void;
  onLoadPendingRoot: () => void;
  onSelectProvider: (providerId: string) => void;
  onRefreshCatalog: () => void;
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
  catalog,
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
  onNavigateGames,
  onNavigateLocal,
  onLoadPendingRoot,
  onSelectProvider,
  onRefreshCatalog,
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
    ...catalog.items.map((p) => ({
      value: p.id,
      label: p.name,
      description: p.url || undefined,
    })),
    {
      value: LOCAL_PROVIDER_ID,
      label: '使用本机模型',
      badge: localEnabled ? '已启用' : '离线备选',
      description: `http://127.0.0.1:${localPort}/v1${localActiveModelName ? ` · ${localActiveModelName}` : ''}`,
    },
  ];

  const modelSelectOptions: SelectOption[] = modelOptions.map((m) => ({
    value: m.id,
    label: m.id,
    badge: m.label && m.label !== m.id ? m.label : undefined,
  }));

  const hasGame = Boolean(loadedRoot);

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
        <div className="flex items-center justify-between gap-2 mb-1.5">
          <FieldLabel htmlFor="api-provider-select" className="mb-0">
            服务商
          </FieldLabel>
          <Badge tone="neutral">
            清单 {catalog.updated_at} · {catalog.from_cache ? '云端缓存' : '内置'}
          </Badge>
        </div>
        <div className="flex items-center gap-2">
          <div className="flex-1 min-w-0">
            <SelectDropdown
              id="api-provider-select"
              value={selectedProviderId}
              options={providerSelectOptions}
              searchable
              searchPlaceholder="搜索服务商名称或地址…"
              disabled={busy}
              placeholder="选择预设服务商或保持自定义"
              onChange={onSelectProvider}
            />
          </div>
          <Button
            disabled={busy}
            loading={busyTask === 'refresh-catalog'}
            onClick={onRefreshCatalog}
          >
            <RefreshCw className="h-3.5 w-3.5" />
            刷新模型清单
          </Button>
          {busyTask === 'refresh-catalog' && (
            <Button variant="ghost" size="sm" onClick={onCancelNetwork}>
              <X className="h-3.5 w-3.5" />
              取消
            </Button>
          )}
        </div>
        <Hint className="mt-2.5">
          首选 Magpie 网关，可集中管理模型和路由组。也可直连 OpenCode 等服务商，或选用离线本机模型。
        </Hint>
      </Card>

      {isMagpieSelected && (
        <MagpiePanel address={baseUrl} disabled={busy} onAddressChange={onBaseUrlChange} />
      )}

      {isLocalSelected && (
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl bg-[var(--accent-subtle)] border border-[var(--accent-border)] px-4 py-3 text-[12.5px]">
          <div className="flex items-start gap-2.5 min-w-0">
            <HardDrive className="h-4 w-4 text-[var(--accent)] shrink-0 mt-0.5" />
            <div className="min-w-0">
              <div className="font-medium text-[var(--text-primary)]">
                当前游戏已选择「使用本机模型」
              </div>
              <div className="text-[12px] text-[var(--text-secondary)] mt-0.5">
                本机托管地址无需填写 API Key；
                {localEnabled
                  ? `网关监听于 127.0.0.1:${localPort}${localActiveModelName ? `（${localActiveModelName}）` : ''}。`
                  : '本地托管总开关尚未开启，请前往「本地模型」页开启并选择模型。'}
              </div>
            </div>
          </div>
          <Button size="sm" variant="primary" onClick={onNavigateLocal}>
            前往「本地模型」设置
          </Button>
        </div>
      )}

      <Card>
        <SectionTitle>接口参数</SectionTitle>

        <div className="space-y-4">
          <div>
            <FieldLabel htmlFor="api-base-url">API 地址</FieldLabel>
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
                <Button variant="ghost" size="sm" onClick={onCancelNetwork}>
                  <X className="h-3.5 w-3.5" />
                  取消
                </Button>
              )}
            </div>
            {modelFetchStatus && (
              <Hint className="mt-2 text-[var(--accent)]">{modelFetchStatus}</Hint>
            )}
          </div>

          <div>
            <FieldLabel htmlFor="api-key-input">API Key</FieldLabel>
            <div className="relative">
              <Input
                id="api-key-input"
                type={showKey ? 'text' : 'password'}
                value={newApiKey}
                disabled={busy || clearKey}
                autoComplete="off"
                placeholder={
                  isLocalSelected
                    ? '本机模型无需填写 API Key'
                    : hasEncryptedKey
                      ? '••••••••••••••••（地址相同时可留空）'
                      : isMagpieSelected ? '本机 Magpie 可留空' : '请输入 API Key'
                }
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
          </div>

          {lastTestResult && (
            <div className="flex items-center justify-between gap-3 rounded-lg bg-[var(--success-subtle)] px-3.5 py-2.5 text-[12.5px] text-[var(--success)]">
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

      <div className="space-y-3 pt-0.5">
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
              <Button variant="ghost" size="sm" onClick={onCancelNetwork}>
                <X className="h-3.5 w-3.5" />
                取消测试
              </Button>
            )}
          </div>
          <UnsavedChangesHint dirty={dirty} disabled={busy} onDiscard={onDiscard} />
        </div>
        <Hint>
          测试会向所填地址发送一条 Hello 翻译请求，可能产生少量费用。密钥使用当前 Windows 用户的 DPAPI 加密存储，解密仅在本地后端完成。
        </Hint>
      </div>
    </div>
  );
}
