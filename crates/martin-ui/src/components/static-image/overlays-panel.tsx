import {
  ArrowDown,
  ArrowUp,
  CircleDot,
  FileJson,
  type LucideIcon,
  Pentagon,
  Spline,
  Trash2,
} from 'lucide-react';
import { useState } from 'react';
import { ColorField } from '@/components/style-editor/color-field';
import { Color, formatColor } from '@/components/style-editor/colors';
import {
  Hint,
  IconButton,
  NumberInput,
  PrimaryButton,
  SecondaryButton,
  SettingsSection,
  TextInput,
} from '@/components/style-editor/style-settings/ui';
import { Switch } from '@/components/ui/switch';
import { cn } from '@/lib/utils';
import { Row, Segmented } from './controls';
import {
  drawsFill,
  drawsOutline,
  LINE_CAPS,
  LINE_JOINS,
  type LineCap,
  type LineJoin,
  type Overlay,
  type OverlayKey,
  type OverlayKind,
  type OverlayProps,
  SPEC_DEFAULTS,
  startingProps,
} from './model';

/** Icon, label and shortcut of each overlay kind. */
export const KINDS: Record<OverlayKind, { icon: LucideIcon; label: string; key: string }> = {
  area: { icon: Pentagon, key: 'A', label: 'Area' },
  line: { icon: Spline, key: 'L', label: 'Line' },
  marker: { icon: CircleDot, key: 'C', label: 'Circle' },
};

/** Overlay kinds in the order the tools list them. */
export const KIND_ORDER: readonly OverlayKind[] = ['marker', 'line', 'area'];

/** Name shown for an overlay: its own, or its kind and position in the list. */
export function overlayName(overlay: Overlay, overlays: readonly Overlay[]): string {
  if (overlay.name) return overlay.name;
  const sameKind = overlays.filter((o) => o.kind === overlay.kind);
  return `${KINDS[overlay.kind].label} ${sameKind.indexOf(overlay) + 1}`;
}

/** The color that best represents an overlay in the list. */
export function overlayColor(overlay: Overlay): string {
  const p = overlay.props;
  if (overlay.kind === 'marker') return p['circle-color'] ?? SPEC_DEFAULTS['circle-color'];
  if (overlay.kind === 'line') return p['line-color'] ?? SPEC_DEFAULTS['line-color'];
  return drawsFill(p)
    ? (p['fill-color'] ?? SPEC_DEFAULTS['fill-color'])
    : (p['line-color'] ?? SPEC_DEFAULTS['line-color']);
}

/** Props of {@link OverlaysPanel}. */
export interface OverlaysPanelProps {
  overlays: readonly Overlay[];
  selectedId: string | null;
  onSelect: (id: string | null) => void;
  /** Replaces one overlay; `coalesce` merges a run of edits into one undo step. */
  onChange: (overlay: Overlay, coalesce?: string) => void;
  onDelete: (id: string) => void;
  /** Moves an overlay `by` places in drawing order; positive draws it later, on top. */
  onMove: (id: string, by: number) => void;
  /** The line or area being drawn, shown as a pending row. */
  draft: { kind: 'line' | 'area'; vertices: number } | null;
  /** Adds overlays parsed from pasted GeoJSON, throwing when the text is not GeoJSON. */
  onImport: (text: string) => { added: number; skipped: number };
}

