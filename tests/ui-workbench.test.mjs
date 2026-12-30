import test from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { formatJsonText, highlightJson } from '../src/utils/jsonEditor.js'
test('JSON format preserves exact number tokens, escapes and duplicate keys', () => {
  const source = '{"id":9007199254740993123,"rate":1.2300e+40,"a":[],"a":{},"text":"a, b: \\"q\\""}'
  // Build the escaped string separately to make the test fixture readable.
  const input = source.slice(0, source.indexOf(',"text"')) + ',"text":' + JSON.stringify('a, b: "q"') + '}'
  const formatted = formatJsonText(input)
  assert.ok(formatted.includes('9007199254740993123'))
  assert.ok(formatted.includes('1.2300e+40'))
  assert.equal((formatted.match(/"a":/g) || []).length, 2)
  assert.equal(formatJsonText(formatted, true), input)
  assert.deepEqual(JSON.parse(formatted), JSON.parse(input))
  assert.throws(() => formatJsonText('{"x":}'))
})

test('JSON highlighting escapes all input HTML including strings and invalid input', () => {
  const html = highlightJson('{"html":"<img src=x onerror=alert(1)>","n":12}<script>')
  assert.ok(!html.includes('<img'))
  assert.ok(!html.includes('<script>'))
  assert.ok(html.includes('&lt;img'))
  assert.ok(html.includes('json-key'))
})

let moduleId = 0

/** 模拟 Rust 端 notesstore：按与 Rust 相同的语义应用细粒度操作。 */
function applyOps(list, ops) {
  let notes = structuredClone(list)
  const find = id => notes.find(n => n.id === id)
  for (const op of ops) {
    const n = op.noteId ? find(op.noteId) : null
    switch (op.op) {
      case 'createNote': if (!find(op.note.id)) notes.unshift(structuredClone(op.note)); break
      case 'patchNote': if (n) { const { id, todos, log, createdAt, ...patch } = op.patch; Object.assign(n, patch) } break
      case 'purgeNote': notes = notes.filter(x => x.id !== op.noteId); break
      case 'addTodo': if (n && !n.todos.some(t => t.id === op.todo.id)) n.todos.push(structuredClone(op.todo)); break
      case 'patchTodo': if (n) Object.assign(n.todos.find(t => t.id === op.id) || {}, op.patch); break
      case 'removeTodo': if (n) n.todos = n.todos.filter(t => t.id !== op.id); break
      case 'addLog': if (n) (n.log ||= []).push(structuredClone(op.log)); break
      case 'patchLog': if (n) Object.assign(n.log.find(e => e.id === op.id) || {}, op.patch); break
      case 'removeLog': if (n) n.log = n.log.filter(e => e.id !== op.id); break
      default: throw new Error('unknown op ' + op.op)
    }
  }
  return notes
}

function fakeStore(initialNotes = [], beforeApply = async () => {}) {
  const backend = { notes: structuredClone(initialNotes), revision: 0, applies: [], listeners: {} }
  backend.bridge = {
    NotesSnapshot: async () => JSON.stringify({ version: 5, revision: backend.revision, notes: backend.notes }),
    NotesApply: async opsJSON => {
      const ops = JSON.parse(opsJSON)
      await beforeApply(ops)
      backend.notes = applyOps(backend.notes, ops)
      backend.applies.push(ops)
      return ++backend.revision
    },
  }
  backend.events = { On: (name, cb) => { backend.listeners[name] = cb } }
  /** 模拟 MCP 修改：直接改 Rust 端并推送事件 */
  backend.remote = ops => {
    backend.notes = applyOps(backend.notes, ops)
    backend.revision++
    backend.listeners['notes:changed']?.({ data: { revision: backend.revision, source: 'mcp' } })
  }
  return backend
}

async function loadNotes(backend) {
  globalThis.__notesTestBridge = backend.bridge
  globalThis.__notesTestEvents = { Events: backend.events }
  let source = await readFile(new URL('../src/composables/useNotes.js', import.meta.url), 'utf8')
  source = source.replace("from 'vue'", `from '${import.meta.resolve('vue')}'`)
    .replace(/import \* as Native from [^\n]+/, 'const Native = globalThis.__notesTestBridge')
    .replace(/import \{ Events \} from [^\n]+/, 'const { Events } = globalThis.__notesTestEvents')
  const module = await import('data:text/javascript;base64,' + Buffer.from(source + `\n// instance ${moduleId++}`).toString('base64'))
  await module.initNotes()
  return module
}

const settle = () => new Promise(resolve => setTimeout(resolve, 0))

test('note saves serialize edits arriving while a Rust apply is in flight', async () => {
  let release
  let calls = 0
  const backend = fakeStore([], async () => {
    if (++calls === 1) await new Promise(resolve => { release = resolve })
  })
  const store = await loadNotes(backend)
  const note = store.createNote({ content: 'first' })
  const saving = store.flushSave()
  await settle()
  while (Date.now() === note.updatedAt) await settle() // 同一毫秒内 updatedAt 不变
  store.updateNote(note.id, { content: 'latest' })
  release()
  assert.equal(await saving, true)
  assert.equal(backend.applies.length, 2)
  assert.deepEqual(backend.applies[1].map(op => op.op), ['patchNote'])
  assert.deepEqual(Object.keys(backend.applies[1][0].patch).sort(), ['content', 'updatedAt'])
  assert.equal(backend.notes[0].content, 'latest')
  assert.equal(store.noteSaveState.value, 'saved')
})

