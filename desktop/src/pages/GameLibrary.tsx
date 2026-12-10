import { useEffect, useState } from 'react';
import {
  ArrowUpCircle,
  BookmarkPlus,
  CheckCircle2,
  ChevronDown,
  Download,
  FolderSync,
  Library,
  RefreshCw,
  RotateCcw,
  X,
} from 'lucide-react';
import { api, type GameLibraryRow } from '@/lib/api';
import {
  Badge,
  Button,
  Card,
  FieldLabel,
  Hint,
  SelectDropdown,
  type SelectOption,
} from '@/components/ui/primitives';
import {
  CUSTOM_FOLDER_PACK_ID,
  GENERIC_PACK_ID,
  type BundledPackInfo,
} from '@/lib/types';
import { cn, extractGameName, samePathIgnoreCase } from '@/lib/utils';

interface Props {
  root: string;
  busy: boolean;
  history: string[];
  bundledPacks: BundledPackInfo[];
  run: (work: () => Promise<void>) => void;
  confirm: (title: string, body: string) => Promise<boolean>;
  log: (text: string) => void;
  select: (root: string) => void;
  refreshCurrent: () => Promise<void>;
  dirty: boolean;
}

function describePack(pack: string, bundledPacks: BundledPackInfo[]): string {
  if (!pack || pack === GENERIC_PACK_ID) return '通用模式';
  if (pack === CUSTOM_FOLDER_PACK_ID) return '自定义包';
  const matched = bundledPacks.find((p) => p.id === pack);
  return matched ? `${matched.name} 专属` : pack;
}

function rowStatusBadge(row: GameLibraryRow) {
  if (row.upgradable) {
    return <Badge tone="accent">可升级</Badge>;
  }
  if (row.status.includes('需要修复') || row.status.includes('损坏') || row.status.includes('不完整')) {
    return <Badge tone="warning">需修复</Badge>;
  }
  if (row.status.includes('文件完整')) {
    return <Badge tone="success">已安装</Badge>;
  }
  return <Badge tone="neutral">未安装</Badge>;
}

