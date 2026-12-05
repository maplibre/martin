import type { Metric } from '../data';
import type { Theme } from '../lib';
import { CONTOUR_INK } from '../scenes';

interface Props {
  metric: Metric;
  breaks: number[];
  ramp: readonly string[];
  empty: string;
  compact?: boolean;
}

/** Class swatches with the break values between them. The breaks follow the zones in view. */
export default function Legend({ metric, breaks, ramp, empty, compact = false }: Props) {
  const colors = ramp.slice(ramp.length - breaks.length - 1);
  return (
    <figure className={compact ? 'legend legend-compact' : 'legend'}>
      <figcaption className="field-label">{metric.legend}</figcaption>
      <div className="legend-row">
        <div className="legend-none">
          <span className="legend-swatch" style={{ background: empty }} />
          <span>none</span>
        </div>
        <div className="legend-scale">
          <div className="legend-swatches">
            {colors.map((c) => (
              <span className="legend-swatch" key={c} style={{ background: c }} />
            ))}
          </div>
          <div className="legend-labels">
            {breaks.map((b, i) => (
              <span key={b} style={{ left: `${((i + 1) / colors.length) * 100}%` }}>
                {metric.format(b)}
              </span>
            ))}
          </div>
        </div>
      </div>
      {!compact && <p className="legend-note">Each colour holds a sixth of the zones in view.</p>}
    </figure>
  );
}

/** What the terrain scene's lines and shading mean. */
export function TerrainLegend({ theme }: { theme: Theme }) {
  const ink = CONTOUR_INK[theme].line;
  return (
    <figure className="legend">
      <figcaption className="field-label">Terrain</figcaption>
      <ul className="terrain-key">
        <li>
          <svg aria-hidden="true" height="10" viewBox="0 0 28 10" width="28">
            <path
              d="M1 7 C 8 2, 18 9, 27 3"
              fill="none"
              opacity="0.6"
              stroke={ink}
              strokeWidth="1"
            />
          </svg>
          Contour line
        </li>
        <li>
          <svg aria-hidden="true" height="10" viewBox="0 0 28 10" width="28">
            <path d="M1 7 C 8 2, 18 9, 27 3" fill="none" stroke={ink} strokeWidth="2" />
          </svg>
          Every fifth line, labelled in metres
        </li>
        <li>
          <span aria-hidden="true" className="hillshade-swatch" />
          Hillshade, lit from the north-west
        </li>
      </ul>
    </figure>
  );
}
