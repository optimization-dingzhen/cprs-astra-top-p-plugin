# CPRS Astra 快速检测

这是一个独立的 [Codex Proxy RS](https://github.com/zyycn/codex-proxy-rs) 手动检测插件。选择账号后，它向指定的 Astra 模型发送简短文本请求，显示响应中的 `top_p`、返回模型、事件来源和总耗时。无需运行 Codex，也不依赖 Persistent 或其他检测插件。

**[下载 Windows x64 安装包](https://github.com/optimization-dingzhen/cprs-astra-top-p-plugin/releases/latest)** · [CPRS 插件安装指南](https://github.com/zyycn/codex-proxy-rs/blob/main/docs/plugins.md) · [验证记录](docs/verification.md)

> **结果只用于观察。** `top_p` 是采样参数。默认参考值来自[社区讨论](https://linux.do/t/topic/3411362)，尚未验证这些数值与模型身份、推理能力之间的对应关系。请勿单凭提示认定账号被降级。当前版本未在可用账号上取得真实上游响应，安装与离线验证范围见下文。

![管理页示例，全部使用虚构账号和模拟数值](docs/preview.png)

*截图为模拟数据，耗时及结果均为示例。*

## 安装

1. 在 CPRS **插件管理 → 安装 → GitHub** 中填写 `optimization-dingzhen/cprs-astra-top-p-plugin`，留空标签获取最新稳定版，或指定 `v0.1.0`。
2. 选择 `local.astra-top-p-0.1.0-windows-x86_64.tar.gz`，核对平台、版本和 SHA-256 后安装。也可在 Releases 下载同名文件并通过「上传包」安装。自动生成的 Source code 压缩包仅供开发。
3. 打开 **Astra 快速检测**。插件通过宿主 SDK 访问账号列表和模型执行接口，无需额外填写 CPRS 管理员密码。

安装包适用于 **Windows x64 网关**，在 CPRS 3.68.1 上验证过加载。清单要求 CPRS 3.68.0 至 4.0.0 之前的版本。请按网关所在系统选择安装包，Linux 容器无法运行本包。

## 使用

- 默认选择 `gpt-6.3-astra`，也可选择 `gpt-6.2-astra`。两者使用相同的参考值，尤其需要谨慎解读跨模型结果。
- 点击行末「检测」，或勾选账号后点击「检测选中」。表头复选框只选择当前筛选中已启用的账号，跨筛选保留选择。「检测全部」和「复测疑似」面向当前模型的全部符合条件的账号，不受搜索条件限制。
- 默认串行，可选 2、3 并发。队列由当前页面驱动，请保持页面打开。「停止排队」不再发送新请求，已发出的请求继续完成。
- 按账号、套餐和结果筛选，点击 `top_p` 排序。历史记录与账号列表按请求模型显示。「导出 CSV」导出当前筛选结果。CPRS 内嵌页可能限制文件下载，可复制 CSV 后保存为 UTF-8 文本。
- 宿主的「已启用」只表明账号已打开且凭据就绪。额度暂停等调度状态仍由 CPRS 判断。无可用账号时，页面会显示跳过原因，不能据此判断模型表现。

## 如何读取结果

插件调用 `host.model.execute_stream`，绑定选中的账号和请求模型，设置 High 推理强度，要求只回复 OK，不传 `top_p`。插件读取响应事件并等待流结束。耗时包括 CPRS 调度及完整请求时间。

| 观察结果 | 默认显示 |
| --- | --- |
| `1.0` | 参考正常 |
| `0.98` | 疑似降智，建议另行核实 |
| 其他有效数值 | 其他数值 |
| 字段未返回、冲突、无效，或中间件改写 | 无法判断，显示具体原因 |
| 凭据异常、额度限制、网络错误、请求中断 | 单独显示跳过或失败原因 |

在 CPRS 的插件设置中可修改 `normalTopP` 和 `suspectTopP`。请使用两个不同的 0 到 1 之间的十进制字符串。历史结果保留检测当时的判定。插件不会自动停用或切换账号。

## 权限、用量与存储

插件是随网关运行的受信任进程，安装前请确认来源。仅注册管理功能，不监听日常请求，也没有定时任务。每选中一个账号，插件最多提交一次模型调用，实际用量和上游重试取决于宿主与服务商。

首次执行需要模型调用的检测时，插件会创建或复用自己的 `astra-top-p-internal` 账号组和 `astra-top-p-internal-key`，将待测账号加入这个专用组。不会把账号移出原组。内部 Key 并发上限为 3，未额外设置每日、每周费用上限。插件不读取原始密钥，不解除额度暂停。

结果保存在 CPRS 的独立插件状态中，最多 300 条，记录账号 ID、模型、时间、耗时和测量摘要。插件不保存原始响应或账号密码。管理页面和 CSV 可含邮箱等信息，分享前请脱敏。

## 本地验证范围

v0.1.0 已在本机 CPRS 完成安装、管理页面加载、账号枚举、不可用账号处理及历史记录验证。真实账号均处于额度暂停状态，网关未向上游发送验证请求。模拟宿主验证了安装包对四类响应的处理。真实上游是否返回该字段、耗时和判定准确度仍待验证。

## 构建与测试

使用 Rust 1.99.1、Windows GNU 工具链、MinGW-w64 和 Python 3。若另设 `CARGO_TARGET_DIR`，相应替换可执行文件路径。

```powershell
cargo fmt --manifest-path backend/Cargo.toml --check
cargo test --manifest-path backend/Cargo.toml --locked
cargo clippy --manifest-path backend/Cargo.toml --all-targets --locked -- -D warnings
cargo build --manifest-path backend/Cargo.toml --release --locked
python scripts/package_windows.py --binary backend/target/release/cprs-astra-top-p.exe
python scripts/test_wire.py dist/local.astra-top-p-0.1.0-windows-x86_64.tar.gz
```

可选的离线页面测试使用 Python Playwright 和 Chromium，运行 `python scripts/test_ui.py`。协议测试会启动指定安装包中的可执行文件，仅对自己构建或信任的安装包运行。

## 来源

检测思路来自 [LINUX DO 社区讨论](https://linux.do/t/topic/3411362) 及 [codex-plus 中的 Astra 快测](https://github.com/AlexbeatsZ/codex-plus/blob/main/src/subscription/probe/astra.rs)。本插件独立实现，内置 [CPRS 3.68.1 Rust SDK](https://github.com/zyycn/codex-proxy-rs/tree/v3.68.1/backend/crates/gateway-plugin/sdk)，采用 Apache-2.0 许可证。
