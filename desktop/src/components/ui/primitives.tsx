import * as React from 'react';
import * as CheckboxPrimitive from '@radix-ui/react-checkbox';
import * as PopoverPrimitive from '@radix-ui/react-popover';
import * as SwitchPrimitive from '@radix-ui/react-switch';
import { Check, ChevronDown, Search } from 'lucide-react';
import { cn } from '@/lib/utils';

export interface ButtonProps extends React.ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: 'default' | 'primary' | 'danger' | 'ghost';
  size?: 'default' | 'sm' | 'icon';
}

export const Button = React.forwardRef<HTMLButtonElement, ButtonProps>(
  ({ className, variant = 'default', size = 'default', type = 'button', ...props }, ref) => {
    const variantStyles: Record<NonNullable<ButtonProps['variant']>, string> = {
      default:
        'bg-[var(--surface)] text-[var(--text-primary)] border border-[var(--border-strong)] hover:bg-[var(--hover)] hover:border-[var(--border-hover)] active:bg-[var(--active)]',
      primary:
        'bg-[var(--accent)] text-[var(--text-on-accent)] border border-transparent hover:bg-[var(--accent-hover)] active:bg-[var(--accent-pressed)] shadow-xs',
      danger:
        'bg-[var(--danger-subtle)] text-[var(--danger)] border border-[var(--danger-border)] hover:bg-[var(--danger)] hover:text-white active:bg-[var(--danger-hover)]',
      ghost:
        'bg-transparent text-[var(--text-secondary)] border border-transparent hover:bg-[var(--hover)] hover:text-[var(--text-primary)] active:bg-[var(--active)]',
    };
    const sizeStyles: Record<NonNullable<ButtonProps['size']>, string> = {
      default: 'h-[34px] px-3.5 text-[13px] rounded-lg',
      sm: 'h-[30px] px-2.5 text-[12.5px] rounded-md',
      icon: 'h-[30px] w-[30px] rounded-md p-0',
    };
    return (
      <button
        ref={ref}
        type={type}
        className={cn(
          'inline-flex items-center justify-center gap-1.5 font-medium transition-colors duration-150 whitespace-nowrap cursor-pointer',
          'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--accent)]/40',
          'disabled:opacity-45 disabled:pointer-events-none',
          variantStyles[variant],
          sizeStyles[size],
          className
        )}
        {...props}
      />
    );
  }
);
Button.displayName = 'Button';

export function Card({
  className,
  children,
}: {
  className?: string;
  children: React.ReactNode;
}) {
  return (
    <section
      className={cn(
        'rounded-xl bg-[var(--surface)] border border-[var(--border)] p-5 transition-colors duration-150',
        className
      )}
    >
      {children}
    </section>
  );
}

export function PageHeader({
  title,
  subtitle,
  action,
}: {
  title: string;
  subtitle: string;
  action?: React.ReactNode;
}) {
  return (
    <header className="flex items-start justify-between gap-4 pb-1">
      <div>
        <h1 className="text-[20px] font-semibold tracking-tight text-[var(--text-primary)] leading-snug">
          {title}
        </h1>
        <p className="mt-1 text-[13px] text-[var(--text-secondary)]">{subtitle}</p>
      </div>
      {action}
    </header>
  );
}

export function SectionTitle({
  children,
  className,
}: {
  children: React.ReactNode;
  className?: string;
}) {
  return (
    <h2
      className={cn(
        'text-[14px] font-semibold text-[var(--text-primary)] mb-3.5 tracking-tight',
        className
      )}
    >
      {children}
    </h2>
  );
}

export function FieldLabel({
  htmlFor,
  children,
  className,
}: {
  htmlFor?: string;
  children: React.ReactNode;
  className?: string;
}) {
  return (
    <label
      htmlFor={htmlFor}
      className={cn(
        'block text-[12.5px] font-medium text-[var(--text-secondary)] mb-1.5',
        className
      )}
    >
      {children}
    </label>
  );
}

export function Hint({
  children,
  className,
}: {
  children: React.ReactNode;
  className?: string;
}) {
  return (
    <p className={cn('text-[12px] text-[var(--text-muted)] leading-relaxed', className)}>
      {children}
    </p>
  );
}

