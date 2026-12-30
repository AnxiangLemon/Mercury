import { ref } from 'vue'

/** Data 页挂载后消费的待切换分组 key */
export const pendingDataTab = ref(null)

export function requestDataTab(tabKey) {
  pendingDataTab.value = tabKey
}
