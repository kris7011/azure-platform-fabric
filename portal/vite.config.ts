import react from '@vitejs/plugin-react';
import { defineConfig } from 'vitest/config';

// The development server keeps the browser on one origin, so the API needs no cross-origin rules.
const api = process.env['FABRIC_API_URL'] ?? 'http://127.0.0.1:8080';

export default defineConfig({
  base: '/portal/',
  plugins: [react()],
  server: {
    host: '127.0.0.1',
    port: 5173,
    strictPort: true,
    proxy: { '/v1': api, '/health': api },
    // Repository documents under infra and examples are imported at build time.
    fs: { allow: ['..'] },
  },
  build: {
    sourcemap: false,
    assetsInlineLimit: 0,
    // One local application of about 165 kB compressed. Splitting it would add requests and no benefit.
    chunkSizeWarningLimit: 600,
    modulePreload: { polyfill: false },
  },
  test: {
    environment: 'jsdom',
    include: ['src/**/*.test.{ts,tsx}'],
    setupFiles: ['./src/test/setup.ts'],
    restoreMocks: true,
    testTimeout: 15_000,
  },
});
