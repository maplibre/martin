import type { Feature, FeatureCollection, LineString, Point, Polygon, Position } from 'geojson';

/** What a drawn overlay is: a circle marker, a line, or a filled area. */
export type OverlayKind = 'marker' | 'line' | 'area';

/** Style keys Martin reads from an overlay feature's properties. */
export interface OverlayProps {
  'circle-color'?: string;
  'circle-opacity'?: number;
  'circle-radius'?: number;
  'circle-stroke-color'?: string;
  'circle-stroke-opacity'?: number;
  'circle-stroke-width'?: number;
  'line-color'?: string;
  'line-opacity'?: number;
  'line-width'?: number;
  'line-cap'?: LineCap;
  'line-join'?: LineJoin;
  'fill-color'?: string;
  'fill-opacity'?: number;
  'fill-outline-color'?: string;
}

/** Name of one overlay style key. */
export type OverlayKey = keyof OverlayProps;

/** Values Martin accepts for `line-cap`. */
export const LINE_CAPS = ['butt', 'round', 'square'] as const;
/** Ending of an overlay line. */
export type LineCap = (typeof LINE_CAPS)[number];
/** Values Martin accepts for `line-join`. */
export const LINE_JOINS = ['miter', 'bevel', 'round'] as const;
/** Corner of an overlay line. */
export type LineJoin = (typeof LINE_JOINS)[number];

/** Geometry of each overlay kind. */
export interface OverlayGeometry {
  marker: Point;
  line: LineString;
  area: Polygon;
}

/** One drawn feature, sent to Martin as a GeoJSON feature. */
export type Overlay = {
  [K in OverlayKind]: {
    /** Stable id within the editor, never sent. */
    id: string;
    /** Name shown in the list, never sent. */
    name: string;
    kind: K;
    geometry: OverlayGeometry[K];
    props: OverlayProps;
  };
}[OverlayKind];

/** MapLibre's default of each overlay key, what Martin draws when the key is unset. */
export const SPEC_DEFAULTS = {
  'circle-color': '#000000',
  'circle-opacity': 1,
  'circle-radius': 5,
  'circle-stroke-color': '#000000',
  'circle-stroke-opacity': 1,
  'circle-stroke-width': 0,
  'fill-color': '#000000',
  'fill-opacity': 1,
  'line-cap': 'butt',
  'line-color': '#000000',
  'line-join': 'miter',
  'line-opacity': 1,
  'line-width': 1,
} as const satisfies Omit<Required<OverlayProps>, 'fill-outline-color'>;

/** Style a newly drawn overlay of each kind starts with, in `color`. */
export function startingProps(kind: OverlayKind, color: string): OverlayProps {
  switch (kind) {
    case 'marker':
      return {
        'circle-color': color,
        'circle-radius': 8,
        'circle-stroke-color': '#ffffff',
        'circle-stroke-width': 2,
      };
    case 'line':
      return { 'line-cap': 'round', 'line-color': color, 'line-join': 'round', 'line-width': 4 };
    case 'area':
      return { 'fill-color': color, 'fill-opacity': 0.25, 'line-color': color, 'line-width': 2 };
  }
}

/** Whether Martin draws this area's interior: when a `fill-*` key is set, or no `line-*` key is. */
export function drawsFill(props: OverlayProps): boolean {
  return setKeys(props).some((k) => k.startsWith('fill-')) || !drawsOutline(props);
}

/** Whether Martin draws an outline around this area: when any `line-*` key is set. */
export function drawsOutline(props: OverlayProps): boolean {
  return setKeys(props).some((k) => k.startsWith('line-'));
}

/** Keys that will reach Martin: `JSON.stringify` drops the ones holding `undefined`. */
function setKeys(props: OverlayProps): string[] {
  return Object.entries(props)
    .filter(([, v]) => v !== undefined)
    .map(([k]) => k);
}

