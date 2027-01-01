import { ref, shallowRef, watch } from 'vue'
import { monitorSample, monitorView } from '@/utils/captureMonitor'

// The panel can be closed and reopened before an IPC response arrives.
// Keep a single in-flight read even across visibility changes.
export function useCaptureMonitor(visible, api) {
  const report = shallowRef(null), stamp = ref(''), busy = ref(false)
  let baseline = null, timer, generation = 0, active = false

  function setActive(value) {
    if (active === value) return
    active = value
    generation++
    clearTimeout(timer)
    report.value = baseline = null
    stamp.value = ''
    if (active) void refresh()
  }

  async function refresh() {
    if (!active || busy.value) return
    clearTimeout(timer)
    busy.value = true
    const id = generation
    let sample = null
    try {
      sample = monitorSample(await api.GetCaptureMonitor())
    } catch { /* Do not expose IPC errors or compute rates across failures. */ }
    busy.value = false
    if (!active) return
    if (id !== generation) {
      void refresh()
      return
    }
    report.value = monitorView(sample, baseline)
    stamp.value = sample ? new Date().toLocaleTimeString('zh-CN', { hour12: false }) : ''
    baseline = sample
    timer = setTimeout(refresh, 2000)
  }

  watch(visible, (shown, _, onCleanup) => {
    if (!shown) return
    const page = globalThis.document
    const sync = () => setActive(!page?.hidden)
    page?.addEventListener('visibilitychange', sync)
    sync()
    onCleanup(() => {
      page?.removeEventListener('visibilitychange', sync)
      setActive(false)
    })
  }, { immediate: true, flush: 'sync' })

  return { report, stamp, busy, refresh }
}
