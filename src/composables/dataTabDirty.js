import { reactive } from 'vue'

const dataTabDirty = reactive({})

export function setDataTabDirty(key, dirty) {
  if (dirty) {
    dataTabDirty[key] = true
  } else {
    delete dataTabDirty[key]
  }
}

export function isDataTabDirty(key) {
  return Boolean(dataTabDirty[key])
}
