import {
  addProtocol,
  type ExpressionSpecification,
  type LayerSpecification,
  type MapGeoJSONFeature,
  Map as MapLibreMap,
  type MapMouseEvent,
  NavigationControl,
  type StyleSpecification,
  type VectorSourceSpecification,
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
  WEB_UI,
} from '../lib';
import { composeStyle, type Overlays, SCENES, type SceneId } from '../scenes';
import HourChart from './HourChart';
import Icon from './Icon';
import Legend, { TerrainLegend } from './Legend';

const SOURCE = 'taxi';
const SOURCE_LAYER = 'trips';
const LAYER = 'taxi-zones';
const CLASSES = 6;
const EMPTY = { dark: '#2b2a3a', light: '#d9d8e3' } as const;
const HOVER = { dark: '#ffffff', light: '#16142b' } as const;
const PHONE = '(max-width: 760px)';
const PANEL_WIDTH = 300;
const MARTIN_SCHEME = /^martin:/;
const HTTP_SCHEME = /^https?:/;
/** Room the tooltip needs to the right of the pointer. */
const TOOLTIP_WIDTH = 230;
/** New York City and the Catskills: what the basemap covers. */
const MAX_BOUNDS: [[number, number], [number, number]] = [
  [-75, 40.2],
  [-73.3, 42.55],
];

// Fetch tiles on the main thread rather than in MapLibre's worker, so that Resource Timing,
// and with it the live counters under the map, sees every request the map makes to Martin.
addProtocol('martin', async (params, abort) => {
  const res = await fetch(params.url.replace(MARTIN_SCHEME, window.location.protocol), {
    signal: abort.signal,
  });
  if (res.status === 204) return { data: new ArrayBuffer(0) };
  if (!res.ok) throw new Error(`Tile request failed: ${res.status}`);
  return { data: await res.arrayBuffer() };
});

/** A Martin path as a tile URL that goes through the counting protocol. */
const martinTiles = (path: string) => `${TILES_URL}${path}`.replace(HTTP_SCHEME, 'martin:');

function taxiTiles(periodId: string, hour: Hour): string {
  const p = PERIODS.find((x) => x.id === periodId) ?? PERIODS[0];
  return martinTiles(`/get_trips/{z}/{x}/{y}?date_from=${p.from}&date_to=${p.to}&hour=${hour}`);
}

