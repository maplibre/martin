import {
  addProtocol,
  type ExpressionSpecification,
  type MapGeoJSONFeature,
  Map as MapLibreMap,
  type MapMouseEvent,
  NavigationControl,
  type StyleSpecification,
  type VectorTileSource,
} from 'maplibre-gl';
import 'maplibre-gl/dist/maplibre-gl.css';
import { useEffect, useId, useRef, useState } from 'react';
import { type Hour, hourLabel, METRICS, type MetricId, NYC_BOUNDS, PERIODS, RAMPS } from '../data';
import {
  quantileBreaks,
  type Theme,
  TILES_URL,
  type TileStats,
  useMedia,
  useTileStats,
} from '../lib';
import HourChart from './HourChart';
import Icon from './Icon';
import Legend from './Legend';

const SOURCE = 'taxi';
const SOURCE_LAYER = 'trips';
const LAYER = 'taxi-zones';
const CLASSES = 6;
const EMPTY = { dark: '#2a313a', light: '#d8dce3' } as const;
const HOVER = { dark: '#ffffff', light: '#111725' } as const;
const PHONE = '(max-width: 760px)';
const PANEL_WIDTH = 300;
const MARTIN_SCHEME = /^martin:/;
const HTTP_SCHEME = /^https?:/;
/** Room the tooltip needs to the right of the pointer. */
const TOOLTIP_WIDTH = 230;

// Fetch tiles on the main thread rather than in MapLibre's worker, so that Resource Timing,
// and with it the panel's live counters, sees every request the map makes to Martin.
addProtocol('martin', async (params, abort) => {
  const res = await fetch(params.url.replace(MARTIN_SCHEME, window.location.protocol), {
    signal: abort.signal,
  });
  if (res.status === 204) return { data: new ArrayBuffer(0) };
  if (!res.ok) throw new Error(`Tile request failed: ${res.status}`);
  return { data: await res.arrayBuffer() };
});

const viaProtocol = (url: string) => url.replace(HTTP_SCHEME, 'martin:');

function taxiTiles(periodId: string, hour: Hour): string {
  const p = PERIODS.find((x) => x.id === periodId) ?? PERIODS[0];
  return viaProtocol(
    `${TILES_URL}/get_trips/{z}/{x}/{y}?date_from=${p.from}&date_to=${p.to}&hour=${hour}`,
  );
}

/** Martin's style for the theme, with the basemap tiles routed through the counting protocol. */
async function loadStyle(theme: Theme): Promise<StyleSpecification> {
  const res = await fetch(`${TILES_URL}/style/${theme}`);
  if (!res.ok) throw new Error(`Style request failed: ${res.status}`);
  const style = (await res.json()) as StyleSpecification;
  const base = style.sources.openmaptiles as VectorTileSource & { attribution?: string };
  style.sources.openmaptiles = {
    attribution: base.attribution,
    maxzoom: 14,
    tiles: [viaProtocol(`${TILES_URL}/basemap/{z}/{x}/{y}`)],
    type: 'vector',
  };
  return style;
}

function colorExpr(metric: MetricId, breaks: number[], theme: Theme): ExpressionSpecification {
  const hover = ['boolean', ['feature-state', 'hover'], false];
  if (breaks.length === 0)
    return ['case', hover, HOVER[theme], EMPTY[theme]] as unknown as ExpressionSpecification;
  const ramp = RAMPS[theme].slice(RAMPS[theme].length - breaks.length - 1);
  const steps: (string | number)[] = [ramp[0]];
  for (const [i, b] of breaks.entries()) steps.push(b, ramp[i + 1]);
  return [
    'case',
    hover,
    HOVER[theme],
    ['<=', ['get', metric], 0],
    EMPTY[theme],
    ['step', ['get', metric], ...steps],
  ] as unknown as ExpressionSpecification;
}

function heightExpr(
  metric: MetricId,
  breaks: number[],
  threeD: boolean,
): ExpressionSpecification | number {
  if (!threeD || breaks.length === 0) return 0;
  const steps: number[] = [40];
  for (const [i, b] of breaks.entries()) steps.push(b, 40 + (i + 1) * 160);
  return [
    'case',
    ['<=', ['get', metric], 0],
    0,
    ['step', ['get', metric], ...steps],
  ] as unknown as ExpressionSpecification;
}

function zoneValues(map: MapLibreMap, metric: MetricId): number[] {
  const byZone = new Map<number, number>();
  for (const f of map.querySourceFeatures(SOURCE, { sourceLayer: SOURCE_LAYER })) {
    byZone.set(f.properties.locationid, Number(f.properties[metric]) || 0);
  }
  return [...byZone.values()];
}

