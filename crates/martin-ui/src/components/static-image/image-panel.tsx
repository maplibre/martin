import { ArrowLeftRight } from 'lucide-react';
import { Hint, NumberInput, SettingsSection } from '@/components/style-editor/style-settings/ui';
import { cn } from '@/lib/utils';
import { Row, Segmented } from './controls';
import { type Bounds, type Camera, FORMATS, type Format, type ImageSize } from './model';

/** Common image sizes, smallest first. */
export const SIZE_PRESETS = [
  { height: 600, label: '4:3', width: 800 },
  { height: 630, label: 'Social', width: 1200 },
  { height: 1080, label: 'Square', width: 1080 },
  { height: 1080, label: 'HD', width: 1920 },
] as const;

const FORMAT_LABELS: Record<Format, string> = { jpg: 'JPEG', png: 'PNG', webp: 'WebP' };

/** Props of {@link ImagePanel}. */
export interface ImagePanelProps {
  size: ImageSize;
  onSize: (size: ImageSize) => void;
  /** Pixel ratios Martin serves. */
  pixelRatios: readonly number[];
  /** Largest width and height Martin renders, before the pixel ratio. */
  maxWidth: number;
  maxHeight: number;
  format: Format;
  onFormat: (format: Format) => void;
  camera: Camera;
  /** Moves the map so the image shows `camera`. */
  onCamera: (camera: Camera) => void;
  /** Switches between a center camera and a bounding box. */
  onCameraKind: (kind: Camera['kind']) => void;
}

/** The Image tab: output size, pixel ratio, format and camera. */
export function ImagePanel({
  size,
  onSize,
  pixelRatios,
  maxWidth,
  maxHeight,
  format,
  onFormat,
  camera,
  onCamera,
  onCameraKind,
}: ImagePanelProps) {
  return (
    <>
      <SettingsSection title="Output">
        <div className="grid grid-cols-4 gap-1">
          {SIZE_PRESETS.map((p) => {
            const active = p.width === size.width && p.height === size.height;
            return (
              <button
                aria-pressed={active}
                className={cn(
                  'focus-visible:ring-editor-accent flex flex-col items-center gap-0.5 rounded-md border px-1 py-1.5 outline-none focus-visible:ring-1',
                  active
                    ? 'border-editor-accent bg-editor-accent-soft text-foreground dark:bg-editor-accent/15'
                    : 'hover:bg-muted text-muted-foreground',
                )}
                key={p.label}
                onClick={() => onSize({ ...size, height: p.height, width: p.width })}
                type="button"
              >
                <PresetGlyph height={p.height} width={p.width} />
                <span className="text-foreground text-[11px] font-medium">{p.label}</span>
                <span className="font-mono text-[10px] tabular-nums">
                  {p.width}×{p.height}
                </span>
              </button>
            );
          })}
        </div>
        <Row
          hint={`Width and height before the pixel ratio. Martin renders up to ${maxWidth} × ${maxHeight}.`}
          label="Size"
        >
          <div className="grid grid-cols-[1fr_auto_1fr_auto] items-center gap-1">
            <NumberInput
              label="Width"
              max={maxWidth}
              min={1}
              onChange={(w) => w && onSize({ ...size, width: Math.round(w) })}
              suffix="w"
              value={size.width}
            />
            <span className="text-muted-foreground text-xs">×</span>
            <NumberInput
              label="Height"
              max={maxHeight}
              min={1}
              onChange={(h) => h && onSize({ ...size, height: Math.round(h) })}
              suffix="h"
              value={size.height}
            />
            <SwapButton
              onClick={() => onSize({ ...size, height: size.width, width: size.height })}
            />
          </div>
        </Row>
        <Row
          hint="Draws the same map with n times the pixels, for high-density screens. These are the ratios this server is configured to serve."
          label="Pixel ratio"
        >
          <Segmented
            choices={pixelRatios.map((r) => ({ label: `@${r}x`, value: String(r) }))}
            label="Pixel ratio"
            onChange={(r) => onSize({ ...size, scale: Number(r) })}
            value={String(size.scale)}
          />
        </Row>
        <Row label="Format">
          <Segmented
            choices={FORMATS.map((f) => ({ label: FORMAT_LABELS[f], value: f }))}
            label="Format"
            onChange={onFormat}
            value={format}
          />
        </Row>
        {size.scale > 1 ? (
          <Row label="File">
            <p className="font-mono text-xs tabular-nums">
              {size.width * size.scale} × {size.height * size.scale} px
            </p>
          </Row>
        ) : null}
        <Hint>
          Up to {maxWidth === maxHeight ? maxWidth : `${maxWidth} × ${maxHeight}`} px before the
          pixel ratio.{' '}
          {format === 'png'
            ? 'PNG keeps labels sharp, and Martin shrinks it with a color palette unless configured not to.'
            : format === 'jpg'
              ? 'JPEG has no transparency and softens labels a little.'
              : 'WebP is smaller than PNG at the same look.'}
        </Hint>
      </SettingsSection>

      <SettingsSection title="Camera">
        <Segmented
          choices={[
            { label: 'Center & zoom', value: 'center' },
            { label: 'Bounding box', value: 'bounds' },
          ]}
          label="Camera"
          onChange={onCameraKind}
          value={camera.kind}
        />
        {camera.kind === 'center' ? (
          <CenterFields camera={camera} onCamera={onCamera} />
        ) : (
          <BoundsFields
            bounds={camera.bounds}
            onBounds={(b) => onCamera({ bounds: b, kind: 'bounds' })}
          />
        )}
        <Hint>
          {camera.kind === 'center'
            ? 'Pan, zoom, rotate and tilt the map, or type exact values.'
            : 'The whole box stays in view, north up and flat, whatever the image size.'}
        </Hint>
      </SettingsSection>
    </>
  );
}

