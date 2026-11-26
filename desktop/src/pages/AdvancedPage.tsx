import { RotateCcw, Save } from 'lucide-react';
import {
  Button,
  Card,
  FieldLabel,
  Hint,
  Input,
  PageHeader,
  SectionTitle,
  SwitchRow,
  Textarea,
} from '@/components/ui/primitives';
import type { ParamsView } from '@/lib/types';

export interface AdvancedPageProps {
  busy: boolean;
  params: ParamsView;
  onChange: <K extends keyof ParamsView>(key: K, value: ParamsView[K]) => void;
  onSave: () => void;
  onRestoreDefaults: () => void;
}

export function AdvancedPage({
  busy,
  params,
  onChange,
  onSave,
  onRestoreDefaults,
}: AdvancedPageProps) {
  return (
    <div className="space-y-5">
      <PageHeader
        title="高级设置"
        subtitle="翻译调优参数，改动后点击保存写入游戏目录"
      />

      <Card>
        <SectionTitle>请求参数</SectionTitle>
        <div className="grid grid-cols-2 gap-x-5 gap-y-4">
          <div>
            <FieldLabel htmlFor="param-batch-size">每批条数</FieldLabel>
            <Input
              id="param-batch-size"
              value={params.batch_size}
              disabled={busy}
              onChange={(e) => onChange('batch_size', e.target.value)}
            />
          </div>
          <div>
            <FieldLabel htmlFor="param-batch-wait">批量等待（毫秒）</FieldLabel>
            <Input
              id="param-batch-wait"
              value={params.batch_wait_ms}
              disabled={busy}
              onChange={(e) => onChange('batch_wait_ms', e.target.value)}
            />
          </div>
          <div>
            <FieldLabel htmlFor="param-timeout">请求超时（秒）</FieldLabel>
            <Input
              id="param-timeout"
              value={params.request_timeout_seconds}
              disabled={busy}
              onChange={(e) => onChange('request_timeout_seconds', e.target.value)}
            />
          </div>
          <div>
            <FieldLabel htmlFor="param-cooldown">重试冷却（秒）</FieldLabel>
            <Input
              id="param-cooldown"
              value={params.retry_cooldown_seconds}
              disabled={busy}
              onChange={(e) => onChange('retry_cooldown_seconds', e.target.value)}
            />
          </div>
          <div>
            <FieldLabel htmlFor="param-temperature">温度（0 ~ 2）</FieldLabel>
            <Input
              id="param-temperature"
              value={params.temperature}
              disabled={busy}
              onChange={(e) => onChange('temperature', e.target.value)}
            />
          </div>
          <div>
            <FieldLabel htmlFor="param-max-tokens">最大输出 token</FieldLabel>
            <Input
              id="param-max-tokens"
              value={params.max_output_tokens}
              disabled={busy}
              onChange={(e) => onChange('max_output_tokens', e.target.value)}
            />
          </div>
        </div>
      </Card>

      <Card>
        <SectionTitle>运行开关</SectionTitle>
        <div className="divide-y divide-[var(--border)]">
          <SwitchRow
            checked={params.enabled}
            disabled={busy}
            onCheckedChange={(v) => onChange('enabled', v)}
            title="启用翻译"
            description="关闭后游戏内默认不发起实时翻译（仍可按 F9 手动切换）"
          />
          <SwitchRow
            checked={params.thinking_enabled}
            disabled={busy}
            onCheckedChange={(v) => onChange('thinking_enabled', v)}
            title="启用思考模式"
            description="仅对支持 thinking / effort 开关的模型生效，默认关闭以降低翻译延迟"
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
        <SectionTitle>提示词与人名保护</SectionTitle>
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
            <FieldLabel htmlFor="param-names">保护人名（JSON 数组）</FieldLabel>
            <Textarea
              id="param-names"
              rows={3}
              value={params.protected_names}
              disabled={busy}
              className="font-mono text-[12.5px]"
              onChange={(e) => onChange('protected_names', e.target.value)}
            />
          </div>
          <div>
            <FieldLabel htmlFor="param-skip">跳过规则（JSON 数组）</FieldLabel>
            <Textarea
              id="param-skip"
              rows={3}
              value={params.skip_patterns}
              disabled={busy}
              className="font-mono text-[12.5px]"
              onChange={(e) => onChange('skip_patterns', e.target.value)}
            />
          </div>
          <Hint>
            包含这些名字的文本不会被翻译；跳过规则支持基础正则语法，不支持命名组、反向引用或前后查找。恢复默认只改动编辑区，需再点保存才会写入游戏。
          </Hint>
        </div>
      </Card>

      <div className="flex flex-wrap items-center gap-2.5 pt-0.5">
        <Button variant="primary" disabled={busy} onClick={onSave}>
          <Save className="h-3.5 w-3.5" />
          保存配置
        </Button>
        <Button disabled={busy} onClick={onRestoreDefaults}>
          <RotateCcw className="h-3.5 w-3.5" />
          恢复翻译参数默认值
        </Button>
      </div>
    </div>
  );
}
