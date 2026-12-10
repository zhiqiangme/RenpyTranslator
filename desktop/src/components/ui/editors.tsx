import * as React from 'react';
import {
  AlertCircle,
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  FolderCog,
  Info,
  Plus,
  RefreshCw,
  RotateCcw,
  Trash2,
  X,
} from 'lucide-react';
import { Badge, Button, Input, Textarea } from './primitives';
import type { ToastItem } from '@/lib/types';
import { cn, extractGameName, validateSkipPatternClient } from '@/lib/utils';

/** 尝试将 JSON 字符串解析为字符串数组；外部配置若格式损坏则返回 null 进入安全原始修复模式。 */
function tryParseJsonStringArray(raw: string): string[] | null {
  const trimmed = raw.trim();
  if (!trimmed) return [];
  try {
    const parsed: unknown = JSON.parse(trimmed);
    if (!Array.isArray(parsed)) return null;
    if (!parsed.every((item) => typeof item === 'string')) return null;
    return parsed;
  } catch {
    return null;
  }
}

/** 保护人名标签编辑器：回车/逗号/顿号添加、批量粘贴去重、点击删除，格式异常时自动无损回退。 */
export function TagListInput({
  value,
  onChange,
  disabled,
  placeholder = '输入人名后按回车添加（支持逗号分隔或批量粘贴）',
}: {
  value: string;
  onChange: (nextJson: string) => void;
  disabled?: boolean;
  placeholder?: string;
}) {
  const [draft, setDraft] = React.useState('');
  const items = React.useMemo(() => tryParseJsonStringArray(value), [value]);

  if (items === null) {
    return (
      <div className="space-y-2">
        <Textarea
          rows={3}
          value={value}
          disabled={disabled}
          className="font-mono text-[12.5px] border-[var(--danger)]"
          onChange={(e) => onChange(e.target.value)}
        />
        <div className="flex items-center justify-between gap-2 text-[12px] text-[var(--danger)]">
          <span>当前内容不是合法的 JSON 字符串数组，请修正格式或重置为空列表。</span>
          <Button
            size="sm"
            variant="ghost"
            disabled={disabled}
            onClick={() => onChange('[]')}
          >
            重置为空
          </Button>
        </div>
      </div>
    );
  }

  const appendNames = (rawInput: string) => {
    const trimmed = rawInput.trim();
    if (!trimmed) return;

    let candidates: string[];
    const maybeArray = tryParseJsonStringArray(trimmed);
    if (maybeArray) {
      candidates = maybeArray;
    } else {
      candidates = trimmed.split(/[\r\n,，、;；]+/);
    }

    const existing = new Set(items);
    const next = [...items];
    for (const part of candidates) {
      const clean = part.trim().replace(/^["']+|["']+$/g, '').trim();
      if (clean && !existing.has(clean)) {
        existing.add(clean);
        next.push(clean);
      }
    }
    if (next.length !== items.length) {
      onChange(JSON.stringify(next));
    }
    setDraft('');
  };

  const removeAt = (idx: number) => {
    const next = items.filter((_, i) => i !== idx);
    onChange(JSON.stringify(next));
  };

  return (
    <div className="rounded-xl bg-[var(--surface-sunken)] border border-[var(--border-strong)] p-2.5 space-y-2.5">
      <div className="flex items-center gap-2">
        <Input
          value={draft}
          disabled={disabled}
          placeholder={placeholder}
          className="h-[30px] bg-[var(--surface)] text-[12.5px]"
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' || e.key === ',' || e.key === '，' || e.key === '、') {
              if (draft.trim()) {
                e.preventDefault();
                appendNames(draft);
              }
            } else if (e.key === 'Backspace' && !draft && items.length > 0) {
              removeAt(items.length - 1);
            }
          }}
          onPaste={(e) => {
            const pasted = e.clipboardData.getData('text');
            if (/[\r\n,，、;；[\]]/.test(pasted)) {
              e.preventDefault();
              appendNames(pasted);
            }
          }}
        />
        <Button
          size="sm"
          disabled={disabled || !draft.trim()}
          onClick={() => appendNames(draft)}
        >
          <Plus className="h-3.5 w-3.5" />
          添加
        </Button>
        {items.length > 0 && (
          <Button
            size="sm"
            variant="ghost"
            disabled={disabled}
            onClick={() => onChange('[]')}
            title="清空全部保护人名"
          >
            清空
          </Button>
        )}
      </div>

      {items.length === 0 ? (
        <div className="px-1 py-1 text-[12px] text-[var(--text-muted)]">
          暂无保护人名；添加后包含这些英文名字的句子在实时翻译中会保持人名原样。
        </div>
      ) : (
        <div className="max-h-[148px] overflow-y-auto flex flex-wrap gap-1.5 pt-0.5">
          {items.map((name, idx) => (
            <span
              key={`${name}-${idx}`}
              className="inline-flex items-center gap-1 rounded-md bg-[var(--surface)] border border-[var(--border)] pl-2 pr-1 py-0.5 text-[12px] text-[var(--text-primary)]"
            >
              <span className="font-mono">{name}</span>
              <button
                type="button"
                disabled={disabled}
                aria-label={`移除 ${name}`}
                onClick={() => removeAt(idx)}
                className="h-4 w-4 inline-flex items-center justify-center rounded text-[var(--text-muted)] hover:bg-[var(--danger-subtle)] hover:text-[var(--danger)] transition-colors cursor-pointer disabled:pointer-events-none"
              >
                <X className="h-3 w-3" />
              </button>
            </span>
          ))}
        </div>
      )}
    </div>
  );
}

