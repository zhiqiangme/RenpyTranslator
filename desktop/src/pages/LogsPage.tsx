import * as React from 'react';
import { Copy, FileOutput, Filter, Trash2 } from 'lucide-react';
import {
  Badge,
  Button,
  Card,
  PageHeader,
  SectionTitle,
} from '@/components/ui/primitives';
import type { BusyTask, LogEntry } from '@/lib/types';
import { cn } from '@/lib/utils';

export interface LogsPageProps {
  busy: boolean;
  busyTask: BusyTask | null;
  logs: LogEntry[];
  onExportLog: () => void;
  onClearLogs: () => void;
}

export function LogsPage({
  busy,
  busyTask,
  logs,
  onExportLog,
  onClearLogs,
}: LogsPageProps) {
  const [copied, setCopied] = React.useState(false);
  const [onlyErrors, setOnlyErrors] = React.useState(false);
  const logEndRef = React.useRef<HTMLDivElement>(null);

  const errorCount = React.useMemo(
    () => logs.filter((l) => l.level === 'error').length,
    [logs]
  );
  const effectiveOnlyErrors = onlyErrors && errorCount > 0;
  const visibleLogs = React.useMemo(
    () => (effectiveOnlyErrors ? logs.filter((l) => l.level === 'error') : logs),
    [effectiveOnlyErrors, logs]
  );

  React.useEffect(() => {
    logEndRef.current?.scrollIntoView({ behavior: 'auto' });
  }, [visibleLogs.length]);

  const handleCopyLogs = async () => {
    const text = visibleLogs.map((l) => `[${l.time}] ${l.message}`).join('\n');
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch {
      // 忽略剪贴板异常
    }
  };

  return (
    <div className="h-full min-h-[460px] max-w-[820px] w-full px-8 py-7 flex flex-col gap-5">
      <PageHeader
        title="操作日志"
        subtitle="查看、筛选、复制与导出管理器运行过程中的操作记录"
      />

      <Card className="flex-1 min-h-0 flex flex-col">
        <div className="flex flex-wrap items-center justify-between gap-2 mb-3 shrink-0">
          <div className="flex items-center gap-2">
            <SectionTitle className="mb-0">日志记录</SectionTitle>
            {logs.length > 0 && (
              <Badge tone="neutral">
                {effectiveOnlyErrors
                  ? `${visibleLogs.length} / ${logs.length}`
                  : `${logs.length} 条`}
              </Badge>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            {errorCount > 0 && (
              <Button
                variant={effectiveOnlyErrors ? 'danger' : 'ghost'}
                size="sm"
                onClick={() => setOnlyErrors((v) => !v)}
              >
                <Filter className="h-3.5 w-3.5" />
                仅看错误（{errorCount}）
              </Button>
            )}
            <Button
              variant="ghost"
              size="sm"
              disabled={visibleLogs.length === 0}
              onClick={handleCopyLogs}
            >
              <Copy className="h-3.5 w-3.5" />
              {copied ? '已复制' : '复制'}
            </Button>
            <Button
              variant="ghost"
              size="sm"
              disabled={busy || logs.length === 0}
              loading={busyTask === 'export-log'}
              onClick={onExportLog}
            >
              <FileOutput className="h-3.5 w-3.5" />
              导出日志
            </Button>
            <Button
              variant="ghost"
              size="sm"
              disabled={logs.length === 0}
              onClick={() => {
                setOnlyErrors(false);
                onClearLogs();
              }}
            >
              <Trash2 className="h-3.5 w-3.5" />
              清空视图
            </Button>
          </div>
        </div>
        <div className="flex-1 min-h-[240px] overflow-y-auto rounded-xl bg-[var(--surface-sunken)] border border-[var(--border)] p-3 font-mono text-[12px] leading-relaxed selectable">
          {visibleLogs.length === 0 ? (
            <div className="text-[var(--text-muted)]">
              {effectiveOnlyErrors ? '当前无错误日志记录。' : '暂无操作记录。'}
            </div>
          ) : (
            <div className="space-y-1">
              {visibleLogs.map((entry) => (
                <div key={entry.id} className="flex items-baseline gap-2 break-words">
                  <span className="shrink-0 text-[var(--text-muted)]">[{entry.time}]</span>
                  <span
                    className={cn(
                      entry.level === 'error'
                        ? 'text-[var(--danger)]'
                        : entry.level === 'success'
                          ? 'text-[var(--success)]'
                          : 'text-[var(--text-primary)]'
                    )}
                  >
                    {entry.message}
                  </span>
                </div>
              ))}
              <div ref={logEndRef} />
            </div>
          )}
        </div>
      </Card>
    </div>
  );
}
