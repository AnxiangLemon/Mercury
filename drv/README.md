# 可选驱动与构建范围

Mercury 的 Windows x64 源码可以在没有 WinDivert 的环境下构建。Client、Data、内置离线诊断样例和 PCAP 统计都不需要该驱动。部分 Sniff 功能依赖系统权限和可选组件，请仅在授权的测试环境使用。

本仓库只保留这份说明。WinDivert 和 Npcap 的版本、授权与发行信息分别见 [WinDivert 项目](https://github.com/basil00/WinDivert)和 [Npcap 项目](https://npcap.com/)。

**打包前请检查本目录。** 现有[构建脚本](../crates/capture/build.rs)在此处同时发现 `WinDivert.dll` 和 `WinDivert64.sys` 时，会将其嵌入应用。Git 的忽略规则只能防止误提交，无法改变编译器读取本地文件的行为。要生成不带第三方驱动的程序，请从干净的源码目录构建。

[返回开发指南](../CONTRIBUTING.md) · [安全与隐私](../SECURITY.md)
