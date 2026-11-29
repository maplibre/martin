import type { FeatureCollection } from 'geojson';
import { useEffect, useRef, useState } from 'react';

/** The latest image Martin rendered for the editor's request. */
export type RenderResult =
  | { status: 'idle' }
  | { status: 'rendering'; previous?: RenderedImage }
  | { status: 'done'; image: RenderedImage }
  | { status: 'failed'; message: string; previous?: RenderedImage };

/** One image Martin answered with. */
export interface RenderedImage {
  /** Object URL of the image, revoked when a newer one replaces it. */
  src: string;
  /** Encoded size in bytes. */
  bytes: number;
  /** Time from request to the last byte, in milliseconds. */
  ms: number;
  /** Request that produced it, to tell whether it is current. */
  key: string;
}

/** Waiting time after the last change before asking Martin, so dragging does not queue renders. */
const DEBOUNCE_MS = 450;

/** Renders `url` (with `body` as a `POST` when set) whenever either changes, keeping the previous image until the next arrives. */
export function useRender(url: string | null, body: FeatureCollection | null): RenderResult {
  const [result, setResult] = useState<RenderResult>({ status: 'idle' });
  /** Object URL of the image on screen, released when the editor closes. */
  const shown = useRef<string | null>(null);

  useEffect(
    () => () => {
      if (shown.current) URL.revokeObjectURL(shown.current);
    },
    [],
  );
  const payload = body ? JSON.stringify(body) : null;
  const key = `${url}\n${payload ?? ''}`;

  useEffect(() => {
    if (!url) return;
    const controller = new AbortController();
    const timer = setTimeout(async () => {
      setResult((r) => ({ previous: lastImage(r), status: 'rendering' }));
      const started = performance.now();
      try {
        const res = await fetch(url, {
          body: payload ?? undefined,
          headers: payload ? { 'Content-Type': 'application/json' } : undefined,
          method: payload ? 'POST' : 'GET',
          signal: controller.signal,
        });
        if (!res.ok) {
          const text = (await res.text()).trim();
          throw new Error(text || `${res.status} ${res.statusText}`);
        }
        const blob = await res.blob();
        const image = {
          bytes: blob.size,
          key,
          ms: Math.round(performance.now() - started),
          src: URL.createObjectURL(blob),
        };
        if (controller.signal.aborted) {
          URL.revokeObjectURL(image.src);
          return;
        }
        if (shown.current) URL.revokeObjectURL(shown.current);
        shown.current = image.src;
        setResult({ image, status: 'done' });
      } catch (e) {
        if (controller.signal.aborted) return;
        setResult((r) => ({
          message: e instanceof Error ? e.message : String(e),
          previous: lastImage(r),
          status: 'failed',
        }));
      }
    }, DEBOUNCE_MS);
    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [url, payload, key]);

  return result;
}

/** The image currently on screen for `result`, if any. */
export function lastImage(result: RenderResult): RenderedImage | undefined {
  switch (result.status) {
    case 'done':
      return result.image;
    case 'rendering':
    case 'failed':
      return result.previous;
    default:
      return undefined;
  }
}
