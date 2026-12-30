import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'

const { useCryptSymmetric, actions } = await loadModule([
  'composables/useCryptSymmetric.js', 'desktop/api.js',
], {
  'desktop/api.js': `
    export const actions = {}
    export const SymmetricEncrypt = json => actions.encrypt(JSON.parse(json))
    export const SymmetricDecrypt = json => actions.decrypt(JSON.parse(json))
  `,
  'composables/appStatus.js': 'export const STATUS_TYPE = { SUCCESS: "success" }',
  'utils/notification.js': `
    export function toastWarning() {}
    export function showNotification() {}
    export function reportOperationError(action, error) { return action + error.message }
  `,
})

function sample() {
  const form = useCryptSymmetric()
  form.key.value = '00'.repeat(16)
  form.iv.value = '01'.repeat(16)
  form.dataKind.value = 'text'
  form.data.value = '  普通文本 🌐\n'
  form.output.value = 'base64'
  return form
}

test('swap keeps the original text and both representations for the next operation', async () => {
  const form = sample()
  const input = form.data.value
  actions.encrypt = () => ({ output: 'AQID' })
  let received
  actions.decrypt = params => {
    received = params
    return { output: input }
  }
  await form.doEncrypt()
  form.swap()
  assert.equal(form.data.value, 'AQID')
  assert.equal(form.dataKind.value, 'base64')
  assert.equal(form.output.value, 'utf8')
  assert.equal(form.result.value, input)
  assert.equal(form.resultKind.value, 'text')
  await form.doDecrypt()
  assert.equal(received.dataKind, 'base64')
  assert.equal(received.output, 'utf8')
  assert.equal(form.result.value, input)
  form.swap()
  assert.equal(form.dataKind.value, 'text')
  assert.equal(form.output.value, 'base64')
})

test('GCM ignores old tag input when encrypting and parses it only when decrypting', async () => {
  const form = sample()
  form.mode.value = 'GCM'
  form.iv.value = '01'.repeat(12)
  form.tag.value = 'zz'
  let sent
  actions.encrypt = params => {
    sent = params
    return { output: 'AQID', tag: 'AAECAwQFBgcICQoLDA0ODw==' }
  }
  await form.doEncrypt()
  assert.equal(sent?.tag, '')
  assert.equal(form.tagKind.value, 'base64')
  form.swap()
  let calls = 0
  actions.decrypt = () => { calls++ }
  form.tagKind.value = 'hex'
  form.tag.value = 'zz'
  await form.doDecrypt()
  assert.equal(calls, 0)
  assert.equal(form.resultValid.value, false)
  assert.match(form.result.value, /Tag.*第 1 个字符/)
  form.swap()
  assert.equal(form.data.value, 'AQID')
})

test('clearing the form discards a pending response including its tag', async () => {
  const form = sample()
  form.mode.value = 'GCM'
  form.iv.value = '01'.repeat(12)
  let finish
  actions.encrypt = () => new Promise(resolve => { finish = resolve })
  const pending = form.doEncrypt()
  form.clearAll()
  finish({ output: 'old', tag: 'old' })
  await pending
  assert.equal(form.tag.value, '')
  assert.equal(form.result.value, '')
  assert.equal(form.resultValid.value, false)
  assert.equal(form.loading.value, false)
})

test('an older failure cannot overwrite updated input or end a newer request', async () => {
  const form = sample()
  let fail, finish
  actions.encrypt = () => new Promise((_, reject) => { fail = reject })
  const first = form.doEncrypt()
  form.data.value = '改动'
  actions.encrypt = () => new Promise(resolve => { finish = resolve })
  const second = form.doEncrypt()
  fail(new Error('过期的错误'))
  await first
  assert.equal(form.loading.value, true)
  assert.equal(form.result.value, '')
  finish({ output: 'Ag==' })
  await second
  assert.equal(form.result.value, 'Ag==')
  assert.equal(form.loading.value, false)
})
