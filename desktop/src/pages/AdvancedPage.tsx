import { RotateCcw, Save } from 'lucide-react';
import {
  GameContextBar,
  PatternListInput,
  TagListInput,
  UnsavedChangesHint,
} from '@/components/ui/editors';
import {
  Badge,
  Button,
  Card,
  FieldLabel,
  Hint,
  Input,
  PageHeader,
  SectionTitle,
  SelectDropdown,
  SwitchRow,
  Textarea,
} from '@/components/ui/primitives';
import type { BusyTask, ParamsView } from '@/lib/types';
import { detectProviderRules } from '@/lib/utils';

export interface AdvancedPageProps {
  busy: boolean;
  busyTask: BusyTask | null;
  loadedRoot: string;
  pendingRoot: string;
  gameStatus: string;
  baseUrl: string;
  dirty: boolean;
  params: ParamsView;
  onNavigateGames: () => void;
  onLoadPendingRoot: () => void;
  onChange: <K extends keyof ParamsView>(key: K, value: ParamsView[K]) => void;
  onSave: () => void;
  onDiscard: () => void;
  onRestoreDefaults: () => void;
}

function isValidIntRange(raw: string): boolean {
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) return false;
  const n = Number(trimmed);
  return Number.isInteger(n) && n >= 1 && n <= 100000;
}

function isValidTemperature(raw: string): boolean {
  const trimmed = raw.trim();
  if (!trimmed) return false;
  const n = Number(trimmed);
  return Number.isFinite(n) && n >= 0 && n <= 2;
}

