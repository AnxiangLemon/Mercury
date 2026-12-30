import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'

const { useAnalysisWorkspace, analysisStep, analysisDefinition, analysisDiffText, analysisPreview, analysisClipboard } = await loadModule(['composables/useAnalysisWorkspace.js','utils/analysisScheme.js'])

const clone = value => JSON.parse(JSON.stringify(value))
const decoded = { kind: 'bytes', text: '00ff8041', size: 4 }
const successfulRun = () => ({
  success: true,
  steps: [{
    op: 'base64_decode',
    input: { kind: 'text', text: 'AP+AQQ==', size: 8 },
    output: clone(decoded),
    summary: '4 bytes decoded',
  }],
  output: clone(decoded),
})

function memoryAPI() {
  const state = { raw: JSON.stringify({ version: 1, schemes: [] }), writes: [], runs: [] }
  return {
    state,
    LoadAnalysisSchemes: async () => state.raw,
    SaveAnalysisSchemes: async raw => { state.writes.push(raw); state.raw = raw },
    RunAnalysis: async (...args) => { state.runs.push(args); return successfulRun() },
  }
}

async function configured(api = memoryAPI()) {
  const view = useAnalysisWorkspace(api)
  assert.equal(await view.load(), true)
  view.draft.value.name = '响应解码'
  view.draft.value.inputKind = 'text'
  view.draft.value.steps = [analysisStep('base64_decode')]
  view.draft.value.notes = 'Preserve all binary bytes: 00 ff 80 41'
  view.acceptSource({ text: 'AP+AQQ==', label: 'Data · 1 · 选区 10–18' })
  return { view, api }
}

// Let Vue flush batched watchers and any pending bridge promises before moving
// the debounce clock. setImmediate itself is intentionally not mocked.
const settle = () => new Promise(resolve => setImmediate(resolve))
async function advance(t, ms = 350) {
  await settle()
  t.mock.timers.tick(ms)
  await settle()
}

test('preview is opt-in, debounces edits, follows steps, and never writes to storage', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const { view, api } = await configured()
  view.setPanelActive(true)
  await advance(t)
  assert.equal(api.state.runs.length, 0)
  view.autoRun.value = true
  await advance(t, 220)
  view.input.value = 'TQ=='
  await advance(t, 349)
  assert.equal(api.state.runs.length, 0)
  await advance(t, 1)
  assert.equal(view.runSnapshot.value.input, 'TQ==')
  view.draft.value.name = 'title only'
  view.draft.value.notes = 'notes only'
  await advance(t)
  assert.equal(api.state.runs.length, 1)
  view.draft.value.steps[0].params.alphabet = 'url'
  view.draft.value.steps.push(analysisStep('utf8_decode'))
  await advance(t)
  assert.equal(api.state.runs.length, 2)
  assert.deepEqual(JSON.parse(api.state.runs[1][2]), clone(view.draft.value.steps))
  assert.equal(api.state.writes.length, 0)
  view.input.value = 'YQ=='
  await advance(t, 80)
  await view.run()
  await advance(t)
  assert.equal(api.state.runs.length, 3)
})

test('preview excludes oversized UTF-8 inputs, extensions, expensive and unrecognised operations', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const { view, api } = await configured()
  view.autoRun.value = true
  view.setPanelActive(true)
  view.input.value = '测'.repeat(90000)
  await advance(t)
  assert.match(view.autoPauseReason.value, /256 KiB/)
  view.input.value = 'AP+AQQ=='
  for (const op of ['extension', 'keypair', 'pbkdf2', 'new_op']) {
    view.draft.value.steps = [analysisStep('hex_encode'), analysisStep(op)]
    await advance(t)
    assert.match(view.autoPauseReason.value, /第 2 步/)
  }
  assert.equal(api.state.runs.length, 0)
  await view.run()
  assert.equal(api.state.runs.length, 1, 'manual runs still reach the bridge')
  view.draft.value.steps = [analysisStep('url_decode')]
  await advance(t)
  assert.equal(view.autoPauseReason.value, '')
  assert.equal(api.state.runs.length, 2)
})

test('slow previews discard obsolete results, serialize work and drop late errors on close', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const { view, api } = await configured()
  const pending = []
  api.RunAnalysis = input => new Promise((resolve, reject) => pending.push({ input, resolve, reject }))
  view.autoRun.value = true
  view.setPanelActive(true)
  await advance(t)
  assert.equal(view.previewing.value, true)
  assert.equal(view.running.value, false)
  view.acceptSource({ text: 'old', label: 'Data' })
  await advance(t)
  view.input.value = 'new'
  await advance(t)
  assert.equal(pending.length, 1)
  pending[0].resolve(successfulRun())
  await settle()
  assert.equal(view.result.value, null)
  assert.equal(pending[1].input, 'new')
  view.setPanelActive(false)
  pending[1].reject(new Error('late error'))
  await advance(t)
  assert.equal(view.runError.value, '')
  assert.equal(view.previewing.value, false)
  view.setPanelActive(true)
  await advance(t, 200)
  view.autoRun.value = false
  await advance(t)
  assert.equal(pending.length, 2)
})

