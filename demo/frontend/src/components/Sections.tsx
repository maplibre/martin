import { useId, useState } from 'react';
import maplibreLogo from '../assets/maplibre-logo.svg';
import maplibreLogoDark from '../assets/maplibre-logo-dark.svg';
import maplibrePin from '../assets/maplibre-pin.svg';
import maplibrePinDark from '../assets/maplibre-pin-dark.svg';
import { type Theme, WEB_UI } from '../lib';
import CopyButton from './CopyButton';
import Icon, { type IconName } from './Icon';

const DOCS = 'https://maplibre.org/martin/';
const GITHUB = 'https://github.com/maplibre/martin';
const QUICK_START = 'docker run -p 3000:3000 ghcr.io/maplibre/martin';

export function Header({ theme, onToggleTheme }: { theme: Theme; onToggleTheme: () => void }) {
  return (
    <header className="site-header">
      <div className="header-row container">
        <a aria-label="Martin home" className="brand" href="/">
          <img alt="Martin" height="28" src="/martin-logo.svg" width="96" />
        </a>
        <nav aria-label="Main" className="nav">
          <a href={DOCS}>Docs</a>
          <a href={WEB_UI}>Web UI</a>
          <a className="nav-install" href="#install">
            Install
          </a>
          <a className="nav-icon-link" href={GITHUB}>
            <Icon name="github" size={17} />
            <span>GitHub</span>
          </a>
          <button
            aria-label={theme === 'dark' ? 'Switch to light theme' : 'Switch to dark theme'}
            className="icon-button"
            onClick={onToggleTheme}
            type="button"
          >
            <Icon name={theme === 'dark' ? 'sun' : 'moon'} />
          </button>
        </nav>
      </div>
    </header>
  );
}

export function Intro() {
  return (
    <div className="intro">
      <p className="eyebrow">
        <span className="eyebrow-main">Open-source tile server</span>
        <a className="eyebrow-maplibre" href="https://maplibre.org">
          <img alt="" className="for-light" height="16" src={maplibrePin} width="10" />
          <img alt="" className="for-dark" height="16" src={maplibrePinDark} width="10" />a MapLibre
          project
        </a>
      </p>
      <h1>
        Maps from your data, <span className="accent">served in milliseconds</span>
      </h1>
      <p className="lead lead-long">
        Martin serves vector and raster tiles straight from PostGIS, PMTiles, MBTiles, Cloud
        Optimized GeoTIFFs and GeoJSON, plus the styles, fonts and sprites a MapLibre map needs. One
        fast Rust binary.
      </p>
      <p className="lead lead-short">
        An open-source tile server for PostGIS, PMTiles, MBTiles, COGs and GeoJSON. One fast Rust
        binary.
      </p>
    </div>
  );
}

export function IntroActions() {
  return (
    <div className="intro-actions">
      <div className="cta-row">
        <a className="button button-primary" href={`${DOCS}quick-start/`}>
          Get started
          <Icon name="arrowRight" size={16} />
        </a>
        <a className="button button-secondary" href={GITHUB}>
          <Icon name="github" size={16} />
          GitHub
        </a>
      </div>
      <div className="quick-cmd">
        <span aria-hidden="true">$</span>
        <code>{QUICK_START}</code>
        <CopyButton text={QUICK_START} />
      </div>
    </div>
  );
}

const SERVED: { icon: IconName; title: string; text: string; endpoints: string[] }[] = [
  {
    endpoints: ['/get_trips/{z}/{x}/{y}?date_from=2017-01-01&date_to=2017-01-31&hour=18'],
    icon: 'database',
    text: 'A PostGIS function aggregates 9.7 million trips for every tile request, with the filters as URL parameters.',
    title: 'Taxi zones, live from PostGIS',
  },
  {
    endpoints: ['/hillshade/{z}/{x}/{y}', '/contours/{z}/{x}/{y}'],
    icon: 'mountain',
    text: 'Martin fetches open elevation tiles and turns each one into shaded relief or contour lines as it is requested.',
    title: 'Terrain, processed per tile',
  },
  {
    endpoints: ['martin cp --mode bulk', '/basemap/{z}/{x}/{y}'],
    icon: 'layers',
    text: 'Built from OpenStreetMap by Martin itself: New York City and the Catskills in about 90 seconds, served from one MBTiles file.',
    title: 'Basemap, made by martin cp',
  },
  {
    endpoints: ['/style/light', '/font/Noto Sans Bold/0-255', '/sprite/basemap'],
    icon: 'palette',
    text: 'The light and dark styles, the label fonts and the icons all come from the same server.',
    title: 'Styles, fonts and sprites',
  },
];

const URL_BREAK = /(?=[?&])/;

/** An endpoint that may wrap only before its query parameters, never inside one. */
function Endpoint({ path }: { path: string }) {
  const parts = path.split(URL_BREAK);
  return (
    <span>
      {parts.map((part, i) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: the parts never reorder
        <span key={i}>
          {i > 0 ? <wbr /> : null}
          {part}
        </span>
      ))}
    </span>
  );
}

