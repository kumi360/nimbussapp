import { execFileSync } from 'node:child_process'
import { resolve } from 'node:path'
import react from '@vitejs/plugin-react'
import { defineConfig } from 'electron-vite'

// Fresh macOS checkouts must include SF Symbols without a separate manual icons step.
if (process.platform === 'darwin') {
  execFileSync('swift', [resolve('tools/export-symbols.swift')], { stdio: 'inherit' })
}

export default defineConfig({
  // `index.ts` loads each role's modules on demand; their chunks sit beside it so `__dirname` paths stay the same.
  main: { build: { rollupOptions: { output: { chunkFileNames: '[name]-[hash].js' } } } },
  preload: {},
  renderer: {
    resolve: { alias: { '@shared': resolve('src/shared') } },
    server: { fs: { allow: [resolve('..')] } },
    plugins: [react()],
    // Readable function names in error reports; the files are local, so size doesn't matter.
    build: { minify: false },
  },
})
