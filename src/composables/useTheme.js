import { ref, computed } from 'vue'
import {
  LIGHT_THEMES,
  DARK_THEMES,
  DEFAULT_LIGHT_THEME,
  DEFAULT_DARK_THEME,
} from '@/theme/palettes'
import {
  buildElementPlusPrimaryScale,
  ensureContrast,
  hexToRgba,
  mixHex,
} from '@/theme/colorUtils'
import { getPrefSection, patchPrefSection } from '@/utils/preferencesStore'

/** 启动页在 Vue/偏好加载前读取，避免亮色主题仍闪深色 splash */
const COLOR_MODE_CACHE_KEY = 'mercury.colorMode'

function cacheColorMode(mode) {
  try {
    localStorage.setItem(COLOR_MODE_CACHE_KEY, mode)
  } catch {
    /* ignore quota / private mode */
  }
}

const NEUTRAL_CSS_KEYS = [
  '--bg-color',
  '--text-color',
  '--secondary-text',
  '--editor-text-color',
  '--nav-bg',
  '--footer-bg',
  '--border-color',
  '--input-bg',
  '--btn-bg',
  '--btn-hover',
  '--scrollbar-thumb',
  '--tree-hover',
  '--menu-bg',
  '--menu-text-color',
  '--menu-border',
  '--menu-hover-bg',
  '--menu-hover-text',
  '--title-bar-bg',
  '--title-bar-text',
  '--title-bar-border',
  '--title-bar-hover',
  '--el-text-color-primary',
  '--el-text-color-regular',
  '--el-text-color-secondary',
  '--el-text-color-placeholder',
  '--el-bg-color',
  '--el-bg-color-page',
  '--el-bg-color-overlay',
  '--el-border-color',
  '--el-border-color-light',
  '--el-border-color-lighter',
  '--el-border-color-extra-light',
  '--el-border-color-hover',
  '--el-fill-color',
  '--el-fill-color-light',
  '--el-fill-color-lighter',
  '--el-fill-color-extra-light',
  '--el-fill-color-dark',
  '--el-fill-color-darker',
  '--el-fill-color-blank',
  '--el-disabled-bg-color',
  '--el-disabled-border-color',
  '--el-disabled-text-color',
  '--dialog-solid-bg',
  '--dialog-glass-bg',
  '--surface-card',
  '--surface-card-hover',
  '--status-idle-fg',
  '--status-idle-bg',
  '--status-idle-border',
]

function readThemePrefs() {
  return getPrefSection('theme') || {}
}

function loadColorMode() {
  const stored = readThemePrefs().colorMode
  if (stored === 'light' || stored === 'dark' || stored === 'system') return stored
  return 'dark'
}

function resolveIsDark(mode = colorMode.value) {
  if (mode === 'system') {
    return systemIsDark.value
  }
  return mode === 'dark'
}

/** 新版按浅/深各存一个主题；旧版 primary/neutral 搭配尽量映射到同名主题。 */
function loadLightThemeKey() {
  const prefs = readThemePrefs()
  if (LIGHT_THEMES[prefs.lightTheme]) return prefs.lightTheme
  if (prefs.neutral === 'warm') return 'paper'
  if (prefs.neutral === 'github') return 'github'
  return DEFAULT_LIGHT_THEME
}

function loadDarkThemeKey() {
  const prefs = readThemePrefs()
  if (DARK_THEMES[prefs.darkTheme]) return prefs.darkTheme
  if (prefs.neutral === 'mocha') return 'catppuccin'
  if (DARK_THEMES[prefs.neutral]) return prefs.neutral
  return DEFAULT_DARK_THEME
}

const systemIsDark = ref(window.matchMedia('(prefers-color-scheme: dark)').matches)
export const colorMode = ref(loadColorMode())
export const isDark = computed(() => resolveIsDark())
export const lightThemeKey = ref(loadLightThemeKey())
export const darkThemeKey = ref(loadDarkThemeKey())
/** 当前外观下生效的主题 */
export const activeTheme = computed(() => (isDark.value
  ? DARK_THEMES[darkThemeKey.value] || DARK_THEMES[DEFAULT_DARK_THEME]
  : LIGHT_THEMES[lightThemeKey.value] || LIGHT_THEMES[DEFAULT_LIGHT_THEME]))
export const activePreset = computed(() => activeTheme.value.key)

let systemMediaQuery = null

