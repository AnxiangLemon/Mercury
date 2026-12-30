/** 退出前，逐个等待所有已注册的数据源完成写入。 */
const flushers = new Set()

/** @param {() => Promise<unknown> | unknown} fn */
export function registerDurableFlush(fn) {
  flushers.add(fn)
  return () => { flushers.delete(fn) }
}

/** 每条写入都要有结果。调用方只在全部成功时自动退出。 */
export async function flushAllDurable() {
  const results = await Promise.allSettled([...flushers].map(async fn => fn()))
  const failures = []
  for (const result of results) {
    if (result.status === 'rejected') failures.push(result.reason?.message || String(result.reason))
    else if (result.value === false) failures.push('部分更改尚未保存')
  }
  return failures
}

/** 同一文件的 IPC 写入按调用顺序执行。失败不能使后续重试失效。 */
export function serialWriter(write) {
  let pending = Promise.resolve()
  return (...args) => {
    const run = () => write(...args)
    pending = pending.then(run, run)
    return pending
  }
}
