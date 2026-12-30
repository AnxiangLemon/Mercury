import { ref, computed } from 'vue';

/** 详情侧栏宽度拖拽。 */
export function useSniffSideResize({ detailVisible, mainRef }) {
  const sideDetailPx = ref(560);

  let resizeMode = null;
  let resizeStartX = 0;
  let resizeStartSideW = 0;

  const sideDetailStyle = computed(() =>
    detailVisible.value ? { width: `${sideDetailPx.value}px` } : {}
  );

  const clamp = (n, min, max) => Math.min(max, Math.max(min, n));

  const initSideDetailWidth = () => {
    const el = mainRef.value;
    if (!el) return;
    const w = el.clientWidth;
    // 右侧需容纳「帧列表 + Head/Body」，默认约一半
    sideDetailPx.value = clamp(Math.floor(w * 0.48), 420, Math.min(900, Math.max(420, w - 320)));
  };

  const onResizeMove = (e) => {
    const main = mainRef.value;
    if (!main || resizeMode !== 'side') return;
    const maxW = main.clientWidth - 280;
    sideDetailPx.value = clamp(resizeStartSideW - (e.clientX - resizeStartX), 360, maxW);
  };

  const onResizeEnd = () => {
    resizeMode = null;
    document.removeEventListener('mousemove', onResizeMove);
    document.removeEventListener('mouseup', onResizeEnd);
    document.body.style.cursor = '';
    document.body.style.userSelect = '';
  };

  const startResize = (e, mode) => {
    e.preventDefault();
    resizeMode = mode;
    resizeStartX = e.clientX;
    resizeStartSideW = sideDetailPx.value;
    document.body.style.userSelect = 'none';
    document.body.style.cursor = 'col-resize';
    document.addEventListener('mousemove', onResizeMove);
    document.addEventListener('mouseup', onResizeEnd);
  };

  return { sideDetailStyle, initSideDetailWidth, onResizeEnd, startResize };
}
