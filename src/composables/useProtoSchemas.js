import { ref } from 'vue'
import * as Native from '../desktop/api.js'
import { toastError } from '@/utils/notification'

/** 已导入的 Protobuf schema，Data / Client / Codec 共用 */
export const protoSchemas = ref({ files: [], messages: [], methods: [], error: '' })
export const protoSchemaDialogOpen = ref(false)
export const protoSchemaBusy = ref(false)

function apply(info) {
  protoSchemas.value = { files: info.files || [], messages: info.messages || [], methods: info.methods || [], error: info.error || '' }
}

let loaded = false
let pending = null

// The editor, gRPC tab and analysis schemes share one registry. A slower
// initial read may not replace the results of a subsequent import or removal.
function run(call, reading = false) {
  protoSchemaBusy.value = true
  const task = (pending || Promise.resolve()).then(call).then(info => {
    apply(info)
    loaded = !info.error
  }).catch(e => {
    const error = e?.message || String(e)
    if (reading) {
      loaded = false
      protoSchemas.value.error = error
    }
    toastError(error)
  }).finally(() => {
    if (pending === task) {
      pending = null
      protoSchemaBusy.value = false
    }
  })
  pending = task
  return task
}

export function refreshProtoSchemas() {
  return pending || run(() => Native.GetProtoSchemas(), true)
}

export function loadProtoSchemas() {
  if (pending || loaded) return pending
  return refreshProtoSchemas()
}
export const importProtoSchemas = (directory) => run(() => Native.ImportProtoSchemas(directory))
export const removeProtoSchema = (name) => run(() => Native.RemoveProtoSchema(name))
