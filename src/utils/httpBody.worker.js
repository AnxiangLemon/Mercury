import { buildBodyModel } from './httpBodyModel.js'

self.onmessage = ({ data }) => {
  try {
    self.postMessage(buildBodyModel(data.text, data.format))
  } catch {
    self.postMessage({ error: '正文处理失败，请切换原始视图', lines: [], json: false })
  }
}
