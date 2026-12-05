/** The demo's fixed choices. Hourly totals come from `trips_by_hour` (see demo/db/initdb). */

export type MetricId = 'trips' | 'trips_price' | 'trips_duration';

export interface Metric {
  id: MetricId;
  label: string;
  /** Formats one zone's value for the legend and tooltip. */
  format: (value: number) => string;
  /** The legend's title. */
  legend: string;
}

const compact = new Intl.NumberFormat('en-US', { maximumFractionDigits: 1, notation: 'compact' });
const whole = new Intl.NumberFormat('en-US');

export const METRICS: Metric[] = [
  {
    format: (v) => compact.format(v),
    id: 'trips',
    label: 'Pickups',
    legend: 'Pickups per zone',
  },
  {
    format: (v) => `$${whole.format(Math.round(v))}`,
    id: 'trips_price',
    label: 'Avg fare',
    legend: 'Average fare, USD',
  },
  {
    format: (v) => `${whole.format(Math.round(v))} min`,
    id: 'trips_duration',
    label: 'Trip time',
    legend: 'Average trip time',
  },
];

export interface Period {
  id: string;
  /** Short enough that all four chips share one row on a phone. */
  label: string;
  /** Shown under the chips: what the period is. */
  detail: string;
  from: string;
  to: string;
  /** Pickups in each hour of the period, 0 to 23. */
  hourly: number[];
}

export const PERIODS: Period[] = [
  {
    detail: 'Jan 1-31, 2017',
    from: '2017-01-01',
    hourly: [
      316386, 241363, 187782, 138909, 105924, 103160, 220136, 372003, 453585, 450940, 436763,
      457434, 490837, 496339, 519937, 530174, 487151, 540671, 616318, 591559, 535012, 524503,
      495505, 398428,
    ],
    id: 'january',
    label: 'January',
    to: '2017-01-31',
  },
  {
    detail: 'Mon-Fri, Jan 9-13',
    from: '2017-01-09',
    hourly: [
      37032, 22528, 14796, 10082, 10277, 17923, 45074, 80451, 93894, 84488, 72712, 70965, 74442,
      75110, 83323, 84861, 76303, 90154, 106074, 103235, 95118, 94797, 88357, 65903,
    ],
    id: 'workweek',
    label: 'Work week',
    to: '2017-01-13',
  },
  {
    detail: "Sun, Jan 1, New Year's Day",
    from: '2017-01-01',
    hourly: [
      20814, 23232, 21382, 17989, 12958, 6489, 4747, 4120, 4137, 5571, 8455, 10513, 12163, 12486,
      12860, 13263, 13221, 13019, 12697, 12181, 10696, 10397, 9580, 8292,
    ],
    id: 'new-year',
    label: 'Jan 1',
    to: '2017-01-01',
  },
  {
    detail: "Sat, Jan 21, Women's March",
    from: '2017-01-21',
    hourly: [
      16364, 14100, 11706, 9172, 6761, 3359, 3641, 5401, 8215, 11936, 14642, 15949, 16670, 15667,
      15391, 16141, 15127, 16928, 19475, 19941, 16430, 16661, 19706, 19710,
    ],
    id: 'march',
    label: 'Jan 21',
    to: '2017-01-21',
  },
];

/** -1 means every hour of the day. */
export type Hour = number;

export function hourLabel(hour: Hour): string {
  if (hour < 0) return 'All day';
  const h12 = hour % 12 === 0 ? 12 : hour % 12;
  return `${h12} ${hour < 12 ? 'am' : 'pm'}`;
}

/** Light-to-dark ramp on the light basemap, dark-to-light on the dark one: high values always stand out. */
export const RAMPS = {
  dark: ['#3a2d6e', '#4f3a9c', '#6a4bc9', '#8c6cf0', '#b39cfa', '#e0d6ff'],
  light: ['#e9e3fd', '#cbbcfb', '#a68cf5', '#8160e8', '#5f39cf', '#3f1f9c'],
} as const;

export const NYC_BOUNDS: [number, number, number, number] = [-74.26, 40.49, -73.69, 40.92];