/** 跳过规则逐条正则列表编辑器：自动转义外层 JSON，附带与后端一致的基础正则语法实时校验。 */
export function PatternListInput({
  value,
  onChange,
  disabled,
}: {
  value: string;
  onChange: (nextJson: string) => void;
  disabled?: boolean;
}) {
  const [draft, setDraft] = React.useState('');
  const items = React.useMemo(() => tryParseJsonStringArray(value), [value]);
  const draftError = draft.trim() ? validateSkipPatternClient(draft.trim()) : null;

  if (items === null) {
    return (
      <div className="space-y-2">
        <Textarea
          rows={3}
          value={value}
          disabled={disabled}
          className="font-mono text-[12.5px] border-[var(--danger)]"
          onChange={(e) => onChange(e.target.value)}
        />
        <div className="flex items-center justify-between gap-2 text-[12px] text-[var(--danger)]">
          <span>当前内容不是合法的 JSON 字符串数组，请修正格式或重置为空列表。</span>
          <Button
            size="sm"
            variant="ghost"
            disabled={disabled}
            onClick={() => onChange('[]')}
          >
            重置为空
          </Button>
        </div>
      </div>
    );
  }

  const handleAdd = () => {
    const trimmed = draft.trim();
    if (!trimmed || validateSkipPatternClient(trimmed)) return;
    if (!items.includes(trimmed)) {
      onChange(JSON.stringify([...items, trimmed]));
    }
    setDraft('');
  };

  const updateAt = (idx: number, nextPattern: string) => {
    const next = [...items];
    next[idx] = nextPattern;
    onChange(JSON.stringify(next));
  };

  const removeAt = (idx: number) => {
    onChange(JSON.stringify(items.filter((_, i) => i !== idx)));
  };

  return (
    <div className="rounded-xl bg-[var(--surface-sunken)] border border-[var(--border-strong)] p-2.5 space-y-2">
      {items.length === 0 ? (
        <div className="px-1 py-1 text-[12px] text-[var(--text-muted)]">
          暂无跳过规则。匹配任意一条正则的文本将保持原文，不发送给翻译接口。
        </div>
      ) : (
        <div className="space-y-1.5 max-h-[180px] overflow-y-auto pr-0.5">
          {items.map((pat, idx) => {
            const err = validateSkipPatternClient(pat);
            return (
              <div key={idx} className="space-y-1">
                <div className="flex items-center gap-1.5">
                  <Input
                    value={pat}
                    disabled={disabled}
                    invalid={Boolean(err)}
                    aria-label={`跳过规则 ${idx + 1}`}
                    onChange={(e) => updateAt(idx, e.target.value)}
                    className="h-[30px] bg-[var(--surface)] font-mono text-[12px]"
                  />
                  <Button
                    size="icon"
                    variant="ghost"
                    disabled={disabled}
                    title="删除此规则"
                    onClick={() => removeAt(idx)}
                    className="h-[30px] w-[30px] shrink-0 hover:bg-[var(--danger-subtle)] hover:text-[var(--danger)]"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </Button>
                </div>
                {err && (
                  <p className="text-[11.5px] text-[var(--danger)] pl-1">{err}</p>
                )}
              </div>
            );
          })}
        </div>
      )}

      <div className="pt-1 border-t border-[var(--border)] space-y-1">
        <div className="flex items-center gap-2">
          <Input
            value={draft}
            disabled={disabled}
            invalid={Boolean(draftError)}
            placeholder="输入新正则后回车，例如 ^(?:Hello|World)\s+\d{2,}$"
            className="h-[30px] bg-[var(--surface)] font-mono text-[12px]"
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && draft.trim() && !draftError) {
                e.preventDefault();
                handleAdd();
              }
            }}
          />
          <Button
            size="sm"
            disabled={disabled || !draft.trim() || Boolean(draftError)}
            onClick={handleAdd}
          >
            <Plus className="h-3.5 w-3.5" />
            添加规则
          </Button>
        </div>
        {draftError && (
          <p className="text-[11.5px] text-[var(--danger)] pl-1">{draftError}</p>
        )}
      </div>
    </div>
  );
}

