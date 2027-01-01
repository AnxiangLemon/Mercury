<template>
  <el-dialog
    v-model="open"
    title="导出脱敏 HAR 摘要"
    width="548px"
    class="workbench-dialog sniff-har-dialog"
    append-to-body
    :close-on-click-modal="false"
    :close-on-press-escape="!busy"
    :show-close="!busy"
    @closed="emit('close')"
  >
    <el-radio-group v-if="!fixed" v-model="scope" aria-label="导出范围" :disabled="busy" @change="error = ''">
      <el-radio-button value="all">全部会话</el-radio-button>
      <el-radio-button value="filtered">当前筛选（已加载）</el-radio-button>
      <el-radio-button value="selected">指定会话</el-radio-button>
    </el-radio-group>
    <el-select-v2
      v-if="scope === 'selected'"
      v-model="selected"
      :options="options"
      class="har-picker"
      aria-label="按会话编号选择"
      placeholder="在已加载的筛选结果中按编号选择，可多选"
      multiple filterable clearable collapse-tags
      :max-collapse-tags="5"
      :disabled="busy"
      @change="error = ''"
    />
    <p class="har-range" role="status">
      <template v-if="fixed">仅导出指定的 {{ chosen.length }} 条会话。</template>
      <template v-else-if="scope === 'all'">保存时导出全部会话，包括其他域名和未加载的历史。</template>
      <template v-else-if="scope === 'filtered'">仅导出打开此窗口时已加载的 {{ chosen.length }} 条匹配会话。要包含更早的记录，请先在历史栏加载全部。</template>
      <template v-else>已选择 {{ chosen.length }} 条。编号对应 Sniff 列表首列。</template>
    </p>
    <section aria-label="脱敏预览">
      <h3>脱敏预览</h3>
      <dl>
        <dt>保留</dt>
        <dd>时间、耗时、常见请求方法、协议、状态码、收发大小和响应截断标记。</dd>
        <dt>替换</dt>
        <dd>站点按本次导出临时编号，如 <code>host-1.example.invalid</code>。自定义方法写为 OTHER，响应类型使用固定占位值。</dd>
        <dt>移除</dt>
        <dd>真实域名与地址、路径、参数、请求与响应头、Cookie、正文、消息帧及错误原文。</dd>
      </dl>
    </section>
    <p v-if="error" role="alert">{{ error }}</p>
    <template #footer>
      <el-button :disabled="busy" @click="open = false">取消</el-button>
      <el-button type="primary" :disabled="!canSave" :loading="busy" @click="submit">选择保存位置</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { ref } from 'vue'
import { useSniffHarExport } from '@/composables/sniff/useSniffHarExport'

const props = defineProps({ sessions: Object, selection: Array })
const emit = defineEmits(['close'])
const open = ref(true)
const { fixed, scope, selected, options, chosen, busy, error, canSave, save } = useSniffHarExport(props)

async function submit() {
  if (await save()) open.value = false
}
</script>

<style scoped>
.har-picker { margin-top: 12px; width: 100%; }
.har-range, section, p[role="alert"] { font-size: 13px; line-height: 1.6; }
.har-range { margin: 12px 0; }
section { background: var(--tree-hover); padding: 12px 16px; border-radius: var(--ui-radius); }
h3 { margin: 0 0 8px; font-size: 14px; }
dl { display: grid; grid-template-columns: auto 1fr; gap: 7px 14px; margin: 0; }
dt { font-weight: 600; }
dd { margin: 0; color: var(--secondary-text); overflow-wrap: anywhere; }
code { font-family: var(--font-mono); }
p[role="alert"] { margin: 10px 0 0; color: var(--danger-text); }
</style>
