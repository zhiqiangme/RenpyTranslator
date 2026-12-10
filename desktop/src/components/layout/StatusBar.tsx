import type { LogLevel, UpdateProgress } from '@/lib/types';
import { cn, formatBytes } from '@/lib/utils';

export function StatusBar({
  busy,
  hotkeyHint,
  statusText,
  statusLevel = 'info',
  updateProgress,
  onOpenLogs,
}: {
  busy: boolean;
  hotkeyHint: string;
  statusText: string;
  statusLevel?: LogLevel;
  updateProgress: UpdateProgress | null;
  onOpenLogs?: () => void;
}) {
  const percent =
    updateProgress && updateProgress.total && updateProgress.total > 0
      ? Math.min(100, Math.round((updateProgress.downloaded / updateProgress.total) * 100))
      : null;

  const displayStatus = updateProgress
    ? percent !== null
      ? `${updateProgress.message} ${percent}%（${formatBytes(updateProgress.downloaded)} / ${formatBytes(updateProgress.total!)}）`
      : updateProgress.downloaded > 0
        ? `${updateProgress.message}（已下载 ${formatBytes(updateProgress.downloaded)}）`
        : updateProgress.message
    : statusText;

  const dotColor =
    statusLevel === 'error'
      ? 'bg-[var(--danger)]'
      : statusLevel === 'success'
        ? 'bg-[var(--success)]'
        : 'bg-[var(--accent)]/70';

  return (
    <footer className="h-[28px] shrink-0 bg-[var(--chrome)] border-t border-[var(--border)] px-4 flex items-center justify-between gap-4 text-[12px] select-none">
      <button
        type="button"
        onClick={onOpenLogs}
        title={`${displayStatus}\n（点击查看完整操作日志）`}
        className="flex items-center gap-2.5 min-w-0 flex-1 text-left rounded px-1 -ml-1 py-0.5 hover:bg-[var(--titlebar-hover)] transition-colors cursor-pointer focus:outline-none"
      >
        {busy ? (
          <div className="relative h-[4px] w-[108px] shrink-0 overflow-hidden rounded-full bg-[var(--border-strong)]">
            {percent !== null ? (
              <div
                className="h-full rounded-full bg-[var(--accent)] transition-[width] duration-150"
                style={{ width: `${percent}%` }}
              />
            ) : (
              <div className="h-full w-1/3 rounded-full bg-[var(--accent)] animate-indeterminate" />
            )}
          </div>
        ) : (
          <span className={cn('h-1.5 w-1.5 rounded-full shrink-0', dotColor)} />
        )}
        <span
          className={cn(
            'truncate',
            statusLevel === 'error' && !busy
              ? 'text-[var(--danger)]'
              : 'text-[var(--text-secondary)]'
          )}
        >
          {displayStatus}
        </span>
      </button>
      <div className="shrink-0 font-mono text-[11.5px] text-[var(--text-muted)]">
        {hotkeyHint}
      </div>
    </footer>
  );
}
