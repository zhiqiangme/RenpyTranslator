import * as React from 'react';
import { Copy, FileOutput, Filter, ScrollText, Search, Trash2, X } from 'lucide-react';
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
  const [query, setQuery] = React.useState('');
  const logEndRef = React.useRef<HTMLDivElement>(null);

  const errorCount = React.useMemo(
    () => logs.filter((l) => l.level === 'error').length,
    [logs]
  );
  const effectiveOnlyErrors = onlyErrors && errorCount > 0;
  const trimmedQuery = query.trim().toLowerCase();
  const visibleLogs = React.useMemo(() => {
    const base = effectiveOnlyErrors ? logs.filter((l) => l.level === 'error') : logs;
    if (!trimmedQuery) return base;
    return base.filter(
      (l) => l.message.toLowerCase().includes(trimmedQuery) || l.time.includes(trimmedQuery)
    );
  }, [effectiveOnlyErrors, logs, trimmedQuery]);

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

  const isFiltered = effectiveOnlyErrors || Boolean(trimmedQuery);

  return (
    <div className="h-full min-h-[460px] max-w-[820px] w-full mx-auto px-8 py-7 flex flex-col gap-5 animate-page-in">
      <PageHeader
        title="操作日志"
        subtitle="查看、筛选、复制与导出管理器运行过程中的操作记录"
      />

      <Card className="flex-1 min-h-0 flex flex-col">
        <div className="flex flex-wrap items-center justify-between gap-2.5 mb-3 shrink-0">
          <div className="flex items-center gap-2">
            <SectionTitle className="mb-0">日志记录</SectionTitle>
            {logs.length > 0 && (
              <Badge tone="neutral" className="tabular-nums">
                {isFiltered ? `${visibleLogs.length} / ${logs.length}` : `${logs.length} 条`}
              </Badge>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            {logs.length > 0 && (
              <div className="relative">
                <Search className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 h-3.5 w-3.5 text-[var(--text-muted)]" />
                <input
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder="筛选关键字…"
                  aria-label="筛选日志关键字"
                  className="h-[30px] w-[156px] rounded-md bg-[var(--surface-sunken)] border border-[var(--border-strong)] pl-8 pr-7 text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] transition-colors hover:border-[var(--border-hover)] focus:outline-none focus:border-[var(--accent)] focus:ring-2 focus:ring-[var(--accent)]/20"
                />
                {query && (
                  <button
                    type="button"
                    aria-label="清空筛选"
                    onClick={() => setQuery('')}
                    className="absolute right-1.5 top-1/2 -translate-y-1/2 h-5 w-5 inline-flex items-center justify-center rounded text-[var(--text-muted)] hover:bg-[var(--hover)] hover:text-[var(--text-primary)] cursor-pointer"
                  >
                    <X className="h-3 w-3" />
                  </button>
                )}
              </div>
            )}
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
                setQuery('');
                onClearLogs();
              }}
            >
              <Trash2 className="h-3.5 w-3.5" />
              清空视图
            </Button>
          </div>
        </div>

        <div className="flex-1 min-h-[240px] overflow-y-auto rounded-xl bg-[var(--surface-sunken)] border border-[var(--border)] p-2.5 font-mono text-[12px] leading-relaxed selectable">
          {visibleLogs.length === 0 ? (
            <div className="h-full min-h-[180px] flex flex-col items-center justify-center gap-2 text-center text-[var(--text-muted)] font-sans">
              <div className="flex h-9 w-9 items-center justify-center rounded-xl bg-[var(--surface)] border border-[var(--border)] text-[var(--text-muted)]">
                <ScrollText className="h-4 w-4" />
              </div>
              <div className="text-[13px] font-medium text-[var(--text-secondary)]">
                {trimmedQuery
                  ? '没有匹配当前关键字的日志记录'
                  : effectiveOnlyErrors
                    ? '当前无错误日志记录'
                    : '暂无操作记录'}
              </div>
              <p className="text-[12px] text-[var(--text-muted)]">
                {trimmedQuery
                  ? '尝试缩短或清空筛选关键字。'
                  : '执行读取游戏、安装汉化或接口测试后，详细记录将实时显示在此。'}
              </p>
            </div>
          ) : (
            <div className="space-y-0.5">
              {visibleLogs.map((entry) => {
                const dotColor =
                  entry.level === 'error'
                    ? 'bg-[var(--danger)]'
                    : entry.level === 'success'
                      ? 'bg-[var(--success)]'
                      : 'bg-[var(--text-disabled)]';
                return (
                  <div
                    key={entry.id}
                    className="flex items-start gap-2 rounded-md px-2 py-1 hover:bg-[var(--hover)]/60 transition-colors break-words"
                  >
                    <span className={cn('mt-[6px] h-1.5 w-1.5 rounded-full shrink-0', dotColor)} />
                    <span className="shrink-0 text-[var(--text-muted)] tabular-nums">
                      [{entry.time}]
                    </span>
                    <span
                      className={cn(
                        'min-w-0 flex-1',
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
                );
              })}
              <div ref={logEndRef} />
            </div>
          )}
        </div>
      </Card>
    </div>
  );
}
