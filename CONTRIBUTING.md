# 开发与贡献

Mercury 主要面向 Windows x64。维护时间有限，欢迎提交可独立验证的小改动。涉及工作区格式、外部依赖或需要新权限的功能，建议先在 [Issues](https://github.com/AnxiangLemon/Mercury/issues) 说明使用场景和兼容方案。安全问题请按[安全说明](SECURITY.md)反馈。

## 从源码运行

准备 Visual Studio 的“使用 C++ 的桌面开发”工作负载、Windows SDK、WebView2 Runtime、Rust MSVC 工具链和 Node.js。本项目验证使用 Rust 1.96.0、Node.js 22.15.0、npm 10.9.2。Protobuf 使用 `protox`，无需另装 `protoc`。

在包含 `Cargo.toml` 和 `package.json` 的目录中用 PowerShell 执行以下命令。首次安装依赖或下载 NSIS 工具需要网络，或预先准备本地缓存。

```powershell
npm ci
npm run desktop
```

Tauri 会自动启动 Vite，默认地址为 `127.0.0.1:1420`。若端口被占用，先退出之前的开发进程。单独运行 `npm run dev` 只提供前端，浏览器无法调用桌面服务。

调试时请先退出已打开的 Mercury，避免单实例机制唤起原窗口。可在当前 PowerShell 会话里临时指定新目录，隔离日常数据。

```powershell
$run = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString())
$env:MERCURY_RUST_DATA_DIR = Join-Path $run 'data'
$env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $run 'webview'
npm run desktop
```

关闭这个终端后环境变量随之失效，测试目录会保留。更多细节见[数据与扩展](docs/数据与扩展.md)。

## 从哪里开始读代码

| 位置 | 负责的内容 |
| --- | --- |
| [src/main.js](src/main.js)、[src/App.vue](src/App.vue) | 应用启动、窗口布局和页面切换。模块名称及顺序在 [constants.js](src/constants.js) |
| [src/components](src/components)、[src/composables](src/composables)、[src/utils](src/utils) | Vue 组件、页面状态与操作、可单测的数据处理逻辑 |
| [src/desktop](src/desktop)、[src-tauri/src/main.rs](src-tauri/src/main.rs) | 前端命令与事件、Tauri 分派、应用生命周期 |
| [src-tauri/src](src-tauri/src) | 存储目录、文件对话框、离线诊断、分析方案及扩展 |
| [crates](crates) | `core` 共享上下文，`store` 数据持久化，`client` 请求，`capture` 会话与网卡，`codec` 格式转换，`crypto` 密码库适配，`proto` 消息解析，`mcp` 本机服务 |
| [public](public)、[src-tauri/icons](src-tauri/icons) | 启动资源和应用图标 |
| [tests](tests)、各 crate 的 `tests/` 和 `#[cfg(test)]` | 前端回归、Rust 集成测试和单元测试 |
| [scripts](scripts)、[examples](examples) | 源码清单、打包、桌面回归，以及独立扩展示例 |
| [docs](docs) | 说明、截图及合成样例。两个 [samples](docs/samples) 文件在编译时直接嵌入，请勿替换为个人记录 |

例如，追踪一次“打开诊断文件”操作，可以从 [Diagnostics.vue](src/components/diagnostics/Diagnostics.vue) 找到 `SelectHarFile`，再沿 [api.js](src/desktop/api.js) 找到 [files.rs](src-tauri/src/files.rs) 和 [har.rs](src-tauri/src/har.rs)。增加命令时同步更新两端，Rust 的 `frontend_commands_and_rust_handlers_match` 测试会检查名称是否一致。

## 检查改动

| 命令 | 检查范围 |
| --- | --- |
| `npm run check` | 项目清单、前端生产构建、Vue 类型、Node 测试、Rust 工作区测试 |
| `npm run lint:rust` | Rustfmt 与所有目标的 Clippy，需要安装 `rustfmt` 和 `clippy` 组件 |
| `npm run test:ui` | 单独运行 Node 测试。也可运行 `node --test tests/diagnostics.test.mjs` |
| `cargo test --locked -p mercury-store` | 单独检查一个 Rust 包 |
| `npm run test:desktop` | 先执行 `npm run release` 并退出其它实例。脚本构建示例扩展，在真实 WebView2 窗口使用合成数据和本机回环服务，结果写入 `.test-output/` |

在新目录里先运行 `npm run build` 再单独运行 `npm run typecheck`。Vite 插件生成 `src/auto-imports.d.ts` 和 `src/components.d.ts`，这两个文件不提交。请保留根目录的两份锁文件。更改存储格式时，至少用一份合成的旧版样例测试读取、保存、再读取，以及损坏输入能否保留原件。

## 本地构建与打包

| 命令 | 输出 |
| --- | --- |
| `npm run release` | `target/release/Mercury.exe` |
| `npm run installer` | `target/release/bundle/nsis/` 下的 Windows 安装包 |
| `npm run export:source` | `artifacts/source/` 下的源码 ZIP 与 SHA256SUMS.txt，无需预先编译桌面程序 |
| `npm run package:win` | `artifacts/` 下的程序、安装包、便携 ZIP、源码 ZIP 和 SHA256SUMS.txt |

打包命令在本机运行，不上传文件。Windows PowerShell 和 .NET 负责编写 ZIP，再逐项核对路径和 SHA-256。在 Git 仓库中，源码包只收录[文件清单](scripts/source-files.mjs)允许且已跟踪的路径，内容取自当前磁盘，包含这些文件尚未提交的修改。请先审阅并暂存新增的源码。解压版没有 Git 索引，只按文件清单筛选，请勿在源码目录中混放私人文件。

新增资源时同步检查清单。验证源码包时，在新目录解压后重新运行 `npm ci` 和 `npm run check`。

提交前查看 `git status --short` 和实际差异。请在 PR 中写清问题、复现步骤、预期结果和已跑过的检查。不要附上个人配置、真实请求、调试日志或完整工作区。打包应用前另请检查[可选驱动](drv/README.md)和[第三方组件](docs/第三方组件.md)。
