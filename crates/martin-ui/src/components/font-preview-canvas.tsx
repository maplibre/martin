import { useTheme } from 'next-themes';
import { useEffect, useRef, useState } from 'react';
import { Skeleton } from '@/components/ui/skeleton';
import { buildMartinUrl } from '@/lib/api';
import { BORDER, type Glyph, parseGlyphs } from '@/lib/glyphs';

const PREVIEW = 'The quick brown fox jumps over the lazy dog';
function render(canvas: HTMLCanvasElement, glyphs: Map<number, Glyph>) {
  const ctx = canvas.getContext('2d');
  if (!ctx) return;
  const s = 22 / 24;
  const dpr = devicePixelRatio || 1;
  const w = canvas.clientWidth;
  const advanceOf = (c: string) => (glyphs.get(c.charCodeAt(0))?.advance ?? 8) * s;

  // Vertical extent of the text, so every line shares the same box
  let minY = Number.POSITIVE_INFINITY;
  let maxY = Number.NEGATIVE_INFINITY;
  for (const c of PREVIEW) {
    const g = glyphs.get(c.charCodeAt(0));
    if (!g?.width) continue;
    const y = (-g.top - BORDER) * s;
    minY = Math.min(minY, y);
    maxY = Math.max(maxY, y + (g.height + 2 * BORDER) * s);
  }
  if (!Number.isFinite(minY)) return;
  const lineHeight = Math.ceil(maxY - minY) + 6;

  // Greedy word wrap so the specimen never gets cut mid-word
  const lines: string[] = [];
  let line = '';
  for (const word of PREVIEW.split(' ')) {
    const candidate = line ? `${line} ${word}` : word;
    const width = [...candidate].reduce((sum, c) => sum + advanceOf(c), 0);
    if (line && width > w - 8) {
      lines.push(line);
      line = word;
    } else {
      line = candidate;
    }
  }
  if (line) lines.push(line);

  const h = lines.length * lineHeight + 4;
  canvas.style.height = `${h}px`;
  canvas.width = w * dpr;
  canvas.height = h * dpr;
  ctx.scale(dpr, dpr);

  const tmp = document.createElement('canvas');
  const tc = tmp.getContext('2d');
  if (!tc) return;

  lines.forEach((text, i) => {
    const oy = i * lineHeight + 2 - minY + 3;
    let x = 4;
    for (const c of text) {
      const g = glyphs.get(c.charCodeAt(0));
      if (!g) {
        x += 8 * s;
        continue;
      }
      if (g.width > 0 && g.height > 0) {
        const bw = g.width + 6;
        const bh = g.height + 6;
        const id = ctx.createImageData(bw, bh);
        for (let k = 0; k < g.bitmap.length; k++) {
          const a = Math.max(0, Math.min(255, ((g.bitmap[k] - 172) / 40) * 255));
          id.data.set([0, 0, 0, a], k * 4);
        }
        tmp.width = bw;
        tmp.height = bh;
        tc.putImageData(id, 0, 0);
        ctx.drawImage(tmp, x + (g.left - BORDER) * s, oy + (-g.top - BORDER) * s, bw * s, bh * s);
      }
      x += g.advance * s;
    }
  });

  // Tint the glyph coverage with the current text colour so it follows the theme
  ctx.globalCompositeOperation = 'source-in';
  ctx.fillStyle = getComputedStyle(canvas).color;
  ctx.fillRect(0, 0, w, h);
  ctx.globalCompositeOperation = 'source-over';
}

export function FontPreviewCanvas({ fontName }: { fontName: string }) {
  const ref = useRef<HTMLCanvasElement>(null);
  const [result, setResult] = useState<{
    fontName: string;
    glyphs: Map<number, Glyph> | null;
    error: boolean;
  }>();
  const { resolvedTheme } = useTheme();
  const current = result?.fontName === fontName ? result : undefined;
  const glyphs = current?.glyphs ?? null;
  const error = current?.error ?? false;

  useEffect(() => {
    let cancelled = false;
    fetch(buildMartinUrl(`/font/${fontName}/0-255`))
      .then((r) => {
        if (!r.ok) throw r;
        return r.arrayBuffer();
      })
      .then((buf) => {
        if (!cancelled) setResult({ error: false, fontName, glyphs: parseGlyphs(buf) });
      })
      .catch(() => {
        if (!cancelled) setResult({ error: true, fontName, glyphs: null });
      });
    return () => {
      cancelled = true;
    };
  }, [fontName]);

  // biome-ignore lint/correctness/useExhaustiveDependencies: redraw on theme change because the text colour is read from the canvas
  useEffect(() => {
    if (!glyphs || !ref.current) return;
    const canvas = ref.current;
    render(canvas, glyphs);
    const obs = new ResizeObserver(() => render(canvas, glyphs));
    obs.observe(canvas);
    return () => obs.disconnect();
  }, [glyphs, resolvedTheme]);

  if (error) return <p className="text-muted-foreground text-sm italic">Preview unavailable</p>;
  if (!glyphs) return <Skeleton className="h-14 w-full" />;
  return (
    <canvas
      aria-label={`Preview of ${fontName}`}
      className="block h-14 w-full"
      ref={ref}
      role="img"
    />
  );
}