/** 跨页目标游戏上下文条：在 API / 高级设置 / 数据页清晰标明当前作用的游戏目录及读取状态。 */
export function GameContextBar({
  loadedRoot,
  pendingRoot,
  gameStatus,
  busy,
  loadingGame,
  onNavigateGames,
  onLoadPendingRoot,
}: {
  loadedRoot: string;
  pendingRoot: string;
  gameStatus: string;
  busy: boolean;
  loadingGame?: boolean;
  onNavigateGames: () => void;
  onLoadPendingRoot: () => void;
}) {
  const hasPendingUnloaded =
    Boolean(pendingRoot.trim()) &&
    pendingRoot.trim().toLowerCase() !== loadedRoot.trim().toLowerCase();

  if (!loadedRoot) {
    return (
      <div className="flex items-center justify-between gap-3 rounded-xl bg-[var(--warning-subtle)] border border-[var(--warning-border)] px-4 py-2.5">
        <div className="flex items-center gap-2.5 min-w-0">
          <AlertTriangle className="h-4 w-4 shrink-0 text-[var(--warning)]" />
          <div className="min-w-0 text-[12.5px] text-[var(--text-primary)]">
            {hasPendingUnloaded ? (
              <span className="truncate block" title={pendingRoot}>
                目录「{extractGameName(pendingRoot)}」尚未读取，读取后才可保存配置或操作缓存
              </span>
            ) : (
              <span>尚未选择目标游戏目录 — 保存配置、测试连接或管理缓存前请先选择游戏</span>
            )}
          </div>
        </div>
        {hasPendingUnloaded ? (
          <Button
            size="sm"
            disabled={busy}
            loading={loadingGame}
            onClick={onLoadPendingRoot}
          >
            <RefreshCw className="h-3.5 w-3.5" />
            立即读取
          </Button>
        ) : (
          <Button size="sm" disabled={busy} onClick={onNavigateGames}>
            选择游戏
            <ArrowRight className="h-3.5 w-3.5" />
          </Button>
        )}
      </div>
    );
  }

  const gameName = extractGameName(loadedRoot);
  const statusBadge =
    gameStatus.includes('需要修复') || gameStatus.includes('损坏') || gameStatus.includes('不完整') ? (
      <Badge tone="warning">需修复</Badge>
    ) : gameStatus.includes('可升级') || gameStatus.includes('可直接升级') ? (
      <Badge tone="accent">可升级</Badge>
    ) : gameStatus.includes('文件完整') ? (
      <Badge tone="success">已安装</Badge>
    ) : (
      <Badge tone="neutral">未安装模组</Badge>
    );

  return (
    <div
      style={{ boxShadow: 'var(--shadow-card)' }}
      className="flex items-center justify-between gap-3 rounded-xl bg-[var(--surface)] border border-[var(--border)] px-3.5 py-2"
    >
      <div className="flex items-center gap-2 min-w-0">
        <FolderCog className="h-4 w-4 shrink-0 text-[var(--accent)]" />
        <span className="text-[12px] text-[var(--text-muted)] shrink-0">当前游戏：</span>
        <span
          className="text-[13px] font-medium text-[var(--text-primary)] truncate"
          title={loadedRoot}
        >
          {gameName}
        </span>
        {statusBadge}
        {hasPendingUnloaded && (
          <Badge tone="warning">新选目录未读取</Badge>
        )}
      </div>
      <div className="flex items-center gap-1.5 shrink-0">
        {hasPendingUnloaded && (
          <Button
            size="sm"
            variant="primary"
            disabled={busy}
            loading={loadingGame}
            onClick={onLoadPendingRoot}
          >
            <RefreshCw className="h-3.5 w-3.5" />
            立即读取
          </Button>
        )}
        <Button variant="ghost" size="sm" disabled={busy} onClick={onNavigateGames}>
          切换游戏
        </Button>
      </div>
    </div>
  );
}

