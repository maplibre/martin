import type { ReactNode } from 'react';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import { cn } from '@/lib/utils';

/** One choice of a {@link Segmented}. */
export interface SegmentedChoice<T extends string> {
  value: T;
  label: ReactNode;
  /** Tooltip and accessible name when the label is not plain text. */
  title?: string;
}

/** Props of {@link Segmented}. */
export interface SegmentedProps<T extends string> {
  /** Accessible name of the group. */
  label: string;
  choices: readonly SegmentedChoice<T>[];
  value: T;
  onChange: (value: T) => void;
  className?: string;
}

/** A compact single-choice group for the sidebar, sized like the editor's text inputs. */
export function Segmented<T extends string>({
  label,
  choices,
  value,
  onChange,
  className,
}: SegmentedProps<T>) {
  return (
    <fieldset className={cn('bg-muted m-0 flex h-8 min-w-0 gap-0.5 rounded-md p-0.5', className)}>
      <legend className="sr-only">{label}</legend>
      {choices.map((c) => (
        <button
          aria-label={c.title}
          aria-pressed={c.value === value}
          className={cn(
            'focus-visible:ring-editor-accent flex min-w-0 flex-1 items-center justify-center gap-1 rounded px-2 text-xs font-medium whitespace-nowrap transition-colors outline-none focus-visible:ring-1',
            c.value === value
              ? 'bg-card text-foreground shadow-sm'
              : 'text-muted-foreground hover:text-foreground',
          )}
          key={c.value}
          onClick={() => onChange(c.value)}
          title={c.title}
          type="button"
        >
          {c.label}
        </button>
      ))}
    </fieldset>
  );
}

/** Props of {@link Row}. */
export interface RowProps {
  label: string;
  /** Plain-language explanation shown in a tooltip on the label. */
  hint?: string;
  children: ReactNode;
}

/** A label and a control that runs to the panel's edge, in a `96px / control` grid. */
export function Row({ label, hint, children }: RowProps) {
  const text = (
    <span className="text-foreground min-w-0 truncate text-xs" title={hint ? undefined : label}>
      {label}
    </span>
  );
  return (
    <div className="grid grid-cols-[96px_minmax(0,1fr)] items-center gap-2">
      {hint ? (
        <Tooltip>
          <TooltipTrigger asChild>{text}</TooltipTrigger>
          <TooltipContent className="max-w-72 text-xs" side="left">
            {hint}
          </TooltipContent>
        </Tooltip>
      ) : (
        text
      )}
      <div className="min-w-0">{children}</div>
    </div>
  );
}