/** What the static image looks at: a center with zoom, bearing and pitch, or a bounding box. */
export type Camera =
  | { kind: 'center'; lon: number; lat: number; zoom: number; bearing: number; pitch: number }
  | { kind: 'bounds'; bounds: Bounds };

/** `[west, south, east, north]` in degrees. */
export type Bounds = [number, number, number, number];

/** Image formats the static endpoint encodes. */
export const FORMATS = ['png', 'jpg', 'webp'] as const;
/** Image format of a static image. */
export type Format = (typeof FORMATS)[number];

/** Pixel size of the image before the pixel ratio, and that ratio. */
export interface ImageSize {
  width: number;
  height: number;
  scale: number;
}

const round = (n: number, digits: number) => {
  const r = Number(n.toFixed(digits));
  return Object.is(r, -0) ? 0 : r;
};

/** The `{camera}` path segment: `lon,lat,zoom[@bearing[,pitch]]` or `west,south,east,north`. */
export function cameraSegment(camera: Camera): string {
  if (camera.kind === 'bounds') return camera.bounds.map((v) => round(v, 5)).join(',');
  const base = `${round(camera.lon, 5)},${round(camera.lat, 5)},${round(camera.zoom, 2)}`;
  const bearing = round(camera.bearing, 1);
  const pitch = round(camera.pitch, 1);
  if (pitch !== 0) return `${base}@${bearing},${pitch}`;
  if (bearing !== 0) return `${base}@${bearing}`;
  return base;
}

/** The `{size}` path segment: `WIDTHxHEIGHT`, with `@{n}x` when the scale is not 1. */
export function sizeSegment({ width, height, scale }: ImageSize): string {
  return scale === 1 ? `${width}x${height}` : `${width}x${height}@${scale}x`;
}

/** Path of the static image of `style`, relative to Martin's root. */
export function staticPath(style: string, camera: Camera, size: ImageSize, format: Format): string {
  return `/style/${encodeURIComponent(style)}/static/${cameraSegment(camera)}/${sizeSegment(size)}.${format}`;
}

/** An object with keys in the given order, so snippets read `type` first as GeoJSON usually does. */
const ordered = <T>(entries: [string, unknown][]) => Object.fromEntries(entries) as T;

/** The `POST` body Martin draws on top of the style, or `null` when there is nothing to draw. */
export function overlayBody(overlays: readonly Overlay[]): FeatureCollection | null {
  if (overlays.length === 0) return null;
  const features = overlays.map((o) =>
    ordered<Feature>([
      ['type', 'Feature'],
      [
        'geometry',
        ordered([
          ['type', o.geometry.type],
          ['coordinates', o.geometry.coordinates],
        ]),
      ],
      ['properties', { ...o.props }],
    ]),
  );
  return ordered([
    ['type', 'FeatureCollection'],
    ['features', features],
  ]);
}

const ESCAPED_QUOTE = "'\\''";
const quote = (s: string) => `'${s.replaceAll("'", ESCAPED_QUOTE)}'`;

/** A `curl` command that saves the image as `map.{format}`. */
export function curlCommand(url: string, body: FeatureCollection | null, format: Format): string {
  const out = `-o map.${format}`;
  if (!body) return `curl ${quote(url)} ${out}`;
  return [
    `curl -X POST ${quote(url)} \\`,
    `  -H 'Content-Type: application/json' \\`,
    `  -d ${quote(JSON.stringify(body))} \\`,
    `  ${out}`,
  ].join('\n');
}

/** A `fetch` call that resolves to the image as a `Blob`. */
export function fetchSnippet(url: string, body: FeatureCollection | null): string {
  if (!body) return `const image = await fetch(${JSON.stringify(url)}).then((r) => r.blob());`;
  return [
    `const overlay = ${JSON.stringify(body, null, 2)};`,
    '',
    `const image = await fetch(${JSON.stringify(url)}, {`,
    `  method: 'POST',`,
    `  headers: { 'Content-Type': 'application/json' },`,
    '  body: JSON.stringify(overlay),',
    '}).then((r) => r.blob());',
  ].join('\n');
}