test('current preview errors recover on edit without discarding save errors', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const { view, api } = await configured()
  const originalRun = api.RunAnalysis
  api.RunAnalysis = async () => { throw new Error('invalid input') }
  view.setPanelActive(true)
  view.autoRun.value = true
  await advance(t)
  assert.equal(view.runError.value, 'invalid input')
  api.RunAnalysis = originalRun
  api.SaveAnalysisSchemes = async () => { throw new Error('disk full') }
  assert.equal(await view.save(), false)
  view.input.value = 'YQ=='
  await advance(t)
  assert.equal(view.runError.value, '')
  assert.equal(view.error.value, 'disk full')
  assert.equal(view.output.value.text, decoded.text)
})

test('editing after a failed manual run clears the old error when automatic preview succeeds', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const { view, api } = await configured()
  view.setPanelActive(true)
  view.draft.value.inputKind = 'hex'
  view.draft.value.steps = [analysisStep('hex_encode')]
  view.input.value = 'a'
  api.RunAnalysis = async input => {
    if (input.length % 2) throw new Error('Hex 长度必须为偶数')
    return successfulRun()
  }
  await view.run()
  assert.match(view.runError.value, /偶数/)
  view.autoRun.value = true
  view.input.value = 'aa'
  await advance(t)
  assert.equal(view.runError.value, '')
  assert.equal(view.error.value, '')
  assert.equal(view.result.value.success, true)
})

test('saved schemes and pinned binary baselines survive reopening without persisting the input', async () => {
  const { view, api } = await configured()
  await view.run()
  assert.equal(await view.setBaseline(), true)
  const id = view.draft.value.id
  assert.ok(id)
  assert.equal(view.dirty.value, false)
  const file = JSON.parse(api.state.raw)
  assert.equal(file.version, 1)
  assert.equal(file.schemes.length, 1)
  assert.equal(file.schemes[0].baseline.text, '00ff8041')
  assert.equal(file.schemes[0].baseline.signature, analysisDefinition(view.draft.value))
  assert.equal('input' in file.schemes[0], false)

  const reopened = useAnalysisWorkspace(api)
  await reopened.load()
  reopened.selectScheme(id)
  assert.equal(reopened.draft.value.name, '响应解码')
  assert.equal(reopened.draft.value.notes, view.draft.value.notes)
  assert.deepEqual(clone(reopened.draft.value.steps), [analysisStep('base64_decode')])
  assert.deepEqual(clone(reopened.draft.value.baseline), file.schemes[0].baseline)
  assert.equal(reopened.baselineMatches.value, true)
  assert.equal(reopened.input.value, '')
  assert.equal(reopened.result.value, null)
})

test('changed input or processing steps makes old output ineligible for pinning or comparison', async () => {
  const { view, api } = await configured()
  await view.run()
  assert.equal(await view.setBaseline(), true)
  const writes = api.state.writes.length
  view.input.value = 'changed input'
  assert.equal(view.resultStale.value, true)
  assert.equal(view.output.value, null)
  assert.equal(await view.setBaseline(), false)
  assert.equal(api.state.writes.length, writes)
  assert.equal(view.result.value.output.text, '00ff8041')

  view.input.value = 'AP+AQQ=='
  assert.equal(view.resultStale.value, false)
  view.draft.value.steps.push(analysisStep('hex_encode'))
  assert.equal(view.resultStale.value, true)
  assert.equal(view.baselineMatches.value, false)
  assert.equal(await view.setBaseline(), false)
  view.draft.value.steps.pop()
  assert.equal(view.baselineMatches.value, true)
  assert.equal(view.resultStale.value, false)
  view.draft.value.name = 'Renamed without altering the processing'
  view.draft.value.notes = 'New notes'
  assert.equal(view.baselineMatches.value, true)
  assert.equal(view.resultStale.value, false)
})

test('baseline compatibility includes operation parameters and the input format', async () => {
  const { view } = await configured()
  await view.run()
  await view.setBaseline()
  view.draft.value.steps[0].params.alphabet = 'url'
  assert.equal(view.baselineMatches.value, false)
  assert.equal(view.output.value, null)
  view.draft.value.steps[0].params.alphabet = 'standard'
  assert.equal(view.baselineMatches.value, true)
  view.draft.value.inputKind = 'hex'
  assert.equal(view.baselineMatches.value, false)
})

