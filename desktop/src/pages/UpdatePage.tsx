import Markdown, { type ExtraProps } from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { openUrl } from '@tauri-apps/plugin-opener';
import { AppWindow, Download, Package, RefreshCw, X } from 'lucide-react';
import {
  Badge,
  Button,
  Card,
  Hint,
  PageHeader,
  ProgressBar,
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
  magpieTaskActive: boolean;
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
  magpieTaskActive,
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
            <div className="text-[11.5px] text-[var(--text-muted)] flex items-center gap-1.5">
              <AppWindow className="h-3.5 w-3.5" />
              管理器版本
            </div>
            <div className="mt-1 font-mono text-[14px] font-semibold text-[var(--text-primary)] tabular-nums">
              {managerVersion}
            </div>
            <div className="mt-0.5 text-[11.5px] text-[var(--text-secondary)]">Windows x64</div>
          </div>
          <div className="rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5">
            <div className="text-[11.5px] text-[var(--text-muted)] flex items-center gap-1.5">
              <Package className="h-3.5 w-3.5" />
              内置汉化资源
            </div>
            <div className="mt-1 font-mono text-[14px] font-semibold text-[var(--text-primary)] tabular-nums">
              {resourceVersion}
            </div>
            <div className="mt-0.5 text-[11.5px] text-[var(--text-secondary)]">
              含内置模组与专属译文清单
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
            variant={release?.available ? 'default' : 'primary'}
            disabled={busy}
            loading={busyTask === 'check-update'}
            onClick={onCheckUpdate}
          >
            <RefreshCw className="h-3.5 w-3.5" />
            检查 GitHub 更新
          </Button>
          {busyTask === 'check-update' && (
            <Button variant="ghost" onClick={onCancelNetwork}>
              <X className="h-3.5 w-3.5" />
              取消
            </Button>
          )}
          <Button
            variant={release?.available ? 'primary' : 'default'}
            disabled={busy || magpieTaskActive || !release?.available}
            title={magpieTaskActive ? '请等待 Magpie 操作完成后再更新' : undefined}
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
              <span className="font-mono text-[var(--text-muted)] tabular-nums">
                {percent !== null
                  ? `${percent}% · ${formatBytes(updateProgress.downloaded)} / ${formatBytes(updateProgress.total!)}`
                  : updateProgress.downloaded > 0
                    ? formatBytes(updateProgress.downloaded)
                    : ''}
              </span>
            </div>
            <ProgressBar percent={percent} />
          </div>
        )}

        {showNotes && release && (
          <div className="mt-4 max-h-[340px] overflow-y-auto rounded-xl bg-[var(--surface-sunken)] border border-[var(--border)] p-4 selectable release-markdown">
            <Markdown
              remarkPlugins={[remarkGfm]}
              rehypePlugins={[rehypeReleaseNoteGroups]}
              components={{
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
