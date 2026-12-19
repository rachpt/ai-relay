# 2026-12-18-02：退出草稿保护、历史报表加速与 Release 验证

## 目标与实际变更

按用户确认的优化方向补齐 GUI 退出保护、减少历史查询工作量、增加可重复的混合负载检查，重建并核验 Windows x64 Release。承接[前批修复](2026-12-18-01-config-tunnel-usage.md)，不变更 Cargo 依赖、数据库 schema、配置格式或版本号。

- `src/ui/mod.rs`、`src/ui/settings/`、`src/ui/logs/`：主菜单、托盘及关闭即退出共用确认入口；有效配置按实际草稿比较，无效输入也提示。固定文案、默认否，先恢复 Key 掩码，再询问是否丢弃；取消不关停、不写配置。确认期间防止嵌套退出和处理会重填草稿的异步结果。关闭到托盘保留输入；IPC `quit` 已由后台接受，系统注销／关机也不等待确认。窗口偏好依旧独立限时刷新。
- 保存的日志选项与即时应用的暂存值分开。未应用的表单更改、应用请求在途时拒绝普通保存；放弃恢复已保存表单与主题，不将原暂存值带入下次保存，不静默改变已运行的日志策略。`src/app/controller/` 区分设置完成、普通结果与队列溢出，避免其他命令的回执提前解锁保存。需求 v1.9 补充第 4.2、8.3 节和 A21。
- `src/history/query.rs`：按查询复用明细排序和分组读写预编译语句，在只读连接本地使用 `WITHOUT ROWID` 临时表，减少主键重复存储；`src/history/db.rs` 从 SQLite 借用文本，直接解码报表固定字段，复用别名查询语句。保留 ADR 0008 的只读快照、逐行取消、分页、Token 精确排序、未知值与历史时区规则。损坏行失败后再查、过滤后结果隔离、非文本列数据库失败计数均有回归。
- DPI 切换先创建正文及标题字体再向控件发送句柄，避免第二个字体创建失败时第一个被提前释放。隐藏 HWND 实测四轮 144→192→96 DPI 消息、字体句柄、内容布局、Key 掩码／选区、草稿以及各轮结束 GDI 计数；不修改系统缩放。
- 新增 `tests/proxy_soak.rs`、`tools/smoke-draft-exit-ui.ps1` 和 `tools/SmokeExit.cs`，用法见[测试说明](../../tests/README.md)。已有保留草稿的 GUI 脚本在清理时恢复原值或只向已核验测试进程、主窗口、owner、标题、完整正文和默认按钮的专用对话框发送一次点击；没有给应用增加跳过确认的测试接口。

## 验证与测量

Windows x64 10.0.26300，AMD Ryzen 7 5800H（16 逻辑处理器），Rust/Cargo 1.100.0 MSVC。Cargo 使用 `--locked --offline`、`CARGO_INCREMENTAL=0`。回环模拟上游、合成数据、临时配置；未使用真实模型、Key、用户数据、剪贴板或系统自启变更。

| 验证 | 结果 |
|---|---|
| `cargo fmt --check`、`cargo check --all-targets`、`cargo clippy --all-targets -- -D warnings` | 最终通过。首轮编译拒绝信号指针隐式借用，恢复显式 `Arc::clone` 后通过 |
| `cargo test --locked --offline --no-fail-fast -- --test-threads=1 --quiet` | 373 库＋158 集成＝531 通过，0 失败；4 个实屏及 1 个手动混合负载默认忽略；doc 0 项 |
| 退出确认专项 | 首轮 PowerShell 未提供 `Get-FileHash`，在启动前失败并保留独立临时目录；改为逐字节比较。Debug 定向与最终 Release 均通过：关闭即退出默认否、取消后修改仍在且可编辑、非法空值再次提示、确认后退出码 0、配置不变且未生成备份 |
| Release `smoke-auto-start-ui.ps1` | 7 组 10 个临时场景通过，含普通启动、显式关闭、重复启动、端口占用、错误配置、LAN 保护及正常退出；不代表真实 Windows 登录自启 |
| Release `smoke-modern-ui.ps1` | 单屏 96 DPI，浅深两主题、800×680／1000×820 两种窗口；四页 16、设置分类 24、统计子视图 24 组合通过，含真实回环查询、输入／选区、掩码及配置字节不变。使用 PrintWindow 离屏检查，不代表实屏可读性或历史管理页完整验收 |
| 工具与诊断 | 新退出和九个引用辅助代码的现有 GUI 工具 `-ValidateOnly` 通过；另有登录启动工具预检。`git diff --check` 无空白错误，Git 对部分 CRLF 文件提示换行归一化。Rust 诊断无错误，部分既有 PowerShell 脚本仍有命名／自动变量等分析警告 |

### 报表性能

同机同一 `history_reader` 的 `load_100k_three_groups_query_and_export_do_not_starve_2ms_writer`，分别生成 10 万条高基数合成记录，三级分组和明细按总 Token 降序；全量 CSV 单快照逐行导出。命令 `cargo test --locked --offline --test history_reader load_100k -- --nocapture --test-threads=1`，Release 另加 `--release --target-dir target/bench-2026-12-18-02` 和同样静态 CRT／编译路径映射。下列为各次独立测量，不是 p95 或性能承诺。

| 构建 | 三级分组查询 | 全量 CSV | 查询／导出期间分别入队、队满 |
|---|---:|---:|---|
| 优化前 Debug | 31.720 秒 | 26.541 秒 | 各 1500、0 |
| 优化后 Debug | 14.983 秒 | 18.396 秒 | 各 1500、0 |
| 优化后 Release | 4.014 秒 | 3.517 秒 | 各 1500、0 |

Debug 单次观察分别减少 52.8% 和 30.7%；随后修正非文本列异常计数，最终串行全量和 Release 另行验证。Release 查询返回前写入 1500 条，导出返回前写入 1402 条，两个阶段最终均写入 1500 条，导出共 100000 行。未测优化前 Release，不跨 profile 计算加速比。

### 混合负载和 Release

- `AI_RELAY_SOAK_SECS=600 AI_RELAY_SOAK_CONNECT=1 cargo test --locked --offline --test proxy_soak -- --ignored --nocapture`：Debug 测试进程在 600 秒完成 1164 轮，每轮包含普通 HTTP POST、SSE 主动取消和 CONNECT 半关闭，活动请求、隧道及入站连接归零，取消计数符合预期。首轮／300 秒／600 秒句柄为 123／123／123，私有提交为 12382208／12378112／12701696 字节。样本包括测试客户端与模拟上游，不是独立 GUI 内存基线；不能据此断言无泄漏。
- `cargo build --release --locked --offline`，使用进程级 `+crt-static` 和编译路径映射；`target/release/ai-relay.exe` 为 8072192 字节（7.698 MiB），SHA256 `BF16C2F21F60F8FA5151DD9EF78D6029209A5C2982E538283D843B509871D4D1`。x64 PE32+，导入表仅系统 DLL，`--version` 返回 `AI Relay 2026.10.18`、退出码 0，stderr 为空。报告 `target/release-build-2026-12-18-02.json`，未更新 `dist/` 或发布标签。

## 未完成与下一步

当前机器仅有一块 96 DPI 显示器。实际 150%／200% 多屏拖动、物理托盘与键鼠、真实高对比度／读屏、注销、干净系统、完整 24 小时混合负载及长期 GDI／内存趋势尚未验收。下一步在合适桌面执行 A21 的真实托盘路径和多 DPI 验收，并单独安排 A19；前批未完成的日期／滚动专项仍保留。
