<script setup>
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue';
import { createRowLayout } from '@/utils/detailRows';

const props = defineProps({
  count: { type: Number, required: true },
  rowHeight: { type: Number, required: true },
  dynamic: Boolean,
});
const viewport = ref(null);
const scroll = ref(0);
const height = ref(0);
const revision = ref(0);
let layout = createRowLayout(props.rowHeight);
const visible = computed(() => {
  void revision.value;
  return layout.range(props.count, scroll.value, height.value);
});

// 事件文本会随列宽折行，包列表则始终定高。只监听可见的动态行。
const observer = new ResizeObserver(entries => {
  for (const { target, contentRect } of entries) {
    if (target === viewport.value) {
      if (contentRect.height) height.value = contentRect.height;
    } else if (layout.measure(Number(target.getAttribute('data-index')), contentRect.height)) {
      revision.value++;
    }
  }
});
const vMeasure = {
  mounted(el) { if (props.dynamic) observer.observe(el); },
  unmounted(el) { observer.unobserve(el); },
};
onMounted(() => observer.observe(viewport.value));
onUnmounted(() => observer.disconnect());
watch(() => props.count, (count, prev) => {
  if (count < prev) {
    layout = createRowLayout(props.rowHeight);
    revision.value++;
  }
  if (!prev && count) viewport.value.scrollTop = scroll.value;
}, { flush: 'post' });

function onScroll() {
  const el = viewport.value;
  // keep-alive 停用期间清理缓存会使浏览器将滚动条归零，恢复后仍回到原位置。
  if (props.count && el?.clientHeight) scroll.value = el.scrollTop;
}

async function scrollToIndex(index) {
  if (!viewport.value || index < 0 || index >= props.count) return;
  viewport.value.scrollTop = layout.top(index);
  onScroll();
  await nextTick();
  viewport.value?.querySelector(`[data-index="${index}"]`)?.scrollIntoView({ block: 'nearest' });
}
defineExpose({ scrollToIndex });
</script>

<template>
  <div ref="viewport" role="list" @scroll.passive="onScroll">
    <div :style="{ paddingTop: visible.before + 'px', paddingBottom: visible.after + 'px' }">
      <div
        v-for="n in visible.length"
        :key="visible.start + n"
        v-measure
        role="listitem"
        :aria-posinset="visible.start + n"
        :aria-setsize="count"
        :data-index="visible.start + n - 1"
        :style="{ display: 'flow-root', height: dynamic ? 'auto' : rowHeight + 'px' }"
      >
        <slot :index="visible.start + n - 1" />
      </div>
      <slot v-if="!count" name="empty" />
    </div>
  </div>
</template>
