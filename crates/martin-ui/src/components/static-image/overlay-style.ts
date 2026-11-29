import type {
  LayerSpecification,
  SourceSpecification,
  StyleSpecification,
} from '@maplibre/maplibre-gl-style-spec';
import type { Feature, FeatureCollection, Position } from 'geojson';
import {
  type Bounds,
  drawsFill,
  drawsOutline,
  type Overlay,
  type OverlayProps,
  positions,
  SPEC_DEFAULTS,
} from './model';

/** Prefix of every source and layer the editor adds, so map clicks can tell overlays from the style. */
export const OVERLAY_PREFIX = 'si-overlay-';
/** Source of the selected overlay's vertex handles. */
export const HANDLES_SOURCE = 'si-handles';
/** Layer of the selected overlay's vertex handles. */
export const HANDLES_LAYER = 'si-handles';
/** Source of the typed bounding box outline. */
export const BOX_SOURCE = 'si-box';
/** Ring of vertex handles: dark, so it reads on any overlay color. */
const HANDLE_RING = '#15152e';

/** Source of the line or area being drawn. */
export const DRAFT_SOURCE = 'si-draft';

type Paint = Record<string, unknown>;

function pick(props: OverlayProps, prefix: string, layout: readonly string[]) {
  const paint: Paint = {};
  const lay: Paint = {};
  for (const [k, v] of Object.entries(props)) {
    if (!k.startsWith(prefix) || v === undefined) continue;
    if (layout.includes(k)) lay[k] = v;
    else paint[k] = v;
  }
  return { layout: lay, paint };
}

/** The layers Martin adds for `overlay`, with the same literal paint, so the map previews the render. */
export function overlayLayers(overlay: Overlay, index: number): LayerSpecification[] {
  const source = `${OVERLAY_PREFIX}${index}`;
  const id = (kind: string) => `${source}-${kind}`;
  const circle = pick(overlay.props, 'circle-', []);
  const line = pick(overlay.props, 'line-', ['line-cap', 'line-join']);
  const fill = pick(overlay.props, 'fill-', []);
  switch (overlay.kind) {
    case 'marker':
      return [{ id: id('circle'), source, type: 'circle', ...circle } as LayerSpecification];
    case 'line':
      return [{ id: id('line'), source, type: 'line', ...line } as LayerSpecification];
    case 'area':
      return [
        ...(drawsFill(overlay.props)
          ? [{ id: id('fill'), source, type: 'fill', ...fill } as LayerSpecification]
          : []),
        ...(drawsOutline(overlay.props)
          ? [{ id: id('line'), source, type: 'line', ...line } as LayerSpecification]
          : []),
      ];
  }
}

/** One GeoJSON source per overlay, as Martin adds them. */
export function overlaySources(overlays: readonly Overlay[]): Record<string, SourceSpecification> {
  return Object.fromEntries(
    overlays.map((o, i) => [
      `${OVERLAY_PREFIX}${i}`,
      { data: o.geometry, type: 'geojson' } satisfies SourceSpecification,
    ]),
  );
}

/** A line or area being drawn: placed vertices plus the pointer. */
export interface Draft {
  kind: 'line' | 'area';
  vertices: Position[];
  pointer: Position | null;
}

const EMPTY: FeatureCollection = { features: [], type: 'FeatureCollection' };

function point(coordinates: Position, properties: Record<string, unknown>): Feature {
  return { geometry: { coordinates, type: 'Point' }, properties, type: 'Feature' };
}

/** Vertex handles of the selected overlay, each carrying its index. */
export function handleFeatures(overlay: Overlay | undefined): FeatureCollection {
  if (!overlay) return EMPTY;
  return {
    features: positions(overlay).map((p, i) => point(p, { index: i })),
    type: 'FeatureCollection',
  };
}

