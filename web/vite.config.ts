import { defineConfig, type Plugin } from 'vite';
import react from '@vitejs/plugin-react';
import { files, pages } from './docs.mjs';

/** `virtual:docs`: the documents as HTML, made at build time from docs/*.md. */
function docs(): Plugin {
  const id = '\0virtual:docs';
  return {
    name: 'mush-docs',
    resolveId: (name) => (name === 'virtual:docs' ? id : undefined),
    load(name) {
      if (name !== id) return;
      files().forEach((f) => this.addWatchFile(f));
      const all = pages((page, at) => `#/docs/${page}${at && `?at=${at}`}`)
        .map(({ md: _, ...page }) => page);
      return `export const DOCS = ${JSON.stringify(all)};`;
    },
  };
}

// The page is served by `mush ui` from the same origin as /api, at the root path.
export default defineConfig({
  plugins: [react(), docs()],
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