/** The Overlays tab: what Martin draws on top of the style, in drawing order. */
export function OverlaysPanel({
  overlays,
  selectedId,
  onSelect,
  onChange,
  onDelete,
  onMove,
  onImport,
  draft,
}: OverlaysPanelProps) {
  const selected = overlays.find((o) => o.id === selectedId);
  const [importing, setImporting] = useState(false);
  return (
    <>
      <SettingsSection
        actions={
          <SecondaryButton aria-expanded={importing} onClick={() => setImporting((o) => !o)}>
            <FileJson className="size-3.5" />
            Paste GeoJSON
          </SecondaryButton>
        }
        title="Overlays"
      >
        {importing ? (
          <ImportGeoJson onClose={() => setImporting(false)} onImport={onImport} />
        ) : null}
        {draft ? <DraftRow draft={draft} /> : null}
        {overlays.length === 0 && !draft ? (
          <Hint>
            Pick Circle, Line or Area above the map and click to draw. Martin draws overlays on top
            of the style, for this image only.
          </Hint>
        ) : overlays.length === 0 ? null : (
          <>
            <ul aria-label="Overlays, topmost first" className="-mx-1 space-y-0.5">
              {[...overlays].reverse().map((o, i) => (
                <OverlayRow
                  canDown={i < overlays.length - 1}
                  canUp={i > 0}
                  key={o.id}
                  name={overlayName(o, overlays)}
                  onDelete={() => onDelete(o.id)}
                  onMove={(by) => onMove(o.id, by)}
                  onSelect={() => onSelect(o.id === selectedId ? null : o.id)}
                  overlay={o}
                  selected={o.id === selectedId}
                />
              ))}
            </ul>
            <Hint>Topmost first: an overlay draws over the ones below it.</Hint>
          </>
        )}
      </SettingsSection>

      {selected ? (
        <OverlayInspector
          key={selected.id}
          name={overlayName(selected, overlays)}
          onChange={onChange}
          overlay={selected}
        />
      ) : null}
    </>
  );
}

function DraftRow({ draft }: { draft: NonNullable<OverlaysPanelProps['draft']> }) {
  const { icon: Icon, label } = KINDS[draft.kind];
  return (
    <div className="border-editor-accent/60 -mx-1 flex items-center gap-2 rounded-md border border-dashed px-1 py-1.5">
      <span className="text-editor-accent flex size-6 shrink-0 items-center justify-center">
        <Icon aria-hidden="true" className="size-3.5" />
      </span>
      <span className="min-w-0 flex-1">
        <span className="block text-xs font-medium">New {label.toLowerCase()}</span>
        <span className="text-muted-foreground block font-mono text-[10px] tabular-nums">
          {draft.vertices} {draft.vertices === 1 ? 'point' : 'points'} · drawing
        </span>
      </span>
    </div>
  );
}

function OverlayRow({
  overlay,
  name,
  selected,
  canUp,
  canDown,
  onSelect,
  onMove,
  onDelete,
}: {
  overlay: Overlay;
  name: string;
  selected: boolean;
  canUp: boolean;
  canDown: boolean;
  onSelect: () => void;
  onMove: (by: number) => void;
  onDelete: () => void;
}) {
  const { icon: Icon } = KINDS[overlay.kind];
  const points =
    overlay.kind === 'marker'
      ? overlay.geometry.coordinates.map((c) => c.toFixed(3)).join(', ')
      : `${overlay.kind === 'line' ? overlay.geometry.coordinates.length : overlay.geometry.coordinates[0].length - 1} points`;
  return (
    <li
      className={cn(
        'group flex items-center gap-1 rounded-md pr-1',
        selected ? 'bg-editor-accent-soft dark:bg-editor-accent/25' : 'hover:bg-muted',
      )}
    >
      <button
        aria-pressed={selected}
        className="focus-visible:ring-editor-accent flex min-w-0 flex-1 items-center gap-2 rounded-md px-1 py-1.5 text-left outline-none focus-visible:ring-1"
        onClick={onSelect}
        type="button"
      >
        <span
          className="flex size-6 shrink-0 items-center justify-center rounded"
          style={{ backgroundColor: overlayColor(overlay) }}
        >
          <Icon
            aria-hidden="true"
            className="size-3.5 text-white drop-shadow-[0_1px_1px_rgba(0,0,0,0.5)]"
          />
        </span>
        <span className="min-w-0 flex-1">
          <span className="block truncate text-xs font-medium">{name}</span>
          <span className="text-muted-foreground block truncate font-mono text-[10px] tabular-nums">
            {points}
          </span>
        </span>
      </button>
      <div
        className={cn(
          'flex items-center',
          !selected &&
            'opacity-0 group-focus-within:opacity-100 group-hover:opacity-100 [@media(hover:none)]:opacity-100',
        )}
      >
        <IconButton
          className="disabled:pointer-events-none disabled:opacity-30"
          disabled={!canUp}
          label={`Bring ${name} forward`}
          onClick={() => onMove(1)}
        >
          <ArrowUp className="size-3.5" />
        </IconButton>
        <IconButton
          className="disabled:pointer-events-none disabled:opacity-30"
          disabled={!canDown}
          label={`Send ${name} back`}
          onClick={() => onMove(-1)}
        >
          <ArrowDown className="size-3.5" />
        </IconButton>
        <IconButton label={`Delete ${name}`} onClick={onDelete}>
          <Trash2 className="size-3.5" />
        </IconButton>
      </div>
    </li>
  );
}

