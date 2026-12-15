/** The map's scenes: each shows a different kind of source that Martin serves. */
import type {
  LayerSpecification,
  SourceSpecification,
  StyleSpecification,
  TerrainSpecification,
} from 'maplibre-gl';
import type { Theme } from './lib';

export type SceneId = 'taxi' | 'terrain';

interface Camera {
  bearing: number;
  center: [number, number];
  pitch: number;
  zoom: number;
}

export interface Scene {
  id: SceneId;
  /** The tab's title. */
  label: string;
  /** The tab's second line: what kind of source it shows. */
  kind: string;
  camera: { desktop: Camera; phone: Camera };
  /** Pitch when the 2D/3D switch is on 3D. */
  pitch3d: number;
}

export const SCENES: Scene[] = [
  {
    camera: {
      // On a phone, turn the map so Manhattan runs up the screen.
      desktop: { bearing: -20, center: [-73.94, 40.74], pitch: 50, zoom: 10.9 },
      phone: { bearing: 29, center: [-73.965, 40.745], pitch: 50, zoom: 10.75 },
    },
    id: 'taxi',
    kind: 'Live from PostGIS',
    label: 'Taxi trips',
    pitch3d: 50,
  },
  {
    camera: {
      // From the Hudson valley, looking west up at the Catskill escarpment.
      desktop: { bearing: -80, center: [-74.17, 42.14], pitch: 66, zoom: 11.1 },
      phone: { bearing: -80, center: [-74.17, 42.14], pitch: 60, zoom: 10.4 },
    },
    id: 'terrain',
    kind: 'Shaded and traced live',
    label: 'Terrain',
    pitch3d: 66,
  },
];

/** Everything the scenes need on top of the basemap, for one set of choices. */
export interface Overlays {
  scene: SceneId;
  theme: Theme;
  threeD: boolean;
  hillshade: boolean;
  contours: boolean;
  /** The taxi source and layer, as the taxi controls currently have them. */
  taxiSource: SourceSpecification;
  taxiLayer: LayerSpecification;
}

export const TERRAIN_SOURCE = 'elevation';
export const CONTOUR_SOURCE = 'contours';
export const CONTOUR_LAYERS = ['contour-lines', 'contour-labels'];

export const CONTOUR_INK = {
  dark: { halo: '#14131c', label: '#d9d4c7', line: '#b8ad94' },
  light: { halo: '#f6f5f1', label: '#6b5532', line: '#8a6d3b' },
} as const;

const HILLSHADE_OPACITY = { dark: 0.55, light: 0.85 } as const;

function terrainSources(tiles: (path: string) => string): Record<string, SourceSpecification> {
  return {
    [CONTOUR_SOURCE]: {
      attribution:
        '<a href="https://github.com/tilezen/joerd/blob/master/docs/attribution.md">Elevation: Mapzen, USGS</a>',
      maxzoom: 14,
      minzoom: 9,
      tiles: [tiles('/contours/{z}/{x}/{y}')],
      type: 'vector',
    },
    [TERRAIN_SOURCE]: {
      encoding: 'terrarium',
      maxzoom: 12,
      tileSize: 256,
      tiles: [tiles('/elevation/{z}/{x}/{y}')],
      type: 'raster-dem',
    },
    hillshade: {
      maxzoom: 14,
      tileSize: 512,
      tiles: [tiles('/hillshade/{z}/{x}/{y}')],
      type: 'raster',
    },
  };
}

function terrainLayers(o: Overlays): { below: LayerSpecification[]; above: LayerSpecification[] } {
  const on = o.scene === 'terrain';
  const visible = (show: boolean) => (on && show ? 'visible' : 'none') as 'visible' | 'none';
  const ink = CONTOUR_INK[o.theme];
  return {
    above: [
      {
        id: 'contour-lines',
        layout: { 'line-join': 'round', visibility: visible(o.contours) },
        paint: {
          'line-color': ink.line,
          'line-opacity': ['case', ['get', 'major'], 0.95, 0.55],
          'line-width': ['case', ['get', 'major'], 1.3, 0.6],
        },
        source: CONTOUR_SOURCE,
        'source-layer': 'contour',
        type: 'line',
      },
      {
        filter: ['==', ['get', 'major'], true],
        id: 'contour-labels',
        layout: {
          'symbol-placement': 'line',
          'text-field': ['concat', ['to-string', ['get', 'ele']], ' m'],
          'text-font': ['Noto Sans Regular'],
          'text-size': 11,
          visibility: visible(o.contours),
        },
        paint: {
          'text-color': ink.label,
          'text-halo-color': ink.halo,
          'text-halo-width': 1.4,
        },
        source: CONTOUR_SOURCE,
        'source-layer': 'contour',
        type: 'symbol',
      },
    ],
    below: [
      {
        id: 'hillshade',
        layout: { visibility: visible(o.hillshade) },
        paint: { 'raster-opacity': HILLSHADE_OPACITY[o.theme] },
        source: 'hillshade',
        type: 'raster',
      },
    ],
  };
}

/** Overlays go above the roads and under the labels: before the first symbol layer after the last line layer. */
export function overlaySlot(layers: readonly { type: string }[]): number {
  let lastLine = -1;
  for (const [i, l] of layers.entries()) if (l.type === 'line') lastLine = i;
  const slot = layers.findIndex((l, i) => i > lastLine && l.type === 'symbol');
  return slot < 0 ? layers.length : slot;
}

/** The basemap style with every scene's sources and layers in it, only the current scene's shown. */
export function composeStyle(
  base: StyleSpecification,
  o: Overlays,
  tiles: (path: string) => string,
): StyleSpecification {
  const terrain = terrainLayers(o);
  const taxi = {
    ...o.taxiLayer,
    layout: { visibility: o.scene === 'taxi' ? 'visible' : 'none' },
  } as LayerSpecification;
  const layers = [...base.layers];
  // Relief sits over the land fills, which turn opaque at higher zooms, and under the water,
  // so lakes and the river stay flat. The water moves up from under the land fills to allow that.
  const waterAt = layers.findIndex((l) => l.id === 'water');
  const water = waterAt < 0 ? [] : layers.splice(waterAt, 1);
  const landTop = layers.findIndex((l) => l.type !== 'background' && l.type !== 'fill');
  layers.splice(landTop < 0 ? layers.length : landTop, 0, ...terrain.below, ...water);
  layers.splice(overlaySlot(layers), 0, taxi, ...terrain.above);
  const showTerrain = o.scene === 'terrain' && o.threeD;
  const terrainSpec: TerrainSpecification | undefined = showTerrain
    ? { exaggeration: 1.8, source: TERRAIN_SOURCE }
    : undefined;
  return {
    ...base,
    layers,
    sources: { ...base.sources, ...terrainSources(tiles), taxi: o.taxiSource },
    ...(terrainSpec ? { terrain: terrainSpec } : {}),
  };
}
