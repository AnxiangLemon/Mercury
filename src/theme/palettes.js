/**
 * 主题预设：浅色与深色各一组，参考 Codex 的主题列表。
 * 每个主题只需给出背景、前景、强调色三个种子色，其余表面层级自动推导并保证可读性。
 */
import { buildPrimaryFromHex, contrast, ensureContrast, mixHex } from './colorUtils'

export const DEFAULT_LIGHT_THEME = 'light'
export const DEFAULT_DARK_THEME = 'ayu'

function surfaceStack(base, fg, accent, dark) {
  const shade = (ratio) => mixHex(base, fg, ratio)
  if (dark) {
    return {
      bg: base,
      surface: shade(0.045),
      raised: shade(0.075),
      hover: shade(0.11),
      border: shade(0.17),
      selected: mixHex(shade(0.085), accent, 0.1),
      selectedStrong: mixHex(shade(0.13), accent, 0.13),
    }
  }
  return {
    bg: base,
    surface: shade(0.035),
    raised: base,
    btnBg: shade(0.06),
    hover: shade(0.09),
    border: shade(0.16),
  }
}

/** 让前景在所有给定表面上都达到最小对比度。 */
function readableOn(color, surfaces, minimum = 4.5) {
  let result = color
  for (let i = 0; i < 2; i++) {
    for (const surface of surfaces) result = ensureContrast(result, surface, minimum)
  }
  return result
}

function buildNeutral({ bg, fg, accent }, dark) {
  const s = surfaceStack(bg, fg, accent, dark)
  const surfaces = [s.bg, s.surface, s.raised]
  // 正文还要在选中层上可读；编辑区与次要文字只需在常规表面上可读。
  const text = readableOn(fg, dark ? [...surfaces, s.selectedStrong] : surfaces)
  // 深色下编辑区与 Codex 一致，直接用主题前景色，不再压暗。
  const editor = dark ? text : readableOn(mixHex(text, bg, 0.12), surfaces)
  const muted = readableOn(mixHex(text, bg, 0.32), surfaces)
  const neutral = {
    swatch: dark ? s.border : s.hover,
    bg: s.bg,
    navBg: s.surface,
    footerBg: s.surface,
    inputBg: s.surface,
    titleBarBg: dark ? s.bg : s.surface,
    border: s.border,
    text,
    secondaryText: muted,
    editorText: editor,
    treeHover: s.hover,
    btnBg: dark ? s.raised : s.btnBg,
    btnHover: s.hover,
    scrollbar: mixHex(bg, fg, 0.35),
    menuBg: s.raised,
    raised: s.raised,
    menuBorder: s.border,
    menuHover: dark ? s.border : s.hover,
    titleBarBorder: s.border,
    titleBarHover: s.hover,
  }
  if (dark) {
    neutral.selected = s.selected
    neutral.selectedStrong = s.selectedStrong
  }
  return neutral
}

function buildAccent({ bg, fg, accent }) {
  // 实心按钮文字在白色与主题底/前景中取对比度最高者，保持强调色原貌。
  const onSolid = ['#ffffff', bg, fg, '#000000']
    .reduce((best, candidate) => (contrast(candidate, accent) > contrast(best, accent) ? candidate : best))
  return { ...buildPrimaryFromHex(accent), solid: accent, light: accent, onSolid, solidMinimumContrast: 3 }
}

function seedTheme(key, label, mode, seed) {
  const dark = mode === 'dark'
  return { key, label, mode, seed, primary: buildAccent(seed), neutral: buildNeutral(seed, dark) }
}

const light = (key, label, bg, fg, accent) => seedTheme(key, label, 'light', { bg, fg, accent })
const dark = (key, label, bg, fg, accent) => seedTheme(key, label, 'dark', { bg, fg, accent })

/** 清浅：沿用 style.css 的原有浅色变量，这里仅提供预览与对比度校验用的表面色。 */
const CLEAR_LIGHT = {
  key: 'light',
  label: '清浅',
  mode: 'light',
  usesBaseCss: true,
  primary: {
    ...buildPrimaryFromHex('#21a158'), solid: '#21a158', light: '#187d43', onSolid: '#ffffff', solidMinimumContrast: 3,
  },
  neutral: {
    swatch: '#a8b4c0', bg: '#f5f7fa', navBg: '#eef2f6', footerBg: '#eef2f6', inputBg: '#eef2f6', titleBarBg: '#eef2f6',
    border: '#c8d0da', text: '#1e293b', secondaryText: '#475569', editorText: '#334155', treeHover: '#d8dee6',
    btnBg: '#e4e9ef', btnHover: '#d8dee6', scrollbar: '#a8b4c0', menuBg: '#f5f7fa', raised: '#f5f7fa',
    menuBorder: '#c8d0da', menuHover: '#c8d0da', titleBarBorder: '#c8d0da', titleBarHover: '#d8dee6',
  },
}

