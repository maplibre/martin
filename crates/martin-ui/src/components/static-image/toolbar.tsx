import { Image as ImageIcon, Map as MapIcon, MousePointer2, Scan } from 'lucide-react';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import { cn } from '@/lib/utils';
import type { OverlayKind } from './model';
import { KINDS } from './overlays-panel';

/** What a click on the map does. */
export type Tool = 'select' | OverlayKind;

/** Keyboard shortcut of each tool, lower-case. */
export const TOOL_KEYS: Readonly<Record<string, Tool>> = {
  a: 'area',
  c: 'marker',
  l: 'line',
  v: 'select',
};

const SEGMENT =
  'flex h-7 items-center gap-1.5 rounded-md px-2 text-[11px] font-medium transition-colors outline-none focus-visible:ring-1 focus-visible:ring-editor-accent';

const TOOLS: readonly {
  tool: Tool;
  label: string;
  key: string;
  hint: string;
  icon: typeof Scan;
}[] = [
  {
    hint: 'Select, move and reshape overlays',
    icon: MousePointer2,
    key: 'V',
    label: 'Select',
    tool: 'select',
  },
  { ...KINDS.marker, hint: 'Click to place a circle', tool: 'marker' },
  { ...KINDS.line, hint: 'Click each point, double-click to finish', tool: 'line' },
  { ...KINDS.area, hint: 'Click each corner, click the first one to close', tool: 'area' },
];

/** Props of {@link DrawToolbar}. */
export interface DrawToolbarProps {
  tool: Tool;
  onTool: (tool: Tool) => void;
  /** Frames every overlay, or `undefined` when there are none. */
  onFit?: () => void;
}

/** Floating bar over the map that picks what a click does. */
export function DrawToolbar({ tool, onTool, onFit }: DrawToolbarProps) {
  return (
    <div className="bg-card/95 pointer-events-auto flex items-center gap-1 rounded-lg border p-0.5 shadow-sm backdrop-blur">
      <fieldset className="flex gap-0.5">
        <legend className="sr-only">Map tool</legend>
        {TOOLS.map(({ tool: t, label, icon: Icon, hint, key }) => (
          <Tooltip key={t}>
            <TooltipTrigger asChild>
              <button
                aria-pressed={tool === t}
                className={cn(
                  SEGMENT,
                  tool === t
                    ? 'bg-foreground text-background'
                    : 'text-muted-foreground hover:text-foreground',
                )}
                onClick={() => onTool(t)}
                type="button"
              >
                <Icon aria-hidden="true" className="size-3.5" />
                <span className="sr-only md:not-sr-only">{label}</span>
              </button>
            </TooltipTrigger>
            <TooltipContent>
              {hint} <kbd className="ml-1 font-mono opacity-70">{key}</kbd>
            </TooltipContent>
          </Tooltip>
        ))}
      </fieldset>
      <span aria-hidden="true" className="bg-border mx-0.5 h-4 w-px" />
      <Tooltip>
        <TooltipTrigger asChild>
          <button
            aria-disabled={!onFit}
            className={cn(
              SEGMENT,
              'text-muted-foreground',
              onFit ? 'hover:text-foreground' : 'cursor-default opacity-50',
            )}
            onClick={onFit}
            type="button"
          >
            <Scan aria-hidden="true" className="size-3.5" />
            <span className="sr-only md:not-sr-only">Fit all</span>
          </button>
        </TooltipTrigger>
        <TooltipContent>
          {onFit ? 'Fit the view to every overlay' : 'Nothing drawn to fit yet'}
        </TooltipContent>
      </Tooltip>
    </div>
  );
}

/** Props of {@link ViewSwitch}. */
export interface ViewSwitchProps {
  view: 'map' | 'render';
  onView: (view: 'map' | 'render') => void;
}

/** Switches the main area between the live map and Martin's render. */
export function ViewSwitch({ view, onView }: ViewSwitchProps) {
  const options = [
    { icon: MapIcon, label: 'Map', value: 'map' },
    { icon: ImageIcon, label: 'Result', value: 'render' },
  ] as const;
  return (
    <fieldset className="bg-card/95 pointer-events-auto flex gap-0.5 rounded-lg border p-0.5 shadow-sm backdrop-blur">
      <legend className="sr-only">View</legend>
      {options.map(({ icon: Icon, label, value }) => (
        <button
          aria-pressed={view === value}
          className={cn(
            SEGMENT,
            view === value
              ? 'bg-foreground text-background'
              : 'text-muted-foreground hover:text-foreground',
          )}
          key={value}
          onClick={() => onView(value)}
          type="button"
        >
          <Icon aria-hidden="true" className="size-3.5" />
          <span className="sr-only sm:not-sr-only">{label}</span>
        </button>
      ))}
    </fieldset>
  );
}
