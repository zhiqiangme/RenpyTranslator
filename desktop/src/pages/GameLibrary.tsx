import { useState } from 'react';
import { api, type GameLibraryRow } from '@/lib/api';
import { Button, Card, Hint, SelectDropdown } from '@/components/ui/primitives';
import { samePathIgnoreCase } from '@/lib/utils';

interface Props {
  root: string;
  busy: boolean;
  history: string[];
  run: (work: () => Promise<void>) => void;
  confirm: (title: string, body: string) => Promise<boolean>;
  log: (text: string) => void;
  select: (root: string) => void;
  refreshCurrent: () => Promise<void>;
  dirty: boolean;
}

export function GameLibrary({root, busy, history, run, confirm, log, select, refreshCurrent, dirty}: Props) {
  const [rows, setRows] = useState<GameLibraryRow[]>([]);
  const [previous, setPrevious] = useState('');
  const [notice, setNotice] = useState('');
  const refresh = async () => { setRows(await api.gameLibrary()); };
  const candidates = rows.filter(r => r.upgradable);
  const others = history.filter(r => !samePathIgnoreCase(r, root));
  function report(text: string) { setNotice(text); log(text); }
  return <Card><details onToggle={e => { if (e.currentTarget.open) run(refresh); }}>
    <summary className="cursor-pointer font-medium">游戏总览与默认设置</summary>
    <div className="mt-4 space-y-3">
      <div className="flex flex-wrap gap-2">
        <Button disabled={busy} onClick={() => run(refresh)}>刷新游戏状态</Button>
        <Button disabled={busy || dirty || !candidates.length} onClick={() => run(async () => {
          if (!await confirm('升级已安装的游戏', candidates.map(r => r.root).join('\n') + '\n\n沿用各自的资源模式和配置，逐个备份。运行中或文件有改动的游戏将跳过。')) return;
          const reports = await api.upgradeLibrary(candidates.map(r => r.root));
          report(reports.join('\n'));
          await refresh();
          if (candidates.some(r => samePathIgnoreCase(r.root, root))) await refreshCurrent();
        })}>升级可更新游戏（{candidates.length}）</Button>
      </div>
      {rows.map(r => <div className="flex items-center justify-between gap-2" key={r.root}>
        <div className="min-w-0"><strong className="text-sm">{r.title}</strong><div className="break-all text-sm">{r.root}</div>
          <Hint>{r.pack === 'custom' ? '通用模式' : r.pack === 'folder' ? '自定义包' : r.pack} {r.status}</Hint></div>
        <Button disabled={busy} onClick={() => select(r.root)}>读取</Button></div>)}
      <div className="flex flex-wrap gap-2">
        <Button disabled={busy || !root || dirty} onClick={() => run(async () => {
          if (!await confirm('设置新游戏默认值', '使用当前已保存的模型、接口、字体和翻译参数。不会复制密钥或游戏人名，也不会改动已有配置。')) return;
          await api.setGameDefaults(root); report('已保存新游戏默认设置。');
        })}>用当前设置作为新游戏默认值</Button>
        <Button disabled={busy || !root || dirty} onClick={() => run(async () => {
          if (!await confirm('将默认设置应用到当前游戏', root + '\n会备份已有配置，保留人名、密钥和游戏专用设置。')) return;
          await api.applyGameDefaults(root); await refreshCurrent(); report('当前游戏已应用共享设置。');
        })}>应用到当前游戏</Button>
        <Button disabled={busy} onClick={() => run(async () => {
          if (!await confirm('恢复新游戏默认值', '删除共享模板。已有游戏配置保持不变。')) return;
          await api.setGameDefaults(null); report('已恢复软件内置默认值。');
        })}>恢复内置默认值</Button>
      </div>
      {!!root && others.length > 0 && <div>
        <Hint>游戏搬家后，可把旧目录的预译文草稿复制到当前目录的空工作区。旧稿会保留。</Hint>
        <div className="flex gap-2 mt-2"><SelectDropdown value={previous}
          options={others.map(r => ({value:r, label:r}))} onChange={setPrevious} disabled={busy}/>
          <Button disabled={busy || !others.includes(previous)} onClick={() => run(async () => {
            if (!await confirm('关联预译文工作区', '请确认两个目录是同一款游戏。\n' + previous + '\n→ ' + root)) return;
            await api.reconnectWorkspace(previous, root); report('已关联预译文工作区，旧稿保留。');
            await refreshCurrent();
          })}>关联旧工作区</Button></div></div>}
      {notice && <p className="whitespace-pre-line break-all text-sm" role="status">{notice}</p>}
    </div>
  </details></Card>;
}