test('valid stored Base64 steps with omitted parameters are editable and use the standard alphabet', async () => {
  const api = memoryAPI()
  const scheme = {
    id: 'manual-scheme', name: '手工方案', inputKind: 'text',
    steps: [{ op: 'base64_decode' }, { op: 'hex_encode', params: {} }],
    notes: '', updatedAt: 123,
  }
  const expectedDefinition = analysisDefinition({
    ...scheme, steps: [analysisStep('base64_decode'), analysisStep('hex_encode')],
  })
  scheme.baseline = { kind: 'text', text: '00ff8041', size: 8, createdAt: 100, signature: expectedDefinition }
  api.state.raw = JSON.stringify({ version: 1, schemes: [scheme] })
  const view = useAnalysisWorkspace(api)
  await view.load()
  view.selectScheme(scheme.id)
  assert.equal(view.draft.value.steps[0].params.alphabet, 'standard')
  assert.equal(view.baselineMatches.value, true)
  assert.equal(view.dirty.value, false)
  assert.equal(analysisDefinition(view.draft.value), expectedDefinition)
})

test('failed runs retain completed and failing steps, select the failure and never expose a final output', async () => {
  const { view, api } = await configured()
  view.draft.value.steps.push(analysisStep('decompress'), analysisStep('protobuf'))
  const failure = {
    success: false,
    steps: [successfulRun().steps[0], {
      op: 'decompress', input: clone(decoded), summary: '', error: 'unrecognized compressed data',
    }],
    error: 'Step 2 failed: unrecognized compressed data',
  }
  api.RunAnalysis = async () => clone(failure)
  await view.run()
  assert.deepEqual(clone(view.result.value), failure)
  assert.equal(view.selectedResult.value, 1)
  assert.equal(view.selectedStep.value.op, 'decompress')
  assert.equal(view.result.value.steps[0].output.text, decoded.text)
  assert.equal(view.output.value, null)
  assert.equal(await view.setBaseline(), false)
})

test('a pending run captures its source and rejects duplicate runs, saves and scheme switches', async () => {
  const { view, api } = await configured()
  let complete
  let calls = 0
  api.RunAnalysis = (...args) => {
    calls++
    assert.deepEqual(args, ['AP+AQQ==', 'text', JSON.stringify([analysisStep('base64_decode')])])
    return new Promise(resolve => { complete = resolve })
  }
  const first = view.run()
  assert.equal(view.running.value, true)
  await view.run()
  assert.equal(calls, 1)
  assert.equal(await view.save(), false)
  view.selectScheme()
  assert.equal(view.draft.value.name, '响应解码')
  view.acceptSource({ text: 'other data', label: 'other source' })
  assert.equal(view.input.value, 'AP+AQQ==')

  // A defensive check for changes from outside the disabled UI during a native call.
  view.input.value = 'edited while pending'
  complete(successfulRun())
  await first
  assert.equal(view.running.value, false)
  assert.equal(view.runSnapshot.value.input, 'AP+AQQ==')
  assert.equal(view.runSnapshot.value.source, 'Data · 1 · 选区 10–18')
  assert.equal(view.resultStale.value, true)
  assert.equal(view.output.value, null)
})

test('save failures preserve the original saved scheme and the unsaved draft for retry', async () => {
  const { view, api } = await configured()
  assert.equal(await view.save(), true)
  const original = clone(view.schemes.value)
  view.draft.value.name = 'Updated title'
  view.draft.value.steps.push(analysisStep('hex_encode'))
  const unsaved = clone(view.draft.value)
  api.SaveAnalysisSchemes = async () => { throw new Error('disk is full') }
  assert.equal(await view.save(), false)
  assert.match(view.error.value, /disk is full/)
  assert.equal(view.saving.value, false)
  assert.equal(view.dirty.value, true)
  assert.deepEqual(clone(view.schemes.value), original)
  assert.deepEqual(clone(view.draft.value), unsaved)
})

test('malformed storage cannot be overwritten and can be reloaded after a repair', async () => {
  const api = memoryAPI()
  api.state.raw = '{"version":1,"schemes":{}}'
  const view = useAnalysisWorkspace(api)
  assert.equal(await view.load(), false)
  assert.equal(view.ready.value, false)
  assert.match(view.loadError.value, /格式错误/)
  view.draft.value.name = 'would overwrite'
  view.draft.value.steps = [analysisStep('protobuf')]
  assert.equal(await view.save(), false)
  assert.equal(api.state.writes.length, 0)
  api.state.raw = '{"version":1,"schemes":[]}'
  assert.equal(await view.load(), true)
  assert.equal(view.loadError.value, '')
  assert.equal(await view.save(), true)
})

