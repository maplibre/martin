import type { StyleSpecification } from '@maplibre/maplibre-gl-style-spec';
import type { Position } from 'geojson';
import { ArrowLeft, Compass, Copy, Download, Minus, Plus, Redo2, Undo2 } from 'lucide-react';
import type { Map as MapLibre, MapMouseEvent } from 'maplibre-gl';
import { type ComponentProps, type ReactNode, useEffect, useRef, useState } from 'react';
import { LoadingSpinner } from '@/components/loading/loading-spinner';
import { useMapEvent } from '@/components/style-editor/map-modes/use-map-event';
import { paletteTokens } from '@/components/style-editor/palette/model';
import { StylePaletteProvider } from '@/components/style-editor/style-palette';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import { useCopyToClipboard } from '@/hooks/use-copy-to-clipboard';
import { buildMartinUrl } from '@/lib/api';
import type { RenderingSettings } from '@/lib/types.gen';
import { CodePanel } from './code-panel';
import { FrameMask } from './frame';
import { ImagePanel } from './image-panel';
import {
  type Bounds,
  type Camera,
  curlCommand,
  type Format,
  fitFrame,
  type ImageSize,
  type Overlay,
  overlayBody,
  overlayBounds,
  padBounds,
  parseOverlays,
  type Rect,
  sizeSegment,
  startingProps,
  staticPath,
} from './model';
import { composeStyle, type Draft, HANDLES_LAYER, OVERLAY_PREFIX } from './overlay-style';
import { OverlaysPanel } from './overlays-panel';
import { RenderStatus, ResultView } from './result';
import { DrawToolbar, TOOL_KEYS, type Tool, ViewSwitch } from './toolbar';
import { TrueScaleMap } from './true-scale-map';
import { useOverlayHistory } from './use-overlay-history';
import { lastImage, useRender } from './use-render';

/** Colors new overlays cycle through, so neighbours differ. */
const OVERLAY_COLORS = ['#e6005c', '#6034d6', '#0e8a7d', '#c2410c', '#0369a1'];

/** Space kept around the frame inside the map, in CSS pixels. */
const FRAME_INSET = 56;

/** Space kept around the frame on narrow screens. */
const FRAME_INSET_NARROW = 20;

/** Distance in pixels within which a click closes an area on its first corner. */
const CLOSE_DISTANCE = 10;

type Tab = 'image' | 'overlays' | 'code';

/** Props of {@link StaticImageEditor}. */
export interface StaticImageEditorProps {
  /** Catalog id of the style. */
  styleName: string;
  /** What Martin's rendering endpoints accept. */
  rendering: RenderingSettings;
  /** Leaves the editor. */
  onClose: () => void;
}

/** Full-screen editor for one static image of a style: frame it on the map, draw overlays, copy the request. */
export function StaticImageEditor({ styleName, rendering, onClose }: StaticImageEditorProps) {
  const styleUrl = buildMartinUrl(`/style/${encodeURIComponent(styleName)}`);
  const [base, setBase] = useState<StyleSpecification | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const controller = new AbortController();
    fetch(styleUrl, { signal: controller.signal })
      .then(async (res) => {
        if (!res.ok) throw new Error(`${res.status} ${res.statusText}`);
        setBase(await res.json());
      })
      .catch((e: unknown) => {
        if (!controller.signal.aborted) setError(e instanceof Error ? e.message : String(e));
      });
    return () => controller.abort();
  }, [styleUrl]);

  if (error) {
    return (
      <Shell onClose={onClose} styleName={styleName}>
        <div
          className="text-destructive flex flex-1 items-center justify-center p-6 text-sm"
          role="alert"
        >
          Could not load {styleName}: {error}
        </div>
      </Shell>
    );
  }
  if (!base) {
    return (
      <Shell onClose={onClose} styleName={styleName}>
        <div
          className="text-muted-foreground flex flex-1 items-center justify-center gap-3 text-sm"
          role="status"
        >
          <LoadingSpinner /> Loading style…
        </div>
      </Shell>
    );
  }
  return <Workspace base={base} onClose={onClose} rendering={rendering} styleName={styleName} />;
}