export const Input = React.forwardRef<
  HTMLInputElement,
  React.InputHTMLAttributes<HTMLInputElement>
>(({ className, ...props }, ref) => (
  <input
    ref={ref}
    className={cn(
      'h-[34px] w-full rounded-lg bg-[var(--surface-sunken)] border border-[var(--border-strong)] px-3 text-[13px] text-[var(--text-primary)]',
      'placeholder:text-[var(--text-muted)] transition-colors duration-150',
      'hover:border-[var(--border-hover)] focus:outline-none focus:border-[var(--accent)] focus:ring-2 focus:ring-[var(--accent)]/20',
      'disabled:opacity-50 disabled:cursor-not-allowed',
      className
    )}
    {...props}
  />
));
Input.displayName = 'Input';

export const Textarea = React.forwardRef<
  HTMLTextAreaElement,
  React.TextareaHTMLAttributes<HTMLTextAreaElement>
>(({ className, ...props }, ref) => (
  <textarea
    ref={ref}
    className={cn(
      'w-full rounded-lg bg-[var(--surface-sunken)] border border-[var(--border-strong)] px-3 py-2.5 text-[13px] text-[var(--text-primary)] leading-relaxed',
      'placeholder:text-[var(--text-muted)] transition-colors duration-150 resize-y',
      'hover:border-[var(--border-hover)] focus:outline-none focus:border-[var(--accent)] focus:ring-2 focus:ring-[var(--accent)]/20',
      'disabled:opacity-50 disabled:cursor-not-allowed',
      className
    )}
    {...props}
  />
));
Textarea.displayName = 'Textarea';

export function Checkbox({
  id,
  checked,
  onCheckedChange,
  label,
  disabled,
  className,
}: {
  id?: string;
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  label: string;
  disabled?: boolean;
  className?: string;
}) {
  const autoId = React.useId();
  const fieldId = id ?? autoId;
  return (
    <div className={cn('inline-flex items-center gap-2.5', className)}>
      <CheckboxPrimitive.Root
        id={fieldId}
        checked={checked}
        disabled={disabled}
        onCheckedChange={(state) => onCheckedChange(state === true)}
        className={cn(
          'flex h-[17px] w-[17px] shrink-0 items-center justify-center rounded-[5px] border transition-colors duration-150 cursor-pointer',
          checked
            ? 'bg-[var(--accent)] border-[var(--accent)] text-white'
            : 'bg-[var(--surface-sunken)] border-[var(--border-strong)] hover:border-[var(--border-hover)]',
          'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--accent)]/40',
          'disabled:opacity-50 disabled:cursor-not-allowed'
        )}
      >
        <CheckboxPrimitive.Indicator>
          <Check className="h-3 w-3 stroke-[2.75]" />
        </CheckboxPrimitive.Indicator>
      </CheckboxPrimitive.Root>
      <label
        htmlFor={fieldId}
        className={cn(
          'text-[13px] text-[var(--text-primary)] cursor-pointer select-none',
          disabled && 'opacity-50 cursor-not-allowed'
        )}
      >
        {label}
      </label>
    </div>
  );
}

export function SwitchRow({
  checked,
  onCheckedChange,
  title,
  description,
  disabled,
}: {
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  title: string;
  description?: string;
  disabled?: boolean;
}) {
  const id = React.useId();
  return (
    <div className="flex items-center justify-between gap-4 py-1.5">
      <div className="min-w-0">
        <label
          htmlFor={id}
          className={cn(
            'block text-[13px] font-medium text-[var(--text-primary)] cursor-pointer',
            disabled && 'opacity-50 cursor-not-allowed'
          )}
        >
          {title}
        </label>
        {description && (
          <p className="text-[12px] text-[var(--text-muted)] mt-0.5">{description}</p>
        )}
      </div>
      <SwitchPrimitive.Root
        id={id}
        checked={checked}
        disabled={disabled}
        onCheckedChange={onCheckedChange}
        className={cn(
          'relative inline-flex h-[22px] w-[40px] shrink-0 items-center rounded-full border border-transparent transition-colors duration-150 cursor-pointer',
          checked ? 'bg-[var(--accent)]' : 'bg-[var(--border-strong)]',
          'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--accent)]/40',
          'disabled:opacity-50 disabled:cursor-not-allowed'
        )}
      >
        <SwitchPrimitive.Thumb
          className={cn(
            'block h-[16px] w-[16px] rounded-full bg-white shadow-xs transition-transform duration-150',
            checked ? 'translate-x-[20px]' : 'translate-x-[2px]'
          )}
        />
      </SwitchPrimitive.Root>
    </div>
  );
}

