import { reactive } from 'vue'

export const pbSource = reactive({
  tabKey: null,
  tabLabel: null,
})

export function setPbSource(tabKey, tabLabel) {
  pbSource.tabKey = tabKey
  pbSource.tabLabel = tabLabel
}