function OverlayInspector({
  overlay,
  name,
  onChange,
}: {
  overlay: Overlay;
  name: string;
  onChange: (overlay: Overlay, coalesce?: string) => void;
}) {
  const setProps = (props: OverlayProps, key: string) =>
    onChange({ ...overlay, props } as Overlay, `${overlay.id}:${key}`);
  const set = <K extends OverlayKey>(k: K, v: OverlayProps[K]) => {
    const next: OverlayProps = { ...overlay.props };
    if (v === undefined) delete next[k];
    else next[k] = v;
    setProps(next, k);
  };

  return (
    <SettingsSection title={name}>
      <Row label="Name">
        <TextInput
          aria-label="Name"
          onChange={(e) => onChange({ ...overlay, name: e.target.value }, `${overlay.id}:name`)}
          placeholder={name}
          value={overlay.name}
        />
      </Row>
      <Hint>The name is for this list only. Martin draws no text.</Hint>
      {overlay.kind === 'marker' ? (
        <>
          <Row label="Position">
            <div className="grid grid-cols-2 gap-1">
              {(['lon', 'lat'] as const).map((axis, i) => (
                <NumberInput
                  key={axis}
                  label={axis === 'lon' ? 'Longitude' : 'Latitude'}
                  max={i === 0 ? 180 : 85.0511}
                  min={i === 0 ? -180 : -85.0511}
                  onChange={(v) => {
                    if (v === undefined) return;
                    const coordinates = [...overlay.geometry.coordinates];
                    coordinates[i] = v;
                    onChange(
                      { ...overlay, geometry: { coordinates, type: 'Point' } },
                      `${overlay.id}:position`,
                    );
                  }}
                  suffix={axis}
                  value={Number(overlay.geometry.coordinates[i].toFixed(5))}
                />
              ))}
            </div>
          </Row>
          <ColorRow k="circle-color" label="Color" overlay={overlay} set={set} />
          <NumberRow k="circle-radius" label="Radius" max={60} overlay={overlay} set={set} />
          <ColorRow k="circle-stroke-color" label="Ring color" overlay={overlay} set={set} />
          <NumberRow
            k="circle-stroke-width"
            label="Ring width"
            max={20}
            overlay={overlay}
            set={set}
          />
        </>
      ) : null}
      {overlay.kind === 'line' ? <LineRows overlay={overlay} set={set} /> : null}
      {overlay.kind === 'area' ? (
        <AreaRows color={overlayColor(overlay)} overlay={overlay} set={set} setProps={setProps} />
      ) : null}
    </SettingsSection>
  );
}

type Setter = <K extends OverlayKey>(k: K, v: OverlayProps[K]) => void;

function ColorRow({
  overlay,
  k,
  label,
  set,
  noAlpha,
}: {
  overlay: Overlay;
  k: 'circle-color' | 'circle-stroke-color' | 'line-color' | 'fill-color';
  label: string;
  set: Setter;
  /** Hides the opacity input, for colors with an opacity row of their own. */
  noAlpha?: boolean;
}) {
  const value = overlay.props[k];
  return (
    <Row label={label}>
      <ColorField
        compact={noAlpha}
        isDefault={value === undefined}
        onChange={(c) => set(k, formatColor(c))}
        value={Color.parse(value ?? SPEC_DEFAULTS[k]) ?? Color.black}
      />
    </Row>
  );
}