/** An `<img>` tag for a `GET` image. */
export function imgTag(url: string, size: ImageSize, alt: string): string {
  return `<img src="${url}" width="${size.width}" height="${size.height}" alt="${alt.replaceAll('"', '&quot;')}">`;
}

/** A rectangle inside the map, in CSS pixels from its top left corner. */
export interface Rect {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** The largest rectangle of `aspect` (width / height) centered in `area`, keeping `inset` pixels free on every side. */
export function fitFrame(
  area: { width: number; height: number },
  aspect: number,
  inset: number,
): Rect {
  const maxW = Math.max(1, area.width - 2 * inset);
  const maxH = Math.max(1, area.height - 2 * inset);
  const width = Math.min(maxW, maxH * aspect);
  const height = width / aspect;
  return { height, left: (area.width - width) / 2, top: (area.height - height) / 2, width };
}

/** `overlay` with the outer-ring vertex at `index` moved to `to`, or shifted whole by `dx`, `dy` when `index` is `null`. */
export function moveOverlay(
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
      const [outer, ...holes] = overlay.geometry.coordinates;
      const last = outer.length - 1;
      const ring = outer.map((p, i) =>
        index === null ? shift(p) : i === index || (index === 0 && i === last) ? to : p,
      );
      const inner = index === null ? holes.map((hole) => hole.map(shift)) : holes;
      return { ...overlay, geometry: { coordinates: [ring, ...inner], type: 'Polygon' } };
    }
  }
}

/** `value` as indented JSON, with every array of numbers, such as a coordinate pair, on one line. */
export function compactJson(value: unknown, indent = ''): string {
  const inner = `${indent}  `;
  if (Array.isArray(value)) {
    if (value.length === 0) return '[]';
    if (value.every((v) => typeof v === 'number')) return `[${value.join(', ')}]`;
    const items = value.map((v) => inner + compactJson(v, inner));
    return `[\n${items.join(',\n')}\n${indent}]`;
  }
  if (value !== null && typeof value === 'object') {
    const entries = Object.entries(value);
    if (entries.length === 0) return '{}';
    const items = entries.map(([k, v]) => `${inner + JSON.stringify(k)}: ${compactJson(v, inner)}`);
    return `{\n${items.join(',\n')}\n${indent}}`;
  }
  return JSON.stringify(value);
}

/** Every position of an overlay, outer ring once. */
export function positions(overlay: Overlay): Position[] {
  switch (overlay.kind) {
    case 'marker':
      return [overlay.geometry.coordinates];
    case 'line':
      return overlay.geometry.coordinates;
    case 'area':
      return overlay.geometry.coordinates[0].slice(0, -1);
  }
}

/** Bounds of every overlay, or `null` without overlays. */
export function overlayBounds(overlays: readonly Overlay[]): Bounds | null {
  const all = overlays.flatMap(positions);
  if (all.length === 0) return null;
  const lons = all.map((p) => p[0]);
  const lats = all.map((p) => p[1]);
  return [Math.min(...lons), Math.min(...lats), Math.max(...lons), Math.max(...lats)];
}

/** `bounds` grown by `fraction` of its size on every side, and to at least `minSpan` degrees. */
export function padBounds(bounds: Bounds, fraction: number, minSpan = 0.01): Bounds {
  const [w, s, e, n] = bounds;
  const dx = Math.max(e - w, minSpan) * fraction + Math.max(0, minSpan - (e - w)) / 2;
  const dy = Math.max(n - s, minSpan) * fraction + Math.max(0, minSpan - (n - s)) / 2;
  return [
    Math.max(-180, w - dx),
    Math.max(-85.0511, s - dy),
    Math.min(180, e + dx),
    Math.min(85.0511, n + dy),
  ];
}

