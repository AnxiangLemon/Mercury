import { h } from 'vue'
import { ElMessageBox, ElButton } from 'element-plus'

const CONFIRM_CLASS = 'mercury-message-box'

/**
 * 居中确认框（Tauri 下修正 Element Plus 默认偏上的问题）
 */
export function confirmDialog(message, title, options = {}) {
  const { customClass: extraClass = '', ...rest } = options
  return ElMessageBox.confirm(message, title, {
    appendTo: document.body,
    confirmButtonText: '确定',
    cancelButtonText: '取消',
    confirmButtonType: 'primary',
    ...rest,
    customClass: `${CONFIRM_CLASS}${extraClass ? ` ${extraClass}` : ''}`,
  })
}

/** 删除类确认：危险按钮 + 警告图标 */
export function confirmDelete(message, title, options = {}) {
  return confirmDialog(message, title, {
    type: 'warning',
    confirmButtonType: 'danger',
    confirmButtonText: '删除',
    ...options,
  })
}

/** 输入框对话框（与确认框共用主题样式） */
export function promptDialog(message, title, options = {}) {
  const { customClass: extraClass = '', ...rest } = options
  return ElMessageBox.prompt(message, title, {
    appendTo: document.body,
    confirmButtonText: '确定',
    cancelButtonText: '取消',
    confirmButtonType: 'primary',
    ...rest,
    customClass: `${CONFIRM_CLASS}${extraClass ? ` ${extraClass}` : ''}`,
  })
}

/**
 * 开始新捕获前的未保存确认（三按钮：导出并开始 / 继续不保存 / 取消）。
 * @returns {Promise<'save'|'discard'|null>}
 */
export function confirmUnsavedCapture(message, title = '未保存的数据包') {
  const body =
    message ||
    '开始新捕获前，是否先导出已捕获的数据包？\n若不保存，已有数据将被清空，避免与新捕获混淆。'

  return new Promise((resolve) => {
    let settled = false
    const finish = (value) => {
      if (settled) return
      settled = true
      resolve(value)
      try {
        ElMessageBox.close()
      } catch {
        /* ignore */
      }
    }

    ElMessageBox({
      title,
      type: 'warning',
      appendTo: document.body,
      showConfirmButton: false,
      showCancelButton: false,
      showClose: true,
      closeOnClickModal: false,
      closeOnPressEscape: true,
      customClass: `${CONFIRM_CLASS} unsaved-capture-box`,
      message: h('div', { class: 'unsaved-capture-body' }, [
        h(
          'p',
          {
            class: 'unsaved-capture-text',
            style: 'white-space: pre-wrap; margin: 0 0 16px; line-height: 1.55;',
          },
          body,
        ),
        h(
          'div',
          {
            class: 'unsaved-capture-actions',
            style: 'display: flex; gap: 8px; justify-content: flex-end; flex-wrap: wrap;',
          },
          [
            h(
              ElButton,
              { type: 'primary', onClick: () => finish('save') },
              { default: () => '导出并开始' },
            ),
            h(
              ElButton,
              { onClick: () => finish('discard') },
              { default: () => '继续，不保存' },
            ),
            h(
              ElButton,
              { onClick: () => finish(null) },
              { default: () => '取消' },
            ),
          ],
        ),
      ]),
      beforeClose: (action, _instance, done) => {
        if (!settled && (action === 'close' || action === 'cancel')) {
          settled = true
          resolve(null)
        }
        done()
      },
    }).catch(() => {
      if (!settled) {
        settled = true
        resolve(null)
      }
    })
  })
}

