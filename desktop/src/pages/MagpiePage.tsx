import * as React from 'react';
import { api, errorMessage } from '@/lib/api';
import { Button, Hint } from '@/components/ui/primitives';

// 先隐藏上一个页面的原生 WebView，再处理下一次页面切换或尺寸更新。
let webviewQueue: Promise<void> = Promise.resolve();
function queueWebview(action: () => Promise<void>) {
  const task = webviewQueue.then(action);
  webviewQueue = task.catch(() => {});
  return task;
}

export function MagpiePage({
  paused,
  onBack,
}: {
  paused: boolean;
  onBack: () => void;
}) {
  const area = React.useRef<HTMLDivElement>(null);
  const [ready, setReady] = React.useState(false);
  const [attempt, setAttempt] = React.useState(0);
  const [error, setError] = React.useState('');

  React.useEffect(() => {
    let active = true;
    setReady(false);
    setError('');
    void api.magpiePrepareEmbed()
      .then(() => { if (active) setReady(true); })
      .catch((err) => { if (active) setError(errorMessage(err)); });
    return () => { active = false; };
  }, [attempt]);

  React.useLayoutEffect(() => {
    if (!ready || paused || !area.current) return;
    const target = area.current;
    let active = true;
    let pending = false;
    let previous = '';
    const syncBounds = () => {
      if (pending) return;
      pending = true;
      void queueWebview(async () => {
        pending = false;
        if (!active) return;
        const { x, y, width, height } = target.getBoundingClientRect();
        if (width <= 0 || height <= 0) return;
        const bounds = { x, y, width, height };
        const signature = JSON.stringify(bounds);
        if (signature === previous) return;
        previous = signature;
        await api.magpieShowEmbed(bounds);
      }).catch((err) => {
        if (active) {
          setError(errorMessage(err));
          setReady(false);
        }
      });
    };
    const observer = new ResizeObserver(syncBounds);
    observer.observe(target);
    window.addEventListener('resize', syncBounds);
    syncBounds();
    return () => {
      active = false;
      observer.disconnect();
      window.removeEventListener('resize', syncBounds);
      void queueWebview(api.magpieHideEmbed).catch(() => {});
    };
  }, [paused, ready]);

  return (
    <div className="h-full min-h-0 flex flex-col overflow-hidden">
      <div className="shrink-0 flex flex-wrap items-center justify-between gap-2 px-4 py-2.5 border-b border-[var(--border)]">
        <h1 className="font-semibold text-sm">Magpie 配置</h1>
        <Button size="sm" onClick={onBack}>返回模型 API</Button>
      </div>
      <div ref={area} className="flex-1 min-h-0">
        {!ready && (
          <div className="p-5 space-y-3">
            <div role={error ? 'alert' : 'status'}>
              <Hint>{error || '正在连接 Magpie 网页…'}</Hint>
            </div>
            {error && (
              <Button size="sm" onClick={() => setAttempt((value) => value + 1)}>重试</Button>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
