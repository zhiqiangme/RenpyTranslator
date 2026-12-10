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

interface NavItem {
  id: PageId;
  label: string;
  icon: React.ComponentType<{ className?: string }>;
}

const NAV_GROUPS: { id: string; title: string; items: NavItem[] }[] = [
  {
    id: 'workspace',
    title: '游戏与译文',
    items: [
      { id: 'games', label: '游戏管理', icon: FolderCog },
      { id: 'pretranslate', label: '预译文', icon: BookOpenText },
    ],
  },
  {
    id: 'providers',
    title: '翻译渠道',
    items: [
      { id: 'api', label: '模型 API', icon: Cpu },
      { id: 'magpie', label: 'Magpie', icon: Network },
      { id: 'local', label: '本地模型', icon: HardDrive },
    ],
  },
  {
    id: 'system',
    title: '设置与维护',
    items: [
      { id: 'advanced', label: '高级设置', icon: SlidersHorizontal },
      { id: 'data', label: '数据管理', icon: Database },
      { id: 'logs', label: '操作日志', icon: ScrollText },
      { id: 'update', label: '更新', icon: DownloadCloud },
    ],
  },
];

export function Sidebar({
  activePage,
  onSelectPage,
  collapsed,
  hasUpdate,
  localPhase,
  dirtyPages,
  managerVersion,
  disabled,
}: {
  activePage: PageId;
  onSelectPage: (page: PageId) => void;
  collapsed: boolean;
  hasUpdate: boolean;
  localPhase?: string;
  dirtyPages?: Partial<Record<PageId, boolean>>;
  managerVersion?: string;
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
        <nav className="flex-1 min-h-0 overflow-y-auto space-y-3 pr-0.5">
          {NAV_GROUPS.map((group, groupIdx) => (
            <div key={group.id} className="space-y-0.5">
              {!collapsed ? (
                <div className="px-3 pt-1 pb-1 text-[11px] font-medium tracking-wide text-[var(--text-muted)] whitespace-nowrap select-none">
                  {group.title}
                </div>
              ) : (
                groupIdx > 0 && <div className="mx-2 my-1.5 h-px bg-[var(--border)]" />
              )}

              {group.items.map((item) => {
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

                const collapsedSuffix = showDirtyDot
                  ? '（未保存）'
                  : showUpdateDot
                    ? '（有更新）'
                    : showLocalDot
                      ? localPhase === 'running'
                        ? '（运行中）'
                        : localPhase === 'error'
                          ? '（异常）'
                          : '（待机中）'
                      : '';

                const button = (
                  <button
                    key={item.id}
                    type="button"
                    disabled={disabled}
                    onClick={() => onSelectPage(item.id)}
                    className={cn(
                      'relative w-full h-[35px] flex items-center rounded-lg text-[13px] transition-colors duration-150 cursor-pointer',
                      collapsed ? 'justify-center px-0' : 'gap-2.5 px-3',
                      active
                        ? 'bg-[var(--accent-subtle)] text-[var(--accent)] font-medium'
                        : 'text-[var(--text-secondary)] hover:bg-[var(--hover)] hover:text-[var(--text-primary)]',
                      'disabled:opacity-50 disabled:pointer-events-none'
                    )}
                  >
                    {active && (
                      <span
                        aria-hidden="true"
                        className="absolute left-0 top-1/2 -translate-y-1/2 h-[16px] w-[3px] rounded-r-full bg-[var(--accent)]"
                      />
                    )}
                    <Icon className="h-[16px] w-[16px] shrink-0" />
                    {!collapsed && <span className="truncate whitespace-nowrap">{item.label}</span>}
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
                        style={{ boxShadow: 'var(--shadow-popover)' }}
                        className="animate-popover-in z-50 rounded-lg bg-[var(--surface)] border border-[var(--border-strong)] px-2.5 py-1 text-[12px] text-[var(--text-primary)]"
                      >
                        {item.label}
                        {collapsedSuffix}
                      </Tooltip.Content>
                    </Tooltip.Portal>
                  </Tooltip.Root>
                );
              })}
            </div>
          ))}
        </nav>

        {!collapsed && (
          <div className="mt-2 pt-2 border-t border-[var(--border)] px-3 flex items-center justify-between gap-2 text-[11.5px] text-[var(--text-muted)] whitespace-nowrap overflow-hidden">
            <span className="truncate">实时翻译管理器</span>
            {managerVersion && managerVersion !== '—' && (
              <span className="font-mono text-[11px] opacity-85 shrink-0">v{managerVersion}</span>
            )}
          </div>
        )}
      </aside>
    </Tooltip.Provider>
  );
}
