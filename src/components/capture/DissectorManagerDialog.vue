<template>
  <el-dialog
    :model-value="visible"
    title="协议解析器"
    width="480px"
    top="10vh"
    append-to-body
    class="dissector-config-dialog"
    @update:model-value="emit('update:visible', $event)"
    @closed="dissectorFormOpen = false"
  >
    <div class="dissector-mgr" :class="{ 'has-form': dissectorFormOpen }">
      <div class="dissector-section-head">
        <div class="dissector-mgr-actions">
          <el-button size="small" type="primary" @click="openDissectorForm()">新建</el-button>
          <el-button size="small" @click="openDir">配置目录</el-button>
          <el-button size="small" @click="reload">刷新</el-button>
        </div>
      </div>

      <div v-if="dissectors.length === 0" class="dissector-empty">暂无解析器，点击新建添加</div>
      <ul v-else class="dissector-list">
        <li v-for="d in dissectors" :key="d.id" class="dissector-row">
          <el-switch
            :model-value="!!d.enabled"
            size="small"
            @change="(on) => onToggleEnabled(d, on)"
          />
          <div class="dissector-row-info">
            <strong class="dissector-row-name">{{ d.name }}</strong>
          </div>
          <div class="dissector-row-ops">
            <el-button size="small" link @click="openDissectorForm(d)">编辑</el-button>
            <el-button size="small" link type="danger" @click="onRemove(d)">删除</el-button>
          </div>
        </li>
      </ul>

      <template v-if="dissectorFormOpen">
        <div class="dissector-section-head dissect-form-head">
          <span class="dissector-section-title">{{ editingId ? '编辑' : '新建' }}</span>
          <el-button size="small" link @click="dissectorFormOpen = false">收起</el-button>
        </div>
        <el-form class="dissector-form" label-width="72px" size="small" label-position="right">
          <el-form-item label="ID">
            <el-input v-model="draft.id" :disabled="!!editingId" placeholder="唯一 id" />
          </el-form-item>
          <el-form-item label="名称">
            <el-input v-model="draft.name" placeholder="显示名称" />
          </el-form-item>
          <el-form-item label="URL">
            <div class="dissector-url-row">
              <el-input v-model="draft.http.url" placeholder="http://127.0.0.1:27050/dissect" />
              <el-button
                size="small"
                :disabled="!editingId"
                title="需先保存后再测试连通"
                @click="pingDissector(editingId)"
              >
                测试
              </el-button>
            </div>
          </el-form-item>
          <el-form-item label="超时">
            <el-input-number v-model="draft.timeoutMs" :min="1000" :max="120000" :step="1000" />
            <span class="dissector-unit">ms</span>
          </el-form-item>
          <el-form-item label="解析范围">
            <el-checkbox-group v-model="draft.match.bindings" :min="1">
              <el-checkbox value="tcp-stream">TCP</el-checkbox>
              <el-checkbox value="udp">UDP</el-checkbox>
              <el-checkbox value="http-exchange">HTTP</el-checkbox>
              <el-checkbox value="websocket">WebSocket</el-checkbox>
            </el-checkbox-group>
          </el-form-item>
          <el-form-item v-if="hasBinding('tcp-stream', 'udp')" label="端口">
            <el-input
              v-model="portsText"
              placeholder="可选，如 8080, 9000-9010；选中连接时自动选用"
              @update:model-value="draft.match.dstPort = splitPathList($event)"
            />
          </el-form-item>
          <el-form-item v-if="hasBinding('tcp-stream')" label="历史数据">
            <el-radio-group v-model="draft.historyOrder">
              <el-radio-button value="time">按时间</el-radio-button>
              <el-radio-button value="direction" title="先发送、后接收，MMTLS 使用">按方向</el-radio-button>
            </el-radio-group>
          </el-form-item>
          <template v-if="hasBinding('http-exchange', 'websocket')">
            <el-form-item label="路径包含">
              <el-input
                v-model="pathContainsText"
                placeholder="多个用逗号或 | 分隔，命中任意一个即投递"
                @update:model-value="draft.match.pathContains = splitPathList($event)"
              />
            </el-form-item>
            <el-form-item label="优先级">
              <el-input-number v-model="draft.match.priority" :min="0" :max="1000" :step="10" />
            </el-form-item>
          </template>
        </el-form>
      </template>
    </div>
    <template #footer>
      <el-button @click="emit('update:visible', false)">关闭</el-button>
      <el-button v-if="dissectorFormOpen" type="primary" @click="saveDissectorForm">保存</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { ref, watch } from 'vue';
