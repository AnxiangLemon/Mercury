import { getPrefSection, patchPrefSection } from '@/utils/preferencesStore'

const MAX_RECENTS = 8

export function toolId(groupName, label) {
  return `${groupName}::${label}`
}

function loadList(section, key) {
  try {
    const parsed = getPrefSection(section)?.[key]
    return Array.isArray(parsed) ? parsed : []
  } catch {
    return []
  }
}

function saveList(section, key, list) {
  patchPrefSection(section, { [key]: list })
}

export function loadFavoriteIds() {
  return new Set(loadList('toolbox', 'favorites'))
}

export function isFavorite(groupName, label, favoriteIds) {
  return favoriteIds.has(toolId(groupName, label))
}

export function toggleFavorite(groupName, label) {
  const ids = loadFavoriteIds()
  const id = toolId(groupName, label)
  if (ids.has(id)) {
    ids.delete(id)
  } else {
    ids.add(id)
  }
  saveList('toolbox', 'favorites', [...ids])
  return ids
}

export function loadRecents() {
  return loadList('toolbox', 'recents').filter(
    (item) => item && item.groupName && item.label
  )
}

export function recordRecent(groupName, label) {
  const entry = { groupName, label }
  const id = toolId(groupName, label)
  const list = loadRecents().filter((item) => toolId(item.groupName, item.label) !== id)
  list.unshift(entry)
  saveList('toolbox', 'recents', list.slice(0, MAX_RECENTS))
  return loadRecents()
}

export function removeRecent(groupName, label) {
  const id = toolId(groupName, label)
  const list = loadRecents().filter((item) => toolId(item.groupName, item.label) !== id)
  saveList('toolbox', 'recents', list)
  return list
}

export function removeFavorite(groupName, label) {
  const ids = loadFavoriteIds()
  ids.delete(toolId(groupName, label))
  saveList('toolbox', 'favorites', [...ids])
  return ids
}

function resolveTool(categories, groupName, label) {
  const category = categories.find((cat) => cat.groupName === groupName)
  if (!category) return null
  const btn = category.buttons?.find((b) => b.label === label)
  if (!btn) return null
  return { btn, category }
}

export function resolveToolList(categories, entries, favoriteIds) {
  const seen = new Set()
  const result = []
  for (const entry of entries) {
    const id = toolId(entry.groupName, entry.label)
    if (seen.has(id)) continue
    seen.add(id)
    const resolved = resolveTool(categories, entry.groupName, entry.label)
    if (resolved) {
      result.push({
        ...resolved,
        id,
        isFavorite: favoriteIds.has(id),
      })
    }
  }
  return result
}