export function Badge({
  children,
  tone = 'neutral',
  className,
}: {
  children: React.ReactNode;
  tone?: 'neutral' | 'accent' | 'success' | 'warning' | 'danger';
  className?: string;
}) {
  const styles = {
    neutral: 'bg-[var(--surface-sunken)] text-[var(--text-secondary)] border-[var(--border)]',
    accent: 'bg-[var(--accent-subtle)] text-[var(--accent)] border-[var(--accent-border)]',
    success: 'bg-[var(--success-subtle)] text-[var(--success)] border-transparent',
    warning: 'bg-[var(--warning-subtle)] text-[var(--warning)] border-transparent',
    danger: 'bg-[var(--danger-subtle)] text-[var(--danger)] border-[var(--danger-border)]',
  };
  return (
    <span
      className={cn(
        'inline-flex items-center gap-1 rounded-md border px-2 py-0.5 text-[11.5px] font-medium whitespace-nowrap',
        styles[tone],
        className
      )}
    >
      {children}
    </span>
  );
}

export interface SelectOption {
  value: string;
  label: string;
  badge?: string;
  description?: string;
}

/** 精致风格固定下拉选择框，支持搜索过滤。 */
export function SelectDropdown({
  value,
  options,
  onChange,
  placeholder = '请选择…',
  searchable = false,
  searchPlaceholder = '搜索选项…',
  disabled = false,
  className,
}: {
  value: string;
  options: SelectOption[];
  onChange: (value: string) => void;
  placeholder?: string;
  searchable?: boolean;
  searchPlaceholder?: string;
  disabled?: boolean;
  className?: string;
}) {
  const [open, setOpen] = React.useState(false);
  const [query, setQuery] = React.useState('');

  const selected = options.find((o) => o.value === value);
  const filtered = React.useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return options;
    return options.filter(
      (o) =>
        o.label.toLowerCase().includes(q) ||
        o.value.toLowerCase().includes(q) ||
        (o.badge && o.badge.toLowerCase().includes(q))
    );
  }, [options, query]);

  React.useEffect(() => {
    if (disabled && open) {
      setOpen(false);
    }
  }, [disabled, open]);

  return (
    <PopoverPrimitive.Root
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        if (!next) setQuery('');
      }}
    >
      <PopoverPrimitive.Trigger asChild disabled={disabled}>
        <button
          type="button"
          className={cn(
            'h-[34px] w-full inline-flex items-center justify-between gap-2 rounded-lg bg-[var(--surface-sunken)] border border-[var(--border-strong)] px-3 text-[13px] text-left transition-colors duration-150 cursor-pointer',
            'hover:border-[var(--border-hover)] focus:outline-none focus:border-[var(--accent)] focus:ring-2 focus:ring-[var(--accent)]/20',
            'disabled:opacity-50 disabled:cursor-not-allowed',
            className
          )}
        >
          <span
            className={cn(
              'truncate',
              selected ? 'text-[var(--text-primary)]' : 'text-[var(--text-muted)]'
            )}
            title={selected?.label}
          >
            {selected ? selected.label : placeholder}
          </span>
          <ChevronDown
            className={cn(
              'h-3.5 w-3.5 shrink-0 text-[var(--text-muted)] transition-transform duration-150',
              open && 'rotate-180'
            )}
          />
        </button>
      </PopoverPrimitive.Trigger>
      <PopoverPrimitive.Portal>
        <PopoverPrimitive.Content
          align="start"
          sideOffset={6}
          collisionPadding={8}
          style={{
            width: 'var(--radix-popover-trigger-width)',
            boxShadow: 'var(--shadow-popover)',
          }}
          className="z-50 rounded-xl bg-[var(--surface)] border border-[var(--border-strong)] p-1.5 text-[var(--text-primary)]"
        >
          {searchable && (
            <div className="relative mb-1.5 px-1 pt-0.5">
              <Search className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 h-3.5 w-3.5 text-[var(--text-muted)]" />
              <input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={searchPlaceholder}
                autoFocus
                className="h-[30px] w-full rounded-md bg-[var(--surface-sunken)] border border-[var(--border)] pl-8 pr-2.5 text-[12.5px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none focus:border-[var(--accent)]"
              />
            </div>
          )}
          <div className="max-h-[260px] overflow-y-auto space-y-0.5">
            {filtered.length === 0 ? (
              <div className="px-3 py-4 text-center text-[12.5px] text-[var(--text-muted)]">
                无匹配项
              </div>
            ) : (
              filtered.map((opt) => {
                const active = opt.value === value;
                return (
                  <button
                    key={opt.value}
                    type="button"
                    onClick={() => {
                      onChange(opt.value);
                      setOpen(false);
                    }}
                    className={cn(
                      'w-full flex items-center justify-between gap-2 rounded-lg px-2.5 py-2 text-left text-[13px] transition-colors cursor-pointer',
                      active
                        ? 'bg-[var(--accent-subtle)] text-[var(--accent)] font-medium'
                        : 'text-[var(--text-primary)] hover:bg-[var(--hover)]'
                    )}
                  >
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-2">
                        <span className="truncate">{opt.label}</span>
                        {opt.badge && <Badge tone="accent">{opt.badge}</Badge>}
                      </div>
                      {opt.description && (
                        <div className="text-[11.5px] text-[var(--text-muted)] truncate mt-0.5">
                          {opt.description}
                        </div>
                      )}
                    </div>
                    {active && <Check className="h-3.5 w-3.5 shrink-0" />}
                  </button>
                );
              })
            )}
          </div>
        </PopoverPrimitive.Content>
      </PopoverPrimitive.Portal>
    </PopoverPrimitive.Root>
  );
}

