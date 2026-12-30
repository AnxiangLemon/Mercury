import { rolldown } from 'rolldown'
import { fileURLToPath } from 'node:url'
import { resolve } from 'node:path'

const root = fileURLToPath(new URL('..', import.meta.url))
const src = resolve(root, 'src')

// Compile the actual Vue composables with the same Rust bundler used by Vite.
export async function loadModule(entries, replacements = {}) {
  const bundle = await rolldown({
    cwd: root,
    input: 'test:entry',
    platform: 'browser',
    resolve: { alias: { '@': src } },
    transform: { define: { 'process.env.NODE_ENV': '"production"' } },
    plugins: [{
      name: 'test-input',
      resolveId(id) {
        if (id === 'test:entry') return resolve(src, 'test-entry.mjs')
      },
      load(id) {
        if (id === resolve(src, 'test-entry.mjs')) {
          return entries.map(name => "export * from './" + name + "'").join('\n')
        }
        for (const [name, code] of Object.entries(replacements)) {
          if (id === resolve(src, name)) return code
        }
      },
    }],
  })
  try {
    const { output } = await bundle.generate({ format: 'esm' })
    return await import('data:text/javascript;base64,' + Buffer.from(output[0].code).toString('base64'))
  } finally {
    await bundle.close()
  }
}
