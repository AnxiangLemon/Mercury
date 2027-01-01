import { serialWriter } from './durableFlush.js'
import * as Native from '../desktop/api.js'
import { COMPONENTS } from '@/constants'
import { DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME } from '@/theme/palettes'

const PREF_VERSION = 1
const SAVE_DELAY_MS = 300

function defaultPreferences() {
  return {
    version: PREF_VERSION,
    theme: {
      paletteVersion: 3,
      colorMode: 'dark',
      lightTheme: DEFAULT_LIGHT_THEME,
      darkTheme: DEFAULT_DARK_THEME,
    },
    layout: {
      activeComponent: COMPONENTS.NOTE,
      dataActiveTab: '1',
    },
    toolbox: {
      favorites: [],
      recents: [],
    },
    request: {
      responsePanelHeight: 280,
      workspaceMode: 'http',
      sidebarWidth: 232,
      sidebarCollapsed: false,
    },
    wsTester: {
      url: 'ws://127.0.0.1:18901/',
      clearOnSend: false,
      clearOnReceive: false,
      jsonDecode: false,
      pingIntervalSec: 1,
      pingPayload: 'PING',
    },
    notes: {
      view: 'active',
    },
    sniffWorkspaces: {
      groups: [],
    },
  }
}

let prefs = defaultPreferences()
let ready = false
const writePreferences = serialWriter(Native.SavePreferences)
let saveTimer = null
let initPromise = null

function mergePreferences(stored) {
  const base = defaultPreferences()
  if (!stored || typeof stored !== 'object') return base
  for (const key of Object.keys(base)) {
    const value = stored[key]
    if (value === undefined) continue
    if (value && typeof base[key] === 'object' && !Array.isArray(base[key]) && !Array.isArray(value)) {
      base[key] = { ...base[key], ...value }
    } else {
      base[key] = value
    }
  }
  // 旧版按强调色/底色搭配保存；未选过新版主题时去掉默认值，交给 useTheme 按旧搭配映射。
  if (stored.theme && stored.theme.paletteVersion !== 3) {
    if (!stored.theme.lightTheme) delete base.theme.lightTheme
    if (!stored.theme.darkTheme) delete base.theme.darkTheme
    base.theme.paletteVersion = 3
  }
  base.version = PREF_VERSION
  return base
}

export function isPreferencesReady() {
  return ready
}

export function getPrefSection(section) {
  return prefs[section] ?? defaultPreferences()[section]
}

export function patchPrefSection(section, patch) {
  prefs[section] = { ...(prefs[section] ?? {}), ...patch }
  schedulePrefSave()
}

function schedulePrefSave() {
  if (!ready) return
  clearTimeout(saveTimer)
  saveTimer = setTimeout(() => {
    void flushPrefSave().catch(e => console.error('保存偏好失败', e))
  }, SAVE_DELAY_MS)
}

export async function flushPrefSave() {
  clearTimeout(saveTimer)
  saveTimer = null
  if (!ready) return
  await writePreferences(JSON.stringify(prefs))
}

export async function initPreferences() {
  if (initPromise) return initPromise
  initPromise = (async () => {
    try {
      const raw = await Native.LoadPreferences()
      if (raw?.trim()) {
        prefs = mergePreferences(JSON.parse(raw))
      }
    } catch (e) {
      console.error('initPreferences', e)
      prefs = defaultPreferences()
      return
    }
    ready = true
  })()
  return initPromise
}
