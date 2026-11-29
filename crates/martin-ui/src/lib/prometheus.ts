const DURATION_SUM_RE = /^martin_http_requests_duration_seconds_sum\{(.*)\}\s+([0-9.eE+-]+)$/;
const DURATION_COUNT_RE = /^martin_http_requests_duration_seconds_count\{(.*)\}\s+([0-9.eE+-]+)$/;
const DURATION_BUCKET_RE = /^martin_http_requests_duration_seconds_bucket\{(.*)\}\s+([0-9.eE+-]+)$/;
const ENDPOINT_LABEL_RE = /endpoint="([^"]+)"/;
const LE_LABEL_RE = /le="([^"]+)"/;
const CACHE_LABEL_RE = /cache="([^"]+)"/;
const RESULT_LABEL_RE = /result="([^"]+)"/;
const ZOOM_LABEL_RE = /zoom="([^"]*)"/;

export interface HistogramBucket {
  le: number;
  count: number;
}

/**
 * Parses Prometheus metrics text and extracts sum and count for each endpoint.
 * Returns an object with two maps: sum and count, keyed by endpoint string.
 */
export function parsePrometheusMetrics(text: string): {
  sum: Record<string, number>;
  count: Record<string, number>;
} {
  const lines = text.split('\n');
  const sum: Record<string, number> = {};
  const count: Record<string, number> = {};

  for (const line of lines) {
    const trimmed = line.trim();
    // Example: martin_http_requests_duration_seconds_sum{endpoint="/sprite/{source_ids}.json",method="GET",status="200"} 123.456
    let match = trimmed.match(DURATION_SUM_RE);
    if (match) {
      const labels = match[1];
      const value = Number.parseFloat(match[2]);
      const endpoint = ENDPOINT_LABEL_RE.exec(labels)?.[1];

      if (endpoint) sum[endpoint] = (sum[endpoint] || 0) + value;
      continue;
    }
    match = trimmed.match(DURATION_COUNT_RE);
    if (!match) continue;
    const labels = match[1];
    const value = Number.parseFloat(match[2]);
    const endpoint = ENDPOINT_LABEL_RE.exec(labels)?.[1];
    if (endpoint) count[endpoint] = (count[endpoint] || 0) + value;
  }
  return { count, sum };
}

/**
 * Finds the metric endpoint labels matching a group's route patterns.
 *
 * Labels carry the server's `route_prefix` (e.g. `/martin/{source_ids}/{z}/{x}/{y}`),
 * while the patterns in `ENDPOINT_GROUPS` are unprefixed.
 * Matching by suffix keeps the grouping correct regardless of the configured prefix.
 * Patterns start with `/`, so the suffix always lands on a path-segment boundary.
 */
function matchingLabels(labels: Iterable<string>, patterns: readonly string[]): Set<string> {
  const matched = new Set<string>();
  for (const label of labels) {
    if (patterns.some((pattern) => label === pattern || label.endsWith(pattern))) {
      matched.add(label);
    }
  }
  return matched;
}

/**
 * Aggregates endpoint metrics into logical groups and computes average duration and request count.
 *
 * @param sum - Record of endpoint to sum of durations
 * @param count - Record of endpoint to count of requests
 * @param endpointGroups - Object mapping group name to array of endpoint patterns
 * @returns Object mapping group name to { averageRequestDurationMs, requestCount }
 */
export function aggregateEndpointGroups(
  sum: Record<string, number>,
  count: Record<string, number>,
  endpointGroups: Record<string, readonly string[]>,
): Record<string, { averageRequestDurationMs: number; requestCount: number }> {
  const labels = new Set([...Object.keys(sum), ...Object.keys(count)]);
  const result: Record<string, { averageRequestDurationMs: number; requestCount: number }> = {};
  for (const [group, endpoints] of Object.entries(endpointGroups)) {
    let totalSum = 0;
    let totalCount = 0;
    for (const endpoint of matchingLabels(labels, endpoints)) {
      totalSum += sum[endpoint] || 0;
      totalCount += count[endpoint] || 0;
    }
    result[group] = {
      averageRequestDurationMs: totalCount > 0 ? (totalSum / totalCount) * 1000 : 0,
      requestCount: totalCount,
    };
  }
  return result;
}

/**
 * Parses Prometheus histogram metrics and extracts bucket data for each endpoint.
 * Returns an object mapping endpoint strings to histogram data.
 */
export function parsePrometheusHistogram(text: string): Record<string, HistogramBucket[]> {
  const lines = text.split('\n');
  const histograms: Record<string, HistogramBucket[]> = {};

  for (const line of lines) {
    const trimmed = line.trim();

    // Parse bucket lines: martin_http_requests_duration_seconds_bucket{...le="0.1"} 123
    const match = trimmed.match(DURATION_BUCKET_RE);
    if (!match) continue;
    const labels = match[1];
    const count = Number.parseFloat(match[2]);
    const endpoint = ENDPOINT_LABEL_RE.exec(labels)?.[1];
    const leMatch = LE_LABEL_RE.exec(labels);

    if (!endpoint || !leMatch) continue;
    const le = leMatch[1] === '+Inf' ? Number.POSITIVE_INFINITY : Number.parseFloat(leMatch[1]);

    if (!histograms[endpoint]) {
      histograms[endpoint] = [];
    }

    // Skip +Inf bucket as it's redundant with count
    if (le !== Number.POSITIVE_INFINITY) {
      histograms[endpoint].push({ count, le });
    }
  }

  // Sort buckets by le value for each endpoint
  for (const histogram of Object.values(histograms)) {
    histogram.sort((a, b) => a.le - b.le);
  }

  return histograms;
}

