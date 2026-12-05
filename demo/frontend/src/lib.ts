import { useEffect, useState, useSyncExternalStore } from 'react';

/** Where Martin is mounted. nginx proxies it in production, Vite in development. */
export const TILES_URL = new URL(import.meta.env.VITE_TILES_PATH ?? '/tiles', window.location.href)
  .toString()
  .replace(/\/$/, '');

/** Martin's own web UI: the catalog with previews of every source, style, font and sprite. */
export const WEB_UI = `${TILES_URL}/`;

export type Theme = 'light' | 'dark';
const THEME_KEY = 'martin-demo-theme';

function systemTheme(): Theme {
  return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
}

function storedTheme(): Theme | null {
  const t = localStorage.getItem(THEME_KEY);
  return t === 'light' || t === 'dark' ? t : null;
}

/** The page theme: the stored choice, else the system's. Sets `data-theme` on <html>. */
export function useTheme(): [Theme, () => void] {
  const [theme, setTheme] = useState<Theme>(() => storedTheme() ?? systemTheme());

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
  }, [theme]);

  useEffect(() => {
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    const onChange = () => {
      if (!storedTheme()) setTheme(systemTheme());
    };
    mq.addEventListener('change', onChange);
    return () => mq.removeEventListener('change', onChange);
  }, []);

  const toggle = () => {
    const next = theme === 'dark' ? 'light' : 'dark';
    localStorage.setItem(THEME_KEY, next);
    setTheme(next);
  };
  return [theme, toggle];
}

function subscribeMedia(query: string) {
  return (cb: () => void) => {
    const mq = window.matchMedia(query);
    mq.addEventListener('change', cb);
    return () => mq.removeEventListener('change', cb);
  };
}

export function useMedia(query: string): boolean {
  return useSyncExternalStore(subscribeMedia(query), () => window.matchMedia(query).matches);
}

/**
 * Up to `classes - 1` breaks splitting the values into classes of about equal size,
 * rounded to two significant digits and strictly increasing.
 */
export function quantileBreaks(values: number[], classes: number): number[] {
  const sorted = values.filter((v) => v > 0).sort((a, b) => a - b);
  if (sorted.length === 0) return [];
  const top = sorted.at(-1) ?? 0;
  const breaks: number[] = [];
  for (let i = 1; i < classes; i++) {
    const v = sorted[Math.min(sorted.length - 1, Math.floor((i * sorted.length) / classes))];
    const nice = roundNice(v);
    if (nice > (breaks.at(-1) ?? 0) && nice <= top) breaks.push(nice);
  }
  return breaks;
}

function roundNice(v: number): number {
  if (v < 10) return Math.max(1, Math.round(v));
  const p = 10 ** (Math.floor(Math.log10(v)) - 1);
  return Math.round(v / p) * p;
}

export interface TileStats {
  count: number;
  median: number | null;
}

/** Counts the taxi tiles the browser fetched from Martin and their median time, from Resource Timing. */
export function useTileStats(pathPart: string): TileStats {
  const [stats, setStats] = useState<TileStats>({ count: 0, median: null });
  useEffect(() => {
    const durations: number[] = [];
    const observer = new PerformanceObserver((list) => {
      let added = false;
      for (const e of list.getEntries()) {
        if (!e.name.includes(pathPart)) {
          continue;
        }
        durations.push(e.duration);
        added = true;
      }
      if (!added) return;
      const recent = durations.slice(-60).sort((a, b) => a - b);
      setStats({ count: durations.length, median: recent[Math.floor(recent.length / 2)] });
    });
    observer.observe({ buffered: true, type: 'resource' });
    return () => observer.disconnect();
  }, [pathPart]);
  return stats;
}
