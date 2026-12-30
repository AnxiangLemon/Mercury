export function jsonClone(value) {
  if (value == null) return value
  return JSON.parse(JSON.stringify(value))
}

export function safeFilename(name, fallback = 'export') {
  return String(name || fallback).replace(/[\\/:*?"<>|]+/g, '_')
}
