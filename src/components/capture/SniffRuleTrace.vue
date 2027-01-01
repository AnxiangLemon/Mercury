<template>
  <div class="rule-trace" role="tabpanel" aria-label="规则执行记录">
    <p v-if="loading || view.notice" role="status">{{ loading ? '正在加载规则记录…' : view.notice }}</p>
    <template v-else>
      <div class="rule-trace-total">
        <strong>规则耗时合计</strong>
        <strong>{{ view.elapsed }}</strong>
      </div>
      <section v-for="stage in view.stages" :key="stage.label">
        <header>
          <strong>{{ stage.label }}</strong>
          <span v-if="stage.skipped">{{ stage.skipped }}</span>
          <template v-else>
            <span>命中 {{ stage.matched }} 条</span>
            <span class="elapsed">{{ stage.elapsed }}</span>
          </template>
        </header>
        <template v-if="!stage.skipped">
          <ol>
            <li v-for="row in stage.rows" :key="row.line" class="rule-trace-step" :data-result="row.result">
              <span>第 {{ row.line }} 行</span>
              <span class="action">{{ row.action }}</span>
              <span class="outcome">{{ row.label }}</span>
            </li>
          </ol>
          <p v-if="stage.omitted">另有 {{ stage.omitted }} 条记录未展示，已计入统计。</p>
          <p v-if="stage.remaining">后续 {{ stage.remaining }} 条规则未执行。</p>
          <p v-if="stage.body">{{ stage.body }}</p>
        </template>
      </section>
      <p>行号对应抓取时的规则顺序。命中表示满足本阶段的规则条件，实际内容可能未改变。耗时不含网络传输和等待断点操作的时间。</p>
    </template>
  </div>
</template>

<script setup>
import { computed } from 'vue'
import { describeRuleTrace } from '@/utils/sniffRuleTrace.js'

const props = defineProps({ trace: Object, loading: Boolean })
const view = computed(() => describeRuleTrace(props.trace))
</script>

<style scoped>
.rule-trace {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 12px;
  color: var(--editor-text-color);
  font-size: var(--sniff-fs, 14px);
  font-variant-numeric: tabular-nums;
  line-height: 1.6;
}
.rule-trace-total, header, .rule-trace-step {
  display: flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 2px 12px;
}
.rule-trace-total { justify-content: space-between; }
section {
  margin-top: 12px;
  border: 1px solid var(--border-color);
  border-radius: 6px;
  overflow: hidden;
}
header {
  padding: 6px 10px;
  background: var(--input-bg);
}
ol { margin: 0; padding: 0; }
.rule-trace-step {
  padding: 5px 10px;
  border-top: 1px solid var(--border-color);
}
header span, .rule-trace-step, p { color: var(--secondary-text); }
.rule-trace-step > :first-child { min-width: 4.5em; }
.action { color: var(--editor-text-color); }
.elapsed, .outcome { margin-left: auto; }
[data-result="matched"] .outcome { color: var(--el-color-success); font-weight: 600; }
[data-result="unavailable"] .outcome { color: var(--el-color-warning); }
p { margin: 10px 0 0; font-size: 0.92em; }
section p { margin: 5px 10px; }
</style>
