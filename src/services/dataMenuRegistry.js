/** @typedef {'replace' | 'status' | 'inspect' | 'decompress' | 'tree' | 'proto' | 'clear'} MenuResult */

/**
 * @typedef {{
 *   id: string,
 *   label: string,
 *   result: MenuResult,
 *   requireSelection?: boolean,
 *   successMessage?: string,
 *   group?: 'compress' | 'hex' | 'text' | 'varint',
 *   extensionID?: string,
 *   actionID?: string,
 *   options?: Record<string, string>,
 * }} DataMenuItem
 */
/** @type {Record<string, DataMenuItem>} */
export const DATA_MENU_ITEMS = {
  unpb: {
    id: 'unpb',
    label: 'UnPB',
    result: 'tree',
    requireSelection: true,
  },
  editProto: {
    id: 'editProto',
    label: 'Edit PB',
    result: 'proto',
  },
  hexInterpret: {
    id: 'hexInterpret',
    label: 'Interpret',
    result: 'inspect',
  },
  hexChecksums: {
    id: 'hexChecksums',
    label: 'Checksum',
    result: 'inspect',
  },
  toOneLine: {
    id: 'toOneLine',
    label: 'Flatten',
    result: 'replace',
    group: 'hex',
    successMessage: 'Flatten OK',
  },
  hexFormat: {
    id: 'hexFormat',
    label: 'Format',
    result: 'replace',
    group: 'hex',
    successMessage: 'Format OK',
  },
  escapedToHex: {
    id: 'escapedToHex',
    label: 'Esc → Hex',
    result: 'replace',
    group: 'hex',
    successMessage: 'Esc → Hex OK',
  },
  hexToEscaped: {
    id: 'hexToEscaped',
    label: 'Hex → Esc',
    result: 'replace',
    group: 'hex',
    successMessage: 'Hex → Esc OK',
  },
  /** Hex → UTF-8 文本并写回编辑区（与 Charsets 不同：后者仅对照查看） */
  hex2str: {
    id: 'hex2str',
    label: 'UTF-8',
    result: 'replace',
    group: 'text',
    successMessage: 'UTF-8 OK',
  },
  /** 多字符集对照解码（弹窗，不改写编辑区） */
  hexDecodeText: {
    id: 'hexDecodeText',
    label: 'Charsets',
    result: 'inspect',
    group: 'text',
    successMessage: 'Charsets OK',
  },
  varintDecode: {
    id: 'varintDecode',
    label: 'Decode',
    result: 'replace',
    group: 'varint',
    successMessage: 'Varint Decode OK',
  },
  varintEncode: {
    id: 'varintEncode',
    label: 'Encode',
    result: 'replace',
    group: 'varint',
    successMessage: 'Varint Encode OK',
  },
  tryDecompress: {
    id: 'tryDecompress',
    label: 'Inflate',
    result: 'decompress',
    group: 'compress',
    successMessage: 'Inflate OK',
  },
  compress: {
    id: 'compress',
    label: 'Deflate',
    result: 'replace',
    group: 'compress',
    successMessage: 'Deflate OK',
  },
  clear: {
    id: 'clear',
    label: 'Clear',
    result: 'clear',
    requireSelection: false,
    successMessage: 'Cleared',
  },
}

const HEX_ITEM_ORDER = ['toOneLine', 'hexFormat', 'escapedToHex', 'hexToEscaped']
const TEXT_ITEM_ORDER = ['hex2str', 'hexDecodeText']
const VARINT_ITEM_ORDER = ['varintDecode', 'varintEncode']
const COMPRESS_ITEM_ORDER = ['tryDecompress', 'compress']

/**
 * 菜单骨架：解析 → 分析 → 变换子菜单 → 清空
 * @type {Array<{ divider: true } | { item: string } | { hex: true } | { text: true } | { varint: true } | { extensions: true } | { compress: true }>}
 */
const DATA_MENU_LAYOUT = [
  { item: 'unpb' },
  { item: 'editProto' },
  { divider: true },
  { item: 'hexInterpret' },
  { item: 'hexChecksums' },
  { divider: true },
  { hex: true },
  { text: true },
  { varint: true },
  { compress: true },
  { extensions: true },
  { divider: true },
  { item: 'clear' },
]

function itemNeedsSelection(item) {
  return item.requireSelection !== false
}

function toMenuRow(item, hasSelection) {
  return {
    label: item.label,
    action: item.id,
    disabled: itemNeedsSelection(item) && !hasSelection,
  }
}

/**
 * @param {import('../desktop/types').LocalExtension} extension
 * @param {import('../desktop/types').LocalExtensionDataAction} action
 * @returns {DataMenuItem}
 */
function extensionMenuItem(extension, action) {
  return {
    id: `extension:${extension.id}:${action.id}`,
    label: action.label,
    result: 'replace',
    requireSelection: true,
    extensionID: extension.id,
    actionID: action.action,
    options: action.options ?? {},
    successMessage: action.successMessage,
  }
}

function pushSubmenu(rows, label, items, hasSelection) {
  if (!items.length) return
  const children = items.map((item) => toMenuRow(item, hasSelection))
  rows.push({
    label,
    children,
    disabled: children.every((c) => c.disabled),
  })
}

function collapseDividers(rows) {
  const out = []
  for (const row of rows) {
    if (row.divider) {
      if (!out.length || out[out.length - 1].divider) continue
      out.push(row)
      continue
    }
    out.push(row)
  }
  while (out.length && out[out.length - 1].divider) out.pop()
  return out
}

/**
 * @param {Array} [extensions]
 * @param {boolean} [hasSelection=true]
 */
export function buildDataContextMenu(extensions = [], hasSelection = true) {
  const rows = []

  for (const entry of DATA_MENU_LAYOUT) {
    if ('divider' in entry) {
      rows.push({ divider: true })
      continue
    }

    if ('hex' in entry) {
      pushSubmenu(rows, 'Hex', HEX_ITEM_ORDER.map((id) => DATA_MENU_ITEMS[id]), hasSelection)
      continue
    }

    if ('text' in entry) {
      pushSubmenu(rows, 'Text', TEXT_ITEM_ORDER.map((id) => DATA_MENU_ITEMS[id]), hasSelection)
      continue
    }

    if ('varint' in entry) {
      pushSubmenu(rows, 'Varint', VARINT_ITEM_ORDER.map((id) => DATA_MENU_ITEMS[id]), hasSelection)
      continue
    }

    if ('compress' in entry) {
      pushSubmenu(rows, 'Zip', COMPRESS_ITEM_ORDER.map((id) => DATA_MENU_ITEMS[id]), hasSelection)
      continue
    }

    if ('extensions' in entry) {
      for (const extension of extensions) {
        const items = (extension.dataActions ?? []).map((action) => extensionMenuItem(extension, action))
        pushSubmenu(rows, extension.label, items, hasSelection)
      }
      continue
    }

    const item = DATA_MENU_ITEMS[entry.item]
    if (item) rows.push(toMenuRow(item, hasSelection))
  }

  return collapseDividers(rows)
}

/** @param {string} action */
export function getDataMenuItem(action, extensions = []) {
  if (typeof action !== 'string') return null
  if (Object.hasOwn(DATA_MENU_ITEMS, action)) return DATA_MENU_ITEMS[action]
  const [kind, extensionID, actionID, trailing] = action.split(':')
  if (kind !== 'extension' || trailing !== undefined) return null
  const extension = extensions.find(({ id }) => id === extensionID)
  const dataAction = extension?.dataActions?.find(({ id }) => id === actionID)
  return dataAction ? extensionMenuItem(extension, dataAction) : null
}
