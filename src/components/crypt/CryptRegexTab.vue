<template>
  <div class="crypt-body">
    <div class="tool-card regex-card">
      <!-- 正则 + 标志 -->
      <div class="regex-pattern-bar">
        <div class="regex-pattern-row">
          <span class="regex-slash">/</span>
          <el-input
            v-model="pattern"
            class="regex-pattern-input"
            placeholder="输入正则表达式，例如 (\w+)@(\w+\.\w+)"
            clearable
            spellcheck="false"
          />
          <span class="regex-slash">/{{ flagString }}</span>
        </div>
        <div class="regex-flags">
          <label v-for="f in flagDefs" :key="f.key" class="regex-flag" :title="f.tip">
            <input v-if="fileMode && f.key === 'u'" v-model="fileUnicode" type="checkbox" />
            <input v-else v-model="flags[f.key]" type="checkbox" />
            <span>{{ f.label }}</span>
          </label>
          <el-button size="small" class="btn-outline" @click="clearAll">清空</el-button>
        </div>
      </div>

      <details v-if="!fileMode" class="regex-replace-details"><summary>替换文本（可选）</summary>
      <div class="regex-replace-bar">
        <span class="regex-replace-label">替换为</span>
        <el-input
          v-model="replaceTo"
          class="regex-replace-input"
          placeholder="可选：$1、$& 等；留空亦可"
          clearable
          spellcheck="false"
        />
        <el-button
          size="small"
          class="copy-btn"
          :disabled="!testText || !pattern || !!errorMsg || matching"
          @click="copyReplacePreview"
        >
          复制替换结果
        </el-button>
      </div>

      </details>
      <div class="tool-workspace regex-workspace">
        <!-- 测试文本 -->
        <div class="tool-pane" data-regex-drop data-file-drop-target>
          <div class="panel-header">
            <div class="panel-header-left">
              <span class="panel-title">测试文本</span>
              <span v-if="fileLabel" class="regex-file-chip" :title="fileLabel">{{ fileLabel }}</span>
              <span v-if="fileScanText" class="regex-file-scan">{{ fileScanText }}</span>
            </div>
            <div class="panel-header-right">
              <el-button
                v-if="fileMode && matching"
                size="small"
                class="btn-outline"
                @click="cancelFileScan"
              >
                取消扫描
              </el-button>
              <el-button size="small" class="btn-file" @click="pickFile">
                <el-icon class="btn-file-icon"><FolderOpened /></el-icon>
                选择文件
              </el-button>
            </div>
          </div>
          <p v-if="fileMode && fileWarning" role="status" class="file-warning">{{ fileWarning }}</p>
          <el-input
            v-model="testText"
            type="textarea"
            class="panel-textarea"
            :placeholder="fileMode ? '当前处于文件扫描模式；在这里输入或粘贴文本会切回前端即时匹配' : '在此粘贴测试文本；拖放 / 加载本地文件会使用后端流式扫描'"
            resize="none"
            spellcheck="false"
          />
        </div>

        <!-- 匹配结果 -->
        <div class="tool-pane tool-pane-results">
          <div class="panel-header">
            <div class="panel-header-left">
              <span class="panel-title">匹配结果</span>
              <span class="regex-status" :class="{ 'is-error': !!errorMsg }">{{ statusText }}</span>
            </div>
            <div class="panel-header-right">
              <el-button
                size="small"
                class="copy-btn"
                :disabled="!matchCount"
                @click="copyAllMatches"
              >
                {{ fileMode ? '复制预览匹配' : '复制全部匹配' }}
              </el-button>
              <el-button
                v-if="fileMode"
                size="small"
                class="copy-btn"
                :loading="fileExporting"
                :disabled="!matchCount || matching"
                @click="exportAllFileMatches"
              >
                导出全部
              </el-button>
              <el-dropdown
                v-if="groupCount > 0"
                trigger="click"
                @command="copyAllGroup"
              >
                <el-button size="small" class="copy-btn" :disabled="!matchCount">
                  复制捕获组
                </el-button>
                <template #dropdown>
                  <el-dropdown-menu>
                    <el-dropdown-item
                      v-for="n in groupCount"
                      :key="n"
                      :command="n"
                    >
                      复制全部组 {{ n }}（${{ n }}）
                    </el-dropdown-item>
                  </el-dropdown-menu>
                </template>
              </el-dropdown>
            </div>
          </div>

          <div class="results-scroll regex-results">
            <EmptyState
              v-if="!displayMatches.length && !errorMsg"
              :title="!pattern ? '输入正则表达式以开始匹配' : '没有找到匹配结果'"
              :hint="!testText && !fileMode ? '在左侧粘贴测试文本或选择本地文件' : '可以调整表达式或匹配标志后重试'"
              icon=".*"
              size="panel"
            />
            <article
              v-for="(m, idx) in displayMatches"
              :key="`${m.index}-${idx}`"
              class="regex-match-card"
            >
              <header class="regex-match-head">
                <span class="regex-match-idx">#{{ idx + 1 }}</span>
                <span class="regex-match-pos">{{ fileMode ? '字节' : '位置' }} {{ m.index }}–{{ m.index + m.length }}</span>
                <el-button size="small" class="copy-btn" @click="copyOneMatch(m)">复制</el-button>
              </header>
              <pre class="regex-match-text">{{ m.match }}</pre>
              <div v-if="m.groups?.length" class="regex-groups">
                <div
                  v-for="(g, gi) in m.groups"
                  :key="gi"
                  class="regex-group-row"
                >
                  <span class="regex-group-label">组 {{ gi + 1 }}</span>
                  <code class="regex-group-value">{{ g === '' ? '（空）' : g }}</code>
                </div>
              </div>
            </article>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<script setup>
import { FolderOpened } from '@element-plus/icons-vue'
import { useCryptRegex } from '@/composables/useCryptRegex'
import EmptyState from '@/components/ui/EmptyState.vue'

const flagDefs = [
  { key: 'g', label: 'g 全局', tip: '全局匹配所有结果' },
  { key: 'i', label: 'i 忽略大小写', tip: '忽略大小写' },
  { key: 'm', label: 'm 多行', tip: '^ / $ 匹配每行首尾' },
  { key: 's', label: 's 单行', tip: '点号 . 匹配换行' },
  { key: 'u', label: 'u Unicode', tip: '文件默认按 UTF-8 字符匹配，取消后按字节匹配，非 UTF-8 片段显示为 hex: 前缀的十六进制。' },
]

const {
  pattern,
  testText,
  flags,
  replaceTo,
  displayMatches,
  matchCount,
  errorMsg,
  matching,
  fileLabel,
  fileMode,
  fileUnicode,
  fileWarning,
  fileScanText,
  fileExporting,
  groupCount,
  statusText,
  flagString,
  pickFile,
  clearAll,
  copyAllMatches,
  exportAllFileMatches,
  copyAllGroup,
  copyOneMatch,
  copyReplacePreview,
  cancelFileScan,
} = useCryptRegex()
</script>
