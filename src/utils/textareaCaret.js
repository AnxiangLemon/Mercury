function lineHeightOf(ta) {
  const style = window.getComputedStyle(ta)
  const lh = parseFloat(style.lineHeight)
  if (Number.isFinite(lh) && lh > 4) return lh
  const fs = parseFloat(style.fontSize) || 14
  return fs * 1.5
}

/**
 * Copy layout-affecting styles onto a probe textarea so soft-wrap matches the original.
 * Uses clientWidth (excludes scrollbar) so wrap width stays accurate.
 */
function styleProbeTextarea(probe, ta) {
  const style = window.getComputedStyle(ta)
  const borderL = parseFloat(style.borderLeftWidth) || 0
  const borderR = parseFloat(style.borderRightWidth) || 0

  probe.wrap = ta.wrap || 'soft'
  Object.assign(probe.style, {
    position: 'absolute',
    visibility: 'hidden',
    top: '0',
    left: '-9999px',
    height: '0',
    minHeight: '0',
    maxHeight: 'none',
    overflow: 'hidden',
    overflowX: 'hidden',
    overflowY: 'hidden',
    margin: '0',
    boxSizing: 'border-box',
    // Match content wrap width: clientWidth + borders (scrollbar excluded).
    width: `${ta.clientWidth + borderL + borderR}px`,
    padding: style.padding,
    border: style.border,
    font: style.font,
    fontFamily: style.fontFamily,
    fontSize: style.fontSize,
    fontWeight: style.fontWeight,
    fontStyle: style.fontStyle,
    fontVariant: style.fontVariant,
    fontStretch: style.fontStretch,
    lineHeight: style.lineHeight,
    letterSpacing: style.letterSpacing,
    wordSpacing: style.wordSpacing,
    textAlign: style.textAlign,
    textIndent: style.textIndent,
    textTransform: style.textTransform,
    whiteSpace: style.whiteSpace,
    wordBreak: style.wordBreak,
    overflowWrap: style.overflowWrap,
    wordWrap: style.wordWrap,
    tabSize: style.tabSize,
    direction: style.direction,
  })
}

/**
 * Y offset (content pixels to bottom of caret line) for character `index`.
 * Probe textarea shares the same wrap engine as the real control.
 */
function measureTextareaCaretTop(ta, index) {
  if (!ta) return 0
  const value = ta.value ?? ''
  const pos = Math.max(0, Math.min(index ?? 0, value.length))

  const probe = document.createElement('textarea')
  styleProbeTextarea(probe, ta)
  probe.value = value.slice(0, pos)
  document.body.appendChild(probe)
  const top = probe.scrollHeight
  document.body.removeChild(probe)
  return top
}

function focusTextareaNoScroll(ta) {
  try {
    ta.focus({ preventScroll: true })
  } catch {
    ta.focus()
  }
}

function applySelectionAndScroll(ta, start, end, scrollTop) {
  focusTextareaNoScroll(ta)
  try {
    ta.setSelectionRange(start, end)
  } catch {
    /* ignore */
  }
  ta.scrollTop = scrollTop
}

/**
 * Focus, select range, and scroll match into view.
 * Work is deferred: synchronous focus/scroll inside find-input keydown is often
 * ignored or reverted (focus stays in the find box, scroll snaps back).
 */
export function selectTextareaRange(ta, start, end) {
  if (!ta) return
  const a = Math.max(0, Math.min(start, end))
  const b = Math.max(a, Math.max(start, end))

  const caretBottom = measureTextareaCaretTop(ta, a)
  const margin = 3 * lineHeightOf(ta)
  const maxScroll = Math.max(0, ta.scrollHeight - ta.clientHeight)
  const target = Math.max(0, Math.min(caretBottom - margin, maxScroll))

  const run = () => applySelectionAndScroll(ta, a, b, target)

  // After current keydown/focus bookkeeping (critical for WebView2).
  setTimeout(() => {
    run()
    requestAnimationFrame(() => {
      run()
      requestAnimationFrame(run)
    })
  }, 0)
}