function NumberRow({
  overlay,
  k,
  label,
  max,
  set,
}: {
  overlay: Overlay;
  k: 'circle-radius' | 'circle-stroke-width' | 'line-width';
  label: string;
  max: number;
  set: Setter;
}) {
  const value = overlay.props[k];
  return (
    <Row label={label}>
      <div className="grid grid-cols-[minmax(0,1fr)_64px] items-center gap-2">
        <input
          aria-label={`${label} slider`}
          className="accent-editor-accent h-1 w-full cursor-pointer"
          max={max}
          min={0}
          onChange={(e) => set(k, Number(e.target.value))}
          step={0.5}
          type="range"
          value={value ?? SPEC_DEFAULTS[k]}
        />
        <NumberInput
          label={label}
          max={max * 4}
          min={0}
          onChange={(v) => set(k, v)}
          placeholder={SPEC_DEFAULTS[k]}
          suffix="px"
          value={value}
        />
      </div>
    </Row>
  );
}

function LineRows({ overlay, set }: { overlay: Overlay; set: Setter }) {
  return (
    <>
      <ColorRow k="line-color" label="Color" overlay={overlay} set={set} />
      <NumberRow k="line-width" label="Width" max={24} overlay={overlay} set={set} />
      <Row
        hint="How the line ends: flat at the last point, rounded, or squared past it."
        label="Ends"
      >
        <Segmented
          choices={LINE_CAPS.map((c) => ({
            label: (
              <>
                <CapGlyph cap={c} />
                {c}
              </>
            ),
            title: CAP_TITLES[c],
            value: c,
          }))}
          label="Line ends"
          onChange={(c) => set('line-cap', c)}
          value={overlay.props['line-cap'] ?? SPEC_DEFAULTS['line-cap']}
        />
      </Row>
      <Row hint="How the line turns at each point: sharp, cut off, or rounded." label="Corners">
        <Segmented
          choices={LINE_JOINS.map((j) => ({
            label: (
              <>
                <JoinGlyph join={j} />
                {j}
              </>
            ),
            title: JOIN_TITLES[j],
            value: j,
          }))}
          label="Line corners"
          onChange={(j) => set('line-join', j)}
          value={overlay.props['line-join'] ?? SPEC_DEFAULTS['line-join']}
        />
      </Row>
    </>
  );
}

function AreaRows({
  overlay,
  color,
  set,
  setProps,
}: {
  overlay: Overlay;
  color: string;
  set: Setter;
  setProps: (props: OverlayProps, key: string) => void;
}) {
  const fill = drawsFill(overlay.props);
  const outline = drawsOutline(overlay.props);
  const without = (prefix: string) =>
    Object.fromEntries(
      Object.entries(overlay.props).filter(([k]) => !k.startsWith(prefix)),
    ) as OverlayProps;
  return (
    <>
      <Row label="Fill">
        <Switch
          aria-label="Fill"
          checked={fill}
          className="data-[state=checked]:bg-editor-accent"
          disabled={fill && !outline}
          onCheckedChange={(on) =>
            setProps(
              on
                ? { ...overlay.props, ...pickFill(startingProps('area', color)) }
                : without('fill-'),
              'fill',
            )
          }
        />
      </Row>
      {fill ? (
        <>
          <ColorRow k="fill-color" label="Fill color" noAlpha overlay={overlay} set={set} />
          <Row label="Fill opacity">
            <div className="grid grid-cols-[minmax(0,1fr)_64px] items-center gap-2">
              <input
                aria-label="Fill opacity slider"
                className="accent-editor-accent h-1 w-full cursor-pointer"
                max={1}
                min={0}
                onChange={(e) => set('fill-opacity', Number(e.target.value))}
                step={0.05}
                type="range"
                value={overlay.props['fill-opacity'] ?? 1}
              />
              <NumberInput
                label="Fill opacity"
                max={100}
                min={0}
                onChange={(v) => set('fill-opacity', v === undefined ? undefined : v / 100)}
                suffix="%"
                value={Math.round((overlay.props['fill-opacity'] ?? 1) * 100)}
              />
            </div>
          </Row>
        </>
      ) : null}
      <Row label="Outline">
        <Switch
          aria-label="Outline"
          checked={outline}
          className="data-[state=checked]:bg-editor-accent"
          disabled={outline && !fill}
          onCheckedChange={(on) =>
            setProps(
              on ? { ...overlay.props, 'line-color': color, 'line-width': 2 } : without('line-'),
              'outline',
            )
          }
        />
      </Row>
      {outline ? (
        <>
          <ColorRow k="line-color" label="Outline color" overlay={overlay} set={set} />
          <NumberRow k="line-width" label="Outline width" max={12} overlay={overlay} set={set} />
        </>
      ) : null}
    </>
  );
}

