import type { Metric } from '../data';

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
