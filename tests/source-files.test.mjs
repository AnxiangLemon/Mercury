import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { posix } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'
import { sourceFiles } from '../scripts/source-files.mjs'

const root = fileURLToPath(new URL('..', import.meta.url))
const files = sourceFiles(root)
const names = new Set(files)

test('源码包保留必要的示例、类型和组件，排除本地目录和构建产物', () => {
  assert.equal(files.length, names.size)
  for (const name of [
    'src/components/Data/AnalysisPanel.vue', 'src/desktop/types.d.ts', 'src-tauri/src/storage.rs',
    'docs/samples/mercury-demo.har', 'docs/samples/app-diagnostics.json',
    'crates/crypto/tests/certificate.pem', 'crates/crypto/tests/request.pem', 'LICENSE',
  ]) assert.ok(names.has(name), name)
  for (const name of files) {
    assert.doesNotMatch(name, /(^|\/)(workbench|target|node_modules|gen|data|\.git|\.local-only|\.test-output|artifacts|dist)\//)
    assert.doesNotMatch(name, /\.(dll|sys|exe|pdb|key|pfx|pcapng?|zip|log)$|^src\/(auto-imports|components)\.d\.ts$/i)
  }
})

test('文档中的相对链接指向源码包内的文件或目录，大小写须匹配', () => {
  for (const doc of files.filter(path => path.endsWith('.md'))) {
    const markdown = readFileSync(posix.join(root, doc), 'utf8')
    for (const [, link] of markdown.matchAll(/\]\(([^)\s]+)\)/g)) {
      if (/^(?:[a-z]+:|#)/i.test(link)) continue
      const path = posix.join(posix.dirname(doc), decodeURIComponent(link.split('#')[0]))
      assert.ok(names.has(path) || files.some(name => name.startsWith(path + '/')), doc + ' → ' + link)
    }
  }
})
