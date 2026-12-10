import * as React from 'react';
import * as DialogPrimitive from '@radix-ui/react-dialog';
import { ArchiveRestore, Clock, FileText, FolderOpen, RefreshCw, X } from 'lucide-react';
import { Badge, Button, Hint } from '@/components/ui/primitives';
import type { BackupEntry } from '@/lib/types';
import { extractGameName, formatBytes } from '@/lib/utils';

const FILE_DISPLAY_NAMES: Record<string, string> = {
  'zz_live_translator.rpy': '主翻译模组',
  'zz_live_translator.rpyc': '主模组字节码',
  'live_translator/config.json': 'API 与高级配置',
  'live_translator/cache.jsonl': '运行时缓存',
  'live_translator/pretranslated.jsonl': '预翻译词库',
  'live_translator/installation.json': '安装校验记录',
};

function describeBackupFile(relPath: string): string {
  const norm = relPath.replace(/\\/g, '/');
  if (FILE_DISPLAY_NAMES[norm]) return FILE_DISPLAY_NAMES[norm];
  const extraMatch = /^zz_live_translator_([a-z0-9_-]+)\.(rpyc?)$/i.exec(norm);
  if (extraMatch) {
    const [, suffix, ext] = extraMatch;
    const isBytecode = ext.toLowerCase() === 'rpyc';
    return isBytecode ? `游戏专属脚本字节码（${suffix}）` : `游戏专属脚本（${suffix}）`;
  }
  return norm;
}

export interface BackupRestoreDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  gameRoot: string;
  backups: BackupEntry[];
  loading: boolean;
  restoringId: string | null;
  onRefresh: () => void;
  onOpenBackupsDir: () => void;
  onRestore: (entry: BackupEntry) => void;
}