function applyPrimary(root, p) {
  const dark = root.classList.contains('dark')
  // 高亮文字、实心按钮、淡色选中背景分别取色；按实际表面保证可读性。
  const neutral = activeTheme.value.neutral
  const contentBackground = dark ? (neutral.selectedStrong || neutral.raised) : neutral.inputBg
  const accent = ensureContrast(!dark && p.light ? p.light : p.main, contentBackground, 4.5)
  const onSolid = p.onSolid || '#ffffff'
  const solidMinimumContrast = p.solidMinimumContrast || 4.5
  const solid = ensureContrast(p.solid || p.main, onSolid, solidMinimumContrast)
  const solidScale = buildElementPlusPrimaryScale(solid)
  const solidHover = ensureContrast(p.solidHover || solidScale.light3, onSolid, solidMinimumContrast)
  const opacity = dark ? 0.16 : 0.12
  const selection = hexToRgba(accent, opacity)
  // 选中背景和底栏提示会叠加一层强调色，按叠加后的颜色校正小字号文字。
  const selectedText = ensureContrast(accent, neutral.selectedStrong || mixHex(neutral.navBg, accent, 0.2), 4.6)
  const statusText = ensureContrast(accent, mixHex(neutral.footerBg, accent, opacity), 4.6)
  root.style.setProperty('--primary-color', accent)
  root.style.setProperty('--primary-hover', ensureContrast(p.hover, contentBackground, 4.5))
  root.style.setProperty('--primary-text-color', selectedText)
  root.style.setProperty('--primary-solid-bg', solid)
  root.style.setProperty('--primary-solid-hover', solidHover)
  root.style.setProperty('--primary-solid-active', ensureContrast(p.solidActive || solidScale.dark2, onSolid, solidMinimumContrast))
  root.style.setProperty('--primary-on-solid', onSolid)
  root.style.setProperty('--link-color', accent)
  root.style.setProperty('--selection-bg', selection)
  // 新预设用不透明选中层，防止导航、浮层和表格叠色后层次消失。
  // 每次重新赋值，切回旧主题或浅色时不残留新预设的选中颜色。
  root.style.setProperty('--primary-muted-bg', neutral.selected || `color-mix(in srgb, ${accent} 12%, transparent)`)
  root.style.setProperty('--primary-muted-bg-strong', neutral.selectedStrong || `color-mix(in srgb, ${accent} 20%, transparent)`)

  const ep = buildElementPlusPrimaryScale(accent, dark ? neutral.bg : null)
  if (ep) {
    root.style.setProperty('--el-color-primary', ep.main)
    root.style.setProperty('--el-color-primary-light-3', ep.light3)
    root.style.setProperty('--el-color-primary-light-5', ep.light5)
    root.style.setProperty('--el-color-primary-light-7', ep.light7)
    root.style.setProperty('--el-color-primary-light-8', ep.light8)
    root.style.setProperty('--el-color-primary-light-9', ep.light9)
    root.style.setProperty('--el-color-primary-dark-2', ep.dark2)
  } else {
    root.style.setProperty('--el-color-primary', p.main)
  }
  root.style.setProperty('--status-info-fg', statusText)
  root.style.setProperty('--status-info-bg', selection)
  root.style.setProperty('--status-info-border', selection)
  root.style.setProperty('--status-loading-fg', statusText)
  root.style.setProperty('--status-loading-bg', selection)
  root.style.setProperty('--status-loading-border', selection)

}

/** 底色、内容面、浮层三个不透明层级，避免叠色影响编辑区和菜单。 */
function applyNeutralSurfaces(root, n) {
  root.style.setProperty('--app-backdrop-base', n.bg)
  root.style.setProperty('--app-backdrop-surface', n.navBg)
  root.style.setProperty('--bg-color', n.bg)
  root.style.setProperty('--nav-bg', n.navBg)
  root.style.setProperty('--footer-bg', n.footerBg)
  root.style.setProperty('--input-bg', n.inputBg)
  root.style.setProperty('--btn-bg', n.btnBg)
  root.style.setProperty('--btn-hover', n.btnHover)
  root.style.setProperty('--tree-hover', n.treeHover)
  root.style.setProperty('--border-color', n.border)
  root.style.setProperty('--title-bar-bg', n.titleBarBg)
  root.style.setProperty('--title-bar-border', n.titleBarBorder)
  root.style.setProperty('--title-bar-hover', n.titleBarHover)
  root.style.setProperty('--menu-bg', n.menuBg)
  root.style.setProperty('--menu-border', n.border)
  root.style.setProperty('--menu-hover-bg', n.menuHover || n.btnHover)
  root.style.setProperty('--dialog-solid-bg', n.raised)
  root.style.setProperty('--dialog-glass-bg', n.raised)
  root.style.setProperty('--surface-card', n.inputBg)
  root.style.setProperty('--surface-card-hover', n.btnBg)
}

