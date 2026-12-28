import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

const pkg = JSON.parse(readFileSync(resolve(__dirname, 'package.json'), 'utf8')) as { version: string };
const buildDate = new Date().toISOString().slice(0, 10);

export default defineConfig({
    plugins: [react()],
    clearScreen: false,
    define: {
        __APP_VERSION__: JSON.stringify(pkg.version),
        __BUILD_DATE__: JSON.stringify(buildDate),
    },
    server: {
        port: 1420,
        strictPort: true,
    },
    build: {
        target: ['es2021', 'chrome105', 'safari15'],
        rollupOptions: {
            input: {
                main: resolve(__dirname, 'index.html'),
                overlay: resolve(__dirname, 'overlay.html'),
                toast: resolve(__dirname, 'toast.html'),
            },
        },
    },
});
