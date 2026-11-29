import type { Rect } from './model';

/** Props of {@link FrameMask}. */
export interface FrameMaskProps {
  /** Where the image's edges are on the map. */
  frame: Rect;
  /** Text under the frame, such as the output size. */
  label: string;
}

/** Dims the map outside the area the image will show, and names the output size under it. */
export function FrameMask({ frame, label }: FrameMaskProps) {
  return (
    <div aria-hidden="true" className="pointer-events-none absolute inset-0 z-10 overflow-hidden">
      <div
        className="absolute rounded-[2px] shadow-[0_0_0_100vmax_rgba(12,12,28,0.42)] outline outline-white/80"
        style={{ height: frame.height, left: frame.left, top: frame.top, width: frame.width }}
      >
        <span className="absolute top-full left-0 mt-2 rounded bg-black/55 px-1.5 py-0.5 font-mono text-[11px] text-white tabular-nums backdrop-blur-sm">
          {label}
        </span>
      </div>
    </div>
  );
}
