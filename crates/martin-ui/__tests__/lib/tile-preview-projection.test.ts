import { addProjection } from 'maplibre-gl';
import { describe, expect, it, vi } from 'vitest';
import { preparePreviewProjection } from '@/lib/tile-preview-projection';

vi.mock('maplibre-gl', () => ({ addProjection: vi.fn() }));

const polarGrid = {
  crs: 'EPSG:3575',
  extentAtZoom0: 8_000_000,
  origin: [-4_000_000, 4_000_000] as [number, number],
};

describe('tile preview projection', () => {
  it('keeps legacy sources and the standard Web Mercator grid on the default preview', async () => {
    expect(await preparePreviewProjection()).toStrictEqual({ type: 'mercator' });
    const extent = 40_075_016.685_578_5;
    expect(
      await preparePreviewProjection({
        crs: 'EPSG:3857',
        extentAtZoom0: extent,
        origin: [-extent / 2, extent / 2],
      }),
    ).toStrictEqual({ type: 'mercator' });
  });

  it('registers the reported polar grid and centers the preview on the grid', async () => {
    const result = await preparePreviewProjection(polarGrid);
    if (result.type !== 'custom') throw new Error('Expected a polar preview');
    expect(result.center[1]).toBeCloseTo(90);
    expect(addProjection).toHaveBeenCalledWith(
      expect.objectContaining({
        name: result.style.projection?.type,
        tileMatrixSet: { extentAtZoom0: polarGrid.extentAtZoom0, origin: polarGrid.origin },
      }),
    );
    const lastCall = vi.mocked(addProjection).mock.lastCall;
    const projected = lastCall?.[0].projection.forward([10, 80]);
    expect(projected?.[0]).toBeCloseTo(0);
    expect(projected?.[1]).toBeLessThan(0);
  });

  it('reuses a registered grid and separates different grids in the same CRS', async () => {
    vi.mocked(addProjection).mockClear();
    const first = await preparePreviewProjection({ ...polarGrid, origin: [-2_000_000, 2_000_000] });
    expect(
      await preparePreviewProjection({ ...polarGrid, origin: [-2_000_000, 2_000_000] }),
    ).toStrictEqual(first);
    const second = await preparePreviewProjection({
      ...polarGrid,
      origin: [-3_000_000, 3_000_000],
    });
    expect(second).not.toStrictEqual(first);
    expect(addProjection).toHaveBeenCalledTimes(2);
  });

  it('rejects an unknown CRS or a multi-tile zoom-zero grid', async () => {
    expect(await preparePreviewProjection({ ...polarGrid, crs: 'unknown:map' })).toStrictEqual({
      crs: 'unknown:map',
      type: 'unsupported',
    });
    expect(await preparePreviewProjection({ ...polarGrid, matrixAtZoom0: [2, 1] })).toStrictEqual({
      crs: polarGrid.crs,
      type: 'unsupported',
    });
  });
});