/** 页面底部未保存更改轻提示与一键还原按钮。 */
export function UnsavedChangesHint({
  dirty,
  disabled,
  onDiscard,
}: {
  dirty: boolean;
  disabled?: boolean;
  onDiscard: () => void;
}) {
  if (!dirty) return null;
  return (
    <div className="inline-flex items-center gap-2 rounded-lg bg-[var(--warning-subtle)] px-2.5 py-1 text-[12px] text-[var(--warning)]">
      <span className="h-1.5 w-1.5 rounded-full bg-[var(--warning)]" />
      <span>有未保存的更改</span>
      <button
        type="button"
        disabled={disabled}
        onClick={onDiscard}
        className="inline-flex items-center gap-1 ml-1 font-medium underline underline-offset-2 hover:opacity-80 cursor-pointer disabled:opacity-50 disabled:pointer-events-none"
      >
        <RotateCcw className="h-3 w-3" />
        放弃更改
      </button>
    </div>
  );
}

const TOAST_STACK_PEEK = 9;
const TOAST_EXPAND_GAP = 8;
const TOAST_FALLBACK_HEIGHT = 42;

/** 右下角轻量非阻塞 Toast 通知视口：默认自后向前向上错位堆叠，悬停时展开全部。 */
export function ToastViewport({
  toasts,
  onDismiss,
  onHoverChange,
}: {
  toasts: ToastItem[];
  onDismiss: (id: number) => void;
  onHoverChange?: (hovered: boolean) => void;
}) {
  const [expanded, setExpanded] = React.useState(false);
  const [heights, setHeights] = React.useState<Record<number, number>>({});
  const contentRefs = React.useRef<Map<number, HTMLDivElement>>(new Map());

  React.useEffect(() => {
    if (toasts.length === 0) {
      setExpanded(false);
      onHoverChange?.(false);
    }
  }, [onHoverChange, toasts.length]);

  React.useLayoutEffect(() => {
    if (toasts.length === 0) return;
    setHeights((prev) => {
      const next: Record<number, number> = {};
      let changed = false;
      for (const item of toasts) {
        const node = contentRefs.current.get(item.id);
        const measured = node ? node.offsetHeight + 2 : prev[item.id];
        if (measured !== undefined) {
          next[item.id] = measured;
          if (prev[item.id] !== measured) changed = true;
        }
      }
      if (!changed && Object.keys(prev).length === Object.keys(next).length) {
        return prev;
      }
      return next;
    });
  }, [toasts]);

  if (toasts.length === 0) return null;

  const iconForTone = {
    success: <CheckCircle2 className="h-4 w-4 shrink-0 text-[var(--success)]" />,
    info: <Info className="h-4 w-4 shrink-0 text-[var(--accent)]" />,
    warning: <AlertTriangle className="h-4 w-4 shrink-0 text-[var(--warning)]" />,
    error: <AlertCircle className="h-4 w-4 shrink-0 text-[var(--danger)]" />,
  };

  const frontToast = toasts[toasts.length - 1];
  const frontHeight = heights[frontToast.id] ?? TOAST_FALLBACK_HEIGHT;
  const collapsedHeight = frontHeight + Math.max(0, toasts.length - 1) * TOAST_STACK_PEEK;

  const expandedOffsets = new Map<number, number>();
  let runningOffset = 0;
  for (let i = toasts.length - 1; i >= 0; i -= 1) {
    const item = toasts[i];
    expandedOffsets.set(item.id, runningOffset);
    runningOffset += (heights[item.id] ?? frontHeight) + TOAST_EXPAND_GAP;
  }
  const expandedTotalHeight = Math.max(frontHeight, runningOffset - TOAST_EXPAND_GAP);

  return (
    <div
      aria-live="polite"
      onMouseEnter={() => {
        setExpanded(true);
        onHoverChange?.(true);
      }}
      onMouseLeave={() => {
        setExpanded(false);
        onHoverChange?.(false);
      }}
      style={{ height: expanded ? expandedTotalHeight : collapsedHeight }}
      className="fixed right-4 bottom-10 z-40 w-[340px] max-w-[calc(100vw-2rem)] transition-[height] duration-200 ease-out"
    >
      {toasts.map((item, idx) => {
        const depth = toasts.length - 1 - idx;
        const isFront = depth === 0;
        const isCollapsedBack = !expanded && !isFront;
        const offsetY = expanded ? (expandedOffsets.get(item.id) ?? 0) : depth * TOAST_STACK_PEEK;
        const scale = expanded ? 1 : Math.max(0.86, 1 - depth * 0.05);

        return (
          <div
            key={item.id}
            style={{
              zIndex: 40 - depth,
              height: isCollapsedBack ? frontHeight : heights[item.id],
              transformOrigin: 'top center',
              transform: `translateY(${-offsetY}px) scale(${scale})`,
              boxShadow:
                expanded || isFront
                  ? 'var(--shadow-popover)'
                  : '0 4px 12px -4px rgba(0, 0, 0, 0.22)',
            }}
            className={cn(
              'animate-toast-in absolute bottom-0 right-0 w-full rounded-xl border overflow-hidden',
              'transition-[transform,height,background-color,border-color,box-shadow] duration-200 ease-[cubic-bezier(0.22,1,0.36,1)]',
              isCollapsedBack
                ? depth === 1
                  ? 'bg-[var(--surface-alt)] border-[var(--border-strong)] pointer-events-none'
                  : 'bg-[var(--surface-sunken)] border-[var(--border)] pointer-events-none'
                : 'bg-[var(--surface)] border-[var(--border-strong)]'
            )}
          >
            <div
              ref={(node) => {
                if (node) contentRefs.current.set(item.id, node);
                else contentRefs.current.delete(item.id);
              }}
              className={cn(
                'flex items-start gap-2.5 px-3.5 py-2.5 text-[12.5px] text-[var(--text-primary)] transition-opacity duration-150',
                isCollapsedBack && 'opacity-0'
              )}
            >
              <span className="mt-0.5">{iconForTone[item.tone]}</span>
              <span className="flex-1 leading-snug break-words">{item.message}</span>
              <button
                type="button"
                aria-label="关闭提示"
                tabIndex={isCollapsedBack ? -1 : undefined}
                onClick={() => onDismiss(item.id)}
                className="mt-0.5 rounded p-0.5 text-[var(--text-muted)] hover:bg-[var(--hover)] hover:text-[var(--text-primary)] transition-colors cursor-pointer"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>
        );
      })}
    </div>
  );
}
