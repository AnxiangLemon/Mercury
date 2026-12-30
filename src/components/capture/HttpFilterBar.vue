<template>
  <div class="http-filter-bar">
    <el-select
      :model-value="filterValue"
      class="http-filter-select"
      size="small"
      clearable
      placement="bottom-start"
      :fallback-placements="['bottom-start', 'top-start']"
      placeholder="筛选类型"
      popper-class="http-filter-popper"
      @update:model-value="onFilterChange"
    >
      <el-option-group label="协议">
        <el-option
          v-for="chip in protocolOptions"
          :key="chip.key"
          :label="chip.label"
          :value="chip.key"
        >
          <span class="filter-option">
            <span>{{ chip.label }}</span>
            <span v-if="chipCount(chip.key)" class="filter-count">({{ chipCount(chip.key) }})</span>
          </span>
        </el-option>
      </el-option-group>
      <el-option-group label="内容 / 版本">
        <el-option
          v-for="chip in contentOptions"
          :key="chip.key"
          :label="chip.label"
          :value="chip.key"
        >
          <span class="filter-option">
            <span>{{ chip.label }}</span>
            <span v-if="chipCount(chip.key)" class="filter-count">({{ chipCount(chip.key) }})</span>
          </span>
        </el-option>
      </el-option-group>
      <el-option-group label="状态">
        <el-option
          v-for="chip in statusOptions"
          :key="chip.key"
          :label="chip.label"
          :value="chip.key"
        >
          <span class="filter-option">
            <span>{{ chip.label }}</span>
            <span v-if="chipCount(chip.key)" class="filter-count">({{ chipCount(chip.key) }})</span>
          </span>
        </el-option>
      </el-option-group>
    </el-select>
    <div class="http-search-group">
      <el-input
        :model-value="props.searchText"
        size="small"
        class="http-search-input"
        placeholder="搜索 URL / Host / 方法 / 状态…（支持 status:4xx）"
        clearable
        :prefix-icon="Search"
        @update:model-value="$emit('update:searchText', $event)"
      />
    </div>
    <span class="subbar-metrics">{{ props.sessionCount }} 请求</span>
  </div>
</template>

<script setup>
import { computed } from 'vue';
import { Search } from '@element-plus/icons-vue';
import { HTTP_FILTER_PRIMARY, HTTP_FILTER_MORE } from '@/utils/sniff';

const props = defineProps({
  activeFilter: { type: String, default: 'all' },
  searchText: { type: String, default: '' },
  sessionCount: { type: Number, default: 0 },
  counts: { type: Object, default: () => ({}) },
});

const emit = defineEmits(['update:activeFilter', 'update:searchText']);

const filterValue = computed(() => (props.activeFilter === 'all' ? '' : props.activeFilter));

function onFilterChange(value) {
  emit('update:activeFilter', value || 'all');
}

function chipCount(key) {
  if (key === 'all') return props.sessionCount || props.counts?.all || 0;
  return Number(props.counts?.[key]) || 0;
}

const protocolOptions = HTTP_FILTER_PRIMARY.filter((c) => c.key !== 'all');

const contentKeys = new Set(['JSON', 'XML', '文本', 'HTML', 'JS', '图片', '媒体', '二进制', 'SSE', 'HTTP1', 'HTTP2']);
const contentOptions = HTTP_FILTER_MORE.filter((c) => contentKeys.has(c.key));
const statusOptions = HTTP_FILTER_MORE.filter(
  (c) => c.key === 'error' || /^\dxx$/.test(c.key),
);
</script>
