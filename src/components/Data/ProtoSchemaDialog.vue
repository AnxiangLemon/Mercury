<template>
  <el-dialog v-model="protoSchemaDialogOpen" title="Protobuf schema" width="620px" class="workbench-dialog" append-to-body @open="loadProtoSchemas">
    <div class="schema-bar">
      <el-button size="small" type="primary" :disabled="protoSchemaBusy" @click="importProtoSchemas(false)">导入文件</el-button>
      <el-button size="small" :disabled="protoSchemaBusy" @click="importProtoSchemas(true)">导入目录</el-button>
      <el-button size="small" :loading="protoSchemaBusy" @click="refreshProtoSchemas">刷新</el-button>
      <span class="schema-note">{{ protoSchemas.messages.length }} 个消息，{{ protoSchemas.methods.length }} 个 gRPC 方法</span>
    </div>
    <p v-if="protoSchemas.error" class="schema-error" role="alert">{{ protoSchemas.error }}</p>
    <ul class="schema-list">
      <li v-for="file in protoSchemas.files" :key="file">
        <span :title="file">{{ file }}</span>
        <el-button size="small" text :icon="Delete" :disabled="protoSchemaBusy" :aria-label="`移除 ${file}`" @click="removeProtoSchema(file)" />
      </li>
      <li v-if="!protoSchemas.files.length" class="schema-empty">支持 .proto 与 FileDescriptorSet；有 import 时请导入整个目录</li>
    </ul>
  </el-dialog>
</template>

<script setup>
import { Delete } from '@element-plus/icons-vue'
import { importProtoSchemas, loadProtoSchemas, protoSchemaBusy, protoSchemaDialogOpen, protoSchemas, refreshProtoSchemas, removeProtoSchema } from '@/composables/useProtoSchemas'
</script>

<style scoped>
.schema-bar { display: flex; align-items: center; gap: 8px; padding-bottom: 10px; }
.schema-bar .el-button + .el-button { margin-left: 0; }
.schema-note { margin-left: auto; font-size: 12px; color: var(--secondary-text); }
.schema-error { margin: 0 0 8px; font-size: 12px; white-space: pre-wrap; color: var(--status-error-fg); }
.schema-list { height: 300px; margin: 0; padding: 0; overflow: auto; list-style: none; border-top: 1px solid var(--divider-color); font-size: 13px; }
.schema-list li { display: flex; align-items: center; justify-content: space-between; min-height: 32px; border-bottom: 1px solid var(--divider-color); }
.schema-list li span { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--font-mono); }
.schema-list .schema-empty { justify-content: center; padding: 48px 0; border: 0; color: var(--secondary-text); }
</style>
