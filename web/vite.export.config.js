import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { viteSingleFile } from 'vite-plugin-singlefile';

const LICENSE_BANNER =
  '/*! GHNT Web UI (MIT) | Bundles uPlot (MIT, Copyright (c) 2025 Leon Sorokin) and Svelte (MIT, Copyright (c) 2016-2026 Svelte Contributors). See THIRD_PARTY_NOTICES.md. */';

export default defineConfig({
  plugins: [
    svelte(),
    viteSingleFile({ removeViteModuleLoader: true }),
  ],
  esbuild: {
    legalComments: 'inline',
  },
  build: {
    outDir: '../crates/ghnt/web-dist/export',
    emptyOutDir: true,
    target: 'es2022',
    minify: 'esbuild',
    sourcemap: false,
    cssCodeSplit: false,
    assetsInlineLimit: 100000000,
    rollupOptions: {
      output: {
        banner: LICENSE_BANNER,
      },
    },
  },
});
