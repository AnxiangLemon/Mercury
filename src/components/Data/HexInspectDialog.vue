<template>
  <el-dialog
    :modelValue="modelValue"
    :title="title"
    width="640px"
    class="hex-inspect-dialog"
    append-to-body
    destroy-on-close
    @close="emit('update:modelValue', false)"
  >
    <p v-if="subtitle" class="inspect-subtitle selectable">{{ subtitle }}</p>
    <div class="inspect-table-wrap">
      <table class="inspect-table">
        <thead>
          <tr class="inspect-head">
            <th scope="col">类型</th>
            <th scope="col">值</th>
            <th scope="col">Hex</th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="(row, index) in rows"
            :key="`${row.name}-${index}`"
            class="inspect-row"
            :title="`点击复制数值`"
            tabindex="0"
            @click="copyRow(row)"
            @keydown.enter.prevent="copyRow(row)"
          >
            <td class="inspect-name selectable">{{ row.name }}</td>
            <td class="inspect-value selectable">{{ displayValue(row) }}</td>
            <td class="inspect-hex selectable">{{ displayHex(row) || '—' }}</td>
          </tr>
        </tbody>
      </table>
    </div>
    <template #footer>
      <el-button @click="copyAll">复制全部</el-button>
      <el-button type="primary" @click="emit('update:modelValue', false)">关闭</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { setAppStatus, STATUS_TYPE } from '@/composables/appStatus'
import { copyText } from '@/utils/cryptUtils'

/** @typedef {{ name: string, value: string, rawValue: string, hex: string, line: string }} InspectRow */
const props = defineProps({
  modelValue: Boolean,
  title: { type: String, default: '查看' },
  subtitle: { type: String, default: '' },
  rows: { type: /** @type {import('vue').PropType<InspectRow[]>} */ (Array), default: () => [] },
})

const emit = defineEmits(['update:modelValue'])

function displayValue(row) {
  const raw = String(row?.rawValue ?? row?.value ?? '').trim()
  if (!raw) return '—'
  const m = raw.match(/^(-?\d+)\s+\((0x[0-9A-Fa-f]+)\)$/)
  return m ? m[1] : raw
}

function displayHex(row) {
  const hex = String(row?.hex ?? '').trim()
  if (hex) return hex
  const raw = String(row?.rawValue ?? row?.value ?? '').trim()
  const fromValue = raw.match(/\((0x[0-9A-Fa-f]+)\)\s*$/)
  if (fromValue) return fromValue[1]
  const line = String(row?.line ?? '').trim()
  const fromLine = line.match(/\((0x[0-9A-Fa-f]+)\)\s*$/)
  return fromLine ? fromLine[1] : ''
}

/** 单行：UInt32 BE 3032271289 (0xB4BCC9B9) */
function rowLine(row) {
  if (row?.line) return String(row.line)
  const name = String(row?.name ?? '').trim()
  const value = displayValue(row)
  const hex = displayHex(row)
  if (name && value && hex && value !== '—') return `${name} ${value} (${hex})`
  if (name && value && value !== '—') return `${name} ${value}`
  return name || value || ''
}

function rowCopyText(row) {
  const raw = displayValue(row)
  if (raw === '—') return ''
  const m = raw.match(/^(-?\d+)/)
  return m ? m[1] : raw
}

async function copyRow(row) {
  const ok = await copyText(rowCopyText(row))
  setAppStatus({
    message: ok ? `已复制 ${row.name || ''}`.trim() : '复制失败',
    type: ok ? STATUS_TYPE.SUCCESS : STATUS_TYPE.WARNING,
  })
}

async function copyAll() {
  const lines = []
  if (props.subtitle) lines.push(props.subtitle)
  for (const row of props.rows) {
    lines.push(rowLine(row))
  }
  const ok = await copyText(lines.join('\n'))
  setAppStatus({
    message: ok ? '已复制全部' : '复制失败',
    type: ok ? STATUS_TYPE.SUCCESS : STATUS_TYPE.WARNING,
  })
}
</script>

<style>
.hex-inspect-dialog.el-dialog {
  background-color: var(--dialog-solid-bg, var(--bg-color)) !important;
  backdrop-filter: none !important;
  -webkit-backdrop-filter: none !important;
  box-shadow: none !important;
  filter: none !important;
  border: 1px solid var(--border-color);
}

.hex-inspect-dialog .el-dialog__header {
  border-bottom: 1px solid var(--border-color);
  margin-right: 0;
  padding-bottom: 12px;
}

.hex-inspect-dialog .el-dialog__title {
  color: var(--editor-text-color);
}

.hex-inspect-dialog .el-dialog__headerbtn .el-dialog__close {
  color: var(--secondary-text);
}

.hex-inspect-dialog .el-dialog__body {
  color: var(--editor-text-color);
  padding-top: 12px;
  overflow-x: auto;
}

.hex-inspect-dialog .el-dialog__footer {
  border-top: 1px solid var(--border-color);
}

.hex-inspect-dialog .inspect-subtitle {
  margin: 0 0 10px;
  font-size: 12px;
  color: var(--secondary-text);
  font-family: var(--font-mono);
  white-space: nowrap;
  overflow-x: auto;
}

.hex-inspect-dialog .inspect-table-wrap {
  max-height: min(60vh, 420px);
  overflow: auto;
}

.hex-inspect-dialog .inspect-table {
  width: 100%;
  border-collapse: collapse;
  table-layout: fixed;
  font-size: 13px;
  line-height: 1.4;
}

.hex-inspect-dialog .inspect-table tbody {
  font-family: var(--font-mono);
}

.hex-inspect-dialog .inspect-head th {
  padding: 0 8px 8px;
  border-bottom: 1px solid var(--border-color);
  color: var(--secondary-text);
  font-family: var(--font-sans);
  font-size: 12px;
  font-weight: 500;
  text-align: left;
}

.hex-inspect-dialog .inspect-head th:nth-child(2),
.hex-inspect-dialog .inspect-head th:nth-child(3) {
  text-align: right;
}

.hex-inspect-dialog .inspect-head th:first-child {
  width: 34%;
}

.hex-inspect-dialog .inspect-head th:nth-child(2) {
  width: 36%;
}

.hex-inspect-dialog .inspect-head th:nth-child(3) {
  width: 30%;
}

.hex-inspect-dialog .inspect-row {
  cursor: pointer;
  transition: background-color 0.15s ease;
}

.hex-inspect-dialog .inspect-row:hover,
.hex-inspect-dialog .inspect-row:focus-visible {
  background: var(--tree-hover);
  outline: none;
}

.hex-inspect-dialog .inspect-row td {
  padding: 6px 8px;
  vertical-align: top;
  border-bottom: 1px solid color-mix(in srgb, var(--border-color) 42%, transparent);
}

.hex-inspect-dialog .inspect-row:last-child td {
  border-bottom: none;
}

.hex-inspect-dialog .inspect-name {
  color: var(--secondary-text);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.hex-inspect-dialog .inspect-value {
  text-align: right;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.hex-inspect-dialog .inspect-hex {
  text-align: right;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  color: var(--secondary-text);
}

.hex-inspect-dialog .selectable {
  -webkit-user-select: text;
  user-select: text;
}
</style>