/**
 * Parses complete Prometheus metrics including sum, count, and histogram data.
 * Returns an object with all three types of metrics for comprehensive analysis.
 */
export function parseCompletePrometheusMetrics(text: string): {
  sum: Record<string, number>;
  count: Record<string, number>;
  histograms: Record<string, HistogramBucket[]>;
} {
  return {
    ...parsePrometheusMetrics(text),
    histograms: parsePrometheusHistogram(text),
  };
}

/**
 * Aggregates histogram data for endpoint groups by combining multiple endpoints.
 * Properly handles cumulative histogram buckets and adds histograms together.
 *
 * @param histograms - Record of endpoint to histogram data
 * @param endpointGroups - Object mapping group name to array of endpoint patterns
 * @returns Object mapping group name to aggregated histogram data
 */
export function aggregateHistogramGroups(
  histograms: Record<string, HistogramBucket[]>,
  endpointGroups: Record<string, readonly string[]>,
): Record<string, HistogramBucket[]> {
  const result: Record<string, HistogramBucket[]> = {};

  const labels = Object.keys(histograms);
  for (const [group, endpoints] of Object.entries(endpointGroups)) {
    // due to etags, multiple statuses are relevant.
    // because they are not merged in previous steps, we have to do this here
    // => short-circuiting by setting the result to the histogram would be incorrect
    result[group] = [];
    for (const endpoint of matchingLabels(labels, endpoints)) {
      for (const bucket of histograms[endpoint]) {
        const existingBucket = result[group].find((b) => b.le === bucket.le);
        if (existingBucket) {
          existingBucket.count += bucket.count;
        } else {
          result[group].push(bucket);
        }
      }
    }
  }

  // Sort buckets by le value for each group
  for (const histogram of Object.values(result)) {
    histogram.sort((a, b) => a.le - b.le);
  }

  return result;
}

export interface HitCount {
  hits: number;
  misses: number;
}

export interface ZoomHitCount extends HitCount {
  zoom: number;
}

/**
 * Per-cache hit/miss aggregate plus an optional per-zoom breakdown.
 *
 * `byZoom` is empty for caches without a zoom dimension (`sprite`, `font`).
 * Consumers should treat `[]` as not-applicable, not as no-data.
 */
export interface CacheMetrics extends HitCount {
  byZoom: ZoomHitCount[];
}

export interface EndpointAnalytics {
  averageRequestDurationMs: number;
  requestCount: number;
  histogram: HistogramBucket[];
}

export interface AnalyticsData {
  sprites: EndpointAnalytics;
  tiles: EndpointAnalytics;
  fonts: EndpointAnalytics;
  styles: EndpointAnalytics;
  caches: Record<string, CacheMetrics>;
}

/** `null` when no requests have been recorded; otherwise a value in `[0, 1]`. */
export function hitRate({ hits, misses }: HitCount): number | null {
  const total = hits + misses;
  return total > 0 ? hits / total : null;
}

const CACHE_LINE_RE = /^martin_(?:tile_)?cache_requests_total\{(.*)\}\s+([0-9.eE+-]+)$/;

export function parseCacheMetrics(text: string): Record<string, CacheMetrics> {
  const buckets: Record<string, Record<string, HitCount>> = {};

  for (const line of text.split('\n')) {
    const match = line.trim().match(CACHE_LINE_RE);
    if (!match) continue;

    const labels = match[1];
    const value = Number.parseFloat(match[2]);
    if (!Number.isFinite(value)) continue;

    const cache = CACHE_LABEL_RE.exec(labels)?.[1];
    const result = RESULT_LABEL_RE.exec(labels)?.[1];
    if (!cache || (result !== 'hit' && result !== 'miss')) continue;
    const zoom = ZOOM_LABEL_RE.exec(labels)?.[1] ?? '';

    if (!buckets[cache]) buckets[cache] = {};
    const perCache = buckets[cache];
    if (!perCache[zoom]) perCache[zoom] = { hits: 0, misses: 0 };
    if (result === 'hit') {
      perCache[zoom].hits += value;
    } else {
      perCache[zoom].misses += value;
    }
  }

  const out: Record<string, CacheMetrics> = {};
  for (const [cache, perZoom] of Object.entries(buckets)) {
    let hits = 0;
    let misses = 0;
    const byZoom: ZoomHitCount[] = [];
    for (const [zoomStr, counts] of Object.entries(perZoom)) {
      hits += counts.hits;
      misses += counts.misses;
      const zoomNum = Number(zoomStr);
      if (zoomStr !== '' && Number.isFinite(zoomNum)) {
        byZoom.push({ ...counts, zoom: zoomNum });
      }
    }
    byZoom.sort((a, b) => a.zoom - b.zoom);
    out[cache] = { byZoom, hits, misses };
  }
  return out;
}

export const ENDPOINT_GROUPS = {
  fonts: ['/font/{fontstack}/{start}-{end}'],
  sprites: [
    '/sprite/{source_ids}.json',
    '/sprite/{source_ids}.png',
    '/sdf_sprite/{source_ids}.json',
    '/sdf_sprite/{source_ids}.png',
  ],
  styles: ['/style/{style_id}'],
  tiles: ['/{source_ids}/{z}/{x}/{y}', '/{source_ids}'],
} as Record<string, readonly string[]>;