test('failed note save stays in memory and retry persists the newest version', async t => {
  t.mock.method(console, 'error', () => {})
  let fail = true
  const backend = fakeStore([], async () => { if (fail) throw new Error('disk unavailable') })
  const store = await loadNotes(backend)
  const note = store.createNote({ title: 'draft', content: 'unsaved' })
  assert.equal(await store.flushSave(), false)
  assert.equal(store.noteSaveState.value, 'error')
  assert.equal(store.notes.value[0].content, 'unsaved')
  store.updateNote(note.id, { content: 'retry latest' })
  fail = false
  assert.equal(await store.flushSave(), true)
  assert.equal(backend.notes[0].content, 'retry latest')
  assert.equal(store.noteSaveError.value, '')
})

test('legacy notes keep timestamps and todo edits survive save, archive and restore', async () => {
  const backend = fakeStore([{ id: 'legacy', title: '旧便签', content: '', createdAt: 1000, todos: [] }])
  const store = await loadNotes(backend)
  assert.equal(store.notes.value[0].updatedAt, 1000)
  assert.equal(store.notes.value[0].kind, 'note')
  const todo = store.addTodo('legacy', '待办测试')
  store.toggleTodoDone('legacy', todo.id)
  assert.equal(store.todoProgress(store.notes.value[0]).done, 1)
  store.archiveTodo('legacy', todo.id)
  assert.deepEqual(store.todoProgress(store.notes.value[0]), { done: 0, total: 0, archived: 1 })
  store.unarchiveTodo('legacy', todo.id)
  store.toggleTodoDone('legacy', todo.id)
  await store.flushSave()
  const reloaded = await loadNotes(backend)
  const note = reloaded.notes.value[0]
  assert.equal(note.createdAt, 1000)
  assert.ok(note.updatedAt > 1000)
  assert.equal(note.todos[0].done, false)
  assert.equal(note.todos[0].archived, false)
  reloaded.deleteNote(note.id)
  assert.equal(reloaded.toggleTodoDone(note.id, todo.id), null)
  reloaded.restoreNote(note.id)
  await reloaded.flushSave()
  assert.equal(backend.notes[0].deletedAt ?? 0, 0)
  assert.equal(reloaded.notes.value[0].deletedAt, 0)
})

test('remote MCP edits merge with unsaved local edits field by field', async () => {
  const backend = fakeStore([{ id: 'p', kind: 'project', title: 'Mercury', content: 'old', status: 'active', nextStep: '', todos: [{ id: 't1', text: 'a', order: 1024 }], log: [] }])
  const store = await loadNotes(backend)
  // 本地还没保存的修改
  store.updateNote('p', { content: 'typed locally' })
  // 同时 AI 改了下一步、勾选待办、记了一条日志
  backend.remote([
    { op: 'patchNote', noteId: 'p', patch: { nextStep: 'from ai' } },
    { op: 'patchTodo', noteId: 'p', id: 't1', patch: { done: true } },
    { op: 'addLog', noteId: 'p', log: { id: 'l1', at: 5, text: 'ai did x', by: 'ai' } },
  ])
  await settle(); await settle()
  const live = store.notes.value[0]
  assert.equal(live.content, 'typed locally')
  assert.equal(live.nextStep, 'from ai')
  assert.equal(live.todos[0].done, true)
  assert.equal(live.log[0].by, 'ai')
  assert.equal(await store.flushSave(), true)
  assert.equal(backend.notes[0].content, 'typed locally')
  assert.equal(backend.notes[0].nextStep, 'from ai')
  assert.equal(backend.notes[0].todos[0].done, true)
  assert.equal(backend.notes[0].log.length, 1)
})

test('project notes: logs, kind switch and projects view', async () => {
  const backend = fakeStore([{ id: 'n', title: '普通', todos: [] }])
  const store = await loadNotes(backend)
  store.setNoteKind('n', 'project')
  assert.equal(store.notes.value[0].status, 'active')
  store.addLog('n', '  第一步完成  ')
  assert.equal(store.latestLog(store.notes.value[0]).text, '第一步完成')
  store.filter.view = store.NOTE_VIEW.PROJECTS
  assert.equal(store.normalList.value.length, 1)
  assert.equal(store.counts.value.projects, 1)
  await store.flushSave()
  assert.equal(backend.notes[0].kind, 'project')
  assert.equal(backend.notes[0].log[0].text, '第一步完成')
  store.removeLog('n', backend.notes[0].log[0].id)
  await store.flushSave()
  assert.equal(backend.notes[0].log.length, 0)
})

test('note previews preserve source, find late matches and keep complete URLs', async () => {
  const { normalizeNotePreview, notePreviewSource, notePreviewSegments, highlightNoteText } = await import('../src/utils/notePreview.js')
  const original = '\n\n  标题之后的正文  \n\n...\n第二段\n'
  assert.equal(normalizeNotePreview(original), '标题之后的正文\n第二段')
  const note = { content: original, todos: [{text:'修复 C++ [缓存]',archived:true}] }
  assert.equal(notePreviewSource(note, 'C++ [缓存]'), '已归档：修复 C++ [缓存]')
  assert.equal(note.content, original)
  assert.equal(notePreviewSource({content:'',todos:[{text:'完成了',done:true}]}), '已完成 1 项待办')
  assert.equal(notePreviewSource({content:'',todos:[{text:'首条待办'}]}), '首条待办')
  const url = 'https://example.com/' + 'a'.repeat(300) + '?target=Cache'
  const segments = notePreviewSegments('prefix '.repeat(50) + url, 'Cache', 80)
  assert.ok(segments.some(segment => segment.href === url))
  assert.ok(segments.flatMap(segment => segment.parts).some(part => part.match && part.text === 'Cache'))
  assert.equal(highlightNoteText('<script>C++ [缓存]</script>', 'C++ [缓存]').filter(part=>part.match)[0].text, 'C++ [缓存]')
  assert.equal(notePreviewSegments('短正文').flatMap(segment=>segment.parts).map(part=>part.text).join(''), '短正文')
})

