import { ref, computed, onMounted, onUnmounted } from 'vue'
import { formatDateTime, parseDateInput, diffDateTime } from '@/utils/cryptUtils'
import { toastWarning, toastError } from '@/utils/notification'
import { formatError } from '@/utils/errorMessage'

export function useCryptTimestamp() {
  const now = ref(Date.now())
  let clockTimer = null

  const nowLocal = computed(() => formatDateTime(new Date(now.value)))
  const nowSec = computed(() => String(Math.floor(now.value / 1000)))
  const nowMs = computed(() => String(now.value))

  const tsInput = ref('')
  const tsUnit = ref('s')
  const tsToDateResult = ref('')

  const dateInput = ref('')
  const dateToTsResult = ref('')

  const convertTsToDate = () => {
    const raw = tsInput.value.trim()
    if (!raw) {
      toastWarning('请输入时间戳')
      return
    }
    const num = Number(raw)
    if (!Number.isFinite(num)) {
      toastError('时间戳格式无效')
      return
    }
    const ms = tsUnit.value === 'ms' ? num : num * 1000
    const d = new Date(ms)
    if (Number.isNaN(d.getTime())) {
      toastError('无法解析该时间戳')
      return
    }
    tsToDateResult.value = [
      `本地: ${formatDateTime(d)}`,
      `ISO:  ${d.toISOString()}`,
      `UTC:  ${d.toUTCString()}`,
    ].join('\n')
  }

  const convertDateToTs = () => {
    const raw = dateInput.value.trim()
    if (!raw) {
      toastWarning('请输入日期时间')
      return
    }
    try {
      const d = parseDateInput(raw)
      const ms = d.getTime()
      const sec = Math.floor(ms / 1000)
      dateToTsResult.value = `本地: ${formatDateTime(d)}\n秒:   ${sec}\n毫秒: ${ms}`
    } catch (e) {
      toastError(formatError(e))
    }
  }

  const diffTimeA = ref('')
  const diffTimeB = ref('')
  const timeDiffResult = ref('')

  const calcTimeDiff = () => {
    const rawA = diffTimeA.value.trim()
    const rawB = diffTimeB.value.trim()
    if (!rawA || !rawB) {
      toastWarning('请填写时间 A 和时间 B')
      return
    }
    try {
      const dA = parseDateInput(rawA)
      const dB = parseDateInput(rawB)
      const diff = diffDateTime(dA, dB)
      const orderHint = diff.reversed ? '（时间 A 晚于时间 B）' : '（时间 A 早于或等于时间 B）'
      timeDiffResult.value = [
        `相差: ${diff.years}年 ${diff.months}月 ${diff.days}天 ${diff.hours}时 ${diff.minutes}分 ${diff.seconds}秒`,
        `总计: ${diff.totalSec} 秒（${diff.totalMs} 毫秒）`,
        orderHint,
        `时间 A: ${formatDateTime(dA)}`,
        `时间 B: ${formatDateTime(dB)}`,
      ].join('\n')
    } catch (e) {
      toastError(formatError(e))
    }
  }

  onMounted(() => {
    clockTimer = setInterval(() => { now.value = Date.now() }, 1000)
  })

  onUnmounted(() => {
    clearInterval(clockTimer)
  })

  return {
    nowLocal,
    nowSec,
    nowMs,
    tsInput,
    tsUnit,
    tsToDateResult,
    dateInput,
    dateToTsResult,
    diffTimeA,
    diffTimeB,
    timeDiffResult,
    convertTsToDate,
    convertDateToTs,
    calcTimeDiff,
  }
}
