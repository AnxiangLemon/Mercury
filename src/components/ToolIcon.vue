<template>
  <span class="tool-type-icon tool-app-icon" aria-hidden="true">
    <img v-if="icon" :src="icon" alt="" width="20" height="20" draggable="false" @error="icon = ''" />
    <el-icon v-else><Link v-if="isLink" /><Monitor v-else /></el-icon>
  </span>
</template>

<script>
import { GetToolIcon } from '../desktop/api.js'
import { createToolIconLoader } from '@/utils/toolIcons'

const loadIcon = createToolIconLoader(GetToolIcon)
</script>

<script setup>
import { ref, watch } from 'vue'
import { Link, Monitor } from '@element-plus/icons-vue'

const props = defineProps({
  path: { type: String, default: '' },
  isLink: { type: Boolean, default: false },
})
const icon = ref('')

watch(() => [props.path, props.isLink], async ([path, isLink], _, onCleanup) => {
  let current = true
  onCleanup(() => { current = false })
  icon.value = ''
  if (isLink || !path) return
  const value = await loadIcon(path)
  if (current) icon.value = value
}, { immediate: true })
</script>

<style scoped>
.tool-app-icon {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: 0 0 20px;
  width: 20px;
  height: 20px;
  font-size: 18px;
}

.tool-app-icon img {
  display: block;
  width: 20px;
  height: 20px;
  object-fit: contain;
}
</style>