const PAPER_LIGHT = {
  key: 'paper',
  label: '米白',
  mode: 'light',
  primary: { ...buildPrimaryFromHex('#bdaa91'), solid: '#78634c', light: '#78634c', onSolid: '#ffffff' },
  neutral: {
    swatch: '#b4ada1', bg: '#f4f1ea', navBg: '#ece8df', footerBg: '#ece8df', inputBg: '#ece8df', titleBarBg: '#ece8df',
    border: '#d4cec2', text: '#49453e', secondaryText: '#686157', editorText: '#575147', treeHover: '#dfd9cd',
    btnBg: '#e5e0d5', btnHover: '#dfd9cd', scrollbar: '#b4ada1', menuBg: '#f7f4ed', raised: '#f7f4ed',
    menuBorder: '#d4cec2', menuHover: '#dfd9cd', titleBarBorder: '#d4cec2', titleBarHover: '#dfd9cd',
  },
}

export const LIGHT_THEME_LIST = [
  CLEAR_LIGHT,
  PAPER_LIGHT,
  light('absolutely', 'Absolutely', '#faf9f5', '#3d3929', '#c96442'),
  light('catppuccin', 'Catppuccin', '#eff1f5', '#4c4f69', '#8839ef'),
  light('everforest', 'Everforest', '#fdf6e3', '#5c6a72', '#8da101'),
  light('github', 'GitHub', '#ffffff', '#1f2328', '#0969da'),
  light('gruvbox', 'Gruvbox', '#fbf1c7', '#3c3836', '#427b58'),
  light('linear', 'Linear', '#fcfcfd', '#1b1b1f', '#5e6ad2'),
  light('notion', 'Notion', '#ffffff', '#37352f', '#2383e2'),
  light('one', 'One', '#fafafa', '#383a42', '#4078f2'),
  light('proof', 'Proof', '#f7f6f2', '#2f3a33', '#3f7a55'),
  light('raycast', 'Raycast', '#ffffff', '#111111', '#ff6363'),
  light('rosePine', 'Rose Pine', '#faf4ed', '#575279', '#d7827e'),
  light('solarized', 'Solarized', '#fdf6e3', '#586e75', '#b58900'),
  light('vercel', 'Vercel', '#ffffff', '#171717', '#0070f3'),
  light('vscodePlus', 'VS Code Plus', '#ffffff', '#3b3b3b', '#005fb8'),
  light('xcode', 'Xcode', '#ffffff', '#262626', '#3e4bd8'),
]

export const DARK_THEME_LIST = [
  dark('absolutely', 'Absolutely', '#262624', '#e8e6dc', '#d97757'),
  dark('ayu', 'Ayu', '#10141c', '#bfbdb6', '#e6b450'),
  dark('catppuccin', 'Catppuccin', '#1e1e2e', '#cdd6f4', '#cba6f7'),
  dark('dracula', 'Dracula', '#282a36', '#f8f8f2', '#ff79c6'),
  dark('everforest', 'Everforest', '#2d353b', '#d3c6aa', '#a7c080'),
  dark('github', 'GitHub', '#0d1117', '#e6edf3', '#4493f8'),
  dark('gruvbox', 'Gruvbox', '#282828', '#ebdbb2', '#8ec07c'),
  dark('linear', 'Linear', '#0f0f11', '#e3e4e6', '#5e6ad2'),
  dark('lobster', 'Lobster', '#0f1626', '#e2e6ee', '#f05252'),
  dark('material', 'Material', '#263238', '#eeffff', '#80cbc4'),
  dark('matrix', 'Matrix', '#000000', '#b6f5b6', '#00ff41'),
  dark('monokai', 'Monokai', '#272822', '#f8f8f2', '#e6db74'),
  dark('nightOwl', 'Night Owl', '#011627', '#d6deeb', '#7fdbca'),
  dark('nord', 'Nord', '#2e3440', '#eceff4', '#88c0d0'),
  dark('notion', 'Notion', '#191919', '#e3e2e0', '#2383e2'),
  dark('og', 'OG', '#212121', '#ececec', '#10a37f'),
  dark('one', 'One', '#282c34', '#abb2bf', '#61afef'),
  dark('oscurange', 'Oscurange', '#0f0f0f', '#e6e6e6', '#f9b98c'),
  dark('raycast', 'Raycast', '#161616', '#e6e6e6', '#ff6363'),
  dark('rosePine', 'Rose Pine', '#191724', '#e0def4', '#ebbcba'),
  dark('sentry', 'Sentry', '#1d1127', '#ebe6ef', '#7553ff'),
  dark('solarized', 'Solarized', '#002b36', '#93a1a1', '#dc322f'),
  dark('temple', 'Temple', '#0e140d', '#dfe8d5', '#d4f53c'),
  dark('tokyoNight', 'Tokyo Night', '#1a1b26', '#c0caf5', '#7aa2f7'),
  dark('vercel', 'Vercel', '#000000', '#ededed', '#0070f3'),
  dark('vscodePlus', 'VS Code Plus', '#1f1f1f', '#cccccc', '#0078d4'),
  dark('xcode', 'Xcode', '#1f1f24', '#dfdfe0', '#5482ff'),
]

const toMap = (list) => Object.fromEntries(list.map((theme) => [theme.key, theme]))
export const LIGHT_THEMES = toMap(LIGHT_THEME_LIST)
export const DARK_THEMES = toMap(DARK_THEME_LIST)
