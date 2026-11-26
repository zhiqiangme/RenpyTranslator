import type { UpdateProgress } from '@/lib/types';
import { formatBytes } from '@/lib/utils';

export function StatusBar({
  busy,
  statusText,
  updateProgress,
}: {
  busy: boolean;
  statusText: string;
  updateProgress: UpdateProgress | null;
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

  return (
    <footer className="h-[28px] shrink-0 bg-[var(--chrome)] border-t border-[var(--border)] px-4 flex items-center justify-between gap-4 text-[12px] select-none">
      <div className="flex items-center gap-2.5 min-w-0 flex-1">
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
          <span className="h-1.5 w-1.5 rounded-full bg-[var(--success)] shrink-0" />
        )}
        <span className="truncate text-[var(--text-secondary)]" title={displayStatus}>
          {displayStatus}
        </span>
      </div>
      <div className="shrink-0 font-mono text-[11.5px] text-[var(--text-muted)]">
        F9 开关翻译 · F10 查看状态
      </div>
    </footer>
  );
}
