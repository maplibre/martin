import { useState } from 'react';
import type { Overlay } from './model';

/** Overlays plus their undo and redo stacks. */
export interface OverlayHistory {
  overlays: readonly Overlay[];
  /** Replaces the overlays; changes with the same `coalesce` key in a row are one undo step, e.g. while dragging. */
  set: (next: readonly Overlay[], coalesce?: string) => void;
  undo: () => void;
  redo: () => void;
  canUndo: boolean;
  canRedo: boolean;
}

interface State {
  past: (readonly Overlay[])[];
  present: readonly Overlay[];
  coalesce?: string;
  future: (readonly Overlay[])[];
}

/** Undoable overlay state, kept in memory only. */
export function useOverlayHistory(initial: readonly Overlay[] = []): OverlayHistory {
  const [state, setState] = useState<State>({ future: [], past: [], present: initial });
  return {
    canRedo: state.future.length > 0,
    canUndo: state.past.length > 0,
    overlays: state.present,
    redo: () =>
      setState((s) => {
        const [next, ...future] = s.future;
        if (!next) return s;
        return { future, past: [...s.past, s.present], present: next };
      }),
    set: (next, coalesce) =>
      setState((s) => {
        if (coalesce !== undefined && coalesce === s.coalesce) {
          return { ...s, future: [], present: next };
        }
        return { coalesce, future: [], past: [...s.past, s.present], present: next };
      }),
    undo: () =>
      setState((s) => {
        const prev = s.past.at(-1);
        if (!prev) return s;
        return { future: [s.present, ...s.future], past: s.past.slice(0, -1), present: prev };
      }),
  };
}
