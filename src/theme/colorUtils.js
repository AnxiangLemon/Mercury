/** 将任意 #RGB / #RRGGBB 规范为 #rrggbb */
export function normalizeHex(hex) {
  if (!hex || typeof hex !== 'string') return null
  let h = hex.trim().replace(/^#/, '')
  if (/^[0-9a-fA-F]{3}$/.test(h)) {
    h = h
      .split('')
      .map((c) => c + c)
      .join('')
  }
  if (!/^[0-9a-fA-F]{6}$/.test(h)) return null
  return `#${h.toLowerCase()}`
}

function hexToRgb(hex) {
  const normalized = normalizeHex(hex) || hex
  if (!normalized || normalized.length !== 7) return { r: 0, g: 0, b: 0 }
  const n = parseInt(normalized.slice(1), 16)
  return { r: (n >> 16) & 255, g: (n >> 8) & 255, b: n & 255 }
}

export function hexToRgba(hex, alpha) {
  const { r, g, b } = hexToRgb(hex)
  return `rgba(${r}, ${g}, ${b}, ${alpha})`
}

function rgbToHex(r, g, b) {
  const clamp = (v) => Math.max(0, Math.min(255, Math.round(v)))
  return `#${[clamp(r), clamp(g), clamp(b)]
    .map((v) => v.toString(16).padStart(2, '0'))
    .join('')}`
}

function linearChannel(value) {
  const channel = value / 255
  return channel <= 0.04045
    ? channel / 12.92
    : ((channel + 0.055) / 1.055) ** 2.4
}

/** WCAG 相对亮度。 */
function relativeLuminance(hex) {
  const { r, g, b } = hexToRgb(hex)
  return (
    0.2126 * linearChannel(r) +
    0.7152 * linearChannel(g) +
    0.0722 * linearChannel(b)
  )
}

/** 两个不透明颜色之间的 WCAG 对比度。 */
function contrastRatio(foreground, background) {
  const a = relativeLuminance(foreground)
  const b = relativeLuminance(background)
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05)
}

/** 返回在背景上对比度更高的深/浅前景色。 */
function readableForeground(background, light = '#ffffff', dark = '#0f172a') {
  return contrastRatio(light, background) >= contrastRatio(dark, background) ? light : dark
}

/** 按比例混合两个颜色，ratio=0 为 a，ratio=1 为 b。 */
export function mixHex(a, b, ratio) {
  const mixed = mixRgb(hexToRgb(a), hexToRgb(b), ratio)
  return rgbToHex(mixed.r, mixed.g, mixed.b)
}

export function luminance(hex) {
  return relativeLuminance(hex)
}

export function contrast(a, b) {
  return contrastRatio(a, b)
}

/** 将品牌色向黑/白轻微收敛，直到达到指定对比度。 */
export function ensureContrast(foreground, background, minimum = 3) {
  const normalized = normalizeHex(foreground)
  const bg = normalizeHex(background)
  if (!normalized || !bg || contrastRatio(normalized, bg) >= minimum) return normalized || foreground

  const source = hexToRgb(normalized)
  const target = relativeLuminance(bg) > 0.45
    ? { r: 0, g: 0, b: 0 }
    : { r: 255, g: 255, b: 255 }

  for (let ratio = 0.08; ratio <= 0.72; ratio += 0.04) {
    const mixed = mixRgb(source, target, ratio)
    const candidate = rgbToHex(mixed.r, mixed.g, mixed.b)
    if (contrastRatio(candidate, bg) >= minimum) return candidate
  }
  return readableForeground(bg)
}

function mixRgb(a, b, ratio) {
  return {
    r: a.r + (b.r - a.r) * ratio,
    g: a.g + (b.g - a.g) * ratio,
    b: a.b + (b.b - a.b) * ratio,
  }
}

/** Element Plus 主色阶：浅色向白混色，深色向暗底色混色（与 EP dark/css-vars 一致） */
export function buildElementPlusPrimaryScale(mainHex, darkSurfaceHex = null) {
  const main = normalizeHex(mainHex)
  if (!main) return null
  const base = hexToRgb(main)
  const white = { r: 255, g: 255, b: 255 }
  const black = { r: 0, g: 0, b: 0 }
  const surface = darkSurfaceHex ? hexToRgb(normalizeHex(darkSurfaceHex) || '#141414') : null
  const tintTarget = surface || white
  const tint = (ratio) => {
    const c = mixRgb(base, tintTarget, ratio)
    return rgbToHex(c.r, c.g, c.b)
  }
  const active = mixRgb(base, surface ? white : black, 0.2)
  return {
    main,
    light3: tint(0.3),
    light5: tint(0.5),
    light7: tint(0.7),
    light8: tint(0.8),
    light9: tint(0.9),
    dark2: rgbToHex(active.r, active.g, active.b),
  }
}

/** 由自定义 hex 生成 Primary 色板（悬停略亮、选区半透明） */
export function buildPrimaryFromHex(hex) {
  const main = normalizeHex(hex)
  if (!main) return null
  const base = hexToRgb(main)
  const hover = mixRgb(base, { r: 255, g: 255, b: 255 }, 0.28)
  return {
    main,
    hover: rgbToHex(hover.r, hover.g, hover.b),
    selection: `rgba(${base.r}, ${base.g}, ${base.b}, 0.28)`,
    label: '自定义',
  }
}
