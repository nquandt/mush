import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// The page is served by `mush ui` from the same origin as /api, at the root path.
export default defineConfig({
  plugins: [react()],
  base: '/',
  build: {
    outDir: 'dist',
    assetsDir: 'assets',
    emptyOutDir: true,
    sourcemap: false,
    chunkSizeWarningLimit: 600,
  },
  server: { port: 5173, strictPort: false },
});
