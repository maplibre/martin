import { describe, expect, it } from 'vitest';
import { overlayLayers } from '@/components/static-image/overlay-style';

describe('overlayLayers', () => {
  it('draws a circle with the literal style keys, as Martin does', () => {
    expect(
      overlayLayers(
        {
          geometry: { coordinates: [0, 0], type: 'Point' },
          id: 'a',
          kind: 'marker',
          name: '',
          props: { 'circle-color': '#285DAA', 'circle-radius': 8 },
        },
        0,
      ),
    ).toStrictEqual([
      {
        id: 'si-overlay-0-circle',
        layout: {},
        paint: { 'circle-color': '#285DAA', 'circle-radius': 8 },
        source: 'si-overlay-0',
        type: 'circle',
      },
    ]);
  });

  it('puts line-cap and line-join in the layout', () => {
    expect(
      overlayLayers(
        {
          geometry: {
            coordinates: [
              [0, 0],
              [1, 1],
            ],
            type: 'LineString',
          },
          id: 'a',
          kind: 'line',
          name: '',
          props: {
            'line-cap': 'round',
            'line-color': 'red',
            'line-join': 'bevel',
            'line-width': 3,
          },
        },
        2,
      ),
    ).toStrictEqual([
      {
        id: 'si-overlay-2-line',
        layout: { 'line-cap': 'round', 'line-join': 'bevel' },
        paint: { 'line-color': 'red', 'line-width': 3 },
        source: 'si-overlay-2',
        type: 'line',
      },
    ]);
  });

  it('draws only the outline of an area with only line keys', () => {
    const layers = overlayLayers(
      {
        geometry: {
          coordinates: [
            [
              [0, 0],
              [1, 0],
              [1, 1],
              [0, 0],
            ],
          ],
          type: 'Polygon',
        },
        id: 'a',
        kind: 'area',
        name: '',
        props: { 'line-color': 'red' },
      },
      0,
    );

    expect(layers.map((l) => l.type)).toStrictEqual(['line']);
  });

  it('fills an area with fill keys and outlines it when line keys are set too', () => {
    const layers = overlayLayers(
      {
        geometry: {
          coordinates: [
            [
              [0, 0],
              [1, 0],
              [1, 1],
              [0, 0],
            ],
          ],
          type: 'Polygon',
        },
        id: 'a',
        kind: 'area',
        name: '',
        props: { 'fill-color': 'blue', 'line-width': 2 },
      },
      0,
    );

    expect(layers.map((l) => l.type)).toStrictEqual(['fill', 'line']);
  });
});
