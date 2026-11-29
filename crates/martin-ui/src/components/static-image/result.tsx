import { TriangleAlert } from 'lucide-react';
import { useState } from 'react';
import { LoadingSpinner } from '@/components/loading/loading-spinner';
import { cn } from '@/lib/utils';
import type { ImageSize } from './model';
import { lastImage, type RenderResult } from './use-render';

/** `1234` as `1.2 KB`. */
export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(bytes < 10 * 1024 ? 1 : 0)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

/** `830` as `830 ms`, `1074` as `1.07 s`. */
export function formatMs(ms: number): string {
  return ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(2)} s`;
}

type Tone = 'current' | 'stale' | 'busy' | 'error';

function tone(result: RenderResult, current: boolean): Tone {
  if (result.status === 'failed') return 'error';
  if (result.status === 'done') return current ? 'current' : 'stale';
  return 'busy';
}

const DOT: Record<Tone, string> = {
  busy: 'bg-editor-accent animate-pulse',
  current: 'bg-success',
  error: 'bg-destructive',
  stale: 'bg-amber-500',
};

const WORD: Record<Tone, string> = {
  busy: 'Updating',
  current: 'Up to date',
  error: 'Failed',
  stale: 'Outdated',
};

/** Props of {@link RenderStatus}. */
export interface RenderStatusProps {
  result: RenderResult;
  /** Whether the shown image matches the current settings. */
  current: boolean;
  /** Shows or hides the image in the main area, from the thumbnail. */
  onToggleView: () => void;
  /** Whether the main area shows the image. */
  showingImage: boolean;
  size: ImageSize;
}

/** One row about the latest server image: a thumbnail, its state, and its size and time. */
export function RenderStatus({
  result,
  current,
  onToggleView,
  showingImage,
  size,
}: RenderStatusProps) {
  const image = lastImage(result);
  const t = tone(result, current);
  return (
    <div className="flex items-center gap-3 px-3 py-2.5">
      <button
        aria-label={showingImage ? 'Back to the map' : 'Show the image full size'}
        aria-pressed={showingImage}
        className={cn(
          'bg-sunken focus-visible:ring-editor-accent relative h-12 shrink-0 overflow-hidden rounded outline-none focus-visible:ring-2',
          showingImage && 'ring-editor-accent ring-2',
        )}
        onClick={onToggleView}
        style={{ aspectRatio: `${size.width} / ${size.height}`, maxWidth: 96 }}
        type="button"
      >
        {image ? <img alt="" className="size-full object-cover" src={image.src} /> : null}
        {!image && t === 'busy' ? (
          <span className="absolute inset-0 flex items-center justify-center">
            <LoadingSpinner />
          </span>
        ) : null}
      </button>
      <div className="min-w-0 flex-1 space-y-0.5" role="status">
        <p className="flex items-center gap-1.5 text-xs font-medium">
          <span aria-hidden="true" className={cn('size-1.5 shrink-0 rounded-full', DOT[t])} />
          {WORD[t]}
        </p>
        {result.status === 'failed' ? (
          <p className="text-destructive flex min-w-0 items-start gap-1 text-[11px]" role="alert">
            <TriangleAlert aria-hidden="true" className="mt-px size-3 shrink-0" />
            <span className="line-clamp-2 min-w-0 wrap-break-word" title={result.message}>
              {result.message}
            </span>
          </p>
        ) : image ? (
          <p className="text-muted-foreground font-mono text-[11px] tabular-nums">
            {formatBytes(image.bytes)} · {formatMs(image.ms)}
          </p>
        ) : (
          <p className="text-muted-foreground text-[11px]">Waiting for the server</p>
        )}
      </div>
    </div>
  );
}

/** Props of {@link ResultView}. */
export interface ResultViewProps {
  result: RenderResult;
  size: ImageSize;
}

/** The latest server image filling the main area, fitted or at its own pixel size. */
export function ResultView({ result, size }: ResultViewProps) {
  const image = lastImage(result);
  const [actual, setActual] = useState(false);
  /** CSS size at which one image pixel is one screen pixel. */
  const dpr = window.devicePixelRatio || 1;
  const actualWidth = (size.width * size.scale) / dpr;
  const actualHeight = (size.height * size.scale) / dpr;
  const [shown, setShown] = useState<number | null>(null);
  return (
    <div className="bg-sunken absolute inset-0 z-20 flex flex-col">
      <div
        className={cn(
          'flex min-h-0 flex-1 p-12',
          actual ? 'overflow-auto' : 'items-center justify-center',
        )}
      >
        {image ? (
          <img
            alt="What Martin renders for the current settings"
            className={cn(
              'shadow-[0_8px_30px_rgba(0,0,0,0.18)] transition-opacity',
              actual ? 'm-auto max-w-none' : 'max-h-full max-w-full object-contain',
              result.status === 'rendering' && 'opacity-70',
            )}
            onLoad={(e) => setShown(e.currentTarget.clientWidth / actualWidth)}
            ref={(el) => {
              if (el?.complete) setShown(el.clientWidth / actualWidth);
            }}
            src={image.src}
            style={actual ? { height: actualHeight, width: actualWidth } : { width: actualWidth }}
          />
        ) : (
          <div className="m-auto">
            <LoadingSpinner />
          </div>
        )}
      </div>
      {image ? (
        <div className="bg-card/95 absolute bottom-4 left-1/2 flex -translate-x-1/2 items-center gap-3 rounded-full border py-1 pr-1 pl-3 text-xs shadow-sm backdrop-blur">
          <span className="font-mono tabular-nums">
            {size.width} × {size.height}
            {size.scale > 1 ? ` @${size.scale}x` : ''} · {formatBytes(image.bytes)}
            {!actual && shown !== null && shown < 0.995
              ? ` · shown at ${Math.round(shown * 100)}%`
              : ''}
          </span>
          <button
            aria-pressed={actual}
            className="hover:bg-muted focus-visible:ring-editor-accent rounded-full border px-2.5 py-0.5 outline-none focus-visible:ring-1"
            onClick={() => setActual((a) => !a)}
            type="button"
          >
            {actual ? 'Fit' : 'Actual size'}
          </button>
        </div>
      ) : null}
    </div>
  );
}
