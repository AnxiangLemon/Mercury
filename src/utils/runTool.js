import { Browser } from '../desktop/runtime.js'
import * as Native from '../desktop/api.js'
import { recordRecent } from '@/composables/useToolRecents'
import { toastError } from '@/utils/notification'

/** 打开工具箱里的程序或网址，并记入最近使用 */
export async function runTool(tool, groupName) {
  if (groupName) recordRecent(groupName, tool.label)
  try {
    if (tool.isLink) await Browser.OpenURL(tool.path)
    else await Native.OpenApp(tool.path)
  } catch (err) {
    toastError(err?.message || String(err))
  }
}
