# Mercury

Mercury 是一款面向 **Windows x64** 的本地开发工具箱。你可以在同一个窗口里发送请求、比较两次调用的耗时、拆解嵌套编码的二进制数据，并把处理步骤保存下来复用。

[功能与限制](docs/功能对照.md) · [诊断示例](docs/抓包与诊断清单.md) · [数据与扩展](docs/数据与扩展.md) · [开发指南](CONTRIBUTING.md) · [安全与隐私](SECURITY.md)

![Mercury 中的请求耗时对比。等待增加 853 毫秒，接收减少 113 毫秒，总耗时增加 740 毫秒。](docs/media/mercury.gif)

## 从源码启动

准备 Windows x64、WebView2 Runtime、Visual Studio 的 C++ 桌面开发工具与 Windows SDK、Rust MSVC 工具链、Node.js 和 npm。已验证的环境为 Rust 1.96.0、Node.js 22.15.0 和 npm 10.9.2。

下载源码并解压，或克隆 [GitHub 仓库](https://github.com/AnxiangLemon/Mercury)。在含有 `package.json` 和 `Cargo.toml` 的根目录运行以下命令。

```powershell
npm ci
npm run desktop
```

这会启动 Vite 和 Tauri 桌面窗口。首次安装依赖和编译 Rust 需要一些时间。要生成可独立启动的程序，退出开发窗口后运行 `npm run release`，输出为 `target\release\Mercury.exe`。安装包、便携版和测试命令见[开发指南](CONTRIBUTING.md)。

## 试试两个内置示例

首次启动进入 **Note**。按 `Ctrl+K` 可以搜索页面和命令。下面两个例子使用合成数据，无需连接外部服务、安装驱动或修改系统代理。

**同一个接口，为什么慢了 740 毫秒？**

1. 按 `Ctrl+K` 搜索“诊断”，打开 **Diagnostics → 如何记录 → 用 HAR 示例试试**，查看[请求列表](docs/screenshots/diagnostics/archive.png)。
2. 搜索 `GET report`，先勾选状态码 200 的记录，再勾选 503 的记录，点击 **对比两条**。
3. 两次总耗时相差 740 ms，其中等待增加 853 ms，接收减少 113 ms。可以从这里开始对照服务端日志。[查看对比截图](docs/screenshots/diagnostics/compare.png) · [下载合成 HAR](docs/samples/mercury-demo.har)

**这串文本里藏着哪些 Protobuf 字段？**

打开 **Data → 分析方案 → 载入示例 → 运行方案**。示例依次执行 Base64 解码、Gzip 解压和 Protobuf 解析。点选任意一步查看中间结果，最后可以看到数值 `150` 和文本 `hello`。保存基准后，换一份输入即可将两次结果送到 Diff 比较。

![Data 分析方案的三个步骤和 Protobuf 字段结果](docs/screenshots/analysis.png)

## 选哪个页面

| 想做的事 | 入口 |
| --- | --- |
| 调试 HTTP、SSE、WebSocket 或 gRPC，管理环境与请求集合 | [Client](docs/screenshots/client.png) |
| 分析 Sniff 抓包摘要、比较请求耗时、查看连接事件、网卡用量、离线 HAR 和 PCAP 统计 | [Diagnostics](docs/抓包与诊断清单.md) |
| 限时记录调试客户端的请求、按工作区整理会话、导出选定的脱敏 HAR、查看抓包性能和历史用量 | [Sniff 使用清单](docs/抓包与诊断清单.md#使用临时抓包任务)，临时任务只监听本机 |
| 在授权测试环境中查看会话耗时、规则命中、SSE 事件、网卡报文，定位搜索结果或对比会话 | Sniff，部分模式依赖系统权限或[可选驱动](drv/README.md) |
| 处理文本、字节、压缩格式、摘要、时间戳、正则和二维码 | Codec |
| 解析消息字段，导入 `.proto` 或描述符，编辑并重新编码 | Protobuf |
| 检查十六进制选区、组合分析步骤、保存基准 | Data |
| 比较文本或二进制并定位差异 | Diff |
| 整理常用程序、目录与网址，记录便签、待办和进度 | Tool、Note |

## 数据与权限

从 **关于 → 打开数据目录** 查看工作区。普通模式默认写入 `%LOCALAPPDATA%\com.mercurytools.rust\data`。程序旁有 `.portable` 文件时默认写入同级 `data`。切换模式不会自动迁移已有内容。升级或迁移前，退出应用并[备份工作区](docs/数据与扩展.md)。

请求、Cookie、令牌、会话和备份可能包含明文隐私。请勿直接分享工作区或已使用的便携目录。MCP 服务默认关闭，本地扩展按当前用户权限运行。使用前请阅读[权限和分享注意事项](SECURITY.md)。

## 开发与维护

界面基于 Vue 3、Element Plus 和 Vite，桌面端使用 Tauri 2 和 Rust 2024。想了解命令如何从界面到达 Rust 服务，可从[代码导航与测试](CONTRIBUTING.md)开始。完整检查使用 `npm run check`，Rust 格式和静态检查使用 `npm run lint:rust`。

项目以分享源码和方便自行构建为主，后续维护频率较低。欢迎在 [Issues](https://github.com/AnxiangLemon/Mercury/issues) 提供可复现的问题和合成样例。

项目代码采用 [MIT 许可证](LICENSE)。依赖、字体和可选驱动的来源见[第三方组件](docs/第三方组件.md)。
