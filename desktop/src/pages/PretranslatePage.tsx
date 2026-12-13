import * as React from 'react';
import {
  AlertTriangle,
  ArrowRight,
  Bot,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronUp,
  ClipboardCopy,
  Download,
  FileCode2,
  FileJson,
  FileText,
  FolderOpen,
  PackageCheck,
  Play,
  RefreshCw,
  RotateCcw,
  Save,
  ScanSearch,
  Sparkles,
  Square,
  Upload,
} from 'lucide-react';
import { GameContextBar } from '@/components/ui/editors';
import {
  Badge,
  Button,
  Card,
  Checkbox,
  FieldLabel,
  Hint,
  Input,
  PageHeader,
  SectionTitle,
  SelectDropdown,
  Textarea,
} from '@/components/ui/primitives';
import type {
  BusyTask,
  ChunkDetail,
  ChunkSummary,
  ExportPackOptions,
  ExportPackResult,
  ParsePreview,
  PretranslateBatchProgress,
  PretranslateSessionView,
} from '@/lib/types';
import { cn } from '@/lib/utils';

export interface PretranslatePageProps {
  busy: boolean;
  busyTask: BusyTask | null;
  loadedRoot: string;
  pendingRoot: string;
  gameStatus: string;
  activeModelLabel: string;
  session: PretranslateSessionView | null;
  selectedChunkIndex: number;
  chunkDetail: ChunkDetail | null;
  importText: string;
  parsePreview: ParsePreview | null;
  batchProgress: PretranslateBatchProgress | null;
  lastExportResult: ExportPackResult | null;
  onNavigateGames: () => void;
  onLoadPendingRoot: () => void;
  onExtract: (includeAlreadyTranslated: boolean, chunkSize: number) => void;
  onImportCacheQueue: (chunkSize: number) => void;
  onImportQueueFile: (chunkSize: number) => void;
  onChangeChunkSize: (chunkSize: number) => void;
  onResetSession: () => void;
  onSelectChunk: (chunkIndex: number) => void;
  onCopyPrompt: (onlyIndices: number[] | null, onlyUntranslated: boolean) => void;
  onExportChunks: (onlyCurrentChunk: boolean, format: 'txt' | 'json') => void;
  onImportTextChange: (text: string) => void;
  onParseText: () => void;
  onImportResultFile: () => void;
  onEditPreviewTranslation: (entryIdx: number, nextTranslation: string) => void;
  onCommitDraft: () => void;
  onClearPreview: () => void;
  onSaveSingleDraftEdit: (source: string, translation: string, draftRevision: string, queueId: string) => Promise<boolean>;
  onAutoBatch: (onlyCurrentChunk: boolean) => void;
  onCancelAutoBatch: () => void;
  onCopySkill: () => void;
  onExportSkill: () => void;
  onExportPack: (options: ExportPackOptions) => void;
  onBrowseExportDir: (currentDir: string, onPicked: (dir: string) => void) => void;
  onApplyPackToInstall: (packDir: string) => void;
  onOpenDir: (path: string) => void;
}

const CHUNK_SIZE_OPTIONS = [
  { value: '50', label: '50 条 / 片（短上下文模型）' },
  { value: '80', label: '80 条 / 片' },
  { value: '100', label: '100 条 / 片' },
  { value: '120', label: '120 条 / 片（推荐默认）' },
  { value: '150', label: '150 条 / 片' },
  { value: '200', label: '200 条 / 片' },
  { value: '250', label: '250 条 / 片' },
  { value: '300', label: '300 条 / 片（长上下文强模型）' },
];

function chunkStatusBadge(chunk: ChunkSummary) {
  if (chunk.status === 'done') {
    return <Badge tone="success">已完成</Badge>;
  }
  if (chunk.status === 'warning') {
    return <Badge tone="warning">告警 {chunk.warning_count}</Badge>;
  }
  if (chunk.status === 'partial') {
    return <Badge tone="accent">进行中</Badge>;
  }
  return <Badge tone="neutral">未译</Badge>;
}

