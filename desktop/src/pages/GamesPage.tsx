import {
  AlertTriangle,
  ArrowUpCircle,
  FolderOpen,
  Play,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Trash2,
  Type,
  Wrench,
} from 'lucide-react';
import {
  Badge,
  Button,
  Card,
  EditableCombobox,
  FieldLabel,
  Hint,
  Input,
  PageHeader,
  SectionTitle,
  SelectDropdown,
  type SelectOption,
} from '@/components/ui/primitives';
import {
  CUSTOM_FOLDER_PACK_ID,
  CUSTOM_FONT_PRESET,
  GENERIC_PACK_ID,
  SYSTEM_FONT_LABELS,
  type BundledPackInfo,
  type BusyTask,
} from '@/lib/types';
import { extractGameName, samePathIgnoreCase } from '@/lib/utils';

export interface GamesPageProps {
  busy: boolean;
  busyTask: BusyTask | null;
  gameRoot: string;
  loadedRoot: string;
  recoveryRoot: string;
  installed: boolean;
  onRestore: () => void;
  onResetConfig: () => void;
  gamesHistory: string[];
  gameStatus: string;
  gameTitle?: string;
  bundledPacks: BundledPackInfo[];
  selectedPack: string;
  detectedPackId: string | null;
  customPackDir: string;
  fontPreset: number;
  customFontPath: string;
  onGameRootChange: (value: string) => void;
  onSelectHistoryGame: (value: string) => void;
  onRemoveHistoryGame: (value: string) => void;
  onBrowseGame: () => void;
  onReloadGame: () => void;
  onOpenGameDir: () => void;
  onLaunchGame: () => void;
  onPackChange: (pack: string) => void;
  onBrowseCustomPack: () => void;
  onFontPresetChange: (preset: number) => void;
  onBrowseCustomFont: () => void;
  onInstall: () => void;
  onUninstall: () => void;
}