export function BackupRestoreDialog({
  open,
  onOpenChange,
  gameRoot,
  backups,
  loading,
  restoringId,
  onRefresh,
  onOpenBackupsDir,
  onRestore,
}: BackupRestoreDialogProps) {
  const [confirmingId, setConfirmingId] = React.useState<string | null>(null);
  const busy = loading || restoringId !== null;
  const gameName = extractGameName(gameRoot);

  React.useEffect(() => {
    if (!open) {
      setConfirmingId(null);
    }
  }, [open, backups]);

  return (
    <DialogPrimitive.Root
      open={open}
      onOpenChange={(next) => {
        if (!restoringId) onOpenChange(next);
      }}
    >
      <DialogPrimitive.Portal>
        <DialogPrimitive.Overlay className="animate-dialog-overlay fixed inset-0 z-50 bg-black/50 backdrop-blur-[2px]" />
        <DialogPrimitive.Content
          style={{ boxShadow: 'var(--shadow-dialog)' }}
          className="animate-dialog-content fixed left-1/2 top-1/2 z-50 w-[560px] max-w-[calc(100vw-32px)] -translate-x-1/2 -translate-y-1/2 rounded-2xl bg-[var(--surface)] border border-[var(--border-strong)] p-5 focus:outline-none"
        >
          <div className="flex items-start justify-between gap-3">
            <div className="min-w-0">
              <DialogPrimitive.Title className="text-[16px] font-semibold text-[var(--text-primary)] leading-snug">
                从备份快照恢复
              </DialogPrimitive.Title>
              <DialogPrimitive.Description className="mt-1 text-[12.5px] text-[var(--text-secondary)] truncate" title={gameRoot}>
                目标游戏：{gameName}（共 {backups.length} 份可用快照）
              </DialogPrimitive.Description>
            </div>
            <div className="flex items-center gap-1.5 shrink-0">
              <Button
                variant="ghost"
                size="sm"
                disabled={busy}
                loading={loading}
                onClick={onRefresh}
              >
                <RefreshCw className="h-3.5 w-3.5" />
                刷新
              </Button>
              <button
                type="button"
                disabled={restoringId !== null}
                aria-label="关闭窗口"
                onClick={() => onOpenChange(false)}
                className="h-7 w-7 inline-flex items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--hover)] hover:text-[var(--text-primary)] transition-colors cursor-pointer disabled:opacity-40 disabled:pointer-events-none"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
          </div>

          <div className="mt-4 max-h-[340px] overflow-y-auto space-y-2 pr-0.5">
            {loading && backups.length === 0 ? (
              <div className="rounded-xl bg-[var(--surface-sunken)] border border-[var(--border)] py-10 text-center text-[13px] text-[var(--text-muted)]">
                正在读取当前游戏的历史备份快照…
              </div>
            ) : backups.length === 0 ? (
              <div className="rounded-xl bg-[var(--surface-sunken)] border border-[var(--border)] px-4 py-8 text-center space-y-1.5">
                <div className="text-[13px] font-medium text-[var(--text-secondary)]">
                  暂无可恢复的历史快照
                </div>
                <div className="text-[12px] text-[var(--text-muted)]">
                  当您覆盖安装汉化、修改保存配置或清空缓存时，管理器会自动在此保留最多 10 份近期快照与最早一份初始快照。
                </div>
              </div>
            ) : (
              backups.map((entry, idx) => {
                const isLatest = idx === 0;
                const isOldest = backups.length > 1 && idx === backups.length - 1;
                return (
                  <div
                    key={entry.id}
                    className="flex items-center justify-between gap-3 rounded-xl bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-3 hover:border-[var(--border-hover)] transition-colors"
                  >
                    <div className="min-w-0 flex-1 space-y-1.5">
                      <div className="flex items-center gap-2 flex-wrap">
                        <Clock className="h-3.5 w-3.5 text-[var(--text-muted)] shrink-0" />
                        <span className="font-mono text-[13px] font-medium text-[var(--text-primary)]">
                          {entry.created_at}
                        </span>
                        {isLatest && <Badge tone="accent">最新</Badge>}
                        {isOldest && <Badge tone="neutral">最早保留</Badge>}
                        <span className="text-[11.5px] font-mono text-[var(--text-muted)]">
                          {formatBytes(entry.total_bytes)}
                        </span>
                      </div>
                      <div className="flex flex-wrap gap-1.5">
                        {[...entry.files, ...entry.absent_files].map((rel, index) => (
                          <span
                            key={rel}
                            title={`game/${rel}`}
                            className="inline-flex items-center gap-1 rounded-md bg-[var(--surface)] border border-[var(--border)] px-2 py-0.5 text-[11.5px] text-[var(--text-secondary)]"
                          >
                            <FileText className="h-3 w-3 text-[var(--text-muted)]" />
                            {index >= entry.files.length && '移除 '}
                            {describeBackupFile(rel)}
                          </span>
                        ))}
                      </div>
                    </div>
                    {confirmingId === entry.id ? (
                      <div className="flex items-center gap-1.5 shrink-0">
                        <Button
                          size="sm"
                          variant="ghost"
                          disabled={busy}
                          onClick={() => setConfirmingId(null)}
                        >
                          取消
                        </Button>
                        <Button
                          size="sm"
                          variant="primary"
                          disabled={busy}
                          loading={restoringId === entry.id}
                          onClick={() => {
                            setConfirmingId(null);
                            onRestore(entry);
                          }}
                        >
                          确认恢复
                        </Button>
                      </div>
                    ) : (
                      <Button
                        size="sm"
                        disabled={busy}
                        loading={restoringId === entry.id}
                        onClick={() => setConfirmingId(entry.id)}
                      >
                        <ArchiveRestore className="h-3.5 w-3.5" />
                        恢复
                      </Button>
                    )}
                  </div>
                );
              })
            )}
          </div>

          <div className="mt-4 pt-3.5 border-t border-[var(--border)] flex items-center justify-between gap-3">
            <Hint className="flex-1">
              恢复前会自动检测游戏是否关闭，并将当前文件另存为新快照，可随时再次回退。
            </Hint>
            <div className="flex items-center gap-2 shrink-0">
              <Button variant="ghost" size="sm" disabled={busy} onClick={onOpenBackupsDir}>
                <FolderOpen className="h-3.5 w-3.5" />
                打开备份文件夹
              </Button>
              <Button size="sm" disabled={restoringId !== null} onClick={() => onOpenChange(false)}>
                关闭
              </Button>
            </div>
          </div>
        </DialogPrimitive.Content>
      </DialogPrimitive.Portal>
    </DialogPrimitive.Root>
  );
}