export function PretranslatePage({
  busy,
  busyTask,
  loadedRoot,
  pendingRoot,
  gameStatus,
  activeModelLabel,
  session,
  selectedChunkIndex,
  chunkDetail,
  importText,
  parsePreview,
  batchProgress,
  lastExportResult,
  onNavigateGames,
  onLoadPendingRoot,
  onExtract,
  onImportCacheQueue,
  onImportQueueFile,
  onChangeChunkSize,
  onResetSession,
  onSelectChunk,
  onCopyPrompt,
  onExportChunks,
  onImportTextChange,
  onParseText,
  onImportResultFile,
  onEditPreviewTranslation,
  onCommitDraft,
  onClearPreview,
  onSaveSingleDraftEdit,
  onAutoBatch,
  onCancelAutoBatch,
  onCopySkill,
  onExportSkill,
  onExportPack,
  onBrowseExportDir,
  onApplyPackToInstall,
  onOpenDir,
}: PretranslatePageProps) {
  const hasGame = Boolean(loadedRoot);
  const [includeAlreadyTranslated, setIncludeAlreadyTranslated] = React.useState(false);
  const [chunkSize, setChunkSize] = React.useState(120);
  const [showChunkItems, setShowChunkItems] = React.useState(false);
  const [chunkFilter, setChunkFilter] = React.useState<'all' | 'todo' | 'warning'>('all');
  const [previewFilter, setPreviewFilter] = React.useState<'all' | 'issues'>('all');
  // 记录打开编辑器时的版本。后台批翻刷新分片后仍须核对原来的版本。
  const [editingDraft, setEditingDraft] = React.useState<{
    source: string; revision: string; queueId: string;
  } | null>(null);
  const [editingDraftValue, setEditingDraftValue] = React.useState('');

  // 第 3 步副本导出选项
  const [mergePretranslated, setMergePretranslated] = React.useState(true);
  const [mergeCache, setMergeCache] = React.useState(true);
  const [customOutputDir, setCustomOutputDir] = React.useState('');

  // 切换游戏时重置页面局部编辑态与自定义导出路径，防止把 A 游戏的导出目录或编辑态泄漏到 B 游戏。
  React.useEffect(() => {
    setIncludeAlreadyTranslated(false);
    setChunkSize(120);
    setShowChunkItems(false);
    setChunkFilter('all');
    setPreviewFilter('all');
    setEditingDraft(null);
    setEditingDraftValue('');
    setCustomOutputDir('');
  }, [loadedRoot]);

  React.useEffect(() => {
    if (session?.exists && session.chunk_size) {
      setChunkSize(session.chunk_size);
    }
  }, [session?.exists, session?.chunk_size]);

  const activeChunk =
    session && session.chunks.length > 0
      ? session.chunks[Math.min(selectedChunkIndex, session.chunks.length - 1)]
      : null;

  const todoChunkCount = React.useMemo(
    () => (session ? session.chunks.filter((c) => c.status !== 'done').length : 0),
    [session]
  );
  const warningChunkCount = React.useMemo(
    () => (session ? session.chunks.filter((c) => c.warning_count > 0).length : 0),
    [session]
  );
  const visibleChunks = React.useMemo(() => {
    if (!session) return [];
    if (chunkFilter === 'todo') return session.chunks.filter((c) => c.status !== 'done');
    if (chunkFilter === 'warning') return session.chunks.filter((c) => c.warning_count > 0);
    return session.chunks;
  }, [chunkFilter, session]);

  const progressPct =
    session && session.total_items > 0
      ? Math.round((session.translated_count / session.total_items) * 100)
      : 0;

  const isBatchRunning = busyTask === 'pretranslate-auto-batch';

  const visiblePreviewEntries = React.useMemo(() => {
    if (!parsePreview) return [];
    const mapped = parsePreview.entries.map((entry, idx) => ({ entry, idx }));
    if (previewFilter === 'issues') {
      return mapped.filter(({ entry }) => entry.warnings.length > 0);
    }
    return mapped;
  }, [parsePreview, previewFilter]);

  const committableCount = parsePreview?.valid_count ?? 0;

  const canExportPack =
    hasGame &&
    session !== null &&
    (session.draft_total_count > 0 ||
      (mergePretranslated && session.game_pretranslated_count > 0) ||
      (mergeCache && session.game_cache_count > 0));

  return (
    <div className="space-y-5">
      <PageHeader
        title="预译文工作台"
        subtitle="提取未译英文原文，交给外部强 AI（网页 / Agent Skill）或当前模型批翻，生成独立 .jsonl 汉化包副本"
        action={
          <div className="flex items-center gap-2 shrink-0">
            <Button
              size="sm"
              disabled={busy}
              loading={busyTask === 'pretranslate-skill'}
              onClick={onCopySkill}
              title="复制配套外部 AI Agent（Claude Code / Codex / Antigravity / Cursor）预译文技能说明"
            >
              <Bot className="h-3.5 w-3.5" />
              复制 Agent Skill
            </Button>
            <Button
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={onExportSkill}
              title="将 renpy-pretranslate/SKILL.md 导出到指定文件夹"
            >
              <Download className="h-3.5 w-3.5" />
              导出 Skill
            </Button>
          </div>
        }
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

      {/* ─── 步骤 1：原文提取与进度总览 ─────────────────────────────────────── */}
      <Card>
        <div className="flex items-center justify-between gap-3 mb-3.5">
          <div className="flex items-center gap-2">
            <span className="flex h-5 w-5 items-center justify-center rounded-full bg-[var(--accent-subtle)] text-[11.5px] font-semibold text-[var(--accent)]">
              1
            </span>
            <SectionTitle className="mb-0">扫描提取待译原文</SectionTitle>
          </div>
          {session?.exists && (
            <div className="flex items-center gap-1.5">
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() => onOpenDir(session.workspace_dir)}
                title="打开持久化预译文工作区（session.json / queue.json / draft.jsonl）"
              >
                <FolderOpen className="h-3.5 w-3.5" />
                工作区
              </Button>
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={onResetSession}
                title="清空当前游戏的提取队列（可选是否保留已译草稿）"
              >
                <RotateCcw className="h-3.5 w-3.5" />
                重置
              </Button>
            </div>
          )}
        </div>

        <div className="grid grid-cols-1 md:grid-cols-[1fr_220px] gap-3 items-end">
          <div className="space-y-2.5">
            <div className="flex flex-wrap items-center gap-2.5">
              <Button
                variant="primary"
                disabled={busy || !hasGame}
                loading={busyTask === 'pretranslate-extract'}
                onClick={() => onExtract(includeAlreadyTranslated, chunkSize)}
              >
                <ScanSearch className="h-3.5 w-3.5" />
                {session?.exists ? '重新扫描游戏脚本' : '扫描提取待译原文'}
              </Button>
              <Button
                disabled={busy || !hasGame}
                loading={busyTask === 'pretranslate-import-queue'}
                onClick={() => onImportQueueFile(chunkSize)}
                title="支持导入外部提取的 .jsonl 或逐行英文 .txt 队列文件"
              >
                <Upload className="h-3.5 w-3.5" />
                导入外部原文文件
              </Button>
            </div>
            <Checkbox
              checked={includeAlreadyTranslated}
              disabled={busy || !hasGame}
              onCheckedChange={setIncludeAlreadyTranslated}
              label="包含已有预译文与缓存条目（全量重译；默认仅增量提取未译原文）"
            />
          </div>

          <div>
            <FieldLabel htmlFor="pretranslate-chunk-size">每片条数（50 ~ 300）</FieldLabel>
            <SelectDropdown
              id="pretranslate-chunk-size"
              value={String(chunkSize)}
              disabled={busy || !hasGame}
              options={CHUNK_SIZE_OPTIONS}
              onChange={(val) => {
                const next = Number(val) || 120;
                setChunkSize(next);
                if (session?.exists) {
                  onChangeChunkSize(next);
                }
              }}
            />
          </div>
        </div>

        <Hint className="mt-3">
          支持只读解析 <code className="font-mono">.rpy</code> 源码、<code className="font-mono">.rpyc</code> 编译语句以及
          <code className="font-mono">.rpa</code>（标准 RPA-3.0 或已声明索引格式）封包，自动识别角色说话人并排除已有译文，绝不修改原游戏任何文件。
        </Hint>

        {session?.exists && (
          <div className="mt-4 pt-4 border-t border-[var(--border)] space-y-3">
            <div className="grid grid-cols-2 sm:grid-cols-4 gap-2.5">
              <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3 py-2.5">
                <div className="text-[11.5px] text-[var(--text-muted)]">已读取脚本</div>
                <div className="mt-1 text-[15px] font-semibold text-[var(--text-primary)] tabular-nums">
                  {session.stats.disk_rpy_files + session.stats.rpa_rpy_files + session.stats.compiled_read}
                  <span className="ml-1 text-[12px] font-normal text-[var(--text-secondary)]">个</span>
                </div>
                <div className="mt-0.5 text-[11px] text-[var(--text-muted)] tabular-nums">
                  源码 {session.stats.disk_rpy_files + session.stats.rpa_rpy_files} · 编译 {session.stats.compiled_read} · 读取失败 {session.stats.compiled_failed}
                </div>
              </div>

              <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3 py-2.5">
                <div className="text-[11.5px] text-[var(--text-muted)]">本次待译队列</div>
                <div className="mt-1 text-[15px] font-semibold text-[var(--text-primary)] tabular-nums">
                  {session.total_items.toLocaleString()}
                  <span className="ml-1 text-[12px] font-normal text-[var(--text-secondary)]">条</span>
                </div>
                <div className="mt-0.5 text-[11px] text-[var(--text-muted)] tabular-nums">
                  已跳过已译 {session.stats.skipped_existing.toLocaleString()} 条
                </div>
              </div>

              <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3 py-2.5">
                <div className="text-[11.5px] text-[var(--text-muted)]">队列完成进度</div>
                <div className="mt-1 text-[15px] font-semibold text-[var(--accent)] tabular-nums">
                  {progressPct}%
                  <span className="ml-1.5 text-[11.5px] font-normal text-[var(--text-secondary)]">
                    {session.translated_count}/{session.total_items}
                  </span>
                </div>
                <div className="mt-0.5 text-[11px] text-[var(--text-muted)] tabular-nums">
                  共 {session.chunks.length} 片 · 草稿 {session.draft_total_count} 条
                </div>
              </div>

              <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3 py-2.5">
                <div className="text-[11.5px] text-[var(--text-muted)]">角色与人名保护</div>
                <div className="mt-1 text-[15px] font-semibold text-[var(--text-primary)] tabular-nums">
                  {session.protected_names.length}
                  <span className="ml-1 text-[12px] font-normal text-[var(--text-secondary)]">个人名</span>
                </div>
                <div className="mt-0.5 text-[11px] text-[var(--text-muted)] tabular-nums">
                  识别 {session.stats.characters_found} 位角色说话人
                </div>
              </div>
            </div>

            {session.total_items > 0 && (
              <div className="space-y-1">
                <div className="h-2 w-full rounded-full bg-[var(--surface-sunken)] overflow-hidden border border-[var(--border)]">
                  <div
                    className="h-full rounded-full bg-[var(--accent)] transition-[width] duration-300"
                    style={{ width: `${progressPct}%` }}
                  />
                </div>
                <div className="flex items-center justify-between text-[11.5px] text-[var(--text-muted)]">
                  <span>上次扫描：{session.extracted_at}</span>
                  <span>草稿已自动保存在本地，关闭软件不会丢失进度</span>
                </div>
              </div>
            )}

            {session.stats.warnings.length > 0 && (
              <div className="rounded-lg bg-[var(--warning-subtle)] border border-[var(--warning-border)] px-3.5 py-2.5 text-[12px] text-[var(--text-primary)] space-y-1">
                {session.stats.warnings.map((w, i) => (
                  <div key={i} className="flex items-start gap-2">
                    <AlertTriangle className="h-3.5 w-3.5 shrink-0 mt-0.5 text-[var(--warning)]" />
                    <span>{w}</span>
                  </div>
                ))}
              </div>
            )}

            {/* 纯 .rpyc 游戏专属兜底引导 */}
            {session.stats.rpyc_only && (
              <div className="rounded-xl bg-[var(--warning-subtle)] border border-[var(--warning-border)] p-4 space-y-3">
                <div className="flex items-start gap-2.5">
                  <AlertTriangle className="h-4 w-4 shrink-0 mt-0.5 text-[var(--warning)]" />
                  <div className="space-y-1 text-[12.5px]">
                    <div className="font-semibold text-[var(--text-primary)]">
                      本次没有可读取的脚本，发现 {session.stats.rpyc_files_found} 个编译文件
                    </div>
                    <p className="text-[var(--text-secondary)] leading-relaxed">
                      请查看扫描警告。仍可从已有缓存或外部文件导入原文。
                    </p>
                  </div>
                </div>
                <div className="flex flex-wrap items-center gap-2 pl-6">
                  <Button
                    size="sm"
                    variant="primary"
                    disabled={busy}
                    onClick={() => onImportCacheQueue(chunkSize)}
                  >
                    <RefreshCw className="h-3.5 w-3.5" />
                    从游戏运行时缓存 cache.jsonl 导入（{session.game_cache_count} 条）
                  </Button>
                  <Button
                    size="sm"
                    disabled={busy}
                    onClick={() => onImportQueueFile(chunkSize)}
                  >
                    <Upload className="h-3.5 w-3.5" />
                    从外部文件导入原文
                  </Button>
                  <Button size="sm" disabled={busy} onClick={onCopySkill}>
                    <Bot className="h-3.5 w-3.5" />
                    复制 Agent Skill 交由本机 AI 工具处理
                  </Button>
                </div>
              </div>
            )}

            {!session.stats.rpyc_only && session.total_items === 0 && (
              <div className="rounded-xl bg-[var(--success-subtle)] border border-[var(--success-border)] px-4 py-3 flex items-center gap-2.5 text-[12.5px] text-[var(--success)]">
                <CheckCircle2 className="h-4 w-4 shrink-0" />
                <span>
                  {session.stats.skipped_existing > 0
                    ? `全部 ${session.stats.skipped_existing} 条可提取文本均已在现有预译文或缓存中！如需重译可勾选「包含已有预译文与缓存条目」后重新扫描。`
                    : '未在脚本中扫描到可翻译的英文条目。'}
                </span>
              </div>
            )}
          </div>
        )}
      </Card>

      {/* ─── 步骤 2：分片协作工作区（核心区） ──────────────────────────────── */}
      {session?.exists && session.total_items > 0 && activeChunk && (
        <Card className="space-y-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <span className="flex h-5 w-5 items-center justify-center rounded-full bg-[var(--accent-subtle)] text-[11.5px] font-semibold text-[var(--accent)]">
                2
              </span>
              <SectionTitle className="mb-0">分片协作与导回校验</SectionTitle>
            </div>
            <div className="flex flex-wrap items-center gap-2 text-[12px] text-[var(--text-secondary)]">
              <span className="tabular-nums">
                当前：第 {activeChunk.chunk_index + 1} / {session.chunks.length} 片（#
                {activeChunk.start_index} ~ #{activeChunk.end_index}）
              </span>
              {chunkStatusBadge(activeChunk)}
              {session.chunks.length > 1 && (
                <div className="inline-flex items-center gap-1 ml-1">
                  <Button
                    size="icon"
                    variant="ghost"
                    disabled={busy || activeChunk.chunk_index <= 0}
                    title="上一片"
                    aria-label="上一片"
                    className="h-7 w-7"
                    onClick={() => onSelectChunk(activeChunk.chunk_index - 1)}
                  >
                    <ChevronLeft className="h-3.5 w-3.5" />
                  </Button>
                  <Button
                    size="icon"
                    variant="ghost"
                    disabled={busy || activeChunk.chunk_index >= session.chunks.length - 1}
                    title="下一片"
                    aria-label="下一片"
                    className="h-7 w-7"
                    onClick={() => onSelectChunk(activeChunk.chunk_index + 1)}
                  >
                    <ChevronRight className="h-3.5 w-3.5" />
                  </Button>
                </div>
              )}
            </div>
          </div>

          {/* 分片导航网格 */}
          <div className="rounded-xl bg-[var(--surface-sunken)] border border-[var(--border)] p-2.5 space-y-2">
            {session.chunks.length > 4 && (
              <div className="flex flex-wrap items-center justify-between gap-2 px-0.5">
                <div className="flex items-center gap-1">
                  <Button
                    size="sm"
                    variant={chunkFilter === 'all' ? 'default' : 'ghost'}
                    className="h-[26px] px-2 text-[11.5px]"
                    onClick={() => setChunkFilter('all')}
                  >
                    全部（{session.chunks.length}）
                  </Button>
                  <Button
                    size="sm"
                    variant={chunkFilter === 'todo' ? 'default' : 'ghost'}
                    className="h-[26px] px-2 text-[11.5px]"
                    onClick={() => setChunkFilter('todo')}
                  >
                    未完成（{todoChunkCount}）
                  </Button>
                  {warningChunkCount > 0 && (
                    <Button
                      size="sm"
                      variant={chunkFilter === 'warning' ? 'default' : 'ghost'}
                      className="h-[26px] px-2 text-[11.5px]"
                      onClick={() => setChunkFilter('warning')}
                    >
                      含告警（{warningChunkCount}）
                    </Button>
                  )}
                </div>
              </div>
            )}
            <div className="max-h-[176px] overflow-y-auto grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 gap-1.5 pr-0.5">
              {visibleChunks.length === 0 ? (
                <div className="col-span-full py-5 text-center text-[12px] text-[var(--text-muted)] space-x-2">
                  <span>当前筛选下无分片。</span>
                  <button
                    type="button"
                    onClick={() => setChunkFilter('all')}
                    className="text-[var(--accent)] hover:underline cursor-pointer"
                  >
                    显示全部
                  </button>
                </div>
              ) : (
                visibleChunks.map((chunk) => {
                  const selected = chunk.chunk_index === activeChunk.chunk_index;
                  const dotColor =
                    chunk.status === 'done'
                      ? 'bg-[var(--success)]'
                      : chunk.status === 'warning'
                        ? 'bg-[var(--warning)]'
                        : chunk.status === 'partial'
                          ? 'bg-[var(--accent)]'
                          : 'bg-[var(--text-disabled)]';
                  return (
                    <button
                      key={chunk.chunk_index}
                      type="button"
                      disabled={busy}
                      onClick={() => onSelectChunk(chunk.chunk_index)}
                      title={chunk.file_hint}
                      className={cn(
                        'flex flex-col items-start rounded-lg border px-2.5 py-1.5 text-left transition-colors cursor-pointer disabled:opacity-50',
                        selected
                          ? 'bg-[var(--accent-subtle)] border-[var(--accent-border)] text-[var(--accent)]'
                          : 'bg-[var(--surface)] border-[var(--border)] text-[var(--text-primary)] hover:bg-[var(--hover)]'
                      )}
                    >
                      <div className="w-full flex items-center justify-between gap-1 text-[12px] font-medium">
                        <span className="flex items-center gap-1.5">
                          <span className={cn('h-1.5 w-1.5 rounded-full shrink-0', dotColor)} />
                          第 {chunk.chunk_index + 1} 片
                        </span>
                        <span className="text-[11px] opacity-80 tabular-nums">
                          {chunk.translated}/{chunk.total}
                        </span>
                      </div>
                      <div className="w-full truncate text-[11px] text-[var(--text-muted)] mt-0.5">
                        #{chunk.start_index}~{chunk.end_index} · {chunk.file_hint}
                      </div>
                    </button>
                  );
                })
              )}
            </div>
          </div>

          {/* 三条协作路径操作栏 */}
          <div className="rounded-xl bg-[var(--surface-alt)] border border-[var(--border)] p-3.5 space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="text-[12.5px] font-medium text-[var(--text-primary)] truncate">
                来源脚本：<span className="font-mono text-[var(--text-secondary)]">{activeChunk.file_hint}</span>
              </div>
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() => setShowChunkItems((v) => !v)}
              >
                {showChunkItems ? (
                  <>
                    <ChevronUp className="h-3.5 w-3.5" />
                    收起本片明细
                  </>
                ) : (
                  <>
                    <ChevronDown className="h-3.5 w-3.5" />
                    查看 / 微调本片条目（{activeChunk.total}）
                  </>
                )}
              </Button>
            </div>

            {/* 路径 A：复制提示词 / 导出分片给网页版强 AI */}
            <div className="flex flex-wrap items-center gap-2">
              <Button
                size="sm"
                variant="primary"
                disabled={busy}
                onClick={() => onCopyPrompt(null, false)}
              >
                <ClipboardCopy className="h-3.5 w-3.5" />
                复制本片提示词与原文（{activeChunk.total} 条）
              </Button>

              {activeChunk.translated > 0 && activeChunk.translated < activeChunk.total && (
                <Button
                  size="sm"
                  disabled={busy}
                  onClick={() => onCopyPrompt(null, true)}
                >
                  <ClipboardCopy className="h-3.5 w-3.5" />
                  仅复制未译条目（{activeChunk.total - activeChunk.translated} 条）
                </Button>
              )}

              <Button
                size="sm"
                disabled={busy}
                loading={busyTask === 'pretranslate-export-chunks'}
                onClick={() => onExportChunks(true, 'txt')}
                title="将本片提示词保存为 .txt 文件，可直接上传给支持附件的强 AI"
              >
                <FileText className="h-3.5 w-3.5" />
                导出本片 .txt
              </Button>
              <Button
                size="sm"
                disabled={busy}
                onClick={() => onExportChunks(false, 'txt')}
                title="将全部尚未译完的分片批量导出为 .txt 提示词文件"
              >
                <Download className="h-3.5 w-3.5" />
                导出全部未译 .txt
              </Button>
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() => onExportChunks(false, 'json')}
                title="将全部未译分片导出为结构化 .json 任务包"
              >
                <FileJson className="h-3.5 w-3.5" />
                导出 .json 任务包
              </Button>
            </div>

            {/* 使用当前已配置的网关、远程 API 或本机模型批翻。 */}
            <div className="pt-2.5 border-t border-[var(--border)] flex flex-wrap items-center justify-between gap-2.5">
              <div className="flex items-center gap-2 text-[12px] text-[var(--text-secondary)] min-w-0">
                <Sparkles className="h-3.5 w-3.5 shrink-0 text-[var(--accent)]" />
                <span className="truncate">
                  也可由当前模型自动批翻：
                  <strong className="font-medium text-[var(--text-primary)] ml-1">
                    {activeModelLabel}
                  </strong>
                </span>
              </div>
              <div className="flex items-center gap-2">
                {isBatchRunning ? (
                  <Button size="sm" variant="danger" onClick={onCancelAutoBatch}>
                    <Square className="h-3 w-3" />
                    暂停并保留已译草稿
                  </Button>
                ) : (
                  <>
                    <Button
                      size="sm"
                      disabled={busy || activeChunk.translated >= activeChunk.total}
                      onClick={() => onAutoBatch(true)}
                    >
                      <Play className="h-3.5 w-3.5" />
                      自动批翻本片
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={busy || session.translated_count >= session.total_items}
                      onClick={() => onAutoBatch(false)}
                    >
                      自动批翻全部未译
                    </Button>
                  </>
                )}
              </div>
            </div>

            {/* 自动批翻实时进度条 */}
            {batchProgress && (isBatchRunning || batchProgress.total_items > 0) && (
              <div className="rounded-lg bg-[var(--surface)] border border-[var(--border)] p-2.5 space-y-1.5">
                <div className="flex items-center justify-between gap-2 text-[12px]">
                  <span className="text-[var(--text-primary)]">{batchProgress.message}</span>
                  <span className="text-[var(--text-muted)] shrink-0">
                    {batchProgress.completed_items} / {batchProgress.total_items}
                  </span>
                </div>
                <div className="h-1.5 w-full rounded-full bg-[var(--surface-sunken)] overflow-hidden">
                  <div
                    className="h-full rounded-full bg-[var(--accent)] transition-[width] duration-200"
                    style={{
                      width: `${
                        batchProgress.total_items > 0
                          ? Math.min(
                              100,
                              Math.round(
                                (batchProgress.completed_items / batchProgress.total_items) * 100
                              )
                            )
                          : 0
                      }%`,
                    }}
                  />
                </div>
              </div>
            )}
          </div>

          {/* 可折叠：当前分片原文与草稿逐条微调 */}
          {showChunkItems && chunkDetail && chunkDetail.chunk_index === activeChunk.chunk_index &&
            chunkDetail.queue_id === session.queue_id && (
            <div className="rounded-xl border border-[var(--border)] bg-[var(--surface-sunken)] p-3 space-y-2">
              <div className="text-[12px] text-[var(--text-secondary)]">
                本片明细（#{chunkDetail.start_index} ~ #{chunkDetail.end_index}，点击单条右侧可就地修订并保存到草稿）
              </div>
              <div className="max-h-[260px] overflow-y-auto space-y-1.5 pr-1">
                {chunkDetail.items.map((item) => {
                  const isEditing = editingDraft?.source === item.source && editingDraft.queueId === chunkDetail.queue_id;
                  return (
                    <div
                      key={item.index}
                      className="rounded-lg bg-[var(--surface)] border border-[var(--border)] px-3 py-2 text-[12px] space-y-1"
                    >
                      <div className="flex items-start justify-between gap-2">
                        <div className="min-w-0 flex-1 break-words selectable">
                          <span className="font-mono text-[var(--text-muted)] mr-1.5">
                            [{item.index}]
                          </span>
                          {item.speaker_name && (
                            <Badge tone="neutral" className="mr-1.5 py-0">
                              {item.speaker_name}
                            </Badge>
                          )}
                          <span className="text-[var(--text-secondary)]">{item.source}</span>
                        </div>
                        {!isEditing && (
                          <button
                            type="button"
                            disabled={busy}
                            onClick={() => {
                              setEditingDraft({ source: item.source, revision: item.draft_revision, queueId: chunkDetail.queue_id });
                              setEditingDraftValue(item.translation);
                            }}
                            className="text-[11.5px] text-[var(--accent)] hover:underline shrink-0 cursor-pointer"
                          >
                            {item.translation ? '修改' : '手填'}
                          </button>
                        )}
                      </div>
                      {isEditing ? (
                        <div className="flex items-center gap-1.5 pt-1">
                          <Input
                            value={editingDraftValue}
                            disabled={busy}
                            onChange={(e) => setEditingDraftValue(e.target.value)}
                            className="h-[30px] text-[12px]"
                            placeholder="输入简体中文译文…"
                          />
                          <Button
                            size="sm"
                            variant="primary"
                            disabled={busy || !editingDraftValue.trim()}
                            onClick={async () => {
                              if (await onSaveSingleDraftEdit(item.source, editingDraftValue, editingDraft.revision, editingDraft.queueId)) {
                                setEditingDraft(null);
                              }
                            }}
                          >
                            <Save className="h-3 w-3" />
                            保存
                          </Button>
                          <Button
                            size="sm"
                            variant="ghost"
                            onClick={() => setEditingDraft(null)}
                          >
                            取消
                          </Button>
                        </div>
                      ) : item.translation ? (
                        <div className="text-[var(--text-primary)] break-words selectable">
                          → {item.translation}
                        </div>
                      ) : (
                        <div className="text-[var(--text-muted)] italic">（尚未翻译）</div>
                      )}
                      {item.warnings.length > 0 && (
                        <div className="flex flex-wrap gap-1 pt-0.5">
                          {item.warnings.map((w, idx) => (
                            <Badge
                              key={idx}
                              tone={w.severity === 'error' ? 'danger' : 'warning'}
                            >
                              {w.message}
                            </Badge>
                          ))}
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          {/* 导回区域：粘贴文本 / 导入文件 */}
          <div className="space-y-2.5 pt-1">
            <div className="flex items-center justify-between gap-2">
              <FieldLabel htmlFor="pretranslate-paste-box" className="mb-0">
                粘贴外部 AI 回复或导入结果文件
              </FieldLabel>
              <span className="text-[11.5px] text-[var(--text-muted)]">
                支持直接拖入 .json / .txt / .jsonl 文件到此窗口
              </span>
            </div>
            <Textarea
              id="pretranslate-paste-box"
              rows={6}
              value={importText}
              disabled={busy}
              onChange={(e) => onImportTextChange(e.target.value)}
              placeholder={`将外部 AI 的回复直接粘贴到此处（自动剥离 Markdown 代码块与寒暄文字）\n支持格式：{"1": "译文1", "2": "译文2"} / [{"id": 1, "translation": "..."}] / [1] 译文1 / 标准 JSONL`}
              className="font-mono text-[12.5px]"
            />
            <div className="flex flex-wrap items-center gap-2">
              <Button
                variant="primary"
                disabled={busy || !importText.trim()}
                loading={busyTask === 'pretranslate-parse'}
                onClick={onParseText}
              >
                <FileCode2 className="h-3.5 w-3.5" />
                解析并校验回复
              </Button>
              <Button
                disabled={busy}
                loading={busyTask === 'pretranslate-parse'}
                onClick={onImportResultFile}
              >
                <Upload className="h-3.5 w-3.5" />
                从文件导入（.json / .txt / .jsonl）
              </Button>
              {(importText || parsePreview) && (
                <Button variant="ghost" disabled={busy} onClick={onClearPreview}>
                  清空
                </Button>
              )}
            </div>
          </div>

          {/* 校验预览与质量护栏列表 */}
          {parsePreview && (
            <div className="rounded-xl border border-[var(--border-strong)] bg-[var(--surface-sunken)] p-3.5 space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2 text-[12.5px]">
                  <Badge tone="accent">识别格式：{parsePreview.detected_format}</Badge>
                  <Badge tone="success">有效 {committableCount} 条</Badge>
                  {parsePreview.warning_count > 0 && (
                    <Badge tone="warning">告警 {parsePreview.warning_count} 条</Badge>
                  )}
                  {parsePreview.error_count > 0 && (
                    <Badge tone="danger">阻断错误 {parsePreview.error_count} 条</Badge>
                  )}
                  {parsePreview.missing_indices.length > 0 && (
                    <Badge tone="warning">缺失 {parsePreview.missing_indices.length} 条</Badge>
                  )}
                </div>
                <div className="flex items-center gap-1">
                  <Button
                    size="sm"
                    variant={previewFilter === 'all' ? 'default' : 'ghost'}
                    onClick={() => setPreviewFilter('all')}
                  >
                    全部（{parsePreview.entries.length}）
                  </Button>
                  <Button
                    size="sm"
                    variant={previewFilter === 'issues' ? 'default' : 'ghost'}
                    onClick={() => setPreviewFilter('issues')}
                  >
                    仅看告警（
                    {parsePreview.entries.filter((e) => e.warnings.length > 0).length}）
                  </Button>
                </div>
              </div>

              {parsePreview.format_note && (
                <div className="rounded-lg bg-[var(--accent-subtle)] px-3 py-2 text-[12px] text-[var(--accent)]">
                  {parsePreview.format_note}
                </div>
              )}

              {parsePreview.missing_indices.length > 0 && (
                <div className="rounded-lg bg-[var(--warning-subtle)] border border-[var(--warning-border)] px-3 py-2.5 flex flex-wrap items-center justify-between gap-2">
                  <div className="text-[12px] text-[var(--text-primary)]">
                    <strong className="font-medium">本片缺失编号：</strong>
                    {parsePreview.missing_indices.slice(0, 20).map((n) => `#${n}`).join('、')}
                    {parsePreview.missing_indices.length > 20
                      ? ` 等共 ${parsePreview.missing_indices.length} 条`
                      : ''}
                  </div>
                  <Button
                    size="sm"
                    disabled={busy}
                    onClick={() => onCopyPrompt(parsePreview.missing_indices, false)}
                  >
                    <ClipboardCopy className="h-3.5 w-3.5" />
                    仅复制缺失条目的补翻提示词
                  </Button>
                </div>
              )}

              {parsePreview.out_of_range_indices.length > 0 && (
                <div className="text-[11.5px] text-[var(--text-muted)]">
                  已忽略当前分片以外的编号：
                  {parsePreview.out_of_range_indices.slice(0, 15).map((n) => `#${n}`).join('、')}
                </div>
              )}

              <div className="max-h-[300px] overflow-y-auto space-y-2 pr-1">
                {visiblePreviewEntries.length === 0 ? (
                  <div className="py-6 text-center text-[12.5px] text-[var(--text-muted)]">
                    当前筛选条件下无告警条目，全部译文通过标签与人名护栏检查。
                  </div>
                ) : (
                  visiblePreviewEntries.map(({ entry, idx }) => {
                    const hasError = entry.warnings.some((w) => w.severity === 'error');
                    const hasWarn = entry.warnings.some((w) => w.severity === 'warning');
                    return (
                      <div
                        key={`${entry.index}-${idx}`}
                        className={cn(
                          'rounded-lg bg-[var(--surface)] border p-2.5 space-y-1.5',
                          hasError
                            ? 'border-[var(--danger-border)]'
                            : hasWarn
                              ? 'border-[var(--warning)]/45'
                              : 'border-[var(--border)]'
                        )}
                      >
                        <div className="flex items-start justify-between gap-2 text-[12px]">
                          <div className="min-w-0 flex-1 break-words selectable">
                            <span className="font-mono text-[var(--text-muted)] mr-1.5">
                              {entry.index > 0 ? `[${entry.index}]` : '[外部]'}
                            </span>
                            {entry.speaker_name && (
                              <Badge tone="neutral" className="mr-1.5 py-0">
                                {entry.speaker_name}
                              </Badge>
                            )}
                            <span className="text-[var(--text-secondary)]">{entry.source}</span>
                          </div>
                        </div>
                        <Input
                          value={entry.translation}
                          disabled={busy}
                          invalid={hasError}
                          onChange={(e) => onEditPreviewTranslation(idx, e.target.value)}
                          className="h-[30px] text-[12.5px]"
                          placeholder="译文不能为空，可直接在此修正…"
                        />
                        {entry.warnings.length > 0 && (
                          <div className="flex flex-wrap gap-1.5">
                            {entry.warnings.map((w, wi) => (
                              <Badge
                                key={wi}
                                tone={w.severity === 'error' ? 'danger' : 'warning'}
                              >
                                {w.message}
                              </Badge>
                            ))}
                          </div>
                        )}
                      </div>
                    );
                  })
                )}
              </div>

              <div className="flex flex-wrap items-center justify-between gap-2 pt-2 border-t border-[var(--border)]">
                <Hint>
                  请先修复空译文、遗漏的原名或不匹配的变量、标签和占位符。其余告警可核对后写入。
                </Hint>
                <Button
                  variant="primary"
                  disabled={busy || committableCount === 0 || parsePreview.error_count > 0}
                  loading={busyTask === 'pretranslate-commit'}
                  onClick={onCommitDraft}
                >
                  <Check className="h-3.5 w-3.5" />
                  确认写入草稿（{committableCount} 条）
                </Button>
              </div>
            </div>
          )}
        </Card>
      )}

      {/* ─── 步骤 3：生成独立预译文副本 & 一键安装 ──────────────────────────── */}
      <Card>
        <div className="flex items-center gap-2 mb-3.5">
          <span className="flex h-5 w-5 items-center justify-center rounded-full bg-[var(--accent-subtle)] text-[11.5px] font-semibold text-[var(--accent)]">
            3
          </span>
          <SectionTitle className="mb-0">生成独立预译文副本</SectionTitle>
        </div>

        <div className="space-y-3.5">
          {session && (
            <div className="flex flex-wrap items-center gap-2 text-[12.5px]">
              <Badge tone="accent">工作区新草稿：{session.draft_total_count} 条</Badge>
              <Badge tone="neutral">
                游戏已有预译文：{session.game_pretranslated_count} 条
              </Badge>
              <Badge tone="neutral">游戏运行时缓存：{session.game_cache_count} 条</Badge>
            </div>
          )}

          <div className="flex flex-col gap-2">
            <Checkbox
              checked={mergePretranslated}
              disabled={busy || !hasGame}
              onCheckedChange={setMergePretranslated}
              label="合并原游戏已有的预译文（pretranslated.jsonl）"
            />
            <Checkbox
              checked={mergeCache}
              disabled={busy || !hasGame}
              onCheckedChange={setMergeCache}
              label="合并原游戏已有的运行时缓存（cache.jsonl，本次新草稿自动覆盖同原文旧缓存）"
            />
          </div>

          <div>
            <FieldLabel htmlFor="pretranslate-output-dir">副本存放目录（每次创建独立子目录，留空使用默认副本库）</FieldLabel>
            <div className="flex items-center gap-2">
              <Input
                id="pretranslate-output-dir"
                value={customOutputDir}
                disabled={busy || !hasGame}
                onChange={(e) => setCustomOutputDir(e.target.value)}
                placeholder={
                  session?.default_pack_root
                    ? `默认：${session.default_pack_root}\\<游戏名>-<时间>`
                    : '默认输出到 %LOCALAPPDATA%\\RenpyTranslator\\pretranslate_packs'
                }
              />
              <Button
                disabled={busy || !hasGame}
                onClick={() => onBrowseExportDir(customOutputDir, setCustomOutputDir)}
              >
                <FolderOpen className="h-3.5 w-3.5" />
                浏览…
              </Button>
              {customOutputDir && (
                <Button
                  variant="ghost"
                  disabled={busy}
                  onClick={() => setCustomOutputDir('')}
                >
                  恢复默认
                </Button>
              )}
            </div>
            <Hint className="mt-1.5">
              每次均生成独立副本文件夹并通过安装器严格 JSONL 校验，绝不覆盖原游戏文件或您已有的汉化包。
            </Hint>
          </div>

          <div className="flex flex-wrap items-center gap-2.5">
            <Button
              variant="primary"
              disabled={busy || !canExportPack}
              loading={busyTask === 'pretranslate-export-pack'}
              onClick={() =>
                onExportPack({
                  custom_output_dir: customOutputDir.trim() || null,
                  merge_existing_pretranslated: mergePretranslated,
                  merge_existing_cache: mergeCache,
                })
              }
            >
              <PackageCheck className="h-3.5 w-3.5" />
              生成预译文副本（.jsonl）
            </Button>
          </div>

          {lastExportResult && (
            <div className="rounded-xl bg-[var(--success-subtle)] border border-[var(--success-border)] p-4 space-y-3">
              <div className="flex items-start gap-2.5">
                <CheckCircle2 className="h-4 w-4 shrink-0 mt-0.5 text-[var(--success)]" />
                <div className="min-w-0 flex-1 space-y-1">
                  <div className="text-[13px] font-semibold text-[var(--text-primary)]">
                    预译文副本已生成并通过安装校验（共 {lastExportResult.total_entries} 条译文）
                  </div>
                  <div className="text-[12px] text-[var(--text-secondary)]">
                    本次草稿 {lastExportResult.draft_entries} 条 · 合并游戏已有{' '}
                    {lastExportResult.merged_existing_entries} 条
                  </div>
                  <div className="font-mono text-[11.5px] text-[var(--text-secondary)] break-all selectable">
                    {lastExportResult.output_dir}
                  </div>
                </div>
              </div>
              <div className="flex flex-wrap items-center gap-2 pl-6">
                <Button
                  size="sm"
                  variant="primary"
                  disabled={busy}
                  onClick={() => onApplyPackToInstall(lastExportResult.output_dir)}
                >
                  设为自定义汉化包并前往安装
                  <ArrowRight className="h-3.5 w-3.5" />
                </Button>
                <Button
                  size="sm"
                  disabled={busy}
                  onClick={() => onOpenDir(lastExportResult.output_dir)}
                >
                  <FolderOpen className="h-3.5 w-3.5" />
                  打开副本目录
                </Button>
              </div>
            </div>
          )}
        </div>
      </Card>
    </div>
  );
}
