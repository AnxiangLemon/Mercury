import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'
import AutoImport from 'unplugin-auto-import/vite'
import Components from 'unplugin-vue-components/vite'
import { ElementPlusResolver } from 'unplugin-vue-components/resolvers'
import { fileURLToPath, URL } from 'node:url'
import { existsSync, readdirSync } from 'node:fs'

const elementPlusComponents = new URL('./es/components/', import.meta.resolve('element-plus/package.json'))
const elementPlusStyles = readdirSync(elementPlusComponents, { withFileTypes: true })
  .filter((entry) => entry.isDirectory() && existsSync(new URL(entry.name + '/style/css.mjs', elementPlusComponents)))
  .map((entry) => `element-plus/es/components/${entry.name}/style/css`)

// https://vitejs.dev/config/
export default defineConfig({
  plugins: [
    vue(),
    AutoImport({
      resolvers: [ElementPlusResolver()],
      dts: 'src/auto-imports.d.ts',
      dtsMode: 'overwrite',
    }),
    Components({
      resolvers: [ElementPlusResolver()],
      dts: 'src/components.d.ts',
    }),
  ],
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url)),
    },
  },
  optimizeDeps: {
    entries: ['index.html'],
    include: ['element-plus', 'element-plus/es', '@element-plus/icons-vue'],
    // Serve lazy-tab CSS as ESM so newly visited tabs do not trigger optimizer reloads.
    exclude: elementPlusStyles,
  },
  server: {
    host: '127.0.0.1',
    port: Number(process.env.TAURI_VITE_PORT) || 1420,
    strictPort: true,
    watch: { ignored: ['**/src-tauri/**', '**/crates/**', '**/target/**', '**/artifacts/**', '**/.test-output/**', '**/.local-only/**'] },
  },
})
