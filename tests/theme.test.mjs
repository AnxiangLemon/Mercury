import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'
import { mixHex } from '../src/theme/colorUtils.js'

const styles = new Map()
const classes = new Set()
globalThis.window = { matchMedia: () => ({ matches: true }) }
globalThis.localStorage = { setItem() {} }
globalThis.document = { documentElement: {
  dataset: {},
  style: { setProperty: (key, value) => styles.set(key, value), removeProperty: key => styles.delete(key) },
  classList: { contains: key => classes.has(key), add: key => classes.add(key), remove: key => classes.delete(key) },
} }
const theme = await loadModule(['composables/useTheme.js','theme/palettes.js'])

function luminance(hex) {
  const channels = hex.slice(1).match(/../g).map(value => parseInt(value, 16) / 255)
    .map(value => value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4)
  return channels[0] * 0.2126 + channels[1] * 0.7152 + channels[2] * 0.0722
}
function contrast(a, b) {
  const values = [luminance(a), luminance(b)].sort((x, y) => y - x)
  return (values[0] + 0.05) / (values[1] + 0.05)
}

const allThemes = () => [
  ...theme.LIGHT_THEME_LIST.map(item => ['light', item]),
  ...theme.DARK_THEME_LIST.map(item => ['dark', item]),
]

test('theme lists match light and dark sets and keep 清浅/米白', () => {
  assert.deepEqual(theme.LIGHT_THEME_LIST.slice(0, 2).map(item => item.label), ['清浅', '米白'])
  assert.equal(theme.LIGHT_THEME_LIST.length, 17)
  assert.equal(theme.DARK_THEME_LIST.length, 27)
  assert.ok(theme.LIGHT_THEME_LIST.every(item => item.mode === 'light'))
  assert.ok(theme.DARK_THEME_LIST.every(item => item.mode === 'dark'))
})

test('every theme keeps editor, secondary text and accents readable across surfaces', () => {
  for (const [mode, preset] of allThemes()) {
    theme.setColorMode(mode)
    theme.setPreset(preset.key)
    assert.equal(theme.activePreset.value, preset.key)
    const label = `${mode}/${preset.label}`
    const palette = preset.neutral
    const accent = styles.get('--primary-color')
    const navBackground = palette.selected || mixHex(palette.navBg, accent, 0.12)
    const statusBackground = mixHex(palette.footerBg, accent, mode === 'dark' ? 0.16 : 0.12)
    assert.ok(contrast(styles.get('--primary-text-color'), navBackground) >= 4.5, `${label}: selected navigation`)
    for (const type of ['info', 'loading']) {
      assert.ok(contrast(styles.get(`--status-${type}-fg`), statusBackground) >= 4.5, `${label}: ${type} feedback`)
    }
    const buttonMinimum = preset.primary.solidMinimumContrast || 4.5
    for (const key of ['--primary-solid-bg', '--primary-solid-hover', '--primary-solid-active']) {
      assert.ok(contrast(styles.get('--primary-on-solid'), styles.get(key)) >= buttonMinimum, `${label}: button ${key}`)
    }
    for (const surface of [palette.bg, palette.inputBg, palette.raised]) {
      for (const foreground of [palette.text, palette.editorText, palette.secondaryText, styles.get('--primary-color')]) {
        assert.ok(contrast(foreground, surface) >= 4.5, `${label}: ${foreground} on ${surface}`)
      }
    }
    if (mode === 'dark') {
      assert.equal(palette.editorText, palette.text, `${label}: editor uses the theme foreground`)
      assert.equal(styles.get('--primary-muted-bg'), palette.selected)
      assert.equal(styles.get('--primary-muted-bg-strong'), palette.selectedStrong)
      assert.ok(luminance(palette.selectedStrong) > luminance(palette.btnHover), `${label}: selected layer`)
      assert.notEqual(styles.get('--menu-hover-bg'), styles.get('--menu-bg'), `${label}: dropdown hover distinct from menu bg`)
      assert.notEqual(styles.get('--el-fill-color-light'), styles.get('--el-bg-color-overlay'), `${label}: fill light distinct from overlay`)
      assert.ok(luminance(styles.get('--el-color-primary-light-9')) < 0.35, `${label}: dark primary-light-9 stays dark`)
      for (const foreground of [palette.text, styles.get('--primary-color')]) {
        assert.ok(contrast(foreground, palette.selectedStrong) >= 4.5, `${label}: selected text ${foreground}`)
      }
    }
  }
})

test('light and dark remember separate themes; 清浅 falls back to base CSS', () => {
  theme.setColorMode('dark')
  theme.setPreset('dracula')
  theme.setColorMode('light')
  theme.setPreset('github')
  assert.equal(styles.get('--bg-color'), theme.LIGHT_THEMES.github.neutral.bg)
  theme.setColorMode('dark')
  assert.equal(theme.activePreset.value, 'dracula')
  assert.equal(styles.get('--bg-color'), theme.DARK_THEMES.dracula.neutral.bg)
  theme.setPreset('github') // 深色下选择 GitHub 不影响浅色选择
  theme.setColorMode('light')
  theme.setPreset('paper')
  assert.equal(styles.get('--bg-color'), theme.LIGHT_THEMES.paper.neutral.bg)
  theme.setPreset('light')
  assert.equal(classes.has('dark'), false)
  assert.equal(styles.has('--editor-text-color'), false)
  assert.equal(styles.has('--bg-color'), false)
  assert.equal(styles.has('--status-idle-fg'), false)
  assert.equal(styles.has('--el-fill-color-light'), false)
  assert.equal(styles.has('--el-border-color-hover'), false)
  assert.equal(styles.get('--primary-color'), '#187d43')
  assert.equal(styles.get('--primary-solid-bg'), '#21a158')
  assert.match(styles.get('--primary-muted-bg'), /color-mix/)
  theme.setPreset('dracula') // 浅色列表没有 Dracula，忽略
  assert.equal(theme.activePreset.value, 'light')
})
