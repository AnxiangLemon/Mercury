import manifest from '../src-tauri/tauri.conf.json' with { type: 'json' }

// 同一份桌面元数据供界面、导出和无 Vite 环境的测试使用。
export const APP_NAME = manifest.productName
export const APP_VERSION = manifest.version