export function GamesPage({
  busy,
  busyTask,
  gameRoot,
  loadedRoot,
  recoveryRoot,
  installed,
  onRestore,
  onResetConfig,
  gamesHistory,
  gameStatus,
  gameTitle,
  bundledPacks,
  selectedPack,
  detectedPackId,
  customPackDir,
  fontPreset,
  customFontPath,
  onGameRootChange,
  onSelectHistoryGame,
  onRemoveHistoryGame,
  onBrowseGame,
  onReloadGame,
  onOpenGameDir,
  onLaunchGame,
  onPackChange,
  onBrowseCustomPack,
  onFontPresetChange,
  onBrowseCustomFont,
  onInstall,
  onUninstall,
}: GamesPageProps) {
  const packOptions: SelectOption[] = [
    {
      value: GENERIC_PACK_ID,
      label: '通用实时翻译（不导入专属译文）',
    },
    ...bundledPacks.map((pack) => ({
      value: pack.id,
      label: `${pack.name} 专属译文`,
    })),
    {
      value: CUSTOM_FOLDER_PACK_ID,
      label: '自定义汉化包（选择 JSONL 文件夹）',
    },
  ];

  const detectedPack = detectedPackId
    ? bundledPacks.find((pack) => pack.id === detectedPackId) ?? null
    : null;
  const historyOptions: SelectOption[] = gamesHistory.map((p) => ({
    value: p,
    label: extractGameName(p),
    description: p,
    badge: loadedRoot && samePathIgnoreCase(p, loadedRoot) ? '当前' : undefined,
  }));

  const fontOptions: SelectOption[] = [
    ...SYSTEM_FONT_LABELS.map((label, idx) => ({
      value: String(idx),
      label,
    })),
    {
      value: String(CUSTOM_FONT_PRESET),
      label: customFontPath
        ? `自定义本地字体：${customFontPath}`
        : '自定义本地字体（选择 .ttf / .otf / .ttc 文件）',
    },
  ];

  const isRootLoaded = Boolean(loadedRoot) && samePathIgnoreCase(gameRoot, loadedRoot);
  const recovering = Boolean(recoveryRoot) && samePathIgnoreCase(gameRoot, recoveryRoot);
  const hasUnloadedInput = Boolean(gameRoot.trim()) && !isRootLoaded && !recovering;

  const statusKind: 'pending' | 'repair' | 'upgradable' | 'ok' | 'neutral' = hasUnloadedInput
    ? 'pending'
    : recovering || gameStatus.includes('需要修复') || gameStatus.includes('损坏') || gameStatus.includes('不完整')
      ? 'repair'
      : gameStatus.includes('可升级') || gameStatus.includes('可直接升级')
        ? 'upgradable'
        : gameStatus.includes('文件完整')
          ? 'ok'
          : 'neutral';

  const canUninstall = installed && (isRootLoaded || recovering);

  return (
    <div className="space-y-5">
      <PageHeader
        title="游戏管理"
        subtitle="选择 Ren'Py 游戏根目录，安装、升级或修复汉化"
      />

      <Card>
        <div className="flex flex-wrap items-center justify-between gap-2 mb-3">
          <SectionTitle className="mb-0">游戏目录</SectionTitle>
          <span className="text-[11.5px] text-[var(--text-muted)]">
            支持拖入游戏目录 / .exe / 字体 / 汉化包
          </span>
        </div>

        <div className="flex items-center gap-2">
          <div className="flex-1 min-w-0">
            <EditableCombobox
              id="game-root-input"
              value={gameRoot}
              onChange={onGameRootChange}
              onSelectOption={onSelectHistoryGame}
              onRemoveOption={onRemoveHistoryGame}
              removeOptionTitle="从历史目录中移除"
              onEnterSubmit={() => {
                if (gameRoot.trim()) onReloadGame();
              }}
              options={historyOptions}
              disabled={busy}
              placeholder="选择历史目录，或粘贴 / 拖入包含 game 和 renpy 文件夹的游戏目录"
              emptyHint="暂无历史游戏目录，可点击「浏览…」或直接将游戏文件夹 / .exe 拖入窗口"
            />
          </div>
          <Button
            disabled={busy}
            loading={busyTask === 'browse-game'}
            onClick={onBrowseGame}
          >
            <FolderOpen className="h-3.5 w-3.5" />
            浏览…
          </Button>
        </div>

        <div className="mt-3 flex flex-wrap items-center gap-2">
          <Button
            variant={hasUnloadedInput ? 'primary' : 'default'}
            disabled={busy || !gameRoot.trim()}
            loading={busyTask === 'load-game'}
            onClick={onReloadGame}
          >
            <RefreshCw className="h-3.5 w-3.5" />
            读取 / 检查状态
          </Button>
          <Button
            disabled={busy || !gameRoot.trim()}
            onClick={onOpenGameDir}
          >
            <FolderOpen className="h-3.5 w-3.5" />
            打开游戏目录
          </Button>
          <Button
            disabled={busy || !isRootLoaded}
            loading={busyTask === 'launch-game'}
            title={!isRootLoaded ? '请先选择并读取游戏目录' : undefined}
            onClick={onLaunchGame}
          >
            <Play className="h-3.5 w-3.5" />
            启动游戏
          </Button>
        </div>

        <div className="mt-3.5 flex items-start gap-2.5 rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5">
          <div className="shrink-0 pt-px">
            {statusKind === 'ok' && (
              <Badge tone="success">
                <ShieldCheck className="h-3 w-3" />
                正常
              </Badge>
            )}
            {statusKind === 'upgradable' && (
              <Badge tone="accent">
                <ArrowUpCircle className="h-3 w-3" />
                可升级
              </Badge>
            )}
            {statusKind === 'repair' && (
              <Badge tone="warning">
                <AlertTriangle className="h-3 w-3" />
                需修复
              </Badge>
            )}
            {statusKind === 'pending' && (
              <Badge tone="warning">待读取</Badge>
            )}
            {statusKind === 'neutral' && (
              <Badge tone="neutral">{isRootLoaded ? '未安装' : '未选择'}</Badge>
            )}
          </div>
          <span className="text-[12.5px] text-[var(--text-secondary)] leading-relaxed break-words min-w-0">
            {isRootLoaded && gameTitle ? (
              <>
                <strong className="font-medium text-[var(--text-primary)]">{gameTitle}</strong>
                <span className="mx-1.5 text-[var(--text-muted)]">·</span>
              </>
            ) : null}
            {recovering ? 'config.json 损坏。可恢复备份，或修正配置后重新读取。' : gameStatus}
          </span>
        </div>
      </Card>

      {recovering ? (
        <Card>
          <SectionTitle>恢复游戏配置</SectionTitle>
          <Hint>请先关闭游戏。恢复时会备份损坏的配置，默认卸载会保留配置、缓存和预译文。</Hint>
          <div className="mt-3 flex flex-wrap gap-2">
            <Button variant="primary" disabled={busy} onClick={onRestore}>从备份快照恢复…</Button>
            <Button disabled={busy} onClick={onResetConfig}>备份并重建配置…</Button>
            {canUninstall && <Button variant="danger" disabled={busy} onClick={onUninstall}>卸载汉化…</Button>}
          </div>
        </Card>
      ) : (
      <>
      <Card>
        <div className="flex flex-wrap items-center justify-between gap-2 mb-3.5">
          <SectionTitle className="mb-0">汉化资源</SectionTitle>
          {isRootLoaded && detectedPack && selectedPack === detectedPack.id && (
            <Badge tone="accent">
              <Sparkles className="h-3 w-3" />
              已自动识别：{detectedPack.name}
            </Badge>
          )}
        </div>
        <SelectDropdown
          id="game-pack-select"
          value={selectedPack}
          options={packOptions}
          disabled={busy}
          onChange={onPackChange}
        />

        {selectedPack === CUSTOM_FOLDER_PACK_ID && (
          <div className="mt-4 pt-3.5 border-t border-[var(--border)]">
            <FieldLabel htmlFor="custom-pack-input">汉化包文件夹</FieldLabel>
            <div className="flex items-center gap-2">
              <Input
                id="custom-pack-input"
                value={customPackDir}
                readOnly
                disabled={busy}
                title={customPackDir}
                placeholder="请选择包含 JSONL 译文文件的文件夹"
                className="flex-1"
              />
              <Button
                disabled={busy}
                loading={busyTask === 'browse-pack'}
                onClick={onBrowseCustomPack}
              >
                <FolderOpen className="h-3.5 w-3.5" />
                选择文件夹…
              </Button>
            </div>
            <Hint className="mt-2">
              读取该目录及子目录中的全部 JSONL，校验后合并替换游戏已有预译文，并先备份。仅导入译文，保留游戏原确认屏幕；原汉化包不修改。
            </Hint>
          </div>
        )}

        <Hint className="mt-3">
          专属译文仅适用于对应游戏。通用模式保留游戏已有的预译文；切换模式不会自动删除这些译文。
        </Hint>
      </Card>

      <Card>
        <SectionTitle>中文字体</SectionTitle>
        <SelectDropdown
          id="game-font-select"
          value={String(fontPreset)}
          options={fontOptions}
          disabled={busy}
          onChange={(v) => onFontPresetChange(Number(v))}
        />

        {fontPreset === CUSTOM_FONT_PRESET && (
          <div className="mt-4 pt-3.5 border-t border-[var(--border)]">
            <FieldLabel htmlFor="custom-font-input">本地字体文件</FieldLabel>
            <div className="flex items-center gap-2">
              <Input
                id="custom-font-input"
                value={customFontPath}
                readOnly
                disabled={busy}
                title={customFontPath}
                placeholder="请选择或拖入 .ttf / .otf / .ttc 中文字体文件"
                className="flex-1"
              />
              <Button
                disabled={busy}
                loading={busyTask === 'browse-font'}
                onClick={onBrowseCustomFont}
              >
                <Type className="h-3.5 w-3.5" />
                选择字体…
              </Button>
            </div>
            <Hint className="mt-2">
              若所选字体位于当前游戏的 game 目录内，会自动保存为便携相对路径；外部字体保存为绝对路径。
            </Hint>
          </div>
        )}

        <Hint className="mt-3">
          系统字体直接引用本机字体文件，不再随汉化复制；默认优先使用微软雅黑，本机缺失时按列表顺序回退。
        </Hint>
      </Card>

      <Card className="bg-[var(--surface-alt)]">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex flex-wrap items-center gap-2.5">
            <Button
              variant="primary"
              disabled={busy || !isRootLoaded}
              loading={busyTask === 'install'}
              title={!isRootLoaded ? '请先选择并读取游戏目录' : undefined}
              onClick={onInstall}
            >
              <Wrench className="h-3.5 w-3.5" />
              安装 / 升级 / 修复汉化
            </Button>
            <Button
              variant="danger"
              disabled={busy || !canUninstall}
              loading={busyTask === 'uninstall'}
              title={!canUninstall ? '当前所选目录尚未安装汉化' : undefined}
              onClick={onUninstall}
            >
              <Trash2 className="h-3.5 w-3.5" />
              卸载汉化…
            </Button>
          </div>
          {statusKind === 'upgradable' && isRootLoaded && (
            <Badge tone="accent">检测到新版本资源</Badge>
          )}
        </div>

        <Hint className="mt-3">
          默认按 F9 开关翻译、F10 查看状态，可在高级设置更改。修改配置后请重新启动游戏。
        </Hint>
      </Card>
      </>
      )}
    </div>
  );
}