import { useDissect } from '@/composables/useDissect';
import { confirmDelete } from '@/utils/confirm';
import { splitPathList } from '@/utils/dissectorPresentation';

const props = defineProps({
  visible: { type: Boolean, default: false },
});

const emit = defineEmits(['update:visible', 'changed']);

const {
  dissectors,
  draft,
  editingId,
  loadDissectors,
  openConfig,
  saveConfig,
  removeDissector,
  pingDissector,
  setDissectorEnabled,
  openDir,
} = useDissect();

const dissectorFormOpen = ref(false);
// 输入框保留原文；若绑定拆分后再拼接的值，刚输入的分隔符会被立刻吃掉
const portsText = ref('');
const pathContainsText = ref('');

watch(
  () => props.visible,
  (v) => {
    if (v) loadDissectors();
  },
);

function reload() {
  loadDissectors();
}

function hasBinding(...names) {
  return names.some((name) => draft.value.match.bindings.includes(name));
}

function openDissectorForm(edit) {
  openConfig(edit);
  portsText.value = (draft.value.match?.dstPort || []).join(', ');
  pathContainsText.value = (draft.value.match?.pathContains || []).join(', ');
  dissectorFormOpen.value = true;
}

async function saveDissectorForm() {
  if (await saveConfig()) {
    dissectorFormOpen.value = false;
    emit('changed');
  }
}

async function onRemove(d) {
  try {
    await confirmDelete(`确定删除解析器「${d.name || d.id}」？此操作不可撤销。`, '删除确认');
  } catch {
    return;
  }
  await removeDissector(d.id);
  emit('changed');
}

async function onToggleEnabled(d, on) {
  if (await setDissectorEnabled(d.id, on)) emit('changed');
}

defineExpose({ open: () => emit('update:visible', true) });
</script>

<style>
.dissector-config-dialog.el-dialog {
  max-height: min(78vh, 620px);
  display: flex;
  flex-direction: column;
  margin-bottom: 0;
  margin-top: 10vh !important;
  overflow: hidden;
  --el-dialog-padding-primary: 12px;
}

.dissector-config-dialog .el-dialog__header {
  padding-bottom: 6px;
  flex-shrink: 0;
}

.dissector-config-dialog .el-dialog__body {
  padding-top: 4px;
  padding-bottom: 4px;
  overflow: auto;
  min-height: 0;
  flex: 1 1 auto;
}

.dissector-config-dialog .el-dialog__footer {
  padding-top: 8px;
  flex-shrink: 0;
}

.dissector-mgr {
  display: flex;
  flex-direction: column;
  gap: 0;
}

.dissector-section-head {
  display: flex;
  align-items: center;
  justify-content: flex-start;
  gap: 12px;
  margin-bottom: 8px;
  min-height: 28px;
}

.dissect-form-head {
  margin-top: 10px;
  padding-top: 10px;
  border-top: 1px solid var(--border-color, rgba(0, 0, 0, 0.08));
}

.dissector-section-title {
  font-size: var(--sniff-fs, 14px);
  font-weight: 600;
  color: var(--editor-text-color);
}

.dissector-mgr-actions {
  display: flex;
  gap: 8px;
  flex-shrink: 0;
}

.dissector-empty {
  padding: 12px 4px;
  font-size: var(--sniff-fs-sm, 13px);
  color: var(--secondary-text);
}

.dissector-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
  max-height: 260px;
  overflow: auto;
}

.dissector-mgr.has-form .dissector-list {
  max-height: 120px;
}

.dissector-row {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  padding: 8px 10px;
  border: 1px solid var(--border-color, rgba(0, 0, 0, 0.08));
  border-radius: 6px;
  background: var(--panel-bg, rgba(0, 0, 0, 0.03));
}

.dissector-url-row {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
}

.dissector-row-info {
  min-width: 0;
  flex: 1;
}

.dissector-row-name {
  display: block;
  font-size: var(--sniff-fs, 14px);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.dissector-row-ops {
  display: flex;
  gap: 2px;
  flex-shrink: 0;
}

.dissector-form .el-form-item {
  margin-bottom: 8px;
}

.dissector-form .el-form-item:last-child {
  margin-bottom: 0;
}

.dissector-unit {
  margin-left: 6px;
  color: var(--secondary-text);
  font-size: var(--sniff-fs-sm, 13px);
}
</style>