/** Where the map looks, as MapLibre reports it. */
interface MapView {
  lon: number;
  lat: number;
  zoom: number;
  bearing: number;
  pitch: number;
}

function viewOf(map: MapLibre): MapView {
  const { lng, lat } = map.getCenter();
  return { bearing: map.getBearing(), lat, lon: lng, pitch: map.getPitch(), zoom: map.getZoom() };
}

/** The box the frame shows, in degrees. */
function frameBounds(map: MapLibre, frame: Rect): Bounds {
  const sw = map.unproject([frame.left, frame.top + frame.height]);
  const ne = map.unproject([frame.left + frame.width, frame.top]);
  return [sw.lng, sw.lat, ne.lng, ne.lat];
}

/** Map padding that fits a box into the frame. */
function framePadding(frame: Rect, area: { width: number; height: number }) {
  return {
    bottom: Math.max(0, area.height - frame.top - frame.height),
    left: Math.max(0, frame.left),
    right: Math.max(0, area.width - frame.left - frame.width),
    top: Math.max(0, frame.top),
  };
}

let idCounter = 0;
const nextId = () => `o${++idCounter}`;

function Workspace({
  base,
  styleName,
  rendering,
  onClose,
}: {
  base: StyleSpecification;
  styleName: string;
  rendering: RenderingSettings;
  onClose: () => void;
}) {
  const [map, setMap] = useState<MapLibre | null>(null);
  const [area, setArea] = useState({ height: 0, width: 0 });
  const areaRef = useRef<HTMLDivElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState<ImageSize>(() => ({
    height: Math.min(630, rendering.max_static_height),
    scale: rendering.pixel_ratios.includes(1) ? 1 : (rendering.pixel_ratios[0] ?? 1),
    width: Math.min(1200, rendering.max_static_width),
  }));
  const [format, setFormat] = useState<Format>('png');
  const [mapView, setMapView] = useState<MapView | null>(null);
  const [kind, setKind] = useState<Camera['kind']>('center');
  /** A box typed or fitted in bounds mode, until the map is moved by hand. */
  const [typedBounds, setTypedBounds] = useState<Bounds | null>(null);
  const history = useOverlayHistory();
  const { overlays } = history;
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [tool, setTool] = useState<Tool>('select');
  const [draft, setDraft] = useState<Draft | null>(null);
  const [tab, setTab] = useState<Tab>('image');
  const [view, setView] = useState<'map' | 'render'>('map');
  const drag = useRef<{ id: string; index: number | null; last: Position; n: number } | null>(null);

  const frame = fitFrame(
    area,
    size.width / size.height,
    area.width < 640 ? FRAME_INSET_NARROW : FRAME_INSET,
  );
  /** Output pixels per CSS pixel: the map is laid out at the image's scale, so its zoom is the image's zoom. */
  const k = frame.width > 1 ? size.width / frame.width : 1;
  const mapFrame: Rect = {
    height: size.height,
    left: frame.left * k,
    top: frame.top * k,
    width: size.width,
  };
  const mapArea = { height: area.height * k, width: area.width * k };
  const camera: Camera | null =
    !map || !mapView || frame.width <= 1
      ? null
      : kind === 'bounds'
        ? { bounds: typedBounds ?? frameBounds(map, mapFrame), kind: 'bounds' }
        : {
            bearing: mapView.bearing,
            kind: 'center',
            lat: mapView.lat,
            lon: mapView.lon,
            pitch: mapView.pitch,
            zoom: mapView.zoom,
          };
  const selected = overlays.find((o) => o.id === selectedId);
  const accent = readAccent();
  const mapStyle = composeStyle(
    base,
    overlays,
    selected,
    draft,
    accent,
    k,
    kind === 'bounds' ? typedBounds : null,
  );
  const body = overlayBody(overlays);
  const path = camera ? staticPath(styleName, camera, size, format) : null;
  const url = path ? buildMartinUrl(path) : null;
  const result = useRender(url, body);
  const resultKey = `${url}\n${body ? JSON.stringify(body) : ''}`;
  const current = lastImage(result)?.key === resultKey;
  const palette = paletteTokens(base).map((t) => ({
    color: t.color,
    key: t.key,
    uses: t.sites.length,
  }));
  const { copy } = useCopyToClipboard({ successMessage: 'Copied' });

  useEffect(() => {
    const el = areaRef.current;
    if (!el) return;
    const observer = new ResizeObserver(([entry]) =>
      setArea({ height: entry.contentRect.height, width: entry.contentRect.width }),
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  const fitMap = (bounds: Bounds) =>
    map?.fitBounds(bounds, { animate: false, padding: framePadding(mapFrame, mapArea) });

  const showCamera = (next: Camera) => {
    if (next.kind === 'bounds') {
      setTypedBounds(next.bounds);
      return;
    }
    map?.jumpTo({
      bearing: next.bearing,
      center: [next.lon, next.lat],
      pitch: next.pitch,
      zoom: next.zoom,
    });
  };

  const { left, top, width, height } = mapFrame;
  const ready = frame.width > 1;
  useEffect(() => {
    if (!map || !typedBounds || !ready) return;
    map.fitBounds(typedBounds, {
      animate: false,
      padding: {
        bottom: Math.max(0, mapArea.height - top - height),
        left,
        right: Math.max(0, mapArea.width - left - width),
        top,
      },
    });
  }, [map, typedBounds, ready, left, top, width, height, mapArea.width, mapArea.height]);

  useEffect(() => {
    if (!map) return;
    if (kind === 'center') {
      map.dragRotate.enable();
      map.touchZoomRotate.enableRotation();
    } else {
      map.dragRotate.disable();
      map.touchZoomRotate.disableRotation();
    }
  }, [map, kind]);

  useMapEvent(map, 'move', (e) => {
    setMapView(viewOf(e.target));
    if (e.originalEvent) setTypedBounds(null);
  });

  const setOverlays = history.set;
  const replace = (next: Overlay, coalesce?: string) =>
    setOverlays(
      overlays.map((o) => (o.id === next.id ? next : o)),
      coalesce,
    );
  const add = (overlay: Overlay) => {
    setOverlays([...overlays, overlay]);
    setSelectedId(overlay.id);
    setTab('overlays');
  };
  const remove = (id: string) => {
    setOverlays(overlays.filter((o) => o.id !== id));
    if (id === selectedId) setSelectedId(null);
  };
  const color = () => OVERLAY_COLORS[overlays.length % OVERLAY_COLORS.length];

  const finishDraft = (d: Draft | null = draft) => {
    if (!d) return;
    const vertices = d.vertices.filter(
      (p, i) => i === 0 || p[0] !== d.vertices[i - 1][0] || p[1] !== d.vertices[i - 1][1],
    );
    setDraft(null);
    setTool('select');
    if (d.kind === 'line' && vertices.length >= 2) {
      add({
        geometry: { coordinates: vertices, type: 'LineString' },
        id: nextId(),
        kind: 'line',
        name: '',
        props: startingProps('line', color()),
      });
    } else if (d.kind === 'area' && vertices.length >= 3) {
      add({
        geometry: { coordinates: [[...vertices, vertices[0]]], type: 'Polygon' },
        id: nextId(),
        kind: 'area',
        name: '',
        props: startingProps('area', color()),
      });
    }
  };

  const chooseTool = (next: Tool) => {
    setDraft(null);
    setTool(next);
    if (next !== 'select') {
      setSelectedId(null);
      setTab('overlays');
    }
    setView('map');
  };

  const fitOverlays = (target: readonly Overlay[] = overlays) => {
    const bounds = overlayBounds(target);
    if (!bounds) return;
    const padded = padBounds(bounds, 0.12);
    if (kind === 'bounds') setTypedBounds(padded);
    else fitMap(padded);
  };

  useEffect(() => {
    if (!map) return;
    const drawing = tool === 'line' || tool === 'area';
    if (drawing) map.doubleClickZoom.disable();
    else map.doubleClickZoom.enable();
    map.getCanvas().style.cursor = tool === 'select' ? '' : 'crosshair';
  }, [map, tool]);

  const overlayAt = (e: MapMouseEvent) => {
    const layers = e.target
      .getStyle()
      .layers.map((l) => l.id)
      .filter((id) => id.startsWith(OVERLAY_PREFIX) || id === HANDLES_LAYER);
    const { x, y } = e.point;
    const r = 4 * k;
    const hits = e.target.queryRenderedFeatures(
      [
        [x - r, y - r],
        [x + r, y + r],
      ],
      { layers },
    );
    const handle = hits.find((f) => f.layer.id === HANDLES_LAYER);
    if (handle && selected && selected.kind !== 'marker') {
      return { index: Number(handle.properties.index), overlay: selected };
    }
    const hit = hits.find((f) => f.layer.id.startsWith(OVERLAY_PREFIX));
    const i = hit ? Number(hit.layer.id.slice(OVERLAY_PREFIX.length).split('-')[0]) : -1;
    return i >= 0 && overlays[i] ? { index: null, overlay: overlays[i] } : null;
  };

  useMapEvent(map, 'mousedown', (e) => {
    if (tool !== 'select' || e.originalEvent.button !== 0) return;
    const at = overlayAt(e);
    if (!at) return;
    e.preventDefault();
    setSelectedId(at.overlay.id);
    drag.current = {
      id: at.overlay.id,
      index: at.index,
      last: [e.lngLat.lng, e.lngLat.lat],
      n: Date.now(),
    };
  });

  useMapEvent(map, 'mousemove', (e) => {
    const lngLat: Position = [e.lngLat.lng, e.lngLat.lat];
    const d = drag.current;
    if (d) {
      const overlay = overlays.find((o) => o.id === d.id);
      if (!overlay) return;
      const dx = lngLat[0] - d.last[0];
      const dy = lngLat[1] - d.last[1];
      d.last = lngLat;
      replace(moveOverlay(overlay, d.index, lngLat, dx, dy), `drag:${d.id}:${d.n}`);
      return;
    }
    if (draft) {
      setDraft({ ...draft, pointer: lngLat });
      return;
    }
    if (tool === 'select') {
      e.target.getCanvas().style.cursor = overlayAt(e) ? 'move' : '';
    }
  });

  useMapEvent(map, 'mouseup', () => {
    drag.current = null;
  });

  useMapEvent(map, 'touchstart', (e) => {
    if (tool !== 'select' || e.points.length !== 1) return;
    const at = overlayAt(e as unknown as MapMouseEvent);
    if (!at) return;
    e.preventDefault();
    setSelectedId(at.overlay.id);
    drag.current = {
      id: at.overlay.id,
      index: at.index,
      last: [e.lngLat.lng, e.lngLat.lat],
      n: Date.now(),
    };
  });

  useMapEvent(map, 'touchmove', (e) => {
    const d = drag.current;
    if (!d) return;
    e.preventDefault();
    const overlay = overlays.find((o) => o.id === d.id);
    if (!overlay) return;
    const lngLat: Position = [e.lngLat.lng, e.lngLat.lat];
    const dx = lngLat[0] - d.last[0];
    const dy = lngLat[1] - d.last[1];
    d.last = lngLat;
    replace(moveOverlay(overlay, d.index, lngLat, dx, dy), `drag:${d.id}:${d.n}`);
  });

  useMapEvent(map, 'touchend', () => {
    drag.current = null;
  });

  useMapEvent(map, 'click', (e) => {
    const lngLat: Position = [e.lngLat.lng, e.lngLat.lat];
    if (tool === 'marker') {
      add({
        geometry: { coordinates: lngLat, type: 'Point' },
        id: nextId(),
        kind: 'marker',
        name: '',
        props: startingProps('marker', color()),
      });
      setTool('select');
      return;
    }
    if (tool === 'line' || tool === 'area') {
      const vertices = draft?.vertices ?? [];
      if (tool === 'area' && vertices.length >= 3) {
        const first = e.target.project(vertices[0] as [number, number]);
        if (Math.hypot(first.x - e.point.x, first.y - e.point.y) <= CLOSE_DISTANCE * k) {
          finishDraft({ kind: 'area', pointer: null, vertices });
          return;
        }
      }
      setDraft({ kind: tool, pointer: lngLat, vertices: [...vertices, lngLat] });
      return;
    }
    if (!overlayAt(e)) setSelectedId(null);
  });

  useMapEvent(map, 'dblclick', (e) => {
    if (!draft) return;
    e.preventDefault();
    finishDraft();
  });

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      if (target?.closest('input, textarea, select, [contenteditable]')) return;
      const mod = e.metaKey || e.ctrlKey;
      if (mod && e.key.toLowerCase() === 'z') {
        e.preventDefault();
        if (e.shiftKey) history.redo();
        else history.undo();
      } else if (mod && e.key.toLowerCase() === 'y') {
        e.preventDefault();
        history.redo();
      } else if (e.key === 'Escape') {
        if (draft) setDraft(null);
        else if (tool === 'select') setSelectedId(null);
        else setTool('select');
      } else if (e.key === 'Enter' && draft) {
        finishDraft();
      } else if ((e.key === 'Backspace' || e.key === 'Delete') && draft) {
        const vertices = draft.vertices.slice(0, -1);
        setDraft(vertices.length > 0 ? { ...draft, vertices } : null);
      } else if ((e.key === 'Backspace' || e.key === 'Delete') && selectedId) {
        remove(selectedId);
      } else if (!mod && !e.altKey && !e.shiftKey) {
        const next = TOOL_KEYS[e.key.toLowerCase()];
        if (next) chooseTool(next);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  const download = async () => {
    const image = lastImage(result);
    const blob =
      image && current
        ? await (await fetch(image.src)).blob()
        : url
          ? await (
              await fetch(url, {
                body: body ? JSON.stringify(body) : undefined,
                headers: body ? { 'Content-Type': 'application/json' } : undefined,
                method: body ? 'POST' : 'GET',
              })
            ).blob()
          : null;
    if (!blob) return;
    const href = URL.createObjectURL(blob);
    Object.assign(document.createElement('a'), {
      download: `${styleName}-${sizeSegment(size)}.${format}`,
      href,
    }).click();
    URL.revokeObjectURL(href);
  };

  const label = [
    `${size.width} × ${size.height}`,
    size.scale > 1 ? `@${size.scale}x` : null,
    format.toUpperCase(),
    camera?.kind === 'center' ? `z${camera.zoom.toFixed(2)}` : null,
  ]
    .filter(Boolean)
    .join(' · ');

  return (
    <Shell
      actions={
        <>
          <IconButton disabled={!history.canUndo} label="Undo (Ctrl+Z)" onClick={history.undo}>
            <Undo2 className="size-4" />
          </IconButton>
          <IconButton
            disabled={!history.canRedo}
            label="Redo (Ctrl+Shift+Z)"
            onClick={history.redo}
          >
            <Redo2 className="size-4" />
          </IconButton>
          <span className="bg-border h-5 w-px shrink-0" />
          <button
            className="text-muted-foreground hover:bg-muted hover:text-foreground flex h-8 shrink-0 items-center gap-1.5 rounded-md px-2 text-xs disabled:opacity-40"
            disabled={!url}
            onClick={() => url && copy(body ? curlCommand(url, body, format) : url)}
            title={
              body
                ? 'Copies a curl command, because the overlays need a POST body'
                : 'Copies the image URL'
            }
            type="button"
          >
            <Copy className="size-3.5" />
            <span className="hidden md:inline">Copy request</span>
          </button>
          <button
            className="bg-editor-accent flex h-8 shrink-0 items-center gap-1.5 rounded-md px-3 text-xs font-medium text-white hover:opacity-90 disabled:opacity-40"
            disabled={!url}
            onClick={() => void download()}
            type="button"
          >
            <Download className="size-3.5" />
            <span className="hidden sm:inline">Download {format.toUpperCase()}</span>
          </button>
        </>
      }
      onClose={onClose}
      styleName={styleName}
    >
      <StylePaletteProvider colors={palette}>
        <main
          className="relative flex h-[46dvh] min-h-64 min-w-0 shrink-0 overflow-hidden md:h-auto md:flex-1"
          ref={areaRef}
        >
          {area.width > 0 ? (
            <TrueScaleMap
              area={area}
              onReady={(m) => {
                setMap(m);
                setMapView(viewOf(m));
              }}
              scale={k}
              style={mapStyle}
            />
          ) : null}
          {frame.width > 1 && view === 'map' ? <FrameMask frame={frame} label={label} /> : null}
          {view === 'render' ? <ResultView result={result} size={size} /> : null}
          <div className="pointer-events-none absolute inset-x-3 top-3 z-30 flex items-start justify-between gap-3">
            {view === 'map' ? (
              <DrawToolbar
                onFit={overlays.length > 0 ? () => fitOverlays() : undefined}
                onTool={chooseTool}
                tool={tool}
              />
            ) : (
              <span />
            )}
            <ViewSwitch onView={setView} view={view} />
          </div>
          {view === 'map' && tool !== 'select' ? (
            <DrawHint
              draft={draft}
              onCancel={() => {
                setDraft(null);
                setTool('select');
              }}
              onFinish={() => finishDraft()}
              tool={tool}
            />
          ) : null}
          {view === 'map' && map ? (
            <ZoomControls bearing={mapView?.bearing ?? 0} map={map} />
          ) : null}
        </main>

        <aside className="bg-card flex min-h-0 w-full flex-1 flex-col border-t md:w-[380px] md:flex-none md:shrink-0 md:border-t-0 md:border-l">
          <RenderStatus
            current={current}
            onToggleView={() => setView(view === 'render' ? 'map' : 'render')}
            result={result}
            showingImage={view === 'render'}
            size={size}
          />
          <Tabs
            className="flex min-h-0 flex-1 flex-col border-t"
            onValueChange={(v) => {
              setTab(v as Tab);
              panelRef.current?.scrollTo({ top: 0 });
            }}
            value={tab}
          >
            <div className="border-b p-2">
              <TabsList className="grid h-9 w-full grid-cols-3 sm:h-9">
                <TabsTrigger className={TAB} value="image">
                  Image
                </TabsTrigger>
                <TabsTrigger className={`${TAB} gap-1.5`} value="overlays">
                  Overlays <Count n={overlays.length} />
                </TabsTrigger>
                <TabsTrigger className={TAB} value="code">
                  Code
                </TabsTrigger>
              </TabsList>
            </div>
            <div className="min-h-0 flex-1 overflow-x-hidden overflow-y-auto" ref={panelRef}>
              <TabsContent className="mt-0" value="image">
                {camera ? (
                  <ImagePanel
                    camera={camera}
                    format={format}
                    maxHeight={rendering.max_static_height}
                    maxWidth={rendering.max_static_width}
                    onCamera={showCamera}
                    onCameraKind={(next) => {
                      if (next === 'bounds') map?.jumpTo({ bearing: 0, pitch: 0 });
                      setTypedBounds(null);
                      setKind(next);
                    }}
                    onFormat={setFormat}
                    onSize={setSize}
                    pixelRatios={rendering.pixel_ratios}
                    size={size}
                  />
                ) : null}
              </TabsContent>
              <TabsContent className="mt-0" value="overlays">
                <OverlaysPanel
                  draft={draft ? { kind: draft.kind, vertices: draft.vertices.length } : null}
                  onChange={replace}
                  onDelete={remove}
                  onImport={(text) => {
                    const parsed = parseOverlays(text, nextId);
                    if (parsed.overlays.length > 0) {
                      setOverlays([...overlays, ...parsed.overlays]);
                      fitOverlays(parsed.overlays);
                    }
                    return { added: parsed.overlays.length, skipped: parsed.skipped };
                  }}
                  onMove={(id, by) => {
                    const from = overlays.findIndex((o) => o.id === id);
                    const to = from + by;
                    if (from < 0 || to < 0 || to >= overlays.length) return;
                    const next = [...overlays];
                    next.splice(to, 0, ...next.splice(from, 1));
                    setOverlays(next);
                  }}
                  onSelect={setSelectedId}
                  overlays={overlays}
                  selectedId={selectedId}
                />
              </TabsContent>
              <TabsContent className="mt-0" value="code">
                {url ? (
                  <CodePanel
                    body={body}
                    format={format}
                    size={size}
                    styleName={styleName}
                    url={url}
                  />
                ) : null}
              </TabsContent>
            </div>
          </Tabs>
        </aside>
      </StylePaletteProvider>
    </Shell>
  );
}

const TAB = 'focus-visible:ring-editor-accent text-xs outline-none focus-visible:ring-1 sm:px-2';

/** `overlay` with the vertex at `index` moved to `to`, or with every vertex shifted by `dx`, `dy` when `index` is `null`. */
function moveOverlay(
  overlay: Overlay,
  index: number | null,
  to: Position,
  dx: number,
  dy: number,
): Overlay {
  const shift = (p: Position): Position => [p[0] + dx, p[1] + dy];
  switch (overlay.kind) {
    case 'marker':
      return {
        ...overlay,
        geometry: {
          coordinates: index === null ? shift(overlay.geometry.coordinates) : to,
          type: 'Point',
        },
      };
    case 'line': {
      const coords = overlay.geometry.coordinates.map((p, i) =>
        index === null ? shift(p) : i === index ? to : p,
      );
      return { ...overlay, geometry: { coordinates: coords, type: 'LineString' } };
    }
    case 'area': {
      const ring = overlay.geometry.coordinates[0];
      const last = ring.length - 1;
      const coords = ring.map((p, i) =>
        index === null ? shift(p) : i === index || (index === 0 && i === last) ? to : p,
      );
      return { ...overlay, geometry: { coordinates: [coords], type: 'Polygon' } };
    }
  }
}

function DrawHint({
  tool,
  draft,
  onFinish,
  onCancel,
}: {
  tool: Exclude<Tool, 'select'>;
  draft: Draft | null;
  onFinish: () => void;
  onCancel: () => void;
}) {
  const n = draft?.vertices.length ?? 0;
  const enough = draft ? n >= (draft.kind === 'line' ? 2 : 3) : false;
  const text =
    tool === 'marker'
      ? 'Tap or click where the marker goes'
      : n === 0
        ? `Place the first ${tool === 'line' ? 'point' : 'corner'}`
        : enough
          ? `${n} ${tool === 'line' ? 'points' : 'corners'} · keep adding or finish`
          : `Place the next ${tool === 'line' ? 'point' : 'corner'}`;
  const chip =
    'pointer-events-auto rounded-full px-2.5 py-1 font-medium outline-none focus-visible:ring-2 focus-visible:ring-editor-accent';
  return (
    <div className="bg-foreground text-background absolute top-14 left-1/2 z-30 flex max-w-[calc(100%-1.5rem)] -translate-x-1/2 items-center gap-2 rounded-full py-1 pr-1 pl-3.5 text-xs whitespace-nowrap shadow-lg">
      <span className="truncate">{text}</span>
      {n > 0 ? (
        <span className="hidden opacity-60 md:inline">
          <kbd className="font-mono">⌫</kbd> removes the last
        </span>
      ) : null}
      {enough ? (
        <button className={`${chip} bg-editor-accent text-white`} onClick={onFinish} type="button">
          Finish <kbd className="ml-0.5 hidden font-mono opacity-70 md:inline">Enter</kbd>
        </button>
      ) : null}
      <button className={`${chip} hover:bg-background/15`} onClick={onCancel} type="button">
        Cancel <kbd className="ml-0.5 hidden font-mono opacity-60 md:inline">Esc</kbd>
      </button>
    </div>
  );
}

function ZoomControls({ map, bearing }: { map: MapLibre; bearing: number }) {
  const button =
    'flex size-8 items-center justify-center text-muted-foreground hover:bg-muted hover:text-foreground outline-none focus-visible:ring-1 focus-visible:ring-editor-accent';
  return (
    <div className="bg-card/95 absolute right-3 bottom-12 z-30 hidden flex-col overflow-hidden rounded-lg border shadow-sm backdrop-blur md:flex">
      <button aria-label="Zoom in" className={button} onClick={() => map.zoomIn()} type="button">
        <Plus className="size-4" />
      </button>
      <button aria-label="Zoom out" className={button} onClick={() => map.zoomOut()} type="button">
        <Minus className="size-4" />
      </button>
      <button
        aria-label="Reset bearing and pitch"
        className={button}
        onClick={() => map.easeTo({ bearing: 0, pitch: 0 })}
        type="button"
      >
        <Compass className="size-4" style={{ transform: `rotate(${-bearing - 45}deg)` }} />
      </button>
    </div>
  );
}

function Count({ n }: { n: number }) {
  return (
    <span className="bg-muted-foreground/15 text-muted-foreground rounded-full px-1.5 text-[10px] leading-4 tabular-nums">
      {n}
    </span>
  );
}

function readAccent(): string {
  return (
    getComputedStyle(document.documentElement).getPropertyValue('--editor-accent').trim() ||
    '#e6005c'
  );
}

function Shell({
  styleName,
  onClose,
  actions,
  children,
}: {
  styleName: string;
  onClose: () => void;
  actions?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="bg-background text-foreground fixed inset-0 z-50 flex flex-col">
      <header className="bg-card relative flex h-12 shrink-0 items-center gap-2 border-b px-2 sm:px-3">
        <button
          className="text-foreground hover:bg-muted flex h-8 shrink-0 items-center gap-1.5 rounded-md px-2.5 text-sm font-medium"
          onClick={onClose}
          type="button"
        >
          <ArrowLeft aria-hidden="true" className="size-4" />
          <span className="sr-only sm:not-sr-only">Catalog</span>
        </button>
        <span className="bg-border h-5 w-px shrink-0" />
        <div className="flex min-w-0 flex-1 items-baseline gap-2">
          <h2 className="truncate font-mono text-sm font-semibold" title={styleName}>
            {styleName}
          </h2>
          <span className="text-muted-foreground shrink-0 text-xs">Static image</span>
        </div>
        {actions}
      </header>
      <div className="relative flex min-h-0 flex-1 flex-col md:flex-row">{children}</div>
    </div>
  );
}

function IconButton({ label, children, ...props }: ComponentProps<'button'> & { label: string }) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          aria-label={label}
          className="text-muted-foreground hover:bg-muted hover:text-foreground flex size-8 items-center justify-center rounded-md disabled:pointer-events-none disabled:opacity-40"
          type="button"
          {...props}
        >
          {children}
        </button>
      </TooltipTrigger>
      <TooltipContent>{label}</TooltipContent>
    </Tooltip>
  );
}
