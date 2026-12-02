import Markdown, { type ExtraProps } from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { openUrl } from '@tauri-apps/plugin-opener';
import { Download, RefreshCw, X } from 'lucide-react';
import {
  Badge,
  Button,
  Card,
  Hint,
  PageHeader,
  SectionTitle,
} from '@/components/ui/primitives';
import type { BusyTask, ReleaseInfo, UpdateProgress } from '@/lib/types';
import { formatBytes } from '@/lib/utils';

type MarkdownNode = NonNullable<ExtraProps['node']>['children'][number];

function rehypeReleaseNoteGroups() {
  return ({ children }: { children: MarkdownNode[] }) => {
    // 发布脚本在原始标签之间留空行，Markdown 列表会单独解析。只转换这种固定结构。
    for (let index = 0; index < children.length; index += 1) {
      const open = children[index];
      if (open.type !== 'raw') continue;
      const group = /^<details(?: name="(renpytranslator-v[0-9]+\.[0-9]+\.[0-9]+)")?( open)?>\r?\n<summary><strong>([\p{L}]+)<\/strong><\/summary>$/u.exec(open.value);
      const list = children[index + 2];
      const close = children[index + 4];
      if (!group || list?.type !== 'element' || list.tagName !== 'ul' || close?.type !== 'raw' || close.value.trim() !== '</details>') {
        continue;
      }
      const [, name = 'renpytranslator-release-notes', expanded, title] = group;
      children.splice(index, 5, {
        type: 'element',
        tagName: 'details',
        properties: { name, open: Boolean(expanded) },
        children: [
          { type: 'element', tagName: 'summary', properties: {}, children: [{ type: 'text', value: title }] },
          list,
        ],
      });
    }
  };
}

export interface UpdatePageProps {
  busy: boolean;
  busyTask: BusyTask | null;
  managerVersion: string;
  resourceVersion: string;
  release: ReleaseInfo | null;
  updateStatus: string;
  updateProgress: UpdateProgress | null;
  onCheckUpdate: () => void;
  onApplyUpdate: () => void;
  onCancelNetwork: () => void;
}

export function UpdatePage({
  busy,
  busyTask,
  managerVersion,
  resourceVersion,
  release,
  updateStatus,
  updateProgress,
  onCheckUpdate,
  onApplyUpdate,
  onCancelNetwork,
}: UpdatePageProps) {
  const showNotes = Boolean(release?.available && release.notes);
  const percent =
    updateProgress && updateProgress.total && updateProgress.total > 0
      ? Math.min(100, Math.round((updateProgress.downloaded / updateProgress.total) * 100))
      : null;

  return (
    <div className="space-y-5">
      <PageHeader
        title="更新"
        subtitle="检查并安装管理器与汉化资源的新版本"
      />

      <Card>
        <SectionTitle>当前版本</SectionTitle>
        <div className="grid grid-cols-2 gap-3">
          <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5">
            <div className="text-[11.5px] text-[var(--text-muted)]">管理器版本</div>
            <div className="mt-1 font-mono text-[13.5px] font-medium text-[var(--text-primary)]">
              {managerVersion} · Windows x64
            </div>
          </div>
          <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5">
            <div className="text-[11.5px] text-[var(--text-muted)]">内置汉化资源</div>
            <div className="mt-1 font-mono text-[13.5px] font-medium text-[var(--text-primary)]">
              {resourceVersion}
            </div>
          </div>
        </div>
      </Card>

      <Card>
        <div className="flex items-center justify-between gap-2 mb-3.5">
          <SectionTitle className="mb-0">检查更新</SectionTitle>
          {release?.available && <Badge tone="accent">可更新至 {release.tag}</Badge>}
        </div>

        <div className="flex flex-wrap items-center gap-2.5">
          <Button
            disabled={busy}
            loading={busyTask === 'check-update'}
            onClick={onCheckUpdate}
          >
            <RefreshCw className="h-3.5 w-3.5" />
            检查 GitHub 更新
          </Button>
          {busyTask === 'check-update' && (
            <Button variant="ghost" size="sm" onClick={onCancelNetwork}>
              <X className="h-3.5 w-3.5" />
              取消
            </Button>
          )}
          <Button
            variant="primary"
            disabled={busy || !release?.available}
            loading={busyTask === 'apply-update'}
            onClick={onApplyUpdate}
          >
            <Download className="h-3.5 w-3.5" />
            下载并重启更新
          </Button>
        </div>

        <p className="mt-3 text-[13px] text-[var(--text-secondary)]">{updateStatus}</p>

        {updateProgress && (
          <div className="mt-3 rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] p-3 space-y-2">
            <div className="flex items-center justify-between text-[12px] text-[var(--text-secondary)]">
              <span>{updateProgress.message}</span>
              <span className="font-mono text-[var(--text-muted)]">
                {percent !== null
                  ? `${percent}% · ${formatBytes(updateProgress.downloaded)} / ${formatBytes(updateProgress.total!)}`
                  : updateProgress.downloaded > 0
                    ? formatBytes(updateProgress.downloaded)
                    : ''}
              </span>
            </div>
            <div className="h-1.5 w-full overflow-hidden rounded-full bg-[var(--border-strong)]">
              {percent !== null ? (
                <div
                  className="h-full rounded-full bg-[var(--accent)] transition-[width] duration-150"
                  style={{ width: `${percent}%` }}
                />
              ) : (
                <div className="h-full w-1/3 rounded-full bg-[var(--accent)] animate-indeterminate" />
              )}
            </div>
          </div>
        )}

        {showNotes && release && (
          <div className="mt-4 max-h-[320px] overflow-y-auto rounded-xl bg-[var(--surface-sunken)] border border-[var(--border)] p-4 selectable release-markdown">
            <Markdown
              remarkPlugins={[remarkGfm]}
              rehypePlugins={[rehypeReleaseNoteGroups]}
              components={{
                summary: ({ children }) => <summary className="cursor-pointer font-semibold">{children}</summary>,
                a: ({ href, children }) => (
                  <a
                    href={href}
                    onClick={(e) => {
                      e.preventDefault();
                      if (href && /^https?:\/\//i.test(href)) {
                        void openUrl(href);
                      }
                    }}
                  >
                    {children}
                  </a>
                ),
              }}
            >
              {release.notes}
            </Markdown>
          </div>
        )}
      </Card>

      <Hint>
        更新管理器后，请在游戏管理页点击「安装 / 升级 / 修复汉化」，将新模组与译文应用到所选游戏。已有配置与缓存会保留。
      </Hint>
    </div>
  );
}
