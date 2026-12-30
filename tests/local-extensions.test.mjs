import test from 'node:test'
import { readFileSync } from 'node:fs'
import { extensionActions, extensionParams, normalizeAnalysisStep } from '../src/utils/analysisScheme.js'
import assert from 'node:assert/strict'
import { mockIPC, clearMocks } from '@tauri-apps/api/mocks'
import { buildDataContextMenu, getDataMenuItem } from '../src/services/dataMenuRegistry.js'
import { initLocalExtensions, localExtensions, runLocalExtensionAction } from '../src/services/localExtensions.js'

test('local extensions register Data actions only when installed and preserve their order and options', async () => {
  const extension = {
    id: 'example',
    label: 'Example tools',
    dataActions: [
      { id: 'format-text', label: 'Format text', action: 'format', options: { style: 'plain' }, successMessage: 'Formatted' },
      { id: 'format-code', label: 'Format code', action: 'format', options: { style: 'code' } },
    ],
  }
  let installed = null
  const calls = []
  globalThis.window = {}
  mockIPC((command, {method,args}) => {
    assert.equal(command, 'dispatch')
    if (method === 'ListLocalExtensions') return installed
    assert.equal(method, 'RunLocalExtensionAction')
    calls.push(args)
    return 'new text'
  })

  try {
    await initLocalExtensions()
    const originalMenu = buildDataContextMenu(localExtensions.value)
    assert.equal(originalMenu.some((row) => row.label === extension.label), false)
    assert.equal(getDataMenuItem('extension:example:format-text', localExtensions.value), null)

    installed = [extension]
    await initLocalExtensions()
    const menu = buildDataContextMenu(localExtensions.value)
    assert.deepEqual(menu.filter((row) => row.label !== extension.label), originalMenu)
    const submenu = menu.find((row) => row.label === extension.label)
    assert.equal(submenu.disabled, false)
    assert.deepEqual(submenu.children.map((row) => row.label), ['Format text', 'Format code'])
    assert.equal(buildDataContextMenu(localExtensions.value, false).find((row) => row.label === extension.label).disabled, true)

    const item = getDataMenuItem(submenu.children[0].action, localExtensions.value)
    assert.equal(item.result, 'replace')
    assert.equal(item.requireSelection, true)
    assert.equal(item.successMessage, 'Formatted')
    assert.equal(await runLocalExtensionAction(item.extensionID, item.actionID, 'original text', item.options), 'new text')
    assert.deepEqual(calls, [['example', 'format', 'original text', { style: 'plain' }]])
  } finally {
    clearMocks()
    delete globalThis.window
  }
})


test('analysis uses the first choice, and a fixed Data preset keeps its own value', () => {
  const manifest = JSON.parse(readFileSync(new URL('../examples/format-tools/extension.json',import.meta.url)))
  const [preset, choice] = extensionActions([manifest])
  const params = action => normalizeAnalysisStep({op:'extension', params:extensionParams(action)}).params
  assert.deepEqual(params(choice), {extension:'format-tools',action:'normalize',letterCase:'upper'})
  assert.deepEqual(params(preset), {extension:'format-tools',action:'normalize',letterCase:'lower'})
  assert.equal(params({...choice,options:{letterCase:'lower'}}).letterCase, 'lower')
})
