// Share in-flight requests across groups, favorites and recents, and limit
// concurrent Shell lookups so opening a large toolbox remains responsive.
export function createToolIconLoader(readIcon, { cacheSize = 256, concurrency = 4 } = {}) {
  const cache = new Map()
  const pending = new Map()
  const queue = []
  let active = 0

  const drain = () => {
    while (active < concurrency && queue.length) {
      const { path, resolve } = queue.shift()
      active++
      Promise.resolve()
        .then(() => readIcon(path))
        .catch(() => '')
        .then(value => {
          const icon = typeof value === 'string' && value.startsWith('data:image/png;base64,') ? value : ''
          cache.set(path, icon)
          while (cache.size > cacheSize) cache.delete(cache.keys().next().value)
          pending.delete(path)
          active--
          resolve(icon)
          drain()
        })
    }
  }

  return path => {
    path = typeof path === 'string' ? path.trim() : ''
    if (!path) return Promise.resolve('')
    if (cache.has(path)) {
      const icon = cache.get(path)
      cache.delete(path)
      cache.set(path, icon)
      return Promise.resolve(icon)
    }
    if (pending.has(path)) return pending.get(path)
    const request = new Promise(resolve => queue.push({ path, resolve }))
    pending.set(path, request)
    drain()
    return request
  }
}
