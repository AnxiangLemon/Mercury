import { execFileSync } from 'node:child_process'
import { existsSync, lstatSync, readdirSync } from 'node:fs'
import { join } from 'node:path'

// Files other than source code are reviewed individually. In particular, never
// collect arbitrary JSON, certificates, traffic samples or screenshots by suffix.
const inputs = [
  '.gitignore', 'Cargo.lock', 'Cargo.toml', 'index.html', 'package.json', 'package-lock.json',
  'tsconfig.json', 'vite.config.js', 'README.md', 'LICENSE', 'CONTRIBUTING.md', 'SECURITY.md',
  'drv/README.md', 'public/boot-theme.js', 'public/mercury.png',
  'src-tauri/tauri.conf.json', 'src-tauri/capabilities/main.json',
  ...['32x32.png', '128x128.png', '128x128@2x.png', 'icon.ico', 'icon.png'].map(name => 'src-tauri/icons/' + name),
  'examples/format-tools/extension.json',
  'crates/crypto/tests/certificate.pem', 'crates/crypto/tests/request.pem',
  'docs/media/mercury.gif',
  'docs/samples/mercury-demo.har', 'docs/samples/app-diagnostics.json',
  'docs/screenshots/analysis.png', 'docs/screenshots/client.png', 'docs/screenshots/messages.png',
  ...['archive', 'compare', 'events', 'pcap', 'traffic-small'].map(name => 'docs/screenshots/diagnostics/' + name + '.png'),
]
const trees = {
  'crates': /^(?:[^/]+\/)(?:Cargo\.toml|build\.rs|(?:src|tests)\/.+\.rs)$/,
  'examples': /^format-tools\/(?:Cargo\.toml|src\/.+\.rs)$/,
  'src-tauri': /^(?:Cargo\.toml|build\.rs|src\/.+\.rs)$/,
  'src': /\.(?:js|vue|css|d\.ts)$/,
  'scripts': /^[^/]+\.mjs$/,
  'tests': /^[^/]+\.mjs$/,
  'docs': /^[^/]+\.md$/,
}
const skip = /^(?:\.|node_modules$|target$|gen$|dist$|WebView2$|EBWebView$|data$|certs$|.*\.local\.)/i

export function sourceFiles(root, { forArchive = false } = {}) {
  const files = [...inputs]
  function visit(dir, pattern, prefix = '') {
    for (const item of readdirSync(join(root, dir, prefix), { withFileTypes: true })) {
      const name = prefix + item.name
      const path = dir + '/' + name
      // This Vue component directory also matches the workspace name on Windows.
      if (path !== 'src/components/Data' && skip.test(item.name)) continue
      if (item.isSymbolicLink()) throw Error('源码内存在符号链接 ' + path)
      if (item.isDirectory()) visit(dir, pattern, name + '/')
      else if (item.isFile() && pattern.test(name) && !/^src\/(?:auto-imports|components)\.d\.ts$/.test(path)) {
        files.push(path)
      }
    }
  }
  for (const [dir, pattern] of Object.entries(trees)) visit(dir, pattern)
  for (const path of files) {
    if (!lstatSync(join(root, path)).isFile()) throw Error('不是普通源码文件 ' + path)
  }
  // Development checks see new source files. In a checkout, an archive can only
  // use reviewed Git paths. Extracted ZIPs can still be built without Git.
  if (!existsSync(join(root, '.git'))) return files.sort()
  const args = ['ls-files', '--cached', '-z']
  if (!forArchive) args.push('--others', '--exclude-standard')
  const visible = new Set(execFileSync('git', args,
    { cwd: root, encoding: 'utf8' }).split('\0'))
  for (const path of inputs) {
    if (!visible.has(path)) throw Error('Git 未包含必要项目文件 ' + path)
  }
  return files.filter(path => visible.has(path)).sort()
}