const CAP_TITLES: Record<LineCap, string> = {
  butt: 'Flat at the end (butt)',
  round: 'Rounded (round)',
  square: 'Squared past the end (square)',
};

const JOIN_TITLES: Record<LineJoin, string> = {
  bevel: 'Cut off (bevel)',
  miter: 'Sharp (miter)',
  round: 'Rounded (round)',
};

/** A thick stroke ending at a dashed guide, drawn with `cap`. */
function CapGlyph({ cap }: { cap: LineCap }) {
  return (
    <svg aria-hidden="true" className="h-4 w-7" viewBox="0 0 28 16">
      <line
        stroke="currentColor"
        strokeLinecap={cap}
        strokeWidth="7"
        x1="4"
        x2="18"
        y1="8"
        y2="8"
      />
      <line
        stroke="currentColor"
        strokeDasharray="2 2"
        strokeOpacity="0.5"
        x1="18.5"
        x2="18.5"
        y1="1"
        y2="15"
      />
    </svg>
  );
}

/** A thick corner drawn with `join`. */
function JoinGlyph({ join }: { join: LineJoin }) {
  return (
    <svg aria-hidden="true" className="h-3 w-4 shrink-0" viewBox="0 0 28 16">
      <polyline
        fill="none"
        points="5,14 14,4 23,14"
        stroke="currentColor"
        strokeLinejoin={join}
        strokeWidth="5"
      />
    </svg>
  );
}

function pickFill(props: OverlayProps): OverlayProps {
  return { 'fill-color': props['fill-color'], 'fill-opacity': props['fill-opacity'] };
}

function ImportGeoJson({
  onImport,
  onClose,
}: {
  onImport: OverlaysPanelProps['onImport'];
  onClose: () => void;
}) {
  const [text, setText] = useState('');
  const [error, setError] = useState<string | null>(null);
  return (
    <div className="space-y-2">
      <textarea
        aria-label="GeoJSON"
        className="bg-background focus-visible:ring-editor-accent h-28 w-full resize-y rounded-md border p-2 font-mono text-[11px] outline-none focus-visible:ring-1"
        onChange={(e) => setText(e.target.value)}
        placeholder='{"type": "FeatureCollection", "features": [...]}'
        spellCheck={false}
        value={text}
      />
      {error ? (
        <p className="text-destructive text-[11px]" role="alert">
          {error}
        </p>
      ) : (
        <Hint>Points, lines and polygons. Style keys on their properties are kept.</Hint>
      )}
      <div className="flex justify-end gap-1">
        <SecondaryButton onClick={onClose}>Cancel</SecondaryButton>
        <PrimaryButton
          disabled={!text.trim()}
          onClick={() => {
            try {
              const { added } = onImport(text);
              if (added === 0) {
                setError('No points, lines or polygons found.');
                return;
              }
              onClose();
            } catch (e) {
              setError(e instanceof Error ? e.message : String(e));
            }
          }}
        >
          Add to image
        </PrimaryButton>
      </div>
    </div>
  );
}
