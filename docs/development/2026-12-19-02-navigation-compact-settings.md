# 2026-12-19-02：实时日志切页导航防闪与紧凑设置

## 目标与定位

用户反馈切换“实时日志”后导航栏闪动，设置页分类、表单、操作区宽度不统一，间距过松。需求 [v1.11 第 8 节](../../REQUIREMENTS.md)，决策见 [ADR 0023](../decisions/0023-stable-navigation-compact-settings.md)。

原生窗口回归在 1000×880 客户区复现：进入日志页时视口出现滚动条，带动主导航右边缘缩进 17 px；浅色内存 DC 中，单独的 `WM_ERASEBKGND` 已把选中条刷成背景色。仅看切换完成的截图无法覆盖这两个中间状态。

## 实际变更

- `src/ui/mod.rs`：主导航、品牌区及状态栏按主窗口客户区和 DPI 布局，视口宽度按页记录，切页或局部重排保留其他页面的位置缓存。正文依旧在最终定位时刷新视口、子控件和非客户区，避免整窗重画。
- `src/ui/tabs.rs`、`frame.rs`、`overview_dashboard.rs`：不重复设置原生已选项，浅深主题不先擦空主导航；复用有界兼容位图，将背景、图标、文字、焦点和指示条整帧拷贝。保留资源失败直接绘制、打印 DC 和高对比度原生路径。
- `src/ui/settings/{layout,panel,commands}.rs`：分类栏、表单和操作区共用 688 DIP 上限，普通输入起点从 180 调至 136 DIP。常规输入行高 30、行间距 8 DIP，上游监听的操作起点从 310 调至 260 DIP。端口范围移至端口旁，内容宽不足 528 DIP 时换行。六分类使用直接文档坐标，保留网络 680 DIP 双列、688 DIP 操作换行、统计会话编辑器全宽、旧 ID 和草稿。延迟分类通知只使设置页失效，测量和排布按相同像素边距判断换行。
- `src/ui/tests.rs`、`tabs/tests.rs`、`settings/tests.rs` 及 `tools/smoke-modern-ui.ps1` 同步增加窗口、布局、字体、断点、缓存、导航和错误提示回归。没有更改配置格式、网络、安全确认或引入依赖。

## 验证与限制

| 命令或范围 | 结果 |
|---|---|
| `cargo fmt --check`、`cargo check --all-targets --locked --offline`、`cargo clippy --all-targets --locked --offline -- -D warnings` | 最终通过；初次整合编译遗留旧 `State` 初始化，已修正。`git diff --check` 无空白错误，有原有 CRLF 归一化提示 |
| 原生定向回归 | 两项导航回归先失败后通过。缩小的设置页测试窗口受 `WM_GETMINMAXINFO` 限制，初版滚动量断言按请求尺寸算出 58 而实际为 17；改为读取最终客户区并检查末行实际底边。定向 21 项通过，独立复核修正延迟通知、分数 DPI 及窄屏 IP 后另跑 13 项通过。包含 96／120／144／168／192 DPI 参数和 202 DPI 断点，不等于系统实屏缩放 |
| `CARGO_INCREMENTAL=0 cargo test --locked --offline --no-fail-fast -- --test-threads=1 --quiet` | Windows x64 MSVC，395 库＋158 集成＝553 项通过，0 失败，4 实屏和 1 手动混合负载默认忽略 |
| `cargo build --release --locked --offline` | 静态 CRT 和编译路径映射，`target/release/ai-relay.exe` 8113152 字节，SHA256 `FCBDC8D9FC2D274A0919E78E5926381CEA6774EA1967CDFF848C4599B71F148A`。x64 PE32+ 导入检查、`--version` 退出 0 通过。版本 `2026.10.18`，未改 `dist/` |
| `tools/smoke-modern-ui.ps1 -ValidateOnly` 与 `-ExePath target/release/ai-relay.exe` | 通过。96 DPI，浅深两主题、800×680 和 1000×820 两尺寸，四页 16、设置六分类 24、统计子视图 24 组合；检查主导航不随滚动条缩窄、文档和末行、草稿、选区、掩码、正常退出及临时配置不变。复核了上游监听等 PrintWindow 离屏图，不代替实屏连续帧 |
| 临时 `target/tmp/measure-log-navigation.ps1` | 声明编译通过，实屏采样未完成。首轮前台／位置保护拒绝，拆分检查后确认测试窗口不在前台，正常 `SetForegroundWindow` 请求也被拒绝。未绕过保护或用离屏图冒充实屏采样 |

## 下一步

在无遮挡、允许测试实例获得前台的桌面补测浅深主题“实时日志 ↔ 设置”连续帧；在真实高 DPI 多屏、不同 Windows 版本、高对比度下复核布局、超长路径及实际键鼠／读屏。未使用用户配置或真实模型。
