export const MAX_ANALYSIS_STEPS = 20

// Use the gap before the first midpoint below the pointer, including the two ends.
export function analysisDropSlot(rows, y) {
  let slot = 0
  for (const row of rows) {
    const { top, height } = row.getBoundingClientRect()
    if (y < top + height / 2) break
    slot++
  }
  return slot
}

// Slots refer to the list before removal. Keep the original step and its params intact.
export function placeAnalysisStep(steps, slot, { from = -1, step = null }) {
  if (!Number.isInteger(slot) || slot < 0 || slot > steps.length) return steps
  const next = steps.slice()
  if (from === -1) {
    if (!step || steps.length >= MAX_ANALYSIS_STEPS) return steps
  } else {
    if (!Number.isInteger(from) || from < 0 || from >= steps.length) return steps
    if (from < slot) slot--
    if (from === slot) return steps
    step = next.splice(from, 1)[0]
  }
  next.splice(slot, 0, step)
  return next
}
