import { describe, expect, it } from 'vitest';
import {
  cameraSegment,
  compactJson,
  curlCommand,
  drawsFill,
  drawsOutline,
  fitFrame,
  moveOverlay,
  type Overlay,
  overlayBody,
  overlayBounds,
  padBounds,
  parseOverlays,
  sizeSegment,
  staticPath,
} from '@/components/static-image/model';

describe('cameraSegment', () => {
  it('leaves out bearing and pitch when both are zero', () => {
    expect(
      cameraSegment({
        bearing: 0,
        kind: 'center',
        lat: 52.520008,
        lon: 13.404954,
        pitch: 0,
        zoom: 11.456,
      }),
    ).toBe('13.40495,52.52001,11.46');
  });

  it('writes a bearing without a pitch as a single value after @', () => {
    expect(
      cameraSegment({ bearing: -32.04, kind: 'center', lat: 0, lon: 0, pitch: 0, zoom: 2 }),
    ).toBe('0,0,2@-32');
  });

  it('writes bearing and pitch when the map is tilted', () => {
    expect(cameraSegment({ bearing: 0, kind: 'center', lat: 0, lon: 0, pitch: 45, zoom: 2 })).toBe(
      '0,0,2@0,45',
    );
  });

  it('writes bounds as west,south,east,north', () => {
    expect(cameraSegment({ bounds: [-10, -1.000001, 10, 1], kind: 'bounds' })).toBe('-10,-1,10,1');
  });

  it('never writes a negative zero', () => {
    expect(
      cameraSegment({
        bearing: 0,
        kind: 'center',
        lat: -0.000001,
        lon: -0.000001,
        pitch: 0,
        zoom: 0,
      }),
    ).toBe('0,0,0');
  });
});

describe('sizeSegment', () => {
  it('leaves out a pixel ratio of 1', () => {
    expect(sizeSegment({ height: 600, scale: 1, width: 800 })).toBe('800x600');
  });

  it('appends a pixel ratio above 1', () => {
    expect(sizeSegment({ height: 300, scale: 2, width: 400 })).toBe('400x300@2x');
  });
});

describe('staticPath', () => {
  it('encodes the style id', () => {
    expect(
      staticPath(
        'my style',
        { bearing: 0, kind: 'center', lat: 0, lon: 0, pitch: 0, zoom: 2 },
        { height: 200, scale: 1, width: 200 },
        'webp',
      ),
    ).toBe('/style/my%20style/static/0,0,2/200x200.webp');
  });
});

describe('overlayBody', () => {
  it('is null without overlays, so the image is a GET', () => {
    expect(overlayBody([])).toBeNull();
  });

  it('sends geometry and style keys but not the editor id or name', () => {
    const overlays: Overlay[] = [
      {
        geometry: { coordinates: [0, 0], type: 'Point' },
        id: 'a',
        kind: 'marker',
        name: 'Office',
        props: { 'circle-color': '#285DAA', 'circle-radius': 8 },
      },
    ];

    expect(overlayBody(overlays)).toStrictEqual({
      features: [
        {
          geometry: { coordinates: [0, 0], type: 'Point' },
          properties: { 'circle-color': '#285DAA', 'circle-radius': 8 },
          type: 'Feature',
        },
      ],
      type: 'FeatureCollection',
    });
  });
});

describe('drawsFill and drawsOutline', () => {
  it('fills an area without any style keys, like Martin', () => {
    expect([drawsFill({}), drawsOutline({})]).toStrictEqual([true, false]);
  });

  it('draws only the outline of an area with only line keys', () => {
    expect([
      drawsFill({ 'line-color': 'red' }),
      drawsOutline({ 'line-color': 'red' }),
    ]).toStrictEqual([false, true]);
  });

  it('ignores a cleared key, which never reaches Martin', () => {
    const props = { 'line-color': undefined };
    expect([drawsFill(props), drawsOutline(props)]).toStrictEqual([true, false]);
  });

  it('draws both when fill and line keys are set', () => {
    const props = { 'fill-color': 'red', 'line-width': 2 };
    expect([drawsFill(props), drawsOutline(props)]).toStrictEqual([true, true]);
  });
});

