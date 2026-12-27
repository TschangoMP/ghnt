import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

const LICENSE_BANNER =
  '/*! GHNT Web UI (MIT) | Bundles uPlot (MIT, Copyright (c) 2025 Leon Sorokin) and Svelte (MIT, Copyright (c) 2016-2026 Svelte Contributors). See THIRD_PARTY_NOTICES.md. */';

export default defineConfig({
  plugins: [svelte()],
  base: '/',
  esbuild: {
    legalComments: 'inline',
  },
  build: {
    outDir: '../crates/ghnt/web-dist/live',
    emptyOutDir: true,
    target: 'es2022',
    minify: 'esbuild',
    sourcemap: false,
    cssCodeSplit: false,
    rollupOptions: {
      output: {
        banner: LICENSE_BANNER,
        entryFileNames: 'assets/ghnt-[hash].js',
        chunkFileNames: 'assets/ghnt-[hash].js',
        assetFileNames: 'assets/ghnt-[hash][extname]',
      },
    },
  },
  server: {
    port: 5173,
    proxy: {
      '/api': 'http://127.0.0.1:8963',
      '/events': 'http://127.0.0.1:8963',
      '/health': 'http://127.0.0.1:8963',
    },
  },
});
