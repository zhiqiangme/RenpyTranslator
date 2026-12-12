import * as React from 'react';
import * as DialogPrimitive from '@radix-ui/react-dialog';
import { AlertCircle, CheckCircle2, Copy, HelpCircle, ShieldAlert } from 'lucide-react';
import { Button, Checkbox } from '@/components/ui/primitives';
import { cn } from '@/lib/utils';

export interface NoticeModalSpec {
  mode: 'alert' | 'confirm';
  tone: 'info' | 'success' | 'error' | 'danger';
  title: string;
  body: string;
  tip?: string;
  confirmText?: string;
  cancelText?: string;
  secondaryAction?: React.ReactNode;
  showNeverAgain?: boolean;
  checkboxLabel?: string;
  checkboxDefaultChecked?: boolean;
  checkboxWarning?: string;
  onResolve: (action: 'confirm' | 'cancel' | 'secondary', extraChecked: boolean) => void;
}

export function NoticeDialog({
  spec,
}: {
  spec: NoticeModalSpec | null;
}) {
  const [extraChecked, setExtraChecked] = React.useState(false);
  const [copied, setCopied] = React.useState(false);

  React.useEffect(() => {
    if (spec) {
      setExtraChecked(Boolean(spec.checkboxDefaultChecked));
      setCopied(false);
    }
  }, [spec]);

  if (!spec) return null;

  const effectiveCheckboxLabel =
    spec.checkboxLabel ?? (spec.showNeverAgain ? '以后不再显示此成功提示' : undefined);

  const iconMap = {
    success: (
      <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full bg-[var(--success-subtle)] text-[var(--success)]">
        <CheckCircle2 className="h-5 w-5" />
      </div>
    ),
    error: (
      <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full bg-[var(--danger-subtle)] text-[var(--danger)]">
        <AlertCircle className="h-5 w-5" />
      </div>
    ),
    danger: (
      <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full bg-[var(--danger-subtle)] text-[var(--danger)]">
        <ShieldAlert className="h-5 w-5" />
      </div>
    ),
    info: (
      <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full bg-[var(--accent-subtle)] text-[var(--accent)]">
        <HelpCircle className="h-5 w-5" />
      </div>
    ),
  };

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(`${spec.title}\n${spec.body}`);
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch {
      // 忽略剪贴板权限异常
    }
  };

  return (
    <DialogPrimitive.Root
      open
      onOpenChange={(open) => {
        if (!open) spec.onResolve('cancel', extraChecked);
      }}
    >
      <DialogPrimitive.Portal>
        <DialogPrimitive.Overlay className="animate-dialog-overlay fixed inset-0 z-50 bg-black/50 backdrop-blur-[2px]" />
        <DialogPrimitive.Content
          style={{ boxShadow: 'var(--shadow-dialog)' }}
          className={cn(
            'animate-dialog-content fixed left-1/2 top-1/2 z-50 w-[440px] max-w-[calc(100vw-32px)] -translate-x-1/2 -translate-y-1/2',
            'rounded-2xl bg-[var(--surface)] border border-[var(--border-strong)] p-5 focus:outline-none'
          )}
        >
          <div className="flex items-start gap-3.5">
            {iconMap[spec.tone]}
            <div className="min-w-0 flex-1 pt-0.5">
              <DialogPrimitive.Title className="text-[15.5px] font-semibold text-[var(--text-primary)] leading-snug">
                {spec.title}
              </DialogPrimitive.Title>
              <DialogPrimitive.Description className="mt-2 text-[13px] text-[var(--text-secondary)] whitespace-pre-wrap break-words leading-relaxed selectable">
                {spec.body}
              </DialogPrimitive.Description>
            </div>
          </div>

          {spec.tip && (
            <div className="mt-4 rounded-xl bg-[var(--surface-sunken)] border border-[var(--border)] px-3.5 py-2.5 text-[12px] text-[var(--text-secondary)] leading-relaxed">
              {spec.tip}
            </div>
          )}

          {effectiveCheckboxLabel && (
            <div className="mt-4 space-y-2">
              <Checkbox
                checked={extraChecked}
                onCheckedChange={setExtraChecked}
                label={effectiveCheckboxLabel}
              />
              {extraChecked && spec.checkboxWarning && (
                <div className="rounded-lg bg-[var(--danger-subtle)] border border-[var(--danger-border)] px-3 py-2 text-[12px] text-[var(--danger)] leading-relaxed">
                  {spec.checkboxWarning}
                </div>
              )}
            </div>
          )}

          <div className="mt-5 flex items-center justify-between gap-2">
            <div>
              {spec.tone === 'error' && (
                <Button variant="ghost" size="sm" onClick={handleCopy}>
                  <Copy className="h-3.5 w-3.5" />
                  {copied ? '已复制' : '复制信息'}
                </Button>
              )}
            </div>
            <div className="flex items-center gap-2">
              {spec.mode === 'confirm' && (
                <Button onClick={() => spec.onResolve('cancel', false)}>
                  {spec.cancelText ?? '取消'}
                </Button>
              )}
              {spec.secondaryAction && (
                <Button onClick={() => spec.onResolve('secondary', extraChecked)}>
                  {spec.secondaryAction}
                </Button>
              )}
              <Button
                variant={spec.tone === 'danger' ? 'danger' : 'primary'}
                onClick={() => spec.onResolve('confirm', extraChecked)}
                autoFocus
              >
                {spec.confirmText ?? '确定'}
              </Button>
            </div>
          </div>
        </DialogPrimitive.Content>
      </DialogPrimitive.Portal>
    </DialogPrimitive.Root>
  );
}