describe('fitFrame', () => {
  it('fills the height of a wide area, centered, keeping the inset', () => {
    expect(fitFrame({ height: 500, width: 1400 }, 2, 50)).toStrictEqual({
      height: 400,
      left: 300,
      top: 50,
      width: 800,
    });
  });

  it('fills the width of a tall area', () => {
    expect(fitFrame({ height: 900, width: 400 }, 1, 20)).toStrictEqual({
      height: 360,
      left: 20,
      top: 270,
      width: 360,
    });
  });
});

describe('overlayBounds', () => {
  it('covers every vertex of every overlay, ignoring the closing vertex of an area', () => {
    const overlays: Overlay[] = [
      {
        geometry: { coordinates: [5, 5], type: 'Point' },
        id: 'a',
        kind: 'marker',
        name: '',
        props: {},
      },
      {
        geometry: {
          coordinates: [
            [
              [-10, -2],
              [0, -2],
              [0, 1],
              [-10, -2],
            ],
          ],
          type: 'Polygon',
        },
        id: 'b',
        kind: 'area',
        name: '',
        props: {},
      },
    ];

    expect(overlayBounds(overlays)).toStrictEqual([-10, -2, 5, 5]);
  });

  it('is null without overlays', () => {
    expect(overlayBounds([])).toBeNull();
  });
});

describe('padBounds', () => {
  it('grows each side by the fraction of the span', () => {
    expect(padBounds([0, 0, 10, 20], 0.1)).toStrictEqual([-1, -2, 11, 22]);
  });

  it('gives a single point a minimum span', () => {
    expect(padBounds([5, 5, 5, 5], 0, 1)).toStrictEqual([4.5, 4.5, 5.5, 5.5]);
  });

  it('stays inside the Web Mercator world', () => {
    expect(padBounds([-179, -85, 179, 85], 0.5)).toStrictEqual([-180, -85.0511, 180, 85.0511]);
  });
});

describe('parseOverlays', () => {
  it('splits multi-geometries and keeps only style keys and the name', () => {
    let n = 0;
    const text = JSON.stringify({
      features: [
        {
          geometry: {
            coordinates: [
              [1, 2],
              [3, 4],
            ],
            type: 'MultiPoint',
          },
          properties: { 'circle-color': 'red', id: 7, name: 'Stops' },
          type: 'Feature',
        },
        { geometry: null, properties: {}, type: 'Feature' },
      ],
      type: 'FeatureCollection',
    });

    expect(parseOverlays(text, () => `o${n++}`)).toStrictEqual({
      overlays: [
        {
          geometry: { coordinates: [1, 2], type: 'Point' },
          id: 'o0',
          kind: 'marker',
          name: 'Stops',
          props: { 'circle-color': 'red' },
        },
        {
          geometry: { coordinates: [3, 4], type: 'Point' },
          id: 'o1',
          kind: 'marker',
          name: 'Stops',
          props: { 'circle-color': 'red' },
        },
      ],
      skipped: 1,
    });
  });

  it('accepts a bare geometry', () => {
    const text = '{"type":"LineString","coordinates":[[0,0],[1,1]]}';

    expect(parseOverlays(text, () => 'x').overlays).toStrictEqual([
      {
        geometry: {
          coordinates: [
            [0, 0],
            [1, 1],
          ],
          type: 'LineString',
        },
        id: 'x',
        kind: 'line',
        name: '',
        props: {},
      },
    ]);
  });

  it('rejects JSON that is not GeoJSON', () => {
    expect(() => parseOverlays('[1, 2]', () => 'x')).toThrow('Expected GeoJSON with a "type"');
  });
});

