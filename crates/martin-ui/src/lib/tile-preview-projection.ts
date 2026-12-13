import { addProjection, type StyleSpecification } from 'maplibre-gl';

export interface PreviewTileGrid {
  crs: string;
  extentAtZoom0: number;
  matrixAtZoom0?: [number, number];
  origin: [number, number];
}

type PreviewProjection =
  | { type: 'mercator' }
  | { type: 'custom'; crs: string; center: [number, number]; style: StyleSpecification }
  | { type: 'unsupported'; crs: string };

const WEB_MERCATOR_EXTENT = 40_075_016.685_578_5;
const registered = new Set<string>();

// WGS 84 / North Pole LAEA Europe. See https://epsg.io/3575.
const NORTH_POLE_LAEA = '+proj=laea +lat_0=90 +lon_0=10 +datum=WGS84 +units=m +no_defs';

export async function preparePreviewProjection(grid?: PreviewTileGrid): Promise<PreviewProjection> {
  if (!grid) return { type: 'mercator' };

  const { crs, extentAtZoom0, matrixAtZoom0 = [1, 1], origin } = grid;
  const unsupported = { crs, type: 'unsupported' } as const;
  if (
    matrixAtZoom0[0] !== 1 ||
    matrixAtZoom0[1] !== 1 ||
    !Number.isFinite(extentAtZoom0) ||
    extentAtZoom0 <= 0 ||
    origin.length !== 2 ||
    !origin.every(Number.isFinite)
  ) {
    return unsupported;
  }
  if (
    crs === 'EPSG:3857' &&
    extentAtZoom0 === WEB_MERCATOR_EXTENT &&
    origin[0] === -WEB_MERCATOR_EXTENT / 2 &&
    origin[1] === WEB_MERCATOR_EXTENT / 2
  ) {
    return { type: 'mercator' };
  }

  const { default: proj4 } = await import('proj4');
  if (crs !== 'EPSG:3575' && !proj4.defs(crs)) return unsupported;

  const projection = proj4('EPSG:4326', crs === 'EPSG:3575' ? NORTH_POLE_LAEA : crs);
  const center = projection.inverse<[number, number]>([
    origin[0] + extentAtZoom0 / 2,
    origin[1] - extentAtZoom0 / 2,
  ]);
  if (!center.every(Number.isFinite)) return unsupported;

  // The same CRS can have several grids. Key the registration by its tile geometry.
  const name = `martin:${crs}:${origin.join(',')}:${extentAtZoom0}`;
  if (!registered.has(name)) {
    addProjection({ name, projection, tileMatrixSet: { extentAtZoom0, origin } });
    registered.add(name);
  }

  return {
    center,
    crs,
    style: { layers: [], projection: { type: name }, sources: {}, version: 8 },
    type: 'custom',
  };
}
