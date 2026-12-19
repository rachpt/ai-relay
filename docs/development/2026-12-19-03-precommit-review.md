# 2026-12-19-03：提交前复核、恢复确认与草稿保护

## 目标

复核自 `5eb0764` 以来待提交的配置恢复、手动非回环确认、历史报表、代理与用量观察、Win32 布局及验证工具。按[需求 v1.12](../../REQUIREMENTS.md) 第 4.2、6.5、8 节和 [ADR 0022](../decisions/0022-manual-lan-consent.md)、[ADR 0023](../decisions/0023-stable-navigation-compact-settings.md) 补齐失败和并发边界。无新增依赖、配置格式或数据库版本变更。

## 实际变更

- `src/app/controller/`、`src/ui/history/`、`src/ui/settings/`：恢复备份前同时比较已保存和实际历史策略，变化或无法核实时须单独确认具体策略。控制器在写入前再次核对；独立历史策略命令在执行前匹配确认目录。临时库覆盖三条记录、备份上限一条，拒绝后原配置及全部记录保留，确认后才清理；另覆盖历史策略已生效但配置持久化失败。
- 加载被拒绝保留草稿，加载损坏配置后禁用启动、保存和密钥显示但保留恢复入口；已接受配置而日志等服务失败时回传真实快照。导入和恢复提交后不依赖下一次加载才更新基线。首次 CLI 启动意图仅消费一次。普通进度不会挤掉设置终态，回滚、文件操作与后续加载统一保护日志输入，独立响应不解锁无关操作。
- `src/ui/mod.rs`：GUI 退出异步限时等待在途设置、日志应用、登录启动和历史策略回执，超时提示写入可能已经发生；IPC 退出和会话终止不等待交互。`src/logging/service.rs`、`src/ui/logs/`：文件重配明确失败时保留旧运行策略和内存缓存，不承诺撤销已执行的磁盘清理；未修改的整数 MiB 输入保留原字节数。
- `src/usage/observer.rs`：带顶层 `object` 的 Responses SSE 终态封套仍读取嵌套用量，迟到终态不再覆盖首次终态的错误标志；独立错误和传输截断仍可见。`tests/history_reports.rs` 独立验证负 Token 与错误数组长度。
- `src/ui/settings/`、`src/ui/viewport.rs`：长目录、状态及说明根据字体和实际宽度增高；修正分数 DPI 末列对齐和换行后焦点滚出视口。GDI 计数回归在独立测试进程执行。`tools/SmokeExit.cs` 和相关脚本加强子进程核验、取消后实际编辑、必须明确点击丢弃及退出码检查；保留各脚本原有终止权限边界。

## 验证

Windows x64 MSVC，Rust 1.100.0。Cargo 编译和测试使用 `CARGO_INCREMENTAL=0`、`--locked --offline`。临时配置、虚构凭据和本地模拟上游；未访问真实模型，未修改系统代理、防火墙或登录启动项。

| 命令或范围 | 结果 |
|---|---|
| `cargo fmt --check`、`cargo check --all-targets`、`cargo clippy --all-targets -- -D warnings`、`cargo build` | 最终通过。初次格式检查有新增原生测试排版差异，经 `cargo fmt` 修正。构建为 Debug |
| `cargo test --locked --offline --no-fail-fast -- --test-threads=1 --quiet` | 最终 407 库＋161 集成＝568 通过，0 失败，4 实屏＋1 手动负载默认忽略，文档测试 0 项。最后补充运行策略比对和退出等待后，5 项定向与完整串行均通过 |
| `AI_RELAY_SOAK_SECS=10 AI_RELAY_SOAK_CONNECT=1 cargo test --locked --offline --test proxy_soak -- --ignored --nocapture` | 20 轮回环 HTTP、SSE 取消和 CONNECT 半关闭通过，非 24 小时验收。执行于最后两处设置修正之前 |
| `powershell.exe -NoProfile -NonInteractive -File tools/smoke-draft-exit-ui.ps1 -ExePath target/debug/ai-relay.exe` | 默认否、取消保留并可实际编辑、无效输入再次提示、明确丢弃后退出码 0、配置未变通过 |
| 同一 Debug 的 `smoke-auto-start-ui.ps1`、`smoke-modern-ui.ps1` | 普通启动 7 组 10 场景通过。96 DPI 浅深两主题、两尺寸，四页 16、设置 24、统计子视图 24 组合通过，含临时配置未变、正常退出；PrintWindow 离屏检查不代替实屏 |
| 工具声明及诊断 | 退出、普通启动、modern、概览、日志交互、标题菜单、暗色菜单、日期、暗色日期、紧凑页、圆角和 UI 回归工具 `-ValidateOnly` 通过。Rust 无编辑器诊断；既有 PowerShell 分析警告及 `target/tmp/` 两个未跟踪临时探针的编辑器错误不作为本次通过项，未修改这些临时文件 |

## 未完成与下一步

未重建 Release、签名或更新 `dist/`。损坏配置的实际文件选择和二次确认、交互式退出等待、跨 Windows 用户授权、真实系统登录、物理托盘、连续切页中间帧、多屏高 DPI、高对比度、读屏和 24 小时负载仍待专项验证。下一步用包含本批修复的 Release 和临时目录复核恢复与退出交互，不沿用前批成品结果。
