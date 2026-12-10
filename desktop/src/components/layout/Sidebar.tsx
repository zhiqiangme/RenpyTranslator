import * as React from 'react';
import * as Tooltip from '@radix-ui/react-tooltip';
import {
  BookOpenText,
  Cpu,
  Database,
  DownloadCloud,
  FolderCog,
  HardDrive,
  Network,
  ScrollText,
  SlidersHorizontal,
} from 'lucide-react';
import type { PageId } from '@/lib/types';
import { cn } from '@/lib/utils';

const NAV_ITEMS: { id: PageId; label: string; icon: React.ComponentType<{ className?: string }> }[] = [
  { id: 'games', label: '游戏管理', icon: FolderCog },
  { id: 'api', label: '模型 API', icon: Cpu },
  { id: 'magpie', label: 'Magpie', icon: Network },
  { id: 'local', label: '本地模型', icon: HardDrive },
  { id: 'pretranslate', label: '预译文', icon: BookOpenText },
  { id: 'advanced', label: '高级设置', icon: SlidersHorizontal },
  { id: 'update', label: '更新', icon: DownloadCloud },
  { id: 'data', label: '数据管理', icon: Database },
  { id: 'logs', label: '操作日志', icon: ScrollText },
];

export function Sidebar({
  activePage,
  onSelectPage,
  collapsed,
  hasUpdate,
  localPhase,
  dirtyPages,
  disabled,
}: {
  activePage: PageId;
  onSelectPage: (page: PageId) => void;
  collapsed: boolean;
  hasUpdate: boolean;
  localPhase?: string;
  dirtyPages?: Partial<Record<PageId, boolean>>;
  disabled?: boolean;
}) {
  return (
    <Tooltip.Provider delayDuration={250}>
      <aside
        className={cn(
          'shrink-0 bg-[var(--chrome)] flex flex-col justify-between py-2.5 transition-[width] duration-150 ease-out overflow-hidden',
          collapsed ? 'w-[56px] px-2' : 'w-[196px] px-2.5'
        )}
      >
        <nav className="space-y-1">
          {NAV_ITEMS.map((item) => {
            const Icon = item.icon;
            const active = activePage === item.id;
            const showUpdateDot = item.id === 'update' && hasUpdate;
            const showDirtyDot = Boolean(dirtyPages?.[item.id]);
            const showLocalDot = item.id === 'local' && localPhase && localPhase !== 'disabled';

            const dotTone = showDirtyDot
              ? 'bg-[var(--warning)]'
              : showUpdateDot
                ? 'bg-[var(--accent)]'
                : showLocalDot
                  ? localPhase === 'error'
                    ? 'bg-[var(--danger)]'
                    : localPhase === 'running'
                      ? 'bg-[var(--success)]'
                      : 'bg-[var(--accent)]'
                  : null;

            const dotTitle = showDirtyDot
              ? '有未保存的配置更改'
              : showUpdateDot
                ? '发现新版本可更新'
                : showLocalDot
                  ? localPhase === 'running'
                    ? '本地模型已加载运行中'
                    : localPhase === 'error'
                      ? '本地模型异常，点击查看日志'
                      : '本地网关待机中（0 显存）'
                  : undefined;

            const button = (
              <button
                key={item.id}
                type="button"
                disabled={disabled}
                onClick={() => onSelectPage(item.id)}
                className={cn(
                  'relative w-full h-[36px] flex items-center rounded-lg text-[13px] transition-colors duration-150 cursor-pointer',
                  collapsed ? 'justify-center px-0' : 'gap-2.5 px-3',
                  active
                    ? 'bg-[var(--accent-subtle)] text-[var(--accent)] font-medium'
                    : 'text-[var(--text-secondary)] hover:bg-[var(--hover)] hover:text-[var(--text-primary)]',
                  'disabled:opacity-50 disabled:pointer-events-none'
                )}
              >
                <Icon className="h-[16px] w-[16px] shrink-0" />
                {!collapsed && <span className="truncate">{item.label}</span>}
                {dotTone && (
                  <span
                    title={dotTitle}
                    className={cn(
                      'h-2 w-2 rounded-full shrink-0',
                      dotTone,
                      collapsed ? 'absolute top-2 right-2' : 'ml-auto'
                    )}
                  />
                )}
              </button>
            );

            if (!collapsed) return button;

            return (
              <Tooltip.Root key={item.id}>
                <Tooltip.Trigger asChild>{button}</Tooltip.Trigger>
                <Tooltip.Portal>
                  <Tooltip.Content
                    side="right"
                    sideOffset={8}
                    className="z-50 rounded-lg bg-[var(--surface)] border border-[var(--border-strong)] px-2.5 py-1 text-[12px] text-[var(--text-primary)] shadow-md"
                  >
                    {item.label}
                    {showDirtyDot ? '（未保存）' : showUpdateDot ? '（有更新）' : ''}
                  </Tooltip.Content>
                </Tooltip.Portal>
              </Tooltip.Root>
            );
          })}
        </nav>

        {!collapsed && (
          <div className="px-3 py-2 text-[11.5px] text-[var(--text-muted)]">
            实时翻译管理与修复工具
          </div>
        )}
      </aside>
    </Tooltip.Provider>
  );
}
