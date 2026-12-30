import { ref, computed, onScopeDispose, shallowReactive, watch } from 'vue'
import { streamActivity } from '@/utils/clientActivity'
import { Events } from '../../desktop/runtime.js'
import * as Native from '../../desktop/api.js'
import { toastWarning, toastError } from '@/utils/notification'
import { formatResponseBody, responseBytes } from '@/utils/responseFormat'
import { settingsPayload } from '@/utils/requestSettings'
import { applyVariables, findRequestNode } from '@/utils/requestModel'
import {
  responseStorageKey,
  formatStatusLabel,
  buildRequestData,
} from './helpers'

/** 实时事件最多保留的条数 */
const MAX_EVENTS = 1000

export function useRequestSend(collection) {
  const {
    projects,
    activeProjectId,
    activeId,
    activeRequest,
    activeEnvironment,
    responsesByKey,
    setResponse,
  } = collection

  /** 请求 key → 后端 requestId；每个请求可独立发送、取消 */
  const inflight = ref(/** @type {Record<string, string>} */ ({}))
  const activeKey = computed(() =>
    activeProjectId.value && activeId.value ? responseStorageKey(activeProjectId.value, activeId.value) : '',
  )
  const sending = computed(() => Boolean(inflight.value[activeKey.value]))
  const response = computed(() => responsesByKey.value[activeKey.value] ?? null)

  let eventSeq = 0
  /** 后端 requestId → 请求归属；SSE 结束后短暂保留，接住晚到的事件。 */
  const streams = shallowReactive(new Map())
  // 按集合中的项目和节点判断，关闭标签、切换项目、同一轮更新内移动节点都不取消。
  watch(() => [...streams].filter(([, task]) => !task.exists.value), removed => {
    for (const [requestId, { key, activity }] of removed) {
      activity.finish({ streamCancelled: true })
      streams.delete(requestId)
      setResponse(null, key)
      if (inflight.value[key] !== requestId) continue
      delete inflight.value[key]
      void cancelNative(requestId)
    }
  })

  const offStream = Events.On('request-stream', ({ data }) => {
    const task = streams.get(data.requestId)
    if (!task?.exists.value) return
    const { key } = task
    if (data.type === 'open') {
      if (inflight.value[key] !== data.requestId) return
      task.activity.open(data)
      setResponse({ stream: true, live: true, statusCode: data.statusCode, headers: data.headers || {}, events: [], body: '' }, key)
    } else if (data.type === 'event') {
      const events = responsesByKey.value[key]?.events
      if (!events) return
      task.activity.receive(data)
      events.push({ key: ++eventSeq, at: data.at, event: data.event, id: data.id, data: data.data })
      if (events.length > MAX_EVENTS) events.splice(0, events.length - MAX_EVENTS)
    }
  })
  onScopeDispose(() => offStream?.())

  async function sendRequest() {
    if (sending.value) return
    const req = activeRequest.value
    const env = activeEnvironment.value
    if (!req) return
    const { url, headers, body, bodyBase64 } = buildRequestData(req, env)
    if (!url) {
      toastWarning('请填写 URL')
      return
    }
    const key = activeKey.value
    const projectId = activeProjectId.value
    const nodeId = activeId.value
    const exists = computed(() => {
      const project = projects.value.find(p => p.id === projectId)
      return Boolean(project && findRequestNode(project.tree, nodeId))
    })
    const requestId = crypto.randomUUID()
    inflight.value = { ...inflight.value, [key]: requestId }
    for (const [id, task] of streams) {
      if (task.key === key) streams.delete(id)
    }
    const activity = streamActivity('SSE')
    streams.set(requestId, { key, exists, activity })
    // 保留上一次响应，发送期间由响应面板叠加 loading，避免结果区闪烁。
    try {
      /** @type {Record<string, any>} */
      const payload = { method: req.method, url, headers, requestId, ...settingsPayload(req.settings) }
      payload.proxyUrl = applyVariables(payload.proxyUrl, env?.variables)
      if (bodyBase64) payload.bodyBase64 = bodyBase64
      else payload.body = body
      const raw = await Native.SendHTTPRequest(JSON.stringify(payload))
      if (inflight.value[key] !== requestId || !exists.value) return
      const res = JSON.parse(raw)
      activity.finish(res)
      if (res.historyError) toastWarning('历史保存失败，' + res.historyError)
      if (res.decodeError) toastWarning('解码失败，已保留原始数据。' + res.decodeError)
      if (res.error) {
        setResponse(res, key)
        if (res.error !== '请求已取消') toastError(res.error)
      } else {
        // 纯二进制响应只返回原始字节，Text 视图在本地解码，避免同一份数据传两遍
        if (!res.body && res.bodyBase64) res.body = new TextDecoder().decode(responseBytes(res))
        const formatted = formatResponseBody(res.body)
        res.bodyPretty = formatted.text
        res.bodyIsJson = formatted.isJson
        if (res.stream) res.events = (responsesByKey.value[key]?.live && responsesByKey.value[key].events) || []
        if (res.streamError) toastWarning(`事件流中断：${res.streamError}`)
        setResponse(res, key)
      }
    } catch (e) {
      if (inflight.value[key] !== requestId || !exists.value) return
      const msg = e?.message || String(e)
      activity.finish({ error: msg })
      setResponse({ error: msg }, key)
      toastError(msg)
    } finally {
      if (inflight.value[key] === requestId) {
        delete inflight.value[key]
        if (!exists.value) setResponse(null, key)
        if (responsesByKey.value[key]?.stream) setTimeout(() => streams.delete(requestId), 5000)
        else streams.delete(requestId)
      }
    }
  }

  async function cancelNative(requestId) {
    try {
      await Native.CancelHTTPRequest(requestId)
    } catch (e) {
      toastError('取消请求失败，' + (e?.message || String(e)))
    }
  }

  function cancelRequest() {
    const requestId = inflight.value[activeKey.value]
    if (requestId) void cancelNative(requestId)
  }

  function methodClass(method) {
    const m = (method || 'GET').toUpperCase()
    return `method-${m.toLowerCase()}`
  }

  function statusClass(code) {
    if (!code) return ''
    if (code >= 200 && code < 300) return 'status-ok'
    if (code >= 400) return 'status-err'
    return 'status-warn'
  }

  return {
    sending,
    response,
    sendRequest,
    cancelRequest,
    methodClass,
    statusClass,
    formatStatusLabel,
  }
}