function applyNeutralColors(root, n) {
  applyNeutralSurfaces(root, n)
  root.style.setProperty('--text-color', n.text)
  root.style.setProperty('--secondary-text', n.secondaryText)
  root.style.setProperty('--editor-text-color', n.editorText || n.secondaryText)
  root.style.setProperty('--scrollbar-thumb', n.scrollbar)
  root.style.setProperty('--menu-text-color', n.text)
  root.style.setProperty('--menu-hover-text', n.text)
  root.style.setProperty('--title-bar-text', n.text)

  root.style.setProperty('--el-text-color-primary', n.text)
  root.style.setProperty('--el-text-color-regular', n.text)
  root.style.setProperty('--el-text-color-secondary', n.secondaryText)
  root.style.setProperty('--el-text-color-placeholder', n.secondaryText)
  root.style.setProperty('--el-bg-color', n.inputBg)
  root.style.setProperty('--el-bg-color-page', n.bg)
  root.style.setProperty('--el-bg-color-overlay', n.raised)
  root.style.setProperty('--el-border-color', n.border)
  root.style.setProperty('--el-border-color-light', n.border)
  root.style.setProperty('--el-border-color-lighter', n.border)
  root.style.setProperty('--el-border-color-extra-light', n.btnBg)
  root.style.setProperty('--el-border-color-hover', n.scrollbar)
  root.style.setProperty('--el-fill-color', n.btnBg)
  root.style.setProperty('--el-fill-color-light', n.menuHover || n.btnHover)
  root.style.setProperty('--el-fill-color-lighter', n.inputBg)
  root.style.setProperty('--el-fill-color-extra-light', n.bg)
  root.style.setProperty('--el-fill-color-dark', n.btnHover)
  root.style.setProperty('--el-fill-color-darker', n.border)
  root.style.setProperty('--el-fill-color-blank', n.inputBg)
  root.style.setProperty('--el-disabled-bg-color', n.btnBg)
  root.style.setProperty('--el-disabled-border-color', n.border)
  root.style.setProperty('--el-disabled-text-color', n.secondaryText)

  root.style.setProperty('--status-idle-fg', n.secondaryText)
  root.style.setProperty('--status-idle-bg', 'rgba(148, 163, 184, 0.08)')
  root.style.setProperty('--status-idle-border', 'rgba(148, 163, 184, 0.16)')

}

function clearNeutralOverrides(root) {
  NEUTRAL_CSS_KEYS.forEach((key) => root.style.removeProperty(key))
  root.style.removeProperty('--app-backdrop-base')
  root.style.removeProperty('--app-backdrop-surface')
}

export function applyTheme() {
  const root = document.documentElement
  const dark = resolveIsDark()
  const theme = activeTheme.value

  root.dataset.colorMode = colorMode.value
  root.dataset.theme = `${theme.mode}-${theme.key}`
  root.style.colorScheme = dark ? 'dark' : 'light'
  cacheColorMode(colorMode.value)

  if (dark) root.classList.add('dark')
  else root.classList.remove('dark')
  // 清浅使用 style.css 原有浅色变量；其他主题覆盖表面和文字，切换时先清除残留。
  clearNeutralOverrides(root)
  if (!theme.usesBaseCss) applyNeutralColors(root, theme.neutral)

  applyPrimary(root, theme.primary)
}

/** 为当前外观（浅色或深色）选择主题 */
export function setPreset(key) {
  if (isDark.value) {
    if (!DARK_THEMES[key]) return
    darkThemeKey.value = key
    patchPrefSection('theme', { darkTheme: key })
  } else {
    if (!LIGHT_THEMES[key]) return
    lightThemeKey.value = key
    patchPrefSection('theme', { lightTheme: key })
  }
  applyTheme()
}

export function setColorMode(mode) {
  if (!['light', 'dark', 'system'].includes(mode)) return
  colorMode.value = mode
  patchPrefSection('theme', { colorMode: mode })
  applyTheme()
}

function onSystemThemeChange(event) {
  systemIsDark.value = event.matches
  if (colorMode.value === 'system') applyTheme()
}

export function initTheme() {
  systemMediaQuery?.removeEventListener('change', onSystemThemeChange)
  systemMediaQuery = window.matchMedia('(prefers-color-scheme: dark)')
  systemIsDark.value = systemMediaQuery.matches
  systemMediaQuery.addEventListener('change', onSystemThemeChange)
  applyTheme()
}