export function AdvancedPage({
  busy,
  busyTask,
  loadedRoot,
  pendingRoot,
  gameStatus,
  baseUrl,
  dirty,
  params,
  onNavigateGames,
  onLoadPendingRoot,
  onChange,
  onSave,
  onDiscard,
  onRestoreDefaults,
}: AdvancedPageProps) {
  const providerRules = detectProviderRules(baseUrl);
  const hasGame = Boolean(loadedRoot);

  const countArrayItems = (raw: string): number | null => {
    try {
      const parsed: unknown = JSON.parse(raw.trim() || '[]');
      return Array.isArray(parsed) ? parsed.length : null;
    } catch {
      return null;
    }
  };
  const nameCount = countArrayItems(params.protected_names);
  const skipCount = countArrayItems(params.skip_patterns);

  const intFields: {
    id: string;
    key: keyof ParamsView;
    label: string;
    rangeNote: string;
  }[] = [
    { id: 'param-batch-size', key: 'batch_size', label: '每批条数', rangeNote: '建议 4 ~ 16' },
    { id: 'param-batch-wait', key: 'batch_wait_ms', label: '批量等待（毫秒）', rangeNote: '建议 100 ~ 500' },
    { id: 'param-timeout', key: 'request_timeout_seconds', label: '请求超时（秒）', rangeNote: '在线接口建议 30 ~ 120，本机托管至少 630' },
    { id: 'param-cooldown', key: 'retry_cooldown_seconds', label: '重试冷却（秒）', rangeNote: '建议 15 ~ 60' },
    { id: 'param-max-tokens', key: 'max_output_tokens', label: '最大输出 token', rangeNote: '建议 1200 ~ 8192' },
  ];

  const tempInvalid = !isValidTemperature(params.temperature);

  return (
    <div className="min-h-full flex flex-col">
      <div className="max-w-[820px] w-full px-8 pt-7 pb-6 space-y-5 flex-1">
        <PageHeader
          title="高级设置"
          subtitle="翻译调优参数，改动后点击保存写入游戏目录"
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
        <SectionTitle>请求参数</SectionTitle>
        <div className="grid grid-cols-2 gap-x-5 gap-y-4">
          {intFields.slice(0, 4).map((f) => {
            const val = String(params[f.key]);
            const invalid = !isValidIntRange(val);
            return (
              <div key={f.key}>
                <div className="flex items-center justify-between gap-2 mb-1.5">
                  <FieldLabel htmlFor={f.id} className="mb-0">
                    {f.label}
                  </FieldLabel>
                  <span className="text-[11.5px] text-[var(--text-muted)]">{f.rangeNote}</span>
                </div>
                <Input
                  id={f.id}
                  inputMode="numeric"
                  invalid={invalid}
                  value={val}
                  disabled={busy}
                  onChange={(e) => onChange(f.key, e.target.value)}
                />
                {invalid && (
                  <p className="mt-1 text-[11.5px] text-[var(--danger)]">
                    请输入 1 ~ 100000 的整数
                  </p>
                )}
              </div>
            );
          })}

          <div>
            <div className="flex items-center justify-between gap-2 mb-1.5">
              <FieldLabel htmlFor="param-temperature" className="mb-0">
                温度（0 ~ 2）
              </FieldLabel>
              {providerRules.ignoresTemperature ? (
                <Badge tone="neutral">当前服务商自动忽略</Badge>
              ) : (
                <span className="text-[11.5px] text-[var(--text-muted)]">建议 0.1 ~ 0.3</span>
              )}
            </div>
            <Input
              id="param-temperature"
              inputMode="decimal"
              invalid={tempInvalid}
              value={params.temperature}
              disabled={busy}
              className={providerRules.ignoresTemperature ? 'opacity-65' : undefined}
              onChange={(e) => onChange('temperature', e.target.value)}
            />
            {tempInvalid ? (
              <p className="mt-1 text-[11.5px] text-[var(--danger)]">
                请输入 0 到 2 之间的数值
              </p>
            ) : (
              providerRules.temperatureHint && (
                <p className="mt-1 text-[11.5px] text-[var(--text-muted)]">
                  {providerRules.temperatureHint}
                </p>
              )
            )}
          </div>

          {(() => {
            const f = intFields[4];
            const val = String(params[f.key]);
            const invalid = !isValidIntRange(val);
            return (
              <div>
                <div className="flex items-center justify-between gap-2 mb-1.5">
                  <FieldLabel htmlFor={f.id} className="mb-0">
                    {f.label}
                  </FieldLabel>
                  <span className="text-[11.5px] text-[var(--text-muted)]">{f.rangeNote}</span>
                </div>
                <Input
                  id={f.id}
                  inputMode="numeric"
                  invalid={invalid}
                  value={val}
                  disabled={busy}
                  onChange={(e) => onChange(f.key, e.target.value)}
                />
                {invalid && (
                  <p className="mt-1 text-[11.5px] text-[var(--danger)]">
                    请输入 1 ~ 100000 的整数
                  </p>
                )}
              </div>
            );
          })()}
        </div>

        <div className="mt-4 pt-4 border-t border-[var(--border)]">
          <div className="flex items-center justify-between gap-2 mb-1.5">
            <FieldLabel htmlFor="param-pending-text" className="mb-0">
              等待翻译占位提示（可选）
            </FieldLabel>
            <span className="text-[11.5px] text-[var(--text-muted)]">留空则先显示英文原文</span>
          </div>
          <Input
            id="param-pending-text"
            value={params.pending_text}
            disabled={busy}
            placeholder="留空保持显示原文；填写如「翻译中…」则在译文返回前显示占位字样"
            onChange={(e) => onChange('pending_text', e.target.value)}
          />
        </div>
      </Card>

      <Card>
        <SectionTitle>运行开关</SectionTitle>
        <div className="mb-4 grid grid-cols-2 gap-4">
          {(['toggle_key', 'hud_key'] as const).map((key) => <div key={key}>
            <FieldLabel>{key === 'toggle_key' ? '切换实时翻译' : '显示或收起状态面板'}</FieldLabel>
            <SelectDropdown value={params[key]} disabled={busy}
              options={Array.from({length: 12}, (_, i) => ({value: 'K_F' + (i + 1), label: 'F' + (i + 1)}))}
              onChange={value => onChange(key, value)} />
          </div>)}
        </div>
        <div className="divide-y divide-[var(--border)]">
          <SwitchRow
            checked={params.enabled}
            disabled={busy}
            onCheckedChange={(v) => onChange('enabled', v)}
            title="启用翻译"
            description="关闭后游戏内默认不发起实时翻译（仍可用所选快捷键切换）"
          />
          <SwitchRow
            checked={params.thinking_enabled}
            disabled={busy}
            onCheckedChange={(v) => onChange('thinking_enabled', v)}
            title="启用思考模式"
            badge={
              providerRules.ignoresThinkingToggle ? (
                <Badge tone="neutral">当前服务商自动忽略</Badge>
              ) : undefined
            }
            description={
              providerRules.thinkingHint ??
              '仅对支持 thinking / effort 开关的模型生效，默认关闭以降低翻译延迟'
            }
          />
          <SwitchRow
            checked={params.json_response_format}
            disabled={busy}
            onCheckedChange={(v) => onChange('json_response_format', v)}
            title="请求 JSON 格式"
            description="要求接口返回结构化 JSON，提升批量译文解析稳定性"
          />
        </div>
      </Card>

      <Card>
        <SectionTitle>提示词与过滤规则</SectionTitle>
        <div className="space-y-4">
          <div>
            <FieldLabel htmlFor="param-prompt">翻译提示词</FieldLabel>
            <Textarea
              id="param-prompt"
              rows={5}
              value={params.system_prompt}
              disabled={busy}
              onChange={(e) => onChange('system_prompt', e.target.value)}
            />
          </div>

          <div>
            <div className="flex items-center justify-between gap-2 mb-1.5">
              <FieldLabel className="mb-0">保护人名</FieldLabel>
              {nameCount !== null && (
                <Badge tone="neutral">{nameCount} 项</Badge>
              )}
            </div>
            <TagListInput
              value={params.protected_names}
              disabled={busy}
              onChange={(v) => onChange('protected_names', v)}
            />
          </div>

          <div>
            <div className="flex items-center justify-between gap-2 mb-1.5">
              <FieldLabel className="mb-0">跳过规则（基础正则表达式）</FieldLabel>
              {skipCount !== null && (
                <Badge tone="neutral">{skipCount} 条规则</Badge>
              )}
            </div>
            <PatternListInput
              value={params.skip_patterns}
              disabled={busy}
              onChange={(v) => onChange('skip_patterns', v)}
            />
          </div>

          <Hint>
            已匹配汉化包的角色原名始终受到保护。可补充其他名字，保存时会保留包内名单。缺少角色原名的译文不会入库。跳过规则直接填正则表达式本身（无需手写 JSON 引号或双重反斜杠）。恢复默认只改动编辑区，点击保存后写入游戏。
          </Hint>
        </div>
      </Card>
      </div>

      {/* 底部悬浮操作栏：随滚动视口常驻底部，无需翻到最下方即可保存或恢复默认设置 */}
      <div className="sticky bottom-0 z-20 w-full bg-[var(--canvas)]/92 backdrop-blur-md border-t border-[var(--border)] shadow-[0_-6px_18px_-10px_rgba(0,0,0,0.35)]">
        <div className="max-w-[820px] w-full px-8 py-3 flex flex-wrap items-center justify-between gap-2.5">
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
              disabled={busy}
              loading={busyTask === 'restore-defaults'}
              onClick={onRestoreDefaults}
            >
              <RotateCcw className="h-3.5 w-3.5" />
              恢复翻译参数默认值
            </Button>
          </div>
          <UnsavedChangesHint dirty={dirty} disabled={busy} onDiscard={onDiscard} />
        </div>
      </div>
    </div>
  );
}