export function HowItWorks() {
  const titleId = useId();
  return (
    <section aria-labelledby={titleId} className="section">
      <div className="container">
        <h2 className="section-title" id={titleId}>
          One server behind the whole map
        </h2>
        <p className="section-lead">
          Every tile, style and font on the map above goes through a single Martin instance.{' '}
          <a href={WEB_UI}>Browse them in its web UI</a>.
        </p>
        <div className="cards">
          {SERVED.map((s) => (
            <article className="card" key={s.title}>
              <span className="card-icon">
                <Icon name={s.icon} />
              </span>
              <h3>{s.title}</h3>
              <p>{s.text}</p>
              <code className="endpoint">
                {s.endpoints.map((e) => (
                  <Endpoint key={e} path={e} />
                ))}
              </code>
            </article>
          ))}
        </div>
      </div>
    </section>
  );
}

const INSTALL = [
  {
    command:
      'docker run -p 3000:3000 \\\n  ghcr.io/maplibre/martin \\\n  postgres://user:pass@host/db',
    label: 'Docker',
  },
  { command: 'brew install martin', label: 'Homebrew' },
  { command: 'cargo binstall martin', label: 'cargo binstall' },
  { command: 'cargo install martin --locked', label: 'cargo install' },
  {
    command:
      'curl -LO https://github.com/maplibre/martin/releases/latest/download/debian-x86_64.deb\nsudo dpkg -i ./debian-x86_64.deb',
    label: 'Debian',
  },
];

const SOURCES = [
  'PostGIS tables',
  'PostGIS functions',
  'PMTiles',
  'MBTiles',
  'COG',
  'GeoJSON',
  'Other tile servers',
];

const NEXT: { href: string; label: string; text: string }[] = [
  {
    href: `${DOCS}quick-start/`,
    label: 'Quick start',
    text: 'Serve your first tiles in five minutes',
  },
  {
    href: `${DOCS}config-file/`,
    label: 'Configuration',
    text: 'Sources, styles, fonts, sprites, caching',
  },
  { href: `${DOCS}martin-cp/`, label: 'martin cp', text: 'Bake whole tilesets, like this basemap' },
];

export function Install() {
  const titleId = useId();
  const [active, setActive] = useState(0);
  const option = INSTALL[active];
  return (
    // biome-ignore lint/correctness/useUniqueElementIds: the page's #install anchor, rendered once
    <section aria-labelledby={titleId} className="section section-alt" id="install">
      <div className="install-grid container">
        <div>
          <h2 className="section-title" id={titleId}>
            Install Martin
          </h2>
          <p className="section-lead">
            Pick your platform. Martin runs anywhere a single binary does.
          </p>
          <div className="install-box">
            <div aria-label="Install method" className="tabs" role="tablist">
              {INSTALL.map((o, i) => (
                <button
                  aria-selected={i === active}
                  className="tab"
                  key={o.label}
                  onClick={() => setActive(i)}
                  role="tab"
                  type="button"
                >
                  {o.label}
                </button>
              ))}
            </div>
            <div className="code-block" role="tabpanel">
              <pre>
                <code>{option.command}</code>
              </pre>
              <CopyButton text={option.command.replace(/\\\n\s*/g, '')} />
            </div>
          </div>
          <p className="field-label sources-label">Serves tiles from</p>
          <ul className="source-list">
            {SOURCES.map((s) => (
              <li key={s}>{s}</li>
            ))}
          </ul>
        </div>
        <nav aria-label="Documentation" className="next-steps">
          {NEXT.map((n) => (
            <a className="next-link" href={n.href} key={n.label}>
              <span>
                <strong>{n.label}</strong>
                <span>{n.text}</span>
              </span>
              <Icon name="arrowRight" />
            </a>
          ))}
        </nav>
      </div>
    </section>
  );
}

export function Footer() {
  return (
    <footer className="site-footer">
      <div className="footer-row container">
        <a aria-label="MapLibre" className="maplibre" href="https://maplibre.org">
          <img alt="MapLibre" className="for-light" height="36" src={maplibreLogo} width="154" />
          <img alt="MapLibre" className="for-dark" height="36" src={maplibreLogoDark} width="154" />
        </a>
        <p>
          Martin is part of <a href="https://maplibre.org">MapLibre</a>, open source under the MIT
          and Apache 2.0 licenses. Taxi data: NYC Taxi &amp; Limousine Commission. Elevation: Mapzen
          Terrain Tiles, with 3DEP, GMTED2010 and SRTM data courtesy of the U.S. Geological Survey.
          Map data © OpenStreetMap contributors.
        </p>
        <nav aria-label="Footer" className="footer-links">
          <a href={DOCS}>Docs</a>
          <a href={GITHUB}>GitHub</a>
          <a href={`${GITHUB}/releases`}>Releases</a>
        </nav>
      </div>
    </footer>
  );
}
