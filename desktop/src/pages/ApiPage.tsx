import * as React from 'react';
import { Eye, EyeOff, FlaskConical, ListFilter, RefreshCw, Save } from 'lucide-react';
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
import type { ModelOption, ProviderCatalog } from '@/lib/types';

export interface ApiPageProps {
  busy: boolean;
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
  onSelectProvider: (providerId: string) => void;
  onRefreshCatalog: () => void;
  onBaseUrlChange: (value: string) => void;
  onModelChange: (value: string) => void;
  onFetchModels: () => void;
  onNewApiKeyChange: (value: string) => void;
  onClearKeyChange: (checked: boolean) => void;
  onSave: () => void;
  onTestApi: () => void;
}

export function ApiPage({
  busy,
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
  onSelectProvider,
  onRefreshCatalog,
  onBaseUrlChange,
  onModelChange,
  onFetchModels,
  onNewApiKeyChange,
  onClearKeyChange,
  onSave,
  onTestApi,
}: ApiPageProps) {
  const [showKey, setShowKey] = React.useState(false);

  const providerSelectOptions: SelectOption[] = catalog.items.map((p) => ({
    value: p.id,
    label: p.name,
    description: p.url || undefined,
  }));

  const modelSelectOptions: SelectOption[] = modelOptions.map((m) => ({
    value: m.id,
    label: m.id,
    badge: m.label && m.label !== m.id ? m.label : undefined,
  }));

  return (
    <div className="space-y-5">
      <PageHeader
        title="模型 API"
        subtitle="配置 OpenAI 兼容接口或 Anthropic Claude 接口，供游戏内实时翻译调用"
      />

      <Card>
        <div className="flex items-center justify-between gap-2 mb-1.5">
          <FieldLabel className="mb-0">服务商</FieldLabel>
          <Badge tone="neutral">
            清单 {catalog.updated_at} · {catalog.from_cache ? '云端缓存' : '内置'}
          </Badge>
        </div>
        <div className="flex items-center gap-2">
          <div className="flex-1 min-w-0 max-w-[460px]">
            <SelectDropdown
              value={selectedProviderId}
              options={providerSelectOptions}
              searchable
              searchPlaceholder="搜索服务商名称或地址…"
              disabled={busy}
              placeholder="选择预设服务商或保持自定义"
              onChange={onSelectProvider}
            />
          </div>
          <Button disabled={busy} onClick={onRefreshCatalog}>
            <RefreshCw className="h-3.5 w-3.5" />
            刷新模型清单
          </Button>
        </div>
        <Hint className="mt-2.5">
          预设仅作填写参考，实际可用地址与模型以服务商账户支持情况为准。
        </Hint>
      </Card>

      <Card>
        <SectionTitle>接口参数</SectionTitle>

        <div className="space-y-4">
          <div>
            <FieldLabel htmlFor="api-base-url">API 地址</FieldLabel>
            <div className="max-w-[460px]">
              <Input
                id="api-base-url"
                value={baseUrl}
                disabled={busy}
                placeholder="https://api.deepseek.com"
                onChange={(e) => onBaseUrlChange(e.target.value)}
              />
            </div>
          </div>

          <div>
            <FieldLabel>模型名称</FieldLabel>
            <div className="flex items-center gap-2">
              <div className="flex-1 min-w-0 max-w-[460px]">
                <EditableCombobox
                  value={model}
                  onChange={onModelChange}
                  options={modelSelectOptions}
                  disabled={busy}
                  forceOpenToken={modelOpenToken}
                  placeholder="输入或从列表中选择模型 ID"
                  emptyHint="当前无预设模型，可直接输入模型名称或点击「获取可用模型」"
                />
              </div>
              <Button disabled={busy} onClick={onFetchModels}>
                <ListFilter className="h-3.5 w-3.5" />
                获取可用模型
              </Button>
            </div>
            {modelFetchStatus && (
              <Hint className="mt-2 text-[var(--accent)]">{modelFetchStatus}</Hint>
            )}
          </div>

          <div>
            <FieldLabel htmlFor="api-key-input">API Key（留空保留已有密钥）</FieldLabel>
            <div className="relative max-w-[460px]">
              <Input
                id="api-key-input"
                type={showKey ? 'text' : 'password'}
                value={newApiKey}
                disabled={busy || clearKey}
                autoComplete="off"
                placeholder={hasEncryptedKey ? '••••••••••••••••（留空保留已有密钥）' : '请输入 API Key'}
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

            <div className="mt-3 flex items-center justify-between gap-4 max-w-[460px]">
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
                      ? '已有加密密钥；留空即可保留'
                      : '尚未保存密钥'}
              </span>
            </div>
          </div>
        </div>
      </Card>

      <div className="space-y-3 pt-0.5">
        <div className="flex flex-wrap items-center gap-2.5">
          <Button variant="primary" disabled={busy} onClick={onSave}>
            <Save className="h-3.5 w-3.5" />
            保存配置
          </Button>
          <Button disabled={busy} onClick={onTestApi}>
            <FlaskConical className="h-3.5 w-3.5" />
            测试连接 / 翻译
          </Button>
        </div>
        <Hint>
          测试会向所填地址发送一条 Hello 翻译请求，可能产生少量费用。密钥使用当前 Windows 用户的 DPAPI 加密存储，解密仅在本地后端完成。
        </Hint>
      </div>
    </div>
  );
}
