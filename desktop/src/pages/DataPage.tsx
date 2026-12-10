import {
  ArchiveRestore,
  CheckCircle,
  Download,
  Eraser,
  FolderOpen,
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
import type { BusyTask, CacheStats, ThemeMode, ThemeState } from '@/lib/types';
import { formatBytes } from '@/lib/utils';

export interface DataPageProps {
  busy: boolean;
  busyTask: BusyTask | null;
  loadedRoot: string;
  pendingRoot: string;
  gameStatus: string;
  cacheStats: CacheStats | null;
  theme: ThemeState;
  noticeInstallSuccess: boolean;
  onNavigateGames: () => void;
  onLoadPendingRoot: () => void;
  onValidateTranslations: () => void;
  onExportCache: () => void;
  onClearCache: () => void;
  onOpenRestoreBackup: () => void;
  onOpenBackups: () => void;
  onOpenData: () => void;
  onChangeTheme: (mode: ThemeMode) => void;
  onNoticeChange: (enabled: boolean) => void;
}

const THEME_OPTIONS: SelectOption[] = [
  { value: 'system', label: '跟随系统（自动适配 Windows 浅色 / 深色）' },
  { value: 'light', label: '浅色模式' },
  { value: 'dark', label: '深色模式' },
];

export function DataPage({
  busy,
  busyTask,
  loadedRoot,
  pendingRoot,
  gameStatus,
  cacheStats,
  theme,
  noticeInstallSuccess,
  onNavigateGames,
  onLoadPendingRoot,
  onValidateTranslations,
  onExportCache,
  onClearCache,
  onOpenRestoreBackup,
  onOpenBackups,
  onOpenData,
  onChangeTheme,
  onNoticeChange,
}: DataPageProps) {
  const hasGame = Boolean(loadedRoot);

  const activeLabel = theme.is_dark ? '深色' : '浅色';
  const themeDescription =
    theme.mode === 'system'
      ? `当前跟随 Windows 系统（已应用${activeLabel}模式）；也可点击窗口右上角快速切换。`
      : `当前固定使用${activeLabel}模式；也可点击窗口右上角快速切换。`;

  return (
    <div className="space-y-5">
      <PageHeader
        title="数据管理"
        subtitle="校验译文、维护缓存与界面偏好"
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
          {hasGame && cacheStats ? (
            <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
              <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5">
                <div className="text-[11.5px] text-[var(--text-muted)] truncate">
                  运行时缓存（cache.jsonl）
                </div>
                <div className="mt-1 font-mono text-[15px] font-semibold text-[var(--text-primary)] tabular-nums">
                  {cacheStats.runtime_entries.toLocaleString()}
                  <span className="ml-1 font-sans text-[12px] font-normal text-[var(--text-secondary)]">
                    条
                  </span>
                </div>
                <div className="mt-0.5 text-[11.5px] text-[var(--text-secondary)] tabular-nums">
                  {cacheStats.runtime_exists ? formatBytes(cacheStats.runtime_bytes) : '尚未生成'}
                </div>
              </div>
              <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5">
                <div className="text-[11.5px] text-[var(--text-muted)] truncate">
                  预翻译词库（pretranslated）
                </div>
                <div className="mt-1 font-mono text-[15px] font-semibold text-[var(--text-primary)] tabular-nums">
                  {cacheStats.pretranslated_entries.toLocaleString()}
                  <span className="ml-1 font-sans text-[12px] font-normal text-[var(--text-secondary)]">
                    条
                  </span>
                </div>
                <div className="mt-0.5 text-[11.5px] text-[var(--text-secondary)] tabular-nums">
                  {cacheStats.pretranslated_exists
                    ? formatBytes(cacheStats.pretranslated_bytes)
                    : '未导入'}
                </div>
              </div>
              <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5">
                <div className="text-[11.5px] text-[var(--text-muted)] truncate">
                  当前游戏备份快照
                </div>
                <div className="mt-1 font-mono text-[15px] font-semibold text-[var(--text-primary)] tabular-nums">
                  {cacheStats.backup_count}
                  <span className="ml-1 font-sans text-[12px] font-normal text-[var(--text-secondary)]">
                    份
                  </span>
                </div>
                <div className="mt-0.5 text-[11.5px] text-[var(--text-secondary)]">
                  {cacheStats.backup_count > 0 ? '可一键恢复' : '修改时自动创建'}
                </div>
              </div>
            </div>
          ) : (
            <div className="rounded-lg border border-dashed border-[var(--border-strong)] px-4 py-3.5 text-center text-[12.5px] text-[var(--text-muted)]">
              在「游戏管理」选择并读取游戏目录后，将在此显示该游戏的缓存条数、预译文体量与备份快照统计。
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
    </div>
  );
}