/** Overlays from a pasted GeoJSON `FeatureCollection`, `Feature` or geometry, multi-geometries split into parts and malformed parts skipped. */
export function parseOverlays(
  text: string,
  nextId: () => string,
): { overlays: Overlay[]; skipped: number } {
  const json: unknown = JSON.parse(text);
  const features = asFeatures(json);
  const overlays: Overlay[] = [];
  let skipped = 0;
  for (const feature of features) {
    const props = pickStyleProps(feature.properties);
    const { parts, invalid } = splitGeometry(feature.geometry);
    skipped += parts.length === 0 ? Math.max(invalid, 1) : invalid;
    for (const part of parts) {
      const id = nextId();
      const name = typeof feature.properties?.name === 'string' ? feature.properties.name : '';
      overlays.push({ ...part, id, name, props } as Overlay);
    }
  }
  return { overlays, skipped };
}

interface LooseFeature {
  geometry: { type: string; coordinates?: unknown } | null;
  properties: Record<string, unknown> | null;
}

function asFeatures(json: unknown): LooseFeature[] {
  if (!json || typeof json !== 'object' || !('type' in json)) {
    throw new Error('Expected GeoJSON with a "type"');
  }
  const value = json as { type: string; features?: unknown; geometry?: unknown };
  if (value.type === 'FeatureCollection') {
    if (!Array.isArray(value.features)) throw new Error('"features" must be an array');
    return value.features as LooseFeature[];
  }
  if (value.type === 'Feature') return [value as unknown as LooseFeature];
  return [{ geometry: value as LooseFeature['geometry'], properties: null }];
}

function isPosition(p: unknown): p is Position {
  return (
    Array.isArray(p) && p.length >= 2 && p.every((n) => typeof n === 'number' && Number.isFinite(n))
  );
}

function isLine(c: unknown): c is Position[] {
  return Array.isArray(c) && c.length >= 2 && c.every(isPosition);
}

function isPolygon(c: unknown): c is Position[][] {
  return (
    Array.isArray(c) &&
    c.length > 0 &&
    c.every((ring) => Array.isArray(ring) && ring.length >= 4 && ring.every(isPosition))
  );
}

interface Part {
  kind: OverlayKind;
  geometry: Point | LineString | Polygon;
}

/** The drawable parts of `geometry`, and how many parts had coordinates of the wrong shape. */
function splitGeometry(geometry: LooseFeature['geometry']): { parts: Part[]; invalid: number } {
  if (!geometry || !Array.isArray(geometry.coordinates)) return { invalid: 0, parts: [] };
  const coords: unknown[] = geometry.coordinates;
  const single = geometry.type.startsWith('Multi') ? coords : [coords];
  const parts: Part[] = [];
  let invalid = 0;
  for (const c of single) {
    if ((geometry.type === 'Point' || geometry.type === 'MultiPoint') && isPosition(c)) {
      parts.push({ geometry: { coordinates: c, type: 'Point' }, kind: 'marker' });
    } else if (
      (geometry.type === 'LineString' || geometry.type === 'MultiLineString') &&
      isLine(c)
    ) {
      parts.push({ geometry: { coordinates: c, type: 'LineString' }, kind: 'line' });
    } else if ((geometry.type === 'Polygon' || geometry.type === 'MultiPolygon') && isPolygon(c)) {
      parts.push({ geometry: { coordinates: c, type: 'Polygon' }, kind: 'area' });
    } else {
      invalid++;
    }
  }
  return { invalid, parts };
}

const STYLE_KEYS = new Set<string>([
  ...Object.keys(SPEC_DEFAULTS),
  'fill-outline-color',
] satisfies string[]);

function pickStyleProps(properties: Record<string, unknown> | null): OverlayProps {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(properties ?? {})) {
    if (STYLE_KEYS.has(k) && (typeof v === 'string' || typeof v === 'number')) out[k] = v;
  }
  return out as OverlayProps;
}
