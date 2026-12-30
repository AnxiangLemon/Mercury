import { shallowReadonly, shallowRef } from 'vue'
import { ListLocalExtensions, RunLocalExtensionAction } from '../desktop/api.js'

const extensions = shallowRef([])
export const localExtensions = shallowReadonly(extensions)

export async function initLocalExtensions() {
  extensions.value = (await ListLocalExtensions()) ?? []
}

export function runLocalExtensionAction(extensionID, actionID, input, options = {}) {
  return RunLocalExtensionAction(extensionID, actionID, input, options)
}