describe('curlCommand', () => {
  it('is a plain GET without overlays', () => {
    expect(curlCommand('http://localhost:3000/style/a/static/0,0,1/10x10.png', null, 'png')).toBe(
      "curl 'http://localhost:3000/style/a/static/0,0,1/10x10.png' -o map.png",
    );
  });

  it('posts the overlay body with quotes escaped for the shell', () => {
    const body = overlayBody([
      {
        geometry: { coordinates: [0, 0], type: 'Point' },
        id: 'a',
        kind: 'marker',
        name: '',
        props: { 'circle-color': "it's" },
      },
    ]);

    expect(curlCommand('http://h/x.jpg', body, 'jpg')).toMatchInlineSnapshot(`
      "curl -X POST 'http://h/x.jpg' \\
        -H 'Content-Type: application/json' \\
        -d '{"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[0,0]},"properties":{"circle-color":"it'\\''s"}}]}' \\
        -o map.jpg"
    `);
  });
});

describe('parseOverlays with malformed coordinates', () => {
  it('skips a polygon without rings instead of adding it', () => {
    expect(parseOverlays('{"type":"Polygon","coordinates":[]}', () => 'x')).toStrictEqual({
      overlays: [],
      skipped: 1,
    });
  });

  it('keeps the valid parts of a multi-polygon and counts the broken ones', () => {
    const text = JSON.stringify({
      coordinates: [
        [
          [
            [0, 0],
            [1, 0],
            [1, 1],
            [0, 0],
          ],
        ],
        [[[0, 0]]],
      ],
      type: 'MultiPolygon',
    });

    const { overlays, skipped } = parseOverlays(text, () => 'x');

    expect([overlays.length, skipped]).toStrictEqual([1, 1]);
  });

  it('skips a point whose coordinates are not numbers', () => {
    expect(parseOverlays('{"type":"Point","coordinates":["a","b"]}', () => 'x')).toStrictEqual({
      overlays: [],
      skipped: 1,
    });
  });
});

describe('moveOverlay', () => {
  const withHole: Overlay = {
    geometry: {
      coordinates: [
        [
          [0, 0],
          [10, 0],
          [10, 10],
          [0, 10],
          [0, 0],
        ],
        [
          [4, 4],
          [6, 4],
          [6, 6],
          [4, 4],
        ],
      ],
      type: 'Polygon',
    },
    id: 'a',
    kind: 'area',
    name: '',
    props: {},
  };

  it('shifts the holes with the area when the whole area is dragged', () => {
    expect(moveOverlay(withHole, null, [0, 0], 1, 2).geometry).toStrictEqual({
      coordinates: [
        [
          [1, 2],
          [11, 2],
          [11, 12],
          [1, 12],
          [1, 2],
        ],
        [
          [5, 6],
          [7, 6],
          [7, 8],
          [5, 6],
        ],
      ],
      type: 'Polygon',
    });
  });

  it('keeps the holes when one outer corner is dragged, closing the ring on the first corner', () => {
    expect(moveOverlay(withHole, 0, [-1, -1], 0, 0).geometry).toStrictEqual({
      coordinates: [
        [
          [-1, -1],
          [10, 0],
          [10, 10],
          [0, 10],
          [-1, -1],
        ],
        [
          [4, 4],
          [6, 4],
          [6, 6],
          [4, 4],
        ],
      ],
      type: 'Polygon',
    });
  });
});

describe('compactJson', () => {
  it('puts arrays of numbers on one line and indents the rest', () => {
    expect(
      compactJson({ features: [{ geometry: { coordinates: [[1.5, -2], []] } }], type: 'X' }),
    ).toBe(
      [
        '{',
        '  "features": [',
        '    {',
        '      "geometry": {',
        '        "coordinates": [',
        '          [1.5, -2],',
        '          []',
        '        ]',
        '      }',
        '    }',
        '  ],',
        '  "type": "X"',
        '}',
      ].join('\n'),
    );
  });

  it('parses back to the same value', () => {
    const value = { a: [[1, 2]], b: null, c: 'q"uote', d: {} };

    expect(JSON.parse(compactJson(value))).toStrictEqual(value);
  });
});
