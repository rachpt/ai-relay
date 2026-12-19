# 2026-12-18-01：配置恢复与草稿保护、CONNECT 超时和用量修正

## 目标

按需求 5.3、6.3、6.5、8.3、8.5、10.1 和 ADR 0003、0004、0007 检查日常失败路径，优先修复可由临时配置、回环模拟上游或原生控件复现的问题。未修改配置格式、默认值、依赖、凭据策略或代理协议范围。

## 实际变更

- `src/ui/settings/`：配置解析失败但目录已确定时可进入“启动存储 → 恢复备份”。仍禁止普通保存、启动和密钥显示，保留预览、确认以及忙碌期间禁用。`src/ui/choices.rs` 绘制直接遍历不可变标签，消除严格 Clippy 的索引循环告警。
- `src/app/controller/`：根据主文件是否实际提交区分保存结果，不再用配置值相等推断成功。校验、外部冲突和提交前写入失败不回填旧表单；若已停止原代理，按原有授权规则尝试恢复运行。主文件已提交但日志初始化、备份发布或监听失败时仍同步新配置，保留明确确认回滚流程。迁移只在实际切换目录后更新启动路径和表单。
- 设置页依据后台事件类型区分普通操作、登录自启、配置文件和历史策略，避免错误文案里的“自启”“独立”等字样影响按钮解锁、表单回填和错误显示。历史策略主文件已提交但备份发布失败时，`src/ui/history/events.rs` 接收实际策略和备份警告，保留恢复路径；不覆盖网络草稿，不接受旧目录结果。
- `src/proxy/tunnel.rs`：CONNECT 使用 `network.tunnel_idle_timeout_secs`，不再读取 HTTP 响应体空闲超时。`tests/proxy_features.rs` 分别禁用两种计时器，验证空闲关闭、跨过响应体时限后仍可传输、活动续期与限时关停。
- `src/usage/observer.rs`：SSE 通用事件名 `message` 不作为 Anthropic 的 JSON 类型。Responses 顶层对象的 `failed` / `incomplete` 与流式终态采用同一错误标记，保留返回的模型及用量；未知仍为未知。`tests/usage_observer.rs` 和 `tests/proxy_usage.rs` 覆盖逐字节解析、终态对照、字节透传及恰好一次记录。只影响新观察，不回填旧历史。
- 更新根 README 的恢复、保存和独立超时说明，修正 `tests/README.md` 中“尚无可执行测试”的过时描述。

## 验证

Windows x64 MSVC，Rust/Cargo 1.100.0。编译和测试使用 `CARGO_INCREMENTAL=0`、锁定依赖及离线模式；使用临时目录、合成数据和本地模拟上游，未调用真实模型。

| 命令或验收项 | 结果 | 说明 |
|---|---|---|
| 首轮定向回归（`--lib --test proxy_features --test usage_observer --test proxy_usage`） | 修复前 8 失败、1 通过；修复后扩展至 14 项通过 | 复现草稿覆盖、错误判断提交导致代理停止、恢复入口禁用、隧道未按时关闭、Chat 漏计及 Responses 终态不一致；占用端口后明确回滚原本通过 |
| `cargo test --locked --offline --lib -- rejected_migration committed_history_policy --test-threads=1` | 修复前 2 失败 | 无预览迁移被拒后仍回填旧配置；Windows 共享锁阻止备份发布时，已落盘历史策略没有送回界面 |
| 控制器、设置页与历史策略原生定向测试 | 63 项通过 | 覆盖上述两项、主文件与备份内容、保留损坏文件、策略警告与目录隔离；后续精简测试夹具后再跑全量 |
| `cargo fmt --check` | 通过 | 初次格式检查列出本批改动，`cargo fmt` 后通过 |
| `cargo check --all-targets --locked --offline` | 通过 | 包含所有测试目标 |
| `cargo clippy --all-targets --locked --offline -- -D warnings` | 通过 | 初次因 `choices.rs` 的 `needless_range_loop` 失败，改用 `enumerate()` 后通过，未禁用规则 |
| `cargo test --locked --offline --no-fail-fast -- --test-threads=1 --quiet` | 522 通过，0 失败，4 默认忽略 | 366 库测试、156 集成测试；文档测试 0 项。4 项实屏测试需要无遮挡交互桌面 |
| 编辑器诊断、`git diff --check` | 通过 | 未发现错误、警告或差异空白错误；Git 对已有 CRLF 文档提示换行归一化 |

## 未完成与下一步

- 未重新生成 Release 或便携包。未执行真实文件选择对话框、系统自启与目录迁移联调、实屏日历及滚动条、跨用户或长稳验收。隐藏 HWND 与控制器回归不能替代这些验收。
- 下一步用包含本批修复的 Release 和独立临时目录复核“损坏配置 → 选择备份 → 预览 → 确认恢复”及外部编辑冲突后的草稿保留，再执行已有的 Windows 验收计划。
