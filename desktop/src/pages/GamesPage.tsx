import { FolderOpen, RefreshCw, ShieldCheck, Trash2, Wrench } from 'lucide-react';
import {
  Badge,
  Button,
  Card,
  Checkbox,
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
  CUSTOM_FONT_PRESET,
  SYSTEM_FONT_LABELS,
  type BusyTask,
} from '@/lib/types';
import { samePathIgnoreCase } from '@/lib/utils';

export interface GamesPageProps {
  busy: boolean;
  busyTask: BusyTask | null;
  gameRoot: string;
  loadedRoot: string;
  gamesHistory: string[];
  gameStatus: string;
  packIndex: number;
  customPackDir: string;
  fontPreset: number;
  customFontPath: string;
  removeData: boolean;
  onGameRootChange: (value: string) => void;
  onSelectHistoryGame: (value: string) => void;
  onBrowseGame: () => void;
  onReloadGame: () => void;
  onOpenGameDir: () => void;
  onPackIndexChange: (index: number) => void;
  onBrowseCustomPack: () => void;
  onFontPresetChange: (preset: number) => void;
  onRemoveDataChange: (checked: boolean) => void;
  onInstall: () => void;
  onUninstall: () => void;
}

const PACK_OPTIONS: SelectOption[] = [
  {
    value: '0',
    label: '通用实时翻译（不导入专属译文）',
  },
  {
    value: '1',
    label: 'Camp Buddy Scoutmaster Season 专属译文',
  },
  {
    value: '2',
    label: '自定义汉化包（选择 JSONL 文件夹）',
  },
];

export function GamesPage({
  busy,
  busyTask,
  gameRoot,
  loadedRoot,
  gamesHistory,
  gameStatus,
  packIndex,
  customPackDir,
  fontPreset,
  customFontPath,
  removeData,
  onGameRootChange,
  onSelectHistoryGame,
  onBrowseGame,
  onReloadGame,
  onOpenGameDir,
  onPackIndexChange,
  onBrowseCustomPack,
  onFontPresetChange,
  onRemoveDataChange,
  onInstall,
  onUninstall,
}: GamesPageProps) {
  const historyOptions: SelectOption[] = gamesHistory.map((p) => ({
    value: p,
    label: p,
  }));

  const fontOptions: SelectOption[] = SYSTEM_FONT_LABELS.map((label, idx) => ({
    value: String(idx),
    label,
  }));
  if (fontPreset === CUSTOM_FONT_PRESET && customFontPath) {
    fontOptions.push({
      value: String(CUSTOM_FONT_PRESET),
      label: `保留自定义字体：${customFontPath}`,
    });
  }

  const isRootLoaded = Boolean(loadedRoot) && samePathIgnoreCase(gameRoot, loadedRoot);
  const hasUnloadedInput = Boolean(gameRoot.trim()) && !isRootLoaded;

  const statusTone = hasUnloadedInput
    ? 'warning'
    : gameStatus.includes('文件完整')
      ? 'success'
      : gameStatus.includes('需要修复') || gameStatus.includes('损坏') || gameStatus.includes('旧版')
        ? 'warning'
        : 'neutral';

  const canUninstall =
    isRootLoaded &&
    (gameStatus.includes('已安装') || gameStatus.includes('安装记录'));

  return (
    <div className="space-y-5">
      <PageHeader
        title="游戏管理"
        subtitle="选择 Ren'Py 游戏根目录，安装、升级或修复汉化"
      />

      <Card>
        <FieldLabel htmlFor="game-root-input">游戏目录</FieldLabel>
        <div className="flex items-center gap-2">
          <div className="flex-1 min-w-0">
            <EditableCombobox
              id="game-root-input"
              value={gameRoot}
              onChange={onGameRootChange}
              onSelectOption={onSelectHistoryGame}
              onEnterSubmit={() => {
                if (gameRoot.trim()) onReloadGame();
              }}
              options={historyOptions}
              disabled={busy}
              placeholder="选择历史目录，或粘贴包含 game 和 renpy 文件夹的游戏根目录后按回车"
              emptyHint="暂无历史游戏目录，请点击右侧「浏览…」选择"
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
            打开游戏目录
          </Button>
        </div>

        <div className="mt-3.5 flex items-center gap-2.5 rounded-lg bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5">
          {statusTone === 'success' && (
            <Badge tone="success">
              <ShieldCheck className="h-3 w-3" />
              正常
            </Badge>
          )}
          {statusTone === 'warning' && (
            <Badge tone="warning">{hasUnloadedInput ? '待读取' : '需处理'}</Badge>
          )}
          <span
            className="text-[12.5px] text-[var(--text-secondary)] truncate"
            title={gameStatus}
          >
            {gameStatus}
          </span>
        </div>
      </Card>

      <Card>
        <SectionTitle>汉化资源</SectionTitle>
        <SelectDropdown
          id="game-pack-select"
          value={String(packIndex)}
          options={PACK_OPTIONS}
          disabled={busy}
          onChange={(v) => onPackIndexChange(Number(v))}
        />

        {packIndex === 2 && (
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
        <Hint className="mt-3">
          系统字体直接引用本机字体文件，不再随汉化复制；默认优先使用微软雅黑，本机缺失时按列表顺序回退。
        </Hint>
      </Card>

      <div className="space-y-3 pt-0.5">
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
            卸载汉化
          </Button>
        </div>

        {canUninstall && (
          <Checkbox
            checked={removeData}
            disabled={busy}
            onCheckedChange={onRemoveDataChange}
            label="卸载时删除 game/live_translator 内全部文件（含自行存放的文件）"
          />
        )}

        <Hint>
          安装完成后可关闭管理器。游戏内 F9 开关翻译，F10 查看状态；修改配置后请重新启动游戏。
        </Hint>
      </div>
    </div>
  );
}
