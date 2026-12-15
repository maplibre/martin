import { setWorkerUrl } from 'maplibre-gl';
import maplibreWorkerUrl from 'maplibre-gl/dist/maplibre-gl-worker.mjs?worker&url';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import DemoMap from './components/DemoMap';
import { Footer, Header, HowItWorks, Install, Intro, IntroActions } from './components/Sections';
import { useTheme } from './lib';
import './styles.css';

setWorkerUrl(maplibreWorkerUrl);

export function App() {
  const [theme, toggleTheme] = useTheme();
  return (
    <>
      <Header onToggleTheme={toggleTheme} theme={theme} />
      <main>
        <section aria-label="Martin and its live demo" className="hero">
          <div className="hero-grid container">
            <Intro />
            <DemoMap theme={theme} />
            <IntroActions />
          </div>
        </section>
        <HowItWorks />
        <Install />
      </main>
      <Footer />
    </>
  );
}

const root = document.getElementById('root');
if (!root) throw new Error('index.html has no #root');
createRoot(root).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