test('concurrent workspace loads share one read instead of racing stored data', async () => {
  let reads = 0
  let complete
  const api = memoryAPI()
  api.LoadAnalysisSchemes = () => { reads++; return new Promise(resolve => { complete = resolve }) }
  const view = useAnalysisWorkspace(api)
  const first = view.load()
  const second = view.load()
  assert.equal(reads, 1)
  complete('{"version":1,"schemes":[]}')
  assert.deepEqual(await Promise.all([first, second]), [true, true])
  assert.equal(view.ready.value, true)
})

test('save as creates an independent copy without modifying the original scheme or its baseline', async () => {
  const { view, api } = await configured()
  await view.run()
  await view.setBaseline()
  const original = clone(view.draft.value)
  view.draft.value.name = '独立副本'
  assert.equal(await view.save({ copy: true }), true)
  assert.notEqual(view.draft.value.id, original.id)
  assert.equal(view.schemes.value.length, 2)
  assert.deepEqual(clone(view.schemes.value.find(item => item.id === original.id)), original)
  view.draft.value.baseline.text = 'mutated only in draft'
  assert.equal(view.schemes.value.find(item => item.id === view.draft.value.id).baseline.text, decoded.text)
  assert.equal(JSON.parse(api.state.raw).schemes[0].baseline.text, decoded.text)
})

test('edits during an in-flight save stay dirty while the saved list retains the captured revision', async () => {
  const { view, api } = await configured()
  let complete
  let payload
  api.SaveAnalysisSchemes = raw => { payload = raw; return new Promise(resolve => { complete = resolve }) }
  const pending = view.save()
  assert.equal(view.saving.value, true)
  view.draft.value.notes = 'Edits made after save started'
  assert.equal(view.dirty.value, true)
  complete()
  assert.equal(await pending, true)
  assert.equal(view.saving.value, false)
  assert.equal(view.draft.value.notes, 'Edits made after save started')
  assert.equal(view.dirty.value, true)
  assert.equal(view.schemes.value[0].notes, JSON.parse(payload).schemes[0].notes)
  assert.notEqual(view.schemes.value[0].notes, view.draft.value.notes)
})

test('failed deletion preserves stored content; successful deletion clears only the selected scheme', async () => {
  const { view, api } = await configured()
  await view.save()
  const original = clone(view.schemes.value[0])
  view.draft.value.name = 'copy'
  await view.save({ copy: true })
  const saved = clone(view.schemes.value)
  const save = api.SaveAnalysisSchemes
  api.SaveAnalysisSchemes = async () => { throw new Error('cannot write') }
  assert.equal(await view.remove(), false)
  assert.deepEqual(clone(view.schemes.value), saved)
  assert.equal(view.draft.value.name, 'copy')
  api.SaveAnalysisSchemes = save
  assert.equal(await view.remove(), true)
  assert.deepEqual(clone(view.schemes.value), [original])
  assert.equal(view.draft.value.id, '')
  assert.equal(view.dirty.value, false)
})

test('large binary results retain full content for Diff while preview truncation leaves data intact', () => {
  const bytes = { kind: 'bytes', text: '00ff8041'.repeat(6000), size: 24000 }
  const source = clone(bytes)
  const preview = analysisPreview(bytes)
  assert.match(preview, /预览已截断/)
  assert.ok(preview.length < bytes.text.length)
  const diff = analysisDiffText(bytes)
  assert.equal(diff.replace(/\s/g, ''), source.text)
  assert.equal(diff.split('\n')[0].split(' ').length, 16)
  assert.deepEqual(bytes, source)
  const text = { kind: 'text', text: '中文\u0000\n'.repeat(5000), size: 40000 }
  assert.equal(analysisDiffText(text), text.text)
  assert.match(analysisPreview(text), /预览已截断/)
  assert.equal(analysisDiffText({ kind: 'bytes', text: '', size: 0 }), '')
})

test('clipboard copies binary Hex and plain text directly, and NUL text losslessly as UTF-8 Hex', () => {
  const binary = { kind: 'bytes', text: '00ff80e4b8ad', size: 6 }
  assert.deepEqual(analysisClipboard(binary), { text: binary.text, asHex: false })
  const plain = { kind: 'text', text: '中文🙂\nvisible text', size: 23 }
  assert.deepEqual(analysisClipboard(plain), { text: plain.text, asHex: false })
  const nulText = { kind: 'text', text: '\0中文🙂\0suffix\0', size: 19 }
  const copied = analysisClipboard(nulText)
  assert.equal(copied.asHex, true)
  assert.match(copied.text, /^00e4b8ade69687f09f998200/)
  assert.ok(copied.text.endsWith('00'))
  assert.equal(Buffer.from(copied.text, 'hex').toString('utf8'), nulText.text)
  assert.equal(nulText.text, '\0中文🙂\0suffix\0')
})