/** Martin's style for the theme, with the basemap tiles routed through the counting protocol. */
async function loadBasemap(theme: Theme): Promise<StyleSpecification> {
  const res = await fetch(`${TILES_URL}/style/${theme}`);
  if (!res.ok) throw new Error(`Style request failed: ${res.status}`);
  const style = (await res.json()) as StyleSpecification;
  const base = style.sources.openmaptiles as VectorSourceSpecification;
  style.sources.openmaptiles = {
    attribution: base.attribution,
    maxzoom: 14,
    tiles: [martinTiles('/basemap/{z}/{x}/{y}')],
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

interface Choices {
  breaks: number[];
  contours: boolean;
  hillshade: boolean;
  hour: Hour;
  metricId: MetricId;
  periodId: string;
  scene: SceneId;
  theme: Theme;
  threeD: boolean;
}

/** What the scenes add to the basemap, for the current choices. */
function overlays(c: Choices): Overlays {
  return {
    contours: c.contours,
    hillshade: c.hillshade,
    scene: c.scene,
    taxiLayer: {
      id: LAYER,
      paint: {
        'fill-extrusion-color': colorExpr(c.metricId, c.breaks, c.theme),
        'fill-extrusion-height': heightExpr(c.metricId, c.breaks, c.threeD),
        'fill-extrusion-opacity': 0.86,
      },
      source: SOURCE,
      'source-layer': SOURCE_LAYER,
      type: 'fill-extrusion',
    } as LayerSpecification,
    taxiSource: {
      attribution: 'Taxi data: NYC TLC',
      bounds: NYC_BOUNDS,
      maxzoom: 14,
      minzoom: 8,
      promoteId: 'locationid',
      tiles: [taxiTiles(c.periodId, c.hour)],
      type: 'vector',
    },
    theme: c.theme,
    threeD: c.threeD,
  };
}

/** Apply the basemap with every overlay for the choices; MapLibre diffs it against what is shown. */
function restyle(map: MapLibreMap | null, base: StyleSpecification | null, c: Choices) {
  if (map && base) map.setStyle(composeStyle(base, overlays(c), martinTiles));
}

interface Hovered {
  x: number;
  y: number;
  props: Record<string, string | number>;
}

function SourceRow({ name, kind, stats }: { name: string; kind: string; stats: TileStats }) {
  return (
    <div className="source-row">
      <span aria-hidden="true" className="live-dot" />
      <span className="source-name">{name}</span>
      <span className="source-kind">{kind}</span>
      {stats.count > 0 ? (
        <span className="source-nums">
          <span>
            <strong>{stats.count}</strong> tiles
          </span>
          <span>
            <strong>{Math.round(stats.median ?? 0)}</strong> ms
          </span>
        </span>
      ) : (
        <span className="source-nums">waiting</span>
      )}
    </div>
  );
}

export default function DemoMap({ theme }: { theme: Theme }) {
  const container = useRef<HTMLDivElement>(null);
  const mapRef = useRef<MapLibreMap | null>(null);
  const basemap = useRef<StyleSpecification | null>(null);
  const isPhone = useMedia(PHONE);
  const reducedMotion = useMedia('(prefers-reduced-motion: reduce)');

  const [scene, setScene] = useState<SceneId>('taxi');
  const [metricId, setMetricId] = useState<MetricId>('trips');
  const [periodId, setPeriodId] = useState('january');
  const [hour, setHour] = useState<Hour>(-1);
  const [playing, setPlaying] = useState(false);
  const [threeD, setThreeD] = useState(true);
  const [hillshade, setHillshade] = useState(true);
  const [contours, setContours] = useState(true);
  const [breaks, setBreaks] = useState<number[]>([]);
  const [hovered, setHovered] = useState<Hovered | null>(null);
  const periodLabelId = useId();
  const layersLabelId = useId();
  const [sheetOpen, setSheetOpen] = useState(false);
  const [failed, setFailed] = useState(false);
  const taxiStats = useTileStats('/get_trips/');
  const baseStats = useTileStats('/basemap/');
  const hillshadeStats = useTileStats('/hillshade/');
  const contourStats = useTileStats('/contours/');
  const elevationStats = useTileStats('/elevation/');

  const metric = METRICS.find((m) => m.id === metricId) ?? METRICS[0];
  const period = PERIODS.find((p) => p.id === periodId) ?? PERIODS[0];

  // The latest choices, for map callbacks that outlive a render.
  const state = useRef<Choices>({
    breaks,
    contours,
    hillshade,
    hour,
    metricId,
    periodId,
    scene,
    theme,
    threeD,
  });
  useEffect(() => {
    state.current = {
      breaks,
      contours,
      hillshade,
      hour,
      metricId,
      periodId,
      scene,
      theme,
      threeD,
    };
  });

  // Create the map once.
  useEffect(() => {
    if (!container.current) return;
    const phone = window.matchMedia(PHONE).matches;
    const camera = SCENES[0].camera[phone ? 'phone' : 'desktop'];
    const map = new MapLibreMap({
      attributionControl: { compact: true },
      ...camera,
      container: container.current,
      cooperativeGestures: true,
      maxBounds: MAX_BOUNDS,
      maxPitch: 70,
      maxZoom: 16,
      minZoom: 8,
      style: { layers: [], sources: {}, version: 8 },
    });
    mapRef.current = map;
    if (!phone) {
      // Keep the data clear of the control panel.
      map.setPadding({ bottom: 0, left: PANEL_WIDTH + 28, right: 0, top: 0 });
      map.addControl(new NavigationControl({ visualizePitch: true }), 'top-right');
    }
    loadBasemap(state.current.theme)
      .then((style) => {
        basemap.current = style;
        restyle(map, style, state.current);
      })
      .catch(() => setFailed(true));

    // A phone has no room for the attribution text; it stays behind the (i) button.
    // MapLibre opens it again whenever a style change adds attribution, so close it after each one.
    if (phone)
      map.on('styledata', () => {
        container.current
          ?.querySelector('.maplibregl-compact-show')
          ?.classList.remove('maplibregl-compact-show');
      });
    map.on('error', (e) => console.warn(e.error?.message));

    let hoveredId: string | number | undefined;
    const clearHover = () => {
      if (hoveredId !== undefined && map.getSource(SOURCE)) {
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
        if (state.current.scene !== 'taxi' || !map.getSource(SOURCE)) return;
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

  // Theme: load the other basemap style and put the overlays back on it.
  const shownTheme = useRef(theme);
  useEffect(() => {
    if (shownTheme.current === theme) return;
    shownTheme.current = theme;
    loadBasemap(theme)
      .then((style) => {
        basemap.current = style;
        restyle(mapRef.current, style, state.current);
      })
      .catch(() => setFailed(true));
  }, [theme]);

  // Scene, layer switches and 2D/3D change which overlays show and whether the ground is raised.
  // biome-ignore lint/correctness/useExhaustiveDependencies: these choices reach restyle through state.current.
  useEffect(() => {
    restyle(mapRef.current, basemap.current, state.current);
  }, [scene, hillshade, contours, threeD]);

  // A new scene flies the camera to it.
  const shownScene = useRef(scene);
  useEffect(() => {
    const map = mapRef.current;
    if (!map || shownScene.current === scene) return;
    shownScene.current = scene;
    setHovered(null);
    const s = SCENES.find((x) => x.id === scene) ?? SCENES[0];
    const camera = { ...s.camera[isPhone ? 'phone' : 'desktop'], pitch: threeD ? s.pitch3d : 0 };
    if (reducedMotion) map.jumpTo(camera);
    else map.flyTo({ ...camera, duration: 2400 });
  }, [scene, isPhone, threeD, reducedMotion]);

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

  // The 2D/3D switch tilts the camera. Only the switch does: a new scene brings its own pitch,
  // and easing here would cut that flight short.
  const shownThreeD = useRef(threeD);
  useEffect(() => {
    const map = mapRef.current;
    if (!map || shownThreeD.current === threeD) return;
    shownThreeD.current = threeD;
    const s = SCENES.find((x) => x.id === state.current.scene) ?? SCENES[0];
    const pitch = threeD ? s.pitch3d : 0;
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
  const chooseScene = (id: SceneId) => {
    setPlaying(false);
    setScene(id);
  };

  const sceneTabs = (
    <fieldset aria-label="Demo" className="scene-tabs">
      {SCENES.map((s) => (
        <button
          aria-pressed={s.id === scene}
          className="scene-tab"
          key={s.id}
          onClick={() => chooseScene(s.id)}
          type="button"
        >
          <strong>{s.label}</strong>
          <span>{s.kind}</span>
        </button>
      ))}
    </fieldset>
  );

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

  const layersControl = (
    <div>
      <span className="field-label" id={layersLabelId}>
        Layers
      </span>
      <fieldset aria-labelledby={layersLabelId} className="chips">
        <button
          aria-pressed={hillshade}
          className="chip"
          onClick={() => setHillshade(!hillshade)}
          type="button"
        >
          Hillshade
        </button>
        <button
          aria-pressed={contours}
          className="chip"
          onClick={() => setContours(!contours)}
          type="button"
        >
          Contours
        </button>
      </fieldset>
    </div>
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

  const taxi = scene === 'taxi';
  const controls = taxi ? (
    <>
      {metricControl}
      {periodControl}
      {hourControl}
    </>
  ) : (
    <>
      {layersControl}
      <p className="panel-note">
        Martin fetches open elevation tiles, then shades the relief and traces the contour lines for
        each tile it serves.
      </p>
    </>
  );

  const sources = (
    <div className="sources">
      <div className="sources-head">
        <span className="field-label">Served live by Martin</span>
        <a className="sources-link" href={WEB_UI}>
          Inspect in the web UI
        </a>
      </div>
      {taxi ? (
        <SourceRow kind="PostGIS" name="Zones" stats={taxiStats} />
      ) : (
        <>
          <SourceRow kind="baked" name="Hillshade" stats={hillshadeStats} />
          <SourceRow kind="traced" name="Contours" stats={contourStats} />
          {threeD ? <SourceRow kind="proxied" name="Elevation" stats={elevationStats} /> : null}
        </>
      )}
      <SourceRow kind="MBTiles" name="Basemap" stats={baseStats} />
    </div>
  );

  return (
    <div className="map-card">
      {sceneTabs}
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
                <h2>{taxi ? 'NYC taxi pickups' : 'Catskill Mountains'}</h2>
                <p>{taxi ? '9.7M trips in January 2017' : 'Relief made per tile'}</p>
              </div>
              {threeDToggle}
            </header>
            {controls}
          </aside>
        )}

        {isPhone ? (
          <>
            <div className="phone-bar">
              <div>
                <strong>
                  {taxi ? `NYC taxi ${metric.label.toLowerCase()}` : 'Catskill Mountains'}
                </strong>
                <span>
                  {taxi
                    ? `${period.label}, ${hourLabel(hour).toLowerCase()}`
                    : 'Relief made per tile'}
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
                {controls}
                {threeDToggle}
              </section>
            ) : null}
          </>
        ) : null}

        {hovered && taxi ? (
          <div
            className="tooltip"
            role="status"
            style={{
              left: hovered.x,
              top: Math.max(8, hovered.y - 12),
            }}
          >
            <strong>{hovered.props.zone}</strong>
            <span className="tooltip-sub">{hovered.props.borough}</span>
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
        {taxi ? (
          <Legend
            breaks={breaks}
            compact={isPhone}
            empty={EMPTY[theme]}
            metric={metric}
            ramp={RAMPS[theme]}
          />
        ) : (
          <TerrainLegend theme={theme} />
        )}
        {sources}
      </div>
    </div>
  );
}
