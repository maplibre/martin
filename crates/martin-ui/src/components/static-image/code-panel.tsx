import type { FeatureCollection } from 'geojson';
import { Check, Copy, Download } from 'lucide-react';
import { Fragment, useState } from 'react';
import {
  Hint,
  SecondaryButton,
  SettingsSection,
} from '@/components/style-editor/style-settings/ui';
import { useCopyToClipboard } from '@/hooks/use-copy-to-clipboard';
import { cn } from '@/lib/utils';
import { Segmented } from './controls';
import { curlCommand, type Format, fetchSnippet, type ImageSize, imgTag } from './model';
import { formatBytes } from './result';

type Snippet = 'curl' | 'fetch' | 'html';

/** Props of {@link CodePanel}. */
export interface CodePanelProps {
  /** Absolute URL of the image. */
  url: string;
  /** Overlay body, `null` for a plain `GET`. */
  body: FeatureCollection | null;
  format: Format;
  size: ImageSize;
  styleName: string;
}

/** The Code tab: the request this image is, ready to paste. */
export function CodePanel({ url, body, format, size, styleName }: CodePanelProps) {
  const [snippet, setSnippet] = useState<Snippet>('curl');
  const code =
    snippet === 'curl'
      ? curlCommand(url, body, format)
      : snippet === 'fetch'
        ? fetchSnippet(url, body)
        : imgTag(url, size, `Map of ${styleName}`);

  return (
    <>
      <SettingsSection title="Snippet">
        <Segmented
          choices={[
            { label: 'curl', value: 'curl' },
            { label: 'JavaScript', value: 'fetch' },
            { label: 'HTML', value: 'html' },
          ]}
          label="Snippet"
          onChange={setSnippet}
          value={snippet}
        />
        {snippet === 'html' && body ? (
          <Hint>An &lt;img&gt; can only GET, so it shows the map without the overlays.</Hint>
        ) : null}
        <CodeBlock label={snippet === 'fetch' ? 'JavaScript' : snippet} text={code} />
      </SettingsSection>

      <SettingsSection title="Request">
        <CodeBlock label={body ? 'POST' : 'GET'} text={url} url />
        {body ? (
          <Hint>
            The overlays go in the body, so this is a POST. The same URL as a GET returns the map
            without them, for an &lt;img&gt; or a link.
          </Hint>
        ) : (
          <Hint>A plain GET: use it anywhere an image goes. Drawing overlays makes it a POST.</Hint>
        )}
      </SettingsSection>

      {body ? (
        <SettingsSection
          actions={
            <SecondaryButton
              onClick={() => {
                const href = URL.createObjectURL(
                  new Blob([JSON.stringify(body, null, 2)], { type: 'application/geo+json' }),
                );
                Object.assign(document.createElement('a'), {
                  download: `${styleName}-overlay.geojson`,
                  href,
                }).click();
                URL.revokeObjectURL(href);
              }}
            >
              <Download className="size-3.5" />
              .geojson
            </SecondaryButton>
          }
          title="Body"
        >
          <details className="group">
            <summary className="text-muted-foreground hover:text-foreground cursor-pointer text-xs select-none">
              {body.features.length} {body.features.length === 1 ? 'feature' : 'features'} ·{' '}
              {formatBytes(new Blob([JSON.stringify(body)]).size)}
              <span className="group-open:hidden"> · show</span>
            </summary>
            <div className="mt-2">
              <CodeBlock label="GeoJSON" text={compactJson(body)} />
            </div>
          </details>
        </SettingsSection>
      ) : null}
    </>
  );
}

/** A coordinate pair or a short run of numbers spread over several lines by `JSON.stringify`. */
const NUMBER_ARRAY = /\[\s+(-?[\d.e+-]+(?:,\s+-?[\d.e+-]+)*)\s+\]/g;

/** A comma and the line break after it. */
const LIST_SEPARATOR = /,\s+/;

/** `value` pretty-printed, with every array of numbers on one line. */
function compactJson(value: unknown): string {
  return JSON.stringify(value, null, 2).replace(
    NUMBER_ARRAY,
    (_, inner: string) => `[${inner.split(LIST_SEPARATOR).join(', ')}]`,
  );
}

/** Every position right after a `/` or `,`. */
const AFTER_SEPARATOR = /(?<=[/,])/;

/** `url` with break opportunities after `/` and `,`, so it wraps between path segments. */
function breakable(url: string) {
  return url.split(AFTER_SEPARATOR).map((part, i) => (
    // biome-ignore lint/suspicious/noArrayIndexKey: parts of one fixed string
    <Fragment key={i}>
      {part}
      <wbr />
    </Fragment>
  ));
}

function CodeBlock({ text, label, url }: { text: string; label: string; url?: boolean }) {
  const { copy, copied } = useCopyToClipboard({ successMessage: 'Copied' });
  const content = url ? breakable(text) : text;
  return (
    <div className="bg-sunken min-w-0 overflow-hidden rounded-md">
      <div className="flex h-7 items-center justify-between gap-2 pr-0.5 pl-2">
        <span className="text-muted-foreground font-mono text-[10px] font-semibold tracking-wide uppercase">
          {label}
        </span>
        <button
          aria-label={copied ? 'Copied' : `Copy ${url ? 'URL' : label}`}
          className="text-muted-foreground hover:bg-background hover:text-foreground focus-visible:ring-editor-accent flex h-6 items-center gap-1 rounded px-1.5 text-[11px] outline-none focus-visible:ring-1"
          onClick={() => copy(text)}
          type="button"
        >
          {copied ? <Check className="text-success size-3.5" /> : <Copy className="size-3.5" />}
          {copied ? 'Copied' : 'Copy'}
        </button>
      </div>
      <pre
        className={cn(
          'max-h-64 overflow-auto px-2 pt-0.5 pb-2 font-mono text-[11px] leading-relaxed',
          url ? 'whitespace-normal' : 'break-all whitespace-pre-wrap',
        )}
      >
        {content}
      </pre>
    </div>
  );
}
