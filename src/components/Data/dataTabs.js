const DATA_DIR = 'data'

const CN_TAB_LABELS = ['壹', '贰', '叁', '肆', '伍', '陆', '柒', '捌', '玖', '拾']

const EN_TAB_LABELS = [
  'One',
  'Two',
  'Three',
  'Four',
  'Five',
  'Six',
  'Seven',
  'Eight',
  'Nine',
  'Ten',
]

export const DATA_TABS = [
  ...CN_TAB_LABELS.map((label, index) => {
    const key = String(index + 1)
    return {
      key,
      label,
      fileName: `${DATA_DIR}/InputData_${key}`,
    }
  }),
  ...EN_TAB_LABELS.map((label, index) => {
    const key = String(index + 11)
    return {
      key,
      label,
      fileName: `${DATA_DIR}/InputData_${key}`,
    }
  }),
]
