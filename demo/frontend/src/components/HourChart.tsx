import { useId } from 'react';
import { type Hour, hourLabel } from '../data';
import Icon from './Icon';

const compact = new Intl.NumberFormat('en-US', { maximumFractionDigits: 0, notation: 'compact' });
const TICKS = ['12a', '6a', '12p', '6p', ''];

interface Props {
  hourly: number[];
  hour: Hour;
  playing: boolean;
  onHour: (hour: Hour) => void;
  onPlay: () => void;
}

/** Pickups per hour of the chosen period. Each bar picks its hour; "All day" clears it. */
export default function HourChart({ hourly, hour, playing, onHour, onPlay }: Props) {
  const max = Math.max(...hourly);
  const labelId = useId();
  return (
    <div className="hours">
      <div className="hours-head">
        <span className="field-label" id={labelId}>
          Hour{hour >= 0 && <span className="hours-value"> · {hourLabel(hour)}</span>}
        </span>
        <div className="hours-actions">
          <button
            aria-pressed={hour === -1}
            className="chip chip-small"
            onClick={() => onHour(-1)}
            type="button"
          >
            All day
          </button>
          <button
            aria-label={playing ? 'Pause' : 'Play the day hour by hour'}
            aria-pressed={playing}
            className="chip chip-small"
            onClick={onPlay}
            type="button"
          >
            <Icon name={playing ? 'pause' : 'play'} size={12} />
            {playing ? 'Pause' : 'Play'}
          </button>
        </div>
      </div>
      <fieldset aria-labelledby={labelId} className="hours-bars">
        {hourly.map((count, h) => (
          <button
            aria-label={`${hourLabel(h)}: ${compact.format(count)} pickups`}
            aria-pressed={hour === h}
            className="hour-bar"
            data-active={hour === -1 || hour === h}
            // biome-ignore lint/suspicious/noArrayIndexKey: the index is the hour
            key={h}
            onClick={() => onHour(hour === h ? -1 : h)}
            title={`${hourLabel(h)} · ${compact.format(count)} pickups`}
            type="button"
          >
            <span style={{ height: `${Math.max(6, (count / max) * 100)}%` }} />
          </button>
        ))}
      </fieldset>
      <div aria-hidden="true" className="hours-ticks">
        {TICKS.map((t, i) => (
          // biome-ignore lint/suspicious/noArrayIndexKey: fixed list
          <span key={i}>{t}</span>
        ))}
      </div>
    </div>
  );
}