/** 可自由输入 + 下拉候选 + 关键字过滤组合框（适用于游戏历史目录与模型名称）。 */
export function EditableCombobox({
  value,
  onChange,
  options,
  placeholder,
  disabled,
  className,
  forceOpenToken,
  emptyHint = '暂无候选项，可直接输入',
}: {
  value: string;
  onChange: (value: string) => void;
  options: SelectOption[];
  placeholder?: string;
  disabled?: boolean;
  className?: string;
  forceOpenToken?: number;
  emptyHint?: string;
}) {
  const [open, setOpen] = React.useState(false);
  const [filterText, setFilterText] = React.useState('');
  const anchorRef = React.useRef<HTMLDivElement>(null);

  React.useEffect(() => {
    if (forceOpenToken && forceOpenToken > 0 && !disabled) {
      setOpen(true);
      setFilterText('');
    }
  }, [forceOpenToken, disabled]);

  React.useEffect(() => {
    if (disabled && open) {
      setOpen(false);
    }
  }, [disabled, open]);

  const filtered = React.useMemo(() => {
    const q = filterText.trim().toLowerCase();
    if (!q) return options;
    return options.filter(
      (o) =>
        o.value.toLowerCase().includes(q) ||
        o.label.toLowerCase().includes(q) ||
        (o.badge && o.badge.toLowerCase().includes(q))
    );
  }, [options, filterText]);

  return (
    <PopoverPrimitive.Root
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        if (!next) setFilterText('');
      }}
    >
      {/*
        不能在同一个 Popover.Root 下同时使用 Popover.Anchor 和 Popover.Trigger：
        @radix-ui/react-popover 1.3 + @radix-ui/react-popper 1.4 首次渲染时 hasCustomAnchor 为 false，
        Trigger 会挂载临时 PopperAnchor 覆盖掉 Anchor 的引用并在下一帧卸载，导致浮层锚点永久指向已卸载节点、弹出到左上角 (0, 0)。
        这里仅使用单个 Popover.Anchor 包裹整个组合框，展开按钮用普通受控按钮实现，并在 onInteractOutside 中忽略锚点内部点击。
      */}
      <PopoverPrimitive.Anchor
        ref={anchorRef}
        className={cn('relative flex items-center w-full', className)}
      >
        <input
          value={value}
          disabled={disabled}
          placeholder={placeholder}
          onChange={(e) => onChange(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'ArrowDown' && !open && !disabled) {
              e.preventDefault();
              setOpen(true);
            }
          }}
          className={cn(
            'h-[34px] w-full rounded-lg bg-[var(--surface-sunken)] border border-[var(--border-strong)] pl-3 pr-9 text-[13px] text-[var(--text-primary)]',
            'placeholder:text-[var(--text-muted)] transition-colors duration-150',
            'hover:border-[var(--border-hover)] focus:outline-none focus:border-[var(--accent)] focus:ring-2 focus:ring-[var(--accent)]/20',
            'disabled:opacity-50 disabled:cursor-not-allowed'
          )}
        />
        <button
          type="button"
          disabled={disabled}
          aria-label="展开候选列表"
          aria-haspopup="listbox"
          aria-expanded={open}
          onClick={() => setOpen((prev) => !prev)}
          className="absolute right-1 top-1/2 -translate-y-1/2 h-[26px] w-[26px] inline-flex items-center justify-center rounded-md text-[var(--text-muted)] hover:bg-[var(--hover)] hover:text-[var(--text-primary)] transition-colors cursor-pointer disabled:pointer-events-none"
        >
          <ChevronDown
            className={cn(
              'h-3.5 w-3.5 transition-transform duration-150',
              open && 'rotate-180'
            )}
          />
        </button>
      </PopoverPrimitive.Anchor>
      <PopoverPrimitive.Portal>
        <PopoverPrimitive.Content
          align="start"
          sideOffset={6}
          collisionPadding={8}
          onOpenAutoFocus={(e) => e.preventDefault()}
          onCloseAutoFocus={(e) => e.preventDefault()}
          onInteractOutside={(e) => {
            // 点击输入框或展开按钮本身时阻止外层 DismissableLayer 抢先关闭，避免按钮切换出现“关后立刻重开”。
            if (e.target instanceof Node && anchorRef.current?.contains(e.target)) {
              e.preventDefault();
            }
          }}
          style={{
            width: 'var(--radix-popover-trigger-width)',
            minWidth: '240px',
            boxShadow: 'var(--shadow-popover)',
          }}
          className="z-50 rounded-xl bg-[var(--surface)] border border-[var(--border-strong)] p-1.5 text-[var(--text-primary)]"
        >
          {options.length > 6 && (
            <div className="relative mb-1.5 px-1 pt-0.5">
              <Search className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 h-3.5 w-3.5 text-[var(--text-muted)]" />
              <input
                value={filterText}
                onChange={(e) => setFilterText(e.target.value)}
                placeholder="过滤候选项…"
                className="h-[30px] w-full rounded-md bg-[var(--surface-sunken)] border border-[var(--border)] pl-8 pr-2.5 text-[12.5px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none focus:border-[var(--accent)]"
              />
            </div>
          )}
          <div className="max-h-[260px] overflow-y-auto space-y-0.5">
            {filtered.length === 0 ? (
              <div className="px-3 py-4 text-center text-[12.5px] text-[var(--text-muted)]">
                {options.length === 0 ? emptyHint : '无匹配项'}
              </div>
            ) : (
              filtered.map((opt) => {
                const active = opt.value === value;
                return (
                  <button
                    key={opt.value}
                    type="button"
                    onClick={() => {
                      onChange(opt.value);
                      setOpen(false);
                    }}
                    className={cn(
                      'w-full flex items-center justify-between gap-2 rounded-lg px-2.5 py-2 text-left text-[13px] transition-colors cursor-pointer',
                      active
                        ? 'bg-[var(--accent-subtle)] text-[var(--accent)] font-medium'
                        : 'text-[var(--text-primary)] hover:bg-[var(--hover)]'
                    )}
                  >
                    <div className="min-w-0 flex items-center gap-2 flex-1">
                      <span className="truncate" title={opt.value}>
                        {opt.label}
                      </span>
                      {opt.badge && <Badge tone="accent">{opt.badge}</Badge>}
                    </div>
                    {active && <Check className="h-3.5 w-3.5 shrink-0" />}
                  </button>
                );
              })
            )}
          </div>
        </PopoverPrimitive.Content>
      </PopoverPrimitive.Portal>
    </PopoverPrimitive.Root>
  );
}
