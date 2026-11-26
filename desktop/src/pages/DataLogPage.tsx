import * as React from 'react';
import {
  ArchiveRestore,
  CheckCircle,
  Copy,
  Download,
  Eraser,
  FileOutput,
  Filter,
  FolderOpen,
  Trash2,
} from 'lucide-react';
import { GameContextBar } from '@/components/ui/editors';
import {
  Button,
  Card,
  FieldLabel,
  Hint,
  PageHeader,
  SectionTitle,
  SelectDropdown,
  SwitchRow,
  type SelectOption,
} from '@/components/ui/primitives';
import type { BusyTask, CacheStats, LogEntry, ThemeMode, ThemeState } from '@/lib/types';
import { cn, formatBytes } from '@/lib/utils';

export interface DataLogPageProps {
  busy: boolean;
  busyTask: BusyTask | null;
  loadedRoot: string;
  pendingRoot: string;
  gameStatus: string;
  cacheStats: CacheStats | null;
  theme: ThemeState;
  noticeInstallSuccess: boolean;
  logs: LogEntry[];
  onNavigateGames: () => void;
  onLoadPendingRoot: () => void;
  onValidateTranslations: () => void;
  onExportCache: () => void;
  onClearCache: () => void;
  onOpenRestoreBackup: () => void;
  onOpenBackups: () => void;
  onExportLog: () => void;
  onClearLogs: () => void;
  onOpenData: () => void;
  onChangeTheme: (mode: ThemeMode) => void;
  onNoticeChange: (enabled: boolean) => void;
}

const THEME_OPTIONS: SelectOption[] = [
  { value: 'system', label: '跟随系统（自动适配 Windows 浅色 / 深色）' },
  { value: 'light', label: '浅色模式' },
  { value: 'dark', label: '深色模式' },
];