export function GameLibrary({
  root,
  busy,
  history,
  bundledPacks,
  run,
  confirm,
  log,
  select,
  refreshCurrent,
  dirty,
}: Props) {
  const [open, setOpen] = useState(false);
  const [loadedOnce, setLoadedOnce] = useState(false);
  const [rows, setRows] = useState<GameLibraryRow[]>([]);
  const [previous, setPrevious] = useState('');
  const [notice, setNotice] = useState('');

  const refresh = async () => {
    const data = await api.gameLibrary();
    setRows(data);
    setLoadedOnce(true);
  };

  useEffect(() => {
    if (open && !loadedOnce && !busy) {
      run(refresh);
    }
  }, [busy, loadedOnce, open]);

  const handleToggle = () => {
    const next = !open;
    setOpen(next);
    if (next && loadedOnce && !busy) {
      run(refresh);
    }
  };

  const candidates = rows.filter((r) => r.upgradable);
  const others = history.filter((r) => !samePathIgnoreCase(r, root));
  const otherOptions: SelectOption[] = others.map((p) => ({
    value: p,
    label: extractGameName(p),
    description: p,
  }));

  function report(text: string) {
    setNotice(text);
    log(text);
  }

  return (
    <Card className="p-0 overflow-hidden">
      <button
        type="button"
        onClick={handleToggle}
        aria-expanded={open}
        className="w-full px-5 py-4 flex items-center justify-between gap-3 text-left hover:bg-[var(--hover)]/60 transition-colors cursor-pointer focus:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-[var(--accent)]/40"
      >
        <div className="flex items-center gap-2.5 min-w-0">
          <div className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg bg-[var(--accent-subtle)] text-[var(--accent)]">
            <Library className="h-4 w-4" />
          </div>
          <div className="min-w-0">
            <div className="flex items-center gap-2 flex-wrap">
              <span className="text-[14px] font-semibold text-[var(--text-primary)] tracking-tight">
                游戏总览与默认设置
              </span>
              {history.length > 0 && (
                <Badge tone="neutral">{history.length} 款记录</Badge>
              )}
              {candidates.length > 0 && (
                <Badge tone="accent">{candidates.length} 款可升级</Badge>
              )}
            </div>
            <p className="text-[12px] text-[var(--text-muted)] mt-0.5 truncate">
              批量升级历史游戏、共享新游戏默认模板或迁移旧目录预译文工作区
            </p>
          </div>
        </div>
        <ChevronDown
          className={cn(
            'h-4 w-4 shrink-0 text-[var(--text-muted)] transition-transform duration-150',
            open && 'rotate-180'
          )}
        />
      </button>

      {open && (
        <div className="px-5 pb-5 pt-4 border-t border-[var(--border)] space-y-5">
          {/* 1. 历史游戏总览与批量升级 */}
          <div className="space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <FieldLabel className="mb-0">历史游戏状态</FieldLabel>
              <div className="flex flex-wrap items-center gap-2">
                <Button size="sm" disabled={busy} onClick={() => run(refresh)}>
                  <RefreshCw className="h-3.5 w-3.5" />
                  刷新状态
                </Button>
                <Button
                  size="sm"
                  variant={candidates.length > 0 ? 'primary' : 'default'}
                  disabled={busy || dirty || !candidates.length}
                  title={dirty ? '请先保存或放弃当前未保存的配置更改' : undefined}
                  onClick={() =>
                    run(async () => {
                      if (
                        !(await confirm(
                          '升级已安装的游戏',
                          candidates.map((r) => r.root).join('\n') +
                            '\n\n沿用各自的资源模式和配置，逐个备份。运行中或文件有改动的游戏将跳过。'
                        ))
                      ) {
                        return;
                      }
                      const reports = await api.upgradeLibrary(candidates.map((r) => r.root));
                      report(reports.join('\n'));
                      await refresh();
                      if (candidates.some((r) => samePathIgnoreCase(r.root, root))) {
                        await refreshCurrent();
                      }
                    })
                  }
                >
                  <ArrowUpCircle className="h-3.5 w-3.5" />
                  升级可更新游戏（{candidates.length}）
                </Button>
              </div>
            </div>

            {!loadedOnce ? (
              <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-4 py-6 text-center text-[12.5px] text-[var(--text-muted)]">
                {busy ? '正在检查历史游戏目录状态…' : '点击右上角「刷新状态」以读取历史游戏目录状态。'}
              </div>
            ) : rows.length === 0 ? (
              <div className="rounded-lg border border-dashed border-[var(--border-strong)] px-4 py-5 text-center text-[12.5px] text-[var(--text-muted)]">
                暂无历史游戏记录。在上方读取任意 Ren&apos;Py 游戏目录后会自动归档到这里。
              </div>
            ) : (
              <div className="space-y-2 max-h-[260px] overflow-y-auto pr-0.5">
                {rows.map((r) => {
                  const isCurrent = Boolean(root) && samePathIgnoreCase(r.root, root);
                  return (
                    <div
                      key={r.root}
                      className={cn(
                        'rounded-lg border px-3.5 py-2.5 flex items-center justify-between gap-3 transition-colors',
                        isCurrent
                          ? 'bg-[var(--accent-subtle)]/50 border-[var(--accent-border)]'
                          : 'bg-[var(--surface-sunken)] border-[var(--border)]'
                      )}
                    >
                      <div className="min-w-0 flex-1 space-y-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="text-[13px] font-medium text-[var(--text-primary)] truncate">
                            {r.title || extractGameName(r.root)}
                          </span>
                          {isCurrent && <Badge tone="accent">当前</Badge>}
                          {rowStatusBadge(r)}
                          <Badge tone="neutral">{describePack(r.pack, bundledPacks)}</Badge>
                        </div>
                        <div
                          className="font-mono text-[11.5px] text-[var(--text-muted)] truncate"
                          title={r.root}
                        >
                          {r.root}
                        </div>
                        <div className="text-[11.5px] text-[var(--text-secondary)] truncate" title={r.status}>
                          {r.status}
                        </div>
                      </div>
                      <Button
                        size="sm"
                        variant={isCurrent ? 'ghost' : 'default'}
                        disabled={busy || isCurrent}
                        onClick={() => select(r.root)}
                        className="shrink-0"
                      >
                        {isCurrent ? '已加载' : '切换读取'}
                      </Button>
                    </div>
                  );
                })}
              </div>
            )}
          </div>

          {/* 2. 新游戏默认设置模板 */}
          <div className="pt-4 border-t border-[var(--border)] space-y-2.5">
            <FieldLabel className="mb-0">新游戏默认设置模板</FieldLabel>
            <Hint>
              将当前已保存的模型、接口、字体与翻译参数保存为共享模板，方便新游戏开箱即用（不会复制 API Key 或角色保护名单）。
            </Hint>
            <div className="flex flex-wrap items-center gap-2 pt-0.5">
              <Button
                size="sm"
                disabled={busy || !root || dirty}
                title={dirty ? '请先保存当前未保存的配置更改' : !root ? '请先读取一个游戏目录' : undefined}
                onClick={() =>
                  run(async () => {
                    if (
                      !(await confirm(
                        '设置新游戏默认值',
                        '使用当前已保存的模型、接口、字体和翻译参数。不会复制密钥或游戏人名，也不会改动已有配置。'
                      ))
                    ) {
                      return;
                    }
                    await api.setGameDefaults(root);
                    report('已保存新游戏默认设置。');
                  })
                }
              >
                <BookmarkPlus className="h-3.5 w-3.5" />
                存为新游戏默认值
              </Button>
              <Button
                size="sm"
                disabled={busy || !root || dirty}
                title={dirty ? '请先保存当前未保存的配置更改' : !root ? '请先读取一个游戏目录' : undefined}
                onClick={() =>
                  run(async () => {
                    if (
                      !(await confirm(
                        '将默认设置应用到当前游戏',
                        root + '\n会备份已有配置，保留人名、密钥和游戏专用设置。'
                      ))
                    ) {
                      return;
                    }
                    await api.applyGameDefaults(root);
                    await refreshCurrent();
                    report('当前游戏已应用共享设置。');
                  })
                }
              >
                <Download className="h-3.5 w-3.5" />
                应用到当前游戏
              </Button>
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() =>
                  run(async () => {
                    if (
                      !(await confirm(
                        '恢复新游戏默认值',
                        '删除共享模板。已有游戏配置保持不变。'
                      ))
                    ) {
                      return;
                    }
                    await api.setGameDefaults(null);
                    report('已恢复软件内置默认值。');
                  })
                }
              >
                <RotateCcw className="h-3.5 w-3.5" />
                恢复内置默认
              </Button>
            </div>
          </div>

          {/* 3. 旧目录预译文工作区迁移 */}
          {Boolean(root) && others.length > 0 && (
            <div className="pt-4 border-t border-[var(--border)] space-y-2">
              <FieldLabel className="mb-0">迁移旧目录预译文工作区</FieldLabel>
              <Hint>
                游戏更换路径后，可把旧目录的预译文草稿复制到当前目录的空工作区；旧目录草稿会保持原样保留。
              </Hint>
              <div className="flex items-center gap-2 pt-0.5">
                <div className="flex-1 min-w-0">
                  <SelectDropdown
                    value={previous}
                    options={otherOptions}
                    placeholder="选择迁移来源的旧游戏目录…"
                    onChange={setPrevious}
                    disabled={busy}
                  />
                </div>
                <Button
                  disabled={busy || !others.includes(previous)}
                  onClick={() =>
                    run(async () => {
                      if (
                        !(await confirm(
                          '关联预译文工作区',
                          '请确认两个目录是同一款游戏。\n' + previous + '\n→ ' + root
                        ))
                      ) {
                        return;
                      }
                      await api.reconnectWorkspace(previous, root);
                      report('已关联预译文工作区，旧稿保留。');
                      await refreshCurrent();
                    })
                  }
                >
                  <FolderSync className="h-3.5 w-3.5" />
                  关联旧工作区
                </Button>
              </div>
            </div>
          )}

          {notice && (
            <div
              role="status"
              className="flex items-start justify-between gap-2.5 rounded-lg bg-[var(--success-subtle)] border border-[var(--success-border)] px-3.5 py-2.5 text-[12.5px] text-[var(--text-primary)]"
            >
              <div className="flex items-start gap-2 min-w-0">
                <CheckCircle2 className="h-4 w-4 shrink-0 mt-0.5 text-[var(--success)]" />
                <p className="whitespace-pre-line break-words leading-relaxed selectable">
                  {notice}
                </p>
              </div>
              <button
                type="button"
                aria-label="关闭结果提示"
                onClick={() => setNotice('')}
                className="rounded p-0.5 text-[var(--text-muted)] hover:bg-[var(--hover)] hover:text-[var(--text-primary)] transition-colors cursor-pointer shrink-0"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          )}
        </div>
      )}
    </Card>
  );
}
