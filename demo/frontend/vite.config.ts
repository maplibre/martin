import babel from '@rolldown/plugin-babel';
import react, { reactCompilerPreset } from '@vitejs/plugin-react';
import { defineConfig } from 'vite';
import mkcert from 'vite-plugin-mkcert';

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
  server: { host: true, port: 8080 },
});
