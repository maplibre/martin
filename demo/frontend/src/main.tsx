import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { Footer, Header, Install, Intro, IntroActions } from './components/Sections';
import { useTheme } from './lib';
import './styles.css';

export function App() {
  const [theme, toggleTheme] = useTheme();
  return (
    <>
      <Header onToggleTheme={toggleTheme} theme={theme} />
      <main>
        <section aria-label="Martin and its live demo" className="hero">
          <div className="hero-grid container">
            <Intro />
            <IntroActions />
          </div>
        </section>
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