interface Hovered {
  x: number;
  y: number;
  props: Record<string, string | number>;
}

/** Zones go above the roads and under the labels: before the first symbol layer after the last line layer. */
function zoneSlot(layers: readonly { type: string }[]): number {
  let lastLine = -1;
  for (const [i, l] of layers.entries()) if (l.type === 'line') lastLine = i;
  const slot = layers.findIndex((l, i) => i > lastLine && l.type === 'symbol');
  return slot < 0 ? layers.length : slot;
}

function SourceRow({ kind, name, stats }: { kind: string; name: string; stats: TileStats }) {
  return (
    <div className="source-row">
      <span className="source-kind">{kind}</span>
      <code>{name}</code>
      <span className="source-nums">
        {stats.count > 0 ? (
          <>
            <strong>{stats.count}</strong> tiles · <strong>{Math.round(stats.median ?? 0)}</strong>{' '}
            ms
          </>
        ) : (
          'loading…'
        )}
      </span>
    </div>
  );
}

export default function TaxiMap({ theme }: { theme: Theme }) {
  const container = useRef<HTMLDivElement>(null);
  const mapRef = useRef<MapLibreMap | null>(null);
  const isPhone = useMedia(PHONE);
  const reducedMotion = useMedia('(prefers-reduced-motion: reduce)');

  const [metricId, setMetricId] = useState<MetricId>('trips');
  const [periodId, setPeriodId] = useState('january');
  const [hour, setHour] = useState<Hour>(-1);
  const [playing, setPlaying] = useState(false);
  const [threeD, setThreeD] = useState(true);
  const [breaks, setBreaks] = useState<number[]>([]);
  const [hovered, setHovered] = useState<Hovered | null>(null);
  const periodLabelId = useId();
  const [sheetOpen, setSheetOpen] = useState(false);
  const [failed, setFailed] = useState(false);
  const taxiStats = useTileStats('/get_trips/');
  const baseStats = useTileStats('/basemap/');

  const metric = METRICS.find((m) => m.id === metricId) ?? METRICS[0];
  const period = PERIODS.find((p) => p.id === periodId) ?? PERIODS[0];

  // The latest choices, for map callbacks that outlive a render.
  const state = useRef({ breaks, hour, metricId, periodId, theme, threeD });
  useEffect(() => {
    state.current = { breaks, hour, metricId, periodId, theme, threeD };
  });

  // Create the map once.
  useEffect(() => {
    if (!container.current) return;
    const s = state.current;
    const phone = window.matchMedia(PHONE).matches;
    const map = new MapLibreMap({
      attributionControl: { compact: true },
      // On a phone, turn the map so Manhattan runs up the screen.
      bearing: phone ? 29 : -20,
      center: phone ? [-73.965, 40.745] : [-73.94, 40.74],
      container: container.current,
      cooperativeGestures: true,
      maxBounds: [
        [NYC_BOUNDS[0] - 0.4, NYC_BOUNDS[1] - 0.3],
        [NYC_BOUNDS[2] + 0.4, NYC_BOUNDS[3] + 0.3],
      ],
      maxZoom: 16,
      minZoom: 9,
      pitch: s.threeD ? 50 : 0,
      style: { layers: [], sources: {}, version: 8 },
      zoom: phone ? 10.75 : 10.9,
    });
    mapRef.current = map;
    if (!phone) {
      // Keep the data clear of the control panel.
      map.setPadding({ bottom: 0, left: PANEL_WIDTH + 28, right: 0, top: 0 });
      map.addControl(new NavigationControl({ showCompass: false }), 'top-right');
    }
    loadStyle(s.theme)
      .then((style) => map.setStyle(style))
      .catch(() => setFailed(true));

    map.on('style.load', () => {
      const cur = state.current;
      if (map.getSource(SOURCE)) return;
      const layers = map.getStyle().layers;
      const firstLabel = layers[zoneSlot(layers)]?.id;
      map.addSource(SOURCE, {
        attribution: 'Taxi data: NYC TLC',
        bounds: NYC_BOUNDS,
        maxzoom: 14,
        minzoom: 8,
        promoteId: 'locationid',
        tiles: [taxiTiles(cur.periodId, cur.hour)],
        type: 'vector',
      });
      map.addLayer(
        {
          id: LAYER,
          paint: {
            'fill-extrusion-color': colorExpr(cur.metricId, cur.breaks, cur.theme),
            'fill-extrusion-height': heightExpr(cur.metricId, cur.breaks, cur.threeD),
            'fill-extrusion-opacity': 0.86,
          },
          source: SOURCE,
          'source-layer': SOURCE_LAYER,
          type: 'fill-extrusion',
        },
        firstLabel,
      );
    });
    map.once('load', () => {
      // A phone has no room for the attribution text; it stays behind the (i) button.
      if (phone)
        container.current
          ?.querySelector('.maplibregl-compact-show')
          ?.classList.remove('maplibregl-compact-show');
    });
    map.on('error', (e) => console.warn(e.error?.message));

    let hoveredId: string | number | undefined;
    const clearHover = () => {
      if (hoveredId !== undefined) {
        map.setFeatureState(
          { id: hoveredId, source: SOURCE, sourceLayer: SOURCE_LAYER },
          { hover: false },
        );
      }
      hoveredId = undefined;
      setHovered(null);
    };
    const onHover = (e: MapMouseEvent & { features?: MapGeoJSONFeature[] }) => {
      const f = e.features?.[0];
      if (!f) return;
      if (f.id !== hoveredId) {
        clearHover();
        hoveredId = f.id;
        map.setFeatureState(
          { id: f.id, source: SOURCE, sourceLayer: SOURCE_LAYER },
          { hover: true },
        );
      }
      map.getCanvas().style.cursor = 'pointer';
      // Keep the tooltip inside the map: flip it left of the pointer near the right edge.
      const room = map.getCanvas().clientWidth - TOOLTIP_WIDTH;
      setHovered({ props: f.properties, x: Math.min(e.point.x + 14, room), y: e.point.y });
    };
    map.on('mousemove', LAYER, onHover);
    map.on('click', LAYER, onHover);
    map.on('mouseleave', LAYER, () => {
      map.getCanvas().style.cursor = '';
      clearHover();
    });

    // Re-class the legend from the zones in view whenever new tiles arrive or the view settles.
    let timer: ReturnType<typeof setTimeout> | undefined;
    const reclass = () => {
      clearTimeout(timer);
      timer = setTimeout(() => {
        if (!map.getSource(SOURCE)) return;
        const next = quantileBreaks(zoneValues(map, state.current.metricId), CLASSES);
        setBreaks((prev) => (prev.join() === next.join() ? prev : next));
      }, 120);
    };
    map.on('sourcedata', (e) => {
      if (e.sourceId === SOURCE && e.isSourceLoaded) reclass();
    });
    map.on('moveend', reclass);

    return () => {
      clearTimeout(timer);
      map.remove();
      mapRef.current = null;
    };
  }, []);

  // Theme: swap the basemap style, keeping the taxi source and layer.
  const shownTheme = useRef(theme);
  useEffect(() => {
    const map = mapRef.current;
    if (!map || shownTheme.current === theme) return;
    shownTheme.current = theme;
    loadStyle(theme)
      .then((style) =>
        map.setStyle(style, {
          transformStyle: (prev, next) => {
            if (!prev?.sources[SOURCE]) return next;
            const layer = prev.layers.find((l) => l.id === LAYER);
            const layers = [...next.layers];
            if (layer) layers.splice(zoneSlot(layers), 0, layer);
            return {
              ...next,
              layers,
              sources: { ...next.sources, [SOURCE]: prev.sources[SOURCE] },
            };
          },
        }),
      )
      .catch(() => setFailed(true));
  }, [theme]);

  // New period or hour: point the source at new tile URLs, which Martin answers from PostGIS.
  useEffect(() => {
    const src = mapRef.current?.getSource(SOURCE) as VectorTileSource | undefined;
    src?.setTiles([taxiTiles(periodId, hour)]);
  }, [periodId, hour]);

  // A new metric re-classes the zones already loaded.
  useEffect(() => {
    const map = mapRef.current;
    if (!map?.getSource(SOURCE)) return;
    setBreaks(quantileBreaks(zoneValues(map, metricId), CLASSES));
  }, [metricId]);

  useEffect(() => {
    const map = mapRef.current;
    if (!map?.getLayer(LAYER)) return;
    map.setPaintProperty(LAYER, 'fill-extrusion-color', colorExpr(metricId, breaks, theme));
    map.setPaintProperty(LAYER, 'fill-extrusion-height', heightExpr(metricId, breaks, threeD));
  }, [metricId, breaks, theme, threeD]);

  const firstPitch = useRef(true);
  useEffect(() => {
    const map = mapRef.current;
    if (!map) return;
    if (firstPitch.current) {
      firstPitch.current = false;
      return;
    }
    const pitch = threeD ? 50 : 0;
    if (reducedMotion) map.jumpTo({ pitch });
    else map.easeTo({ duration: 600, pitch });
  }, [threeD, reducedMotion]);

  // "Play the day" steps through the hours.
  useEffect(() => {
    if (!playing) return;
    const id = setInterval(() => setHour((h) => (h + 1) % 24), 1400);
    return () => clearInterval(id);
  }, [playing]);

  const chooseHour = (h: Hour) => {
    setPlaying(false);
    setHour(h);
  };
  const togglePlay = () => {
    if (!playing && hour === -1) setHour(0);
    setPlaying(!playing);
  };

  const metricControl = (
    <fieldset aria-label="What to show" className="segmented">
      {METRICS.map((m) => (
        <button
          aria-pressed={m.id === metricId}
          key={m.id}
          onClick={() => setMetricId(m.id)}
          type="button"
        >
          {m.label}
        </button>
      ))}
    </fieldset>
  );

  const periodControl = (
    <div>
      <div className="field-row">
        <span className="field-label" id={periodLabelId}>
          Dates
        </span>
        <span className="field-hint">{period.detail}</span>
      </div>
      <fieldset aria-labelledby={periodLabelId} className="chips">
        {PERIODS.map((p) => (
          <button
            aria-pressed={p.id === periodId}
            className="chip"
            key={p.id}
            onClick={() => setPeriodId(p.id)}
            type="button"
          >
            {p.label}
          </button>
        ))}
      </fieldset>
    </div>
  );

  const hourControl = (
    <HourChart
      hour={hour}
      hourly={period.hourly}
      onHour={chooseHour}
      onPlay={togglePlay}
      playing={playing}
    />
  );

  const threeDToggle = (
    <fieldset aria-label="Map view" className="segmented segmented-small">
      <button aria-pressed={!threeD} onClick={() => setThreeD(false)} type="button">
        2D
      </button>
      <button aria-pressed={threeD} onClick={() => setThreeD(true)} type="button">
        3D
      </button>
    </fieldset>
  );

  const sources = (
    <div className="sources">
      <span className="field-label">Served live by Martin</span>
      <SourceRow kind="Zones · PostGIS" name="get_trips" stats={taxiStats} />
      <SourceRow kind="Basemap · MBTiles" name="basemap" stats={baseStats} />
    </div>
  );

  return (
    <div className="map-card">
      <div className="map-stage">
        <div className="map" ref={container} />

        {failed ? (
          <div className="map-error" role="alert">
            The demo tile server is not answering right now. Try again in a minute.
          </div>
        ) : null}

        {isPhone ? null : (
          <aside aria-label="Map controls" className="panel" style={{ width: PANEL_WIDTH }}>
            <header className="panel-head">
              <div>
                <h2>NYC taxi pickups</h2>
                <p>9.7M trips · Jan 2017</p>
              </div>
              {threeDToggle}
            </header>
            {metricControl}
            {periodControl}
            {hourControl}
          </aside>
        )}

        {isPhone ? (
          <>
            <div className="phone-bar">
              <div>
                <strong>NYC taxi {metric.label.toLowerCase()}</strong>
                <span>
                  {period.label} · {hourLabel(hour)}
                </span>
              </div>
              <button
                aria-expanded={sheetOpen}
                className="button button-primary button-small"
                data-shot="mobile-controls"
                onClick={(e) => {
                  setSheetOpen(!sheetOpen);
                  // Bring the whole map card into view, so the sheet and the map are both on screen.
                  // scroll-margin-top keeps the card's top clear of the sticky header.
                  e.currentTarget.closest('.map-card')?.scrollIntoView({
                    behavior: reducedMotion ? 'auto' : 'smooth',
                    block: 'start',
                  });
                }}
                type="button"
              >
                <Icon name={sheetOpen ? 'x' : 'sliders'} size={15} />
                {sheetOpen ? 'Done' : 'Filters'}
              </button>
            </div>
            {sheetOpen ? (
              <section aria-label="Map controls" className="sheet">
                {metricControl}
                {periodControl}
                {hourControl}
              </section>
            ) : null}
          </>
        ) : null}

        {hovered ? (
          <div
            className="tooltip"
            role="status"
            style={{
              left: hovered.x,
              top: Math.max(8, hovered.y - 12),
            }}
          >
            <strong>{hovered.props.zone ?? `Taxi zone ${hovered.props.locationid}`}</strong>
            {hovered.props.borough ? (
              <span className="tooltip-sub">{hovered.props.borough}</span>
            ) : null}
            <dl>
              {METRICS.map((m) => (
                <div data-active={m.id === metricId} key={m.id}>
                  <dt>{m.label}</dt>
                  <dd>{m.format(Number(hovered.props[m.id]) || 0)}</dd>
                </div>
              ))}
            </dl>
          </div>
        ) : null}
      </div>
      <div className="map-foot">
        <Legend
          breaks={breaks}
          compact={isPhone}
          empty={EMPTY[theme]}
          metric={metric}
          ramp={RAMPS[theme]}
        />
        {sources}
      </div>
    </div>
  );
}
