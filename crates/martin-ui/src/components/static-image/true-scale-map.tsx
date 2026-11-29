import type { StyleSpecification } from '@maplibre/maplibre-gl-style-spec';
import { Map as MapLibre } from 'maplibre-gl';
import { type CSSProperties, useEffect, useEffectEvent, useRef } from 'react';
import 'maplibre-gl/dist/maplibre-gl.css';
import { mltAcceptTransformRequest } from '@/lib/mlt';

const HASH_CAMERA = /map=([\d.]+)\/(-?[\d.]+)\/(-?[\d.]+)/;

/** Props of {@link TrueScaleMap}. */
export interface TrueScaleMapProps {
  /** Style to render; changes are applied as a diff. */
  style: StyleSpecification;
  /** Width and height of the area the map fills, in CSS pixels. */
  area: { width: number; height: number };
  /** Output pixels per CSS pixel: the map is laid out this much larger and scaled down to fit. */
  scale: number;
  /** Called once with the map instance. */
  onReady?: (map: MapLibre) => void;
}

function cameraFromHash(): { zoom: number; center: [number, number] } | undefined {
  const m = HASH_CAMERA.exec(window.location.hash);
  return m ? { center: [Number(m[3]), Number(m[2])], zoom: Number(m[1]) } : undefined;
}

function writeHash(m: MapLibre) {
  const { lat, lng } = m.getCenter();
  const url = new URL(window.location.href);
  url.hash = `map=${m.getZoom().toFixed(2)}/${lat.toFixed(5)}/${lng.toFixed(5)}`;
  window.history.replaceState(window.history.state, '', url);
}

/**
 * A map laid out in output pixels and scaled down to `area`, so it draws labels, line widths and
 * detail at the zoom Martin renders, while the canvas keeps the screen's resolution.
 */
export function TrueScaleMap({ style, area, scale, onReady }: TrueScaleMapProps) {
  const container = useRef<HTMLDivElement>(null);
  const map = useRef<MapLibre | null>(null);
  const applied = useRef(style);
  const notifyReady = useEffectEvent((m: MapLibre) => onReady?.(m));
  const pixelRatio = (window.devicePixelRatio || 1) / scale;
  const initialPixelRatio = useRef(pixelRatio);

  useEffect(() => {
    if (!container.current) return;
    const m = new MapLibre({
      attributionControl: { compact: true },
      container: container.current,
      pixelRatio: initialPixelRatio.current,
      style: applied.current,
      transformRequest: mltAcceptTransformRequest(() => map.current ?? undefined),
      ...cameraFromHash(),
    });
    m.on('moveend', () => writeHash(m));
    m.once('load', () => {
      const attribution = m.getContainer().querySelector('.maplibregl-ctrl-attrib');
      attribution?.classList.remove('maplibregl-compact-show');
      attribution?.removeAttribute('open');
    });
    map.current = m;
    notifyReady(m);
    return () => {
      m.remove();
      map.current = null;
    };
  }, []);

  // MapLibre follows the container's size itself; only the pixel ratio needs pushing.
  useEffect(() => {
    map.current?.setPixelRatio(pixelRatio);
  }, [pixelRatio]);

  useEffect(() => {
    if (applied.current === style) return;
    applied.current = style;
    map.current?.setStyle(style as Parameters<MapLibre['setStyle']>[0], { diff: true });
  }, [style]);

  // MapLibre's unlayered `.maplibregl-map { position: relative }` beats Tailwind's layered utilities, so position inline.
  const css: CSSProperties = {
    height: area.height * scale,
    left: 0,
    position: 'absolute',
    top: 0,
    transform: `scale(${1 / scale})`,
    transformOrigin: '0 0',
    width: area.width * scale,
    ['--si-scale' as string]: scale,
  };
  return (
    <div
      className="[&_.maplibregl-ctrl-bottom-right]:origin-bottom-right [&_.maplibregl-ctrl-bottom-right]:scale-(--si-scale)"
      ref={container}
      style={css}
    />
  );
}
