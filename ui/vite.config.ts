import { svelte } from '@sveltejs/vite-plugin-svelte';
import { defineConfig } from 'vite';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const desktopTests = process.env.MUVUEL_PACKAGE_TESTS === '1';

export default defineConfig({
  plugins: [svelte()],
  optimizeDeps: { include: ['@tauri-apps/api/event'] },
  define: desktopTests ? {
    __MUVUEL_MAP_ARCHIVE__: process.env.MUVUEL_MAP_TEST_ARCHIVE
      ? JSON.stringify(readFileSync(process.env.MUVUEL_MAP_TEST_ARCHIVE).toString('base64')) : 'undefined',
  } : {},
  build: desktopTests ? {
    rollupOptions: {
      input: {
        index: fileURLToPath(new URL('./index.html', import.meta.url)),
        'desktop-map': fileURLToPath(new URL('./tests/desktop-map.js', import.meta.url)),
        'desktop-navigation': fileURLToPath(new URL('./tests/desktop-navigation.js', import.meta.url)),
      },
      output: {
        entryFileNames: ({ name }) => name.startsWith('desktop-') ? 'tests/[name].js' : 'assets/[name]-[hash].js',
      },
    },
  } : undefined,
});
