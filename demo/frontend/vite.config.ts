import babel from '@rolldown/plugin-babel';
import react, { reactCompilerPreset } from '@vitejs/plugin-react';
import { defineConfig } from 'vite';
import mkcert from 'vite-plugin-mkcert';

// `npm run dev` proxies /tiles to a local Martin, as nginx does in production (see ../tiles/config.yaml).
const martin = process.env.MARTIN_URL ?? 'http://localhost:3000';
const TILES_PREFIX = /^\/tiles/;

export default defineConfig({
  build: {
    target: 'es2022',
  },
  plugins: [
    react(),
    babel({
      presets: [reactCompilerPreset()],
    }),
    mkcert(),
  ],
  server: {
    host: true,
    port: 8080,
    proxy: {
      '/tiles': {
        changeOrigin: false,
        // Martin builds the font and sprite URLs in its styles from the scheme it was reached on.
        headers: { 'X-Forwarded-Proto': 'https' },
        rewrite: (path) => path.replace(TILES_PREFIX, ''),
        target: martin,
      },
    },
  },
});
