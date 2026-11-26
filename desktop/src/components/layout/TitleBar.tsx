import * as React from 'react';
import * as DropdownMenu from '@radix-ui/react-dropdown-menu';
import { getCurrentWindow } from '@tauri-apps/api/window';
import {
  Check,
  Copy,
  Minus,
  Monitor,
  Moon,
  PanelLeft,
  PanelLeftClose,
  Square,
  Sun,
  X,
} from 'lucide-react';
import appIconUrl from '../../../src-tauri/icons/32x32.png';
import type { ThemeMode, ThemeState } from '@/lib/types';
import { cn } from '@/lib/utils';

export function TitleBar({
  sidebarCollapsed,
  onToggleSidebar,
  theme,
  onChangeTheme,
}: {
  sidebarCollapsed: boolean;
  onToggleSidebar: () => void;
  theme: ThemeState;
  onChangeTheme: (mode: ThemeMode) => void;
}) {
  const [maximized, setMaximized] = React.useState(false);

  React.useEffect(() => {
    const win = getCurrentWindow();
    let active = true;
    const syncMax = async () => {
      try {
        const isMax = await win.isMaximized();
        if (active) setMaximized(isMax);
      } catch {
        // 预览模式下无窗口上下文时忽略
      }
    };
    void syncMax();
    let unlisten: (() => void) | undefined;
    win
      .onResized(() => {
        void syncMax();
      })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  const handleMinimize = () => {
    void getCurrentWindow().minimize();
  };
  const handleToggleMaximize = () => {
    void getCurrentWindow().toggleMaximize();
  };
  const handleClose = () => {
    void getCurrentWindow().close();
  };

  const ThemeIcon =
    theme.mode === 'light' ? Sun : theme.mode === 'dark' ? Moon : Monitor;

  const themeOptions: { mode: ThemeMode; label: string; icon: React.ReactNode }[] = [
    { mode: 'system', label: '跟随系统', icon: <Monitor className="h-3.5 w-3.5" /> },
    { mode: 'light', label: '浅色模式', icon: <Sun className="h-3.5 w-3.5" /> },
    { mode: 'dark', label: '深色模式', icon: <Moon className="h-3.5 w-3.5" /> },
  ];

  return (
    <header className="h-[38px] shrink-0 flex items-center justify-between bg-[var(--chrome)] select-none pl-2">
      {/* 左侧：侧边栏折叠 + 应用品牌标识 */}
      <div className="flex items-center gap-1.5 min-w-0">
        <button
          type="button"
          onClick={onToggleSidebar}
          title={sidebarCollapsed ? '展开侧边栏' : '收起侧边栏'}
          className="h-[28px] w-[28px] inline-flex items-center justify-center rounded-md text-[var(--text-secondary)] hover:bg-[var(--titlebar-hover)] hover:text-[var(--text-primary)] active:bg-[var(--titlebar-pressed)] transition-colors cursor-pointer"
        >
          {sidebarCollapsed ? (
            <PanelLeft className="h-[15px] w-[15px]" />
          ) : (
            <PanelLeftClose className="h-[15px] w-[15px]" />
          )}
        </button>

        <div
          data-tauri-drag-region
          className="flex items-center gap-2 pl-1 pr-3 h-[38px]"
        >
          <img
            src={appIconUrl}
            alt=""
            draggable={false}
            className="h-[18px] w-[18px] rounded-[4px] pointer-events-none select-none shrink-0"
          />
          <span className="text-[12.5px] font-semibold text-[var(--text-primary)] tracking-tight pointer-events-none whitespace-nowrap">
            Ren&apos;Py 汉化管理器
          </span>
        </div>
      </div>

      {/* 中间可拖动空区（双击自动最大化/还原） */}
      <div data-tauri-drag-region className="flex-1 h-full" />

      {/* 右侧：主题快捷切换 + 窗口三键 */}
      <div className="flex items-center h-full">
        <DropdownMenu.Root>
          <DropdownMenu.Trigger asChild>
            <button
              type="button"
              title="切换外观主题（跟随系统 / 浅色 / 深色）"
              className="h-[28px] px-2 mr-1 inline-flex items-center gap-1.5 rounded-md text-[12px] text-[var(--text-secondary)] hover:bg-[var(--titlebar-hover)] hover:text-[var(--text-primary)] active:bg-[var(--titlebar-pressed)] transition-colors cursor-pointer focus:outline-none"
            >
              <ThemeIcon className="h-3.5 w-3.5" />
              <span className="whitespace-nowrap">{theme.display_name}</span>
            </button>
          </DropdownMenu.Trigger>
          <DropdownMenu.Portal>
            <DropdownMenu.Content
              align="end"
              sideOffset={6}
              collisionPadding={8}
              style={{ boxShadow: 'var(--shadow-popover)' }}
              className="z-50 min-w-[144px] rounded-xl bg-[var(--surface)] border border-[var(--border-strong)] p-1 text-[var(--text-primary)]"
            >
              {themeOptions.map((item) => {
                const active = theme.mode === item.mode;
                return (
                  <DropdownMenu.Item
                    key={item.mode}
                    onSelect={() => onChangeTheme(item.mode)}
                    className={cn(
                      'flex items-center justify-between gap-2 rounded-lg px-2.5 py-1.5 text-[12.5px] outline-none cursor-pointer transition-colors',
                      active
                        ? 'bg-[var(--accent-subtle)] text-[var(--accent)] font-medium'
                        : 'text-[var(--text-primary)] hover:bg-[var(--hover)]'
                    )}
                  >
                    <span className="inline-flex items-center gap-2">
                      {item.icon}
                      {item.label}
                    </span>
                    {active && <Check className="h-3.5 w-3.5" />}
                  </DropdownMenu.Item>
                );
              })}
            </DropdownMenu.Content>
          </DropdownMenu.Portal>
        </DropdownMenu.Root>

        <div className="h-4 w-px bg-[var(--border)] mx-1" />

        <button
          type="button"
          onClick={handleMinimize}
          title="最小化"
          className="h-full w-[44px] inline-flex items-center justify-center text-[var(--text-secondary)] hover:bg-[var(--titlebar-hover)] hover:text-[var(--text-primary)] active:bg-[var(--titlebar-pressed)] transition-colors cursor-pointer"
        >
          <Minus className="h-3.5 w-3.5 stroke-[1.75]" />
        </button>
        <button
          type="button"
          onClick={handleToggleMaximize}
          title={maximized ? '向下还原' : '最大化'}
          className="h-full w-[44px] inline-flex items-center justify-center text-[var(--text-secondary)] hover:bg-[var(--titlebar-hover)] hover:text-[var(--text-primary)] active:bg-[var(--titlebar-pressed)] transition-colors cursor-pointer"
        >
          {maximized ? (
            <Copy className="h-3 w-3 stroke-[1.75] -scale-x-100" />
          ) : (
            <Square className="h-3 w-3 stroke-[1.75]" />
          )}
        </button>
        <button
          type="button"
          onClick={handleClose}
          title="关闭"
          className="h-full w-[44px] inline-flex items-center justify-center text-[var(--text-secondary)] hover:bg-[#e81123] hover:text-white active:bg-[#c50f1f] transition-colors cursor-pointer"
        >
          <X className="h-3.5 w-3.5 stroke-[1.75]" />
        </button>
      </div>
    </header>
  );
}