function CenterFields({
  camera,
  onCamera,
}: {
  camera: Extract<Camera, { kind: 'center' }>;
  onCamera: (camera: Camera) => void;
}) {
  const set = (patch: Partial<typeof camera>) => onCamera({ ...camera, ...patch });
  return (
    <div className="space-y-2">
      <Row label="Center">
        <div className="grid grid-cols-2 gap-1">
          <NumberInput
            label="Longitude"
            max={180}
            min={-180}
            onChange={(lon) => lon !== undefined && set({ lon })}
            suffix="lon"
            value={round(camera.lon, 5)}
          />
          <NumberInput
            label="Latitude"
            max={85.0511}
            min={-85.0511}
            onChange={(lat) => lat !== undefined && set({ lat })}
            suffix="lat"
            value={round(camera.lat, 5)}
          />
        </div>
      </Row>
      <Row
        hint="Zoom of the image itself. It follows the size: a wider image at the same view has a higher zoom."
        label="Zoom"
      >
        <NumberInput
          label="Zoom"
          max={22}
          min={0}
          onChange={(zoom) => zoom !== undefined && set({ zoom })}
          step={0.1}
          value={round(camera.zoom, 2)}
        />
      </Row>
      <Row label="Bearing · pitch">
        <div className="grid grid-cols-2 gap-1">
          <NumberInput
            label="Bearing"
            max={180}
            min={-180}
            onChange={(bearing) => bearing !== undefined && set({ bearing })}
            suffix="°"
            value={round(camera.bearing, 1)}
          />
          <NumberInput
            label="Pitch"
            max={85}
            min={0}
            onChange={(pitch) => pitch !== undefined && set({ pitch })}
            suffix="°"
            value={round(camera.pitch, 1)}
          />
        </div>
      </Row>
    </div>
  );
}

function BoundsFields({ bounds, onBounds }: { bounds: Bounds; onBounds: (b: Bounds) => void }) {
  const set = (i: number, v: number | undefined) => {
    if (v === undefined) return;
    const next = [...bounds] as Bounds;
    next[i] = v;
    onBounds(next);
  };
  const corner = (label: string, lonIndex: number, latIndex: number) => (
    <Row label={label}>
      <div className="grid grid-cols-2 gap-1">
        <NumberInput
          label={`${label} longitude`}
          max={180}
          min={-180}
          onChange={(v) => set(lonIndex, v)}
          suffix="lon"
          value={round(bounds[lonIndex], 5)}
        />
        <NumberInput
          label={`${label} latitude`}
          max={85.0511}
          min={-85.0511}
          onChange={(v) => set(latIndex, v)}
          suffix="lat"
          value={round(bounds[latIndex], 5)}
        />
      </div>
    </Row>
  );
  return (
    <div className="space-y-2">
      {corner('South-west', 0, 1)}
      {corner('North-east', 2, 3)}
    </div>
  );
}

function SwapButton({ onClick }: { onClick: () => void }) {
  return (
    <button
      aria-label="Swap width and height"
      className="text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:ring-editor-accent flex size-6 items-center justify-center rounded-md outline-none focus-visible:ring-1"
      onClick={onClick}
      title="Swap width and height"
      type="button"
    >
      <ArrowLeftRight className="size-3.5" />
    </button>
  );
}

/** A rectangle with the preset's proportions, at most 28 × 16 pixels. */
function PresetGlyph({ width, height }: { width: number; height: number }) {
  const scale = Math.min(28 / width, 16 / height);
  return (
    <span className="flex h-4 items-center justify-center">
      <span
        className="rounded-[2px] border-[1.5px] border-current"
        style={{ height: height * scale, width: width * scale }}
      />
    </span>
  );
}

function round(n: number, digits: number): number {
  return Number(n.toFixed(digits));
}