/** The in-progress shape of `draft`, including the segment to the pointer. */
export function draftFeatures(draft: Draft | null): FeatureCollection {
  if (!draft || draft.vertices.length === 0) return EMPTY;
  const path = draft.pointer ? [...draft.vertices, draft.pointer] : draft.vertices;
  const features: Feature[] = draft.vertices.map((p, i) => point(p, { first: i === 0 }));
  if (draft.kind === 'area' && path.length >= 3) {
    features.unshift({
      geometry: { coordinates: [[...path, path[0]]], type: 'Polygon' },
      properties: {},
      type: 'Feature',
    });
  }
  if (path.length >= 2) {
    features.unshift({
      geometry: { coordinates: path, type: 'LineString' },
      properties: {},
      type: 'Feature',
    });
  }
  return { features, type: 'FeatureCollection' };
}

/** The outline of a typed bounding box, or nothing. */
function boxFeatures(box: Bounds | null): FeatureCollection {
  if (!box) return EMPTY;
  const [w, s, e, n] = box;
  return {
    features: [
      {
        geometry: {
          coordinates: [
            [w, s],
            [e, s],
            [e, n],
            [w, n],
            [w, s],
          ],
          type: 'LineString',
        },
        properties: {},
        type: 'Feature',
      },
    ],
    type: 'FeatureCollection',
  };
}

/** `base` with the overlays on top, then the editing aids in `accent`, sized up by `scale` so they keep their screen size. */
export function composeStyle(
  base: StyleSpecification,
  overlays: readonly Overlay[],
  selected: Overlay | undefined,
  draft: Draft | null,
  accent: string,
  scale: number,
  box: Bounds | null,
): StyleSpecification {
  return {
    ...base,
    layers: [
      ...base.layers,
      ...overlays.flatMap(overlayLayers),
      {
        filter: ['==', ['geometry-type'], 'Polygon'],
        id: `${DRAFT_SOURCE}-fill`,
        paint: { 'fill-color': accent, 'fill-opacity': 0.12 },
        source: DRAFT_SOURCE,
        type: 'fill',
      },
      {
        filter: ['==', ['geometry-type'], 'LineString'],
        id: `${DRAFT_SOURCE}-line`,
        layout: { 'line-cap': 'round', 'line-join': 'round' },
        paint: { 'line-color': accent, 'line-dasharray': [2, 1.5], 'line-width': 2 * scale },
        source: DRAFT_SOURCE,
        type: 'line',
      },
      {
        filter: ['==', ['geometry-type'], 'Point'],
        id: `${DRAFT_SOURCE}-vertex`,
        paint: {
          'circle-color': ['case', ['get', 'first'], accent, '#ffffff'],
          'circle-radius': ['case', ['get', 'first'], 6 * scale, 4.5 * scale],
          'circle-stroke-color': accent,
          'circle-stroke-width': 2 * scale,
        },
        source: DRAFT_SOURCE,
        type: 'circle',
      },
      {
        id: HANDLES_LAYER,
        paint:
          selected?.kind === 'marker'
            ? {
                'circle-color': 'rgba(0,0,0,0)',
                'circle-radius':
                  (selected.props['circle-radius'] ?? SPEC_DEFAULTS['circle-radius']) +
                  (selected.props['circle-stroke-width'] ?? 0) +
                  5 * scale,
                'circle-stroke-color': accent,
                'circle-stroke-width': 2 * scale,
              }
            : {
                'circle-color': '#ffffff',
                'circle-radius': 5 * scale,
                'circle-stroke-color': HANDLE_RING,
                'circle-stroke-width': 1.5 * scale,
              },
        source: HANDLES_SOURCE,
        type: 'circle',
      },
      {
        id: BOX_SOURCE,
        layout: { 'line-join': 'miter' },
        paint: { 'line-color': accent, 'line-dasharray': [3, 2], 'line-width': 1.5 * scale },
        source: BOX_SOURCE,
        type: 'line',
      },
    ],
    sources: {
      ...base.sources,
      ...overlaySources(overlays),
      [DRAFT_SOURCE]: { data: draftFeatures(draft), type: 'geojson' },
      [HANDLES_SOURCE]: { data: handleFeatures(selected), type: 'geojson' },
      [BOX_SOURCE]: { data: boxFeatures(box), type: 'geojson' },
    },
  };
}