export function DataLogPage({
  busy,
  busyTask,
  loadedRoot,
  pendingRoot,
  gameStatus,
  cacheStats,
  theme,
  noticeInstallSuccess,
  logs,
  onNavigateGames,
  onLoadPendingRoot,
  onValidateTranslations,
  onExportCache,
  onClearCache,
  onOpenRestoreBackup,
  onOpenBackups,
  onExportLog,
  onClearLogs,
  onOpenData,
  onChangeTheme,
  onNoticeChange,
}: DataLogPageProps) {
  const [copied, setCopied] = React.useState(false);
  const [onlyErrors, setOnlyErrors] = React.useState(false);
  const logEndRef = React.useRef<HTMLDivElement>(null);

  const hasGame = Boolean(loadedRoot);
  const errorCount = React.useMemo(
    () => logs.filter((l) => l.level === 'error').length,
    [logs]
  );
  const visibleLogs = React.useMemo(
    () => (onlyErrors ? logs.filter((l) => l.level === 'error') : logs),
    [logs, onlyErrors]
  );

  React.useEffect(() => {
    logEndRef.current?.scrollIntoView({ behavior: 'auto' });
  }, [visibleLogs.length]);

  const activeLabel = theme.is_dark ? '深色' : '浅色';
  const themeDescription =
    theme.mode === 'system'
      ? `当前跟随 Windows 系统（已应用${activeLabel}模式）；也可点击窗口右上角快速切换。`
      : `当前固定使用${activeLabel}模式；也可点击窗口右上角快速切换。`;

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
    <div className="space-y-5">
      <PageHeader
        title="数据与日志"
        subtitle="校验译文、维护缓存、界面偏好与操作记录"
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
        <SectionTitle>缓存与备份维护</SectionTitle>
        <div className="space-y-4">
          {hasGame && cacheStats && (
            <div className="grid grid-cols-3 gap-3">
              <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5">
                <div className="text-[11.5px] text-[var(--text-muted)]">运行时缓存（cache.jsonl）</div>
                <div className="mt-1 font-mono text-[13.5px] font-medium text-[var(--text-primary)]">
                  {cacheStats.runtime_entries.toLocaleString()} 条
                  <span className="ml-2 text-[12px] font-normal text-[var(--text-secondary)]">
                    · {cacheStats.runtime_exists ? formatBytes(cacheStats.runtime_bytes) : '尚未生成'}
                  </span>
                </div>
              </div>
              <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5">
                <div className="text-[11.5px] text-[var(--text-muted)]">预翻译词库（pretranslated）</div>
                <div className="mt-1 font-mono text-[13.5px] font-medium text-[var(--text-primary)]">
                  {cacheStats.pretranslated_entries.toLocaleString()} 条
                  <span className="ml-2 text-[12px] font-normal text-[var(--text-secondary)]">
                    · {cacheStats.pretranslated_exists ? formatBytes(cacheStats.pretranslated_bytes) : '未导入'}
                  </span>
                </div>
              </div>
              <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5">
                <div className="text-[11.5px] text-[var(--text-muted)]">当前游戏备份快照</div>
                <div className="mt-1 font-mono text-[13.5px] font-medium text-[var(--text-primary)]">
                  {cacheStats.backup_count} 份
                  <span className="ml-2 text-[12px] font-normal text-[var(--text-secondary)]">
                    · {cacheStats.backup_count > 0 ? '可一键恢复' : '修改时自动创建'}
                  </span>
                </div>
              </div>
            </div>
          )}

          <div>
            <FieldLabel>当前游戏数据</FieldLabel>
            <div className="flex flex-wrap items-center gap-2">
              <Button
                disabled={
                  busy ||
                  !hasGame ||
                  (cacheStats !== null && !cacheStats.runtime_exists)
                }
                loading={busyTask === 'export-cache'}
                title={
                  !hasGame
                    ? '请先在「游戏管理」读取目标游戏目录'
                    : cacheStats && !cacheStats.runtime_exists
                      ? '当前游戏尚未生成运行时缓存'
                      : undefined
                }
                onClick={onExportCache}
              >
                <Download className="h-3.5 w-3.5" />
                导出运行时缓存
              </Button>
              <Button
                disabled={busy || !hasGame}
                loading={busyTask === 'list-backups' || busyTask === 'restore-backup'}
                title={!hasGame ? '请先在「游戏管理」读取目标游戏目录' : undefined}
                onClick={onOpenRestoreBackup}
              >
                <ArchiveRestore className="h-3.5 w-3.5" />
                从备份恢复…
              </Button>
              <Button
                disabled={busy || !hasGame}
                title={!hasGame ? '请先在「游戏管理」读取目标游戏目录' : undefined}
                onClick={onOpenData}
              >
                <FolderOpen className="h-3.5 w-3.5" />
                打开游戏数据目录
              </Button>
              <Button
                variant="danger"
                disabled={
                  busy ||
                  !hasGame ||
                  (cacheStats !== null && cacheStats.runtime_bytes === 0)
                }
                loading={busyTask === 'clear-cache'}
                title={
                  !hasGame
                    ? '请先在「游戏管理」读取目标游戏目录'
                    : cacheStats && cacheStats.runtime_bytes === 0
                      ? '当前运行时缓存为空，无需清理'
                      : undefined
                }
                onClick={onClearCache}
              >
                <Eraser className="h-3.5 w-3.5" />
                备份并清空缓存
              </Button>
            </div>
          </div>

          <div className="pt-3 border-t border-[var(--border)]">
            <FieldLabel>校验与全局目录</FieldLabel>
            <div className="flex flex-wrap items-center gap-2">
              <Button
                disabled={busy}
                loading={busyTask === 'validate-pack'}
                onClick={onValidateTranslations}
              >
                <CheckCircle className="h-3.5 w-3.5" />
                校验所选译文包
              </Button>
              <Button disabled={busy} onClick={onOpenBackups}>
                <FolderOpen className="h-3.5 w-3.5" />
                打开备份目录
              </Button>
              <Button
                disabled={busy || logs.length === 0}
                loading={busyTask === 'export-log'}
                onClick={onExportLog}
              >
                <FileOutput className="h-3.5 w-3.5" />
                导出操作日志
              </Button>
            </div>
          </div>
        </div>
      </Card>

      <Card>
        <SectionTitle>界面偏好</SectionTitle>
        <div className="space-y-3.5">
          <div>
            <FieldLabel htmlFor="pref-theme-select">外观主题</FieldLabel>
            <SelectDropdown
              id="pref-theme-select"
              value={theme.mode}
              options={THEME_OPTIONS}
              disabled={busy}
              onChange={(v) => onChangeTheme(v as ThemeMode)}
            />
            <Hint className="mt-1.5">{themeDescription}</Hint>
          </div>
          <div className="pt-2.5 border-t border-[var(--border)]">
            <SwitchRow
              checked={noticeInstallSuccess}
              disabled={busy}
              onCheckedChange={onNoticeChange}
              title="汉化成功后弹出结果提示"
              description="关闭等同于在成功提示里选择「不再提醒」；报错提示始终弹出，不受此选项影响。"
            />
          </div>
        </div>
      </Card>

      <Card>
        <div className="flex flex-wrap items-center justify-between gap-2 mb-3">
          <SectionTitle className="mb-0">操作日志</SectionTitle>
          <div className="flex items-center gap-1.5">
            {errorCount > 0 && (
              <Button
                variant={onlyErrors ? 'danger' : 'ghost'}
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
        <div className="h-[260px] overflow-y-auto rounded-xl bg-[var(--surface-sunken)] border border-[var(--border)] p-3 font-mono text-[12px] leading-relaxed selectable">
          {visibleLogs.length === 0 ? (
            <div className="text-[var(--text-muted)]">
              {onlyErrors ? '当前无错误日志记录。' : '暂无操作记录。'}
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
