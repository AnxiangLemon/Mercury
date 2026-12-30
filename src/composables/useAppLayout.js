import { COMPONENTS } from '@/constants'
import { getPrefSection, patchPrefSection } from '@/utils/preferencesStore'

const VALID_COMPONENTS = new Set(Object.values(COMPONENTS))

/** 旧版导航 key → 新 key */
const LEGACY_COMPONENT_MAP = {
  Crypt: COMPONENTS.CODEC,
  AI: COMPONENTS.NOTE, // AI 已拆到独立项目 HonorAi
}

export function loadActiveComponent() {
  let stored = getPrefSection('layout')?.activeComponent
  if (stored && LEGACY_COMPONENT_MAP[stored]) {
    stored = LEGACY_COMPONENT_MAP[stored]
    patchPrefSection('layout', { activeComponent: stored })
  }
  if (stored && VALID_COMPONENTS.has(stored)) {
    return stored
  }
  return COMPONENTS.NOTE
}

export function saveActiveComponent(componentKey) {
  if (VALID_COMPONENTS.has(componentKey)) {
    patchPrefSection('layout', { activeComponent: componentKey })
  }
}

export function loadDataActiveTab(validKeys) {
  const stored = getPrefSection('layout')?.dataActiveTab
  if (stored && validKeys.includes(stored)) {
    return stored
  }
  return '1'
}

export function saveDataActiveTab(tabKey) {
  patchPrefSection('layout', { dataActiveTab: tabKey })
}
