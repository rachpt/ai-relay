# 2026-12-19-01：手动非回环监听记住确认与撤销

## 目标

解决反复点击启动时同一份非回环配置每次都要确认的问题，不默认开放监听，不让 CLI 或自动启动取得原本仅限手动的授权。依据[需求 v1.10](../../REQUIREMENTS.md) 5.5、6.1、8.3、A22 及 [ADR 0022](../decisions/0022-manual-lan-consent.md)。

## 实际变更

- `src/ui/settings/lan.rs` 使用原生任务对话框，显示目标地址和访问控制状态；默认取消、默认不勾选，失败回退为只确认本次。`commands.rs`、`events.rs`、`panel.rs` 及 `src/ui/overview.rs` 统一手动启动、重启及保存应用，访问控制页可恢复提示。重启先确认再停止，普通回执不解锁非回环操作。保持明文、正向代理等独立风险确认。`src/ui/tabs.rs` 在拿到配置状态前禁用概览启停按钮。
- `src/config/lan_consent.rs` 仅后台读写当前数据目录的 `lan-consent.dat`，以现有当前用户 DPAPI 保护版本化摘要，限制读取大小和文件类型，复用原子发布逻辑。记录不进入 TOML、导出、迁移或 Git。无需新增依赖或迁移旧配置。
- `src/app/controller/` 将明确授权一次、成功后记住、请求复用分开。核对目录、已保存快照、外部修改和风险范围，复用先于日志初始化／停服验证，启动前复核。关键配置提交后重查并撤销匹配旧确认；导入／恢复已提交但附属操作失败也回填实际配置、提示保留路径，不冒充未写入。未通过授权的重启不再先停止当前服务。
- `src/app/controller/tests/startup.rs`、`src/app/controller/tests.rs`、`src/ui/settings/tests.rs` 和对话框单测覆盖多次启动、撤销、启动失败、跨目录、配置范围、锁定和损坏、命令行隔离、状态与按钮。使用方法见 [README](../../README.md) 和[便携说明](../PORTABLE.md)。

## 验证

Windows x64 MSVC，Rust 1.100.0。使用临时目录和合成凭据。通配监听测试仅允许回环来源，测试连接只走回环，不改防火墙、系统代理、登录自启或用户配置，不访问真实模型。

| 验证 | 结果 |
|---|---|
| `cargo fmt --check`、`cargo check --all-targets --locked --offline`、`cargo clippy --all-targets --locked --offline -- -D warnings` | 最终通过。首轮格式差异由 `cargo fmt` 修正。新增 Rust 模块无诊断，既有 PowerShell 工具仍有分析警告 |
| `cargo test --lib --locked --offline -- lan_ ui::settings::lan:: launch_and_cli_never_bind_unconfirmed_non_loopback_config --test-threads=1` | 最终 16 项通过；首轮测试闭包缺引用类型导致 E0506，已显式标注。初版用特定回环地址占端口并未阻止 Windows 上的通配绑定，绑定失败用例改用未分配给本机的 IPv6 文档地址，保留失败及无授权文件断言 |
| `CARGO_INCREMENTAL=0 cargo test --locked --offline --no-fail-fast -- --test-threads=1 --quiet` | 最终 387 库＋158 集成＝545 项通过，0 失败；4 项实屏和 1 项混合负载默认忽略，doc 0 项 |
| `cargo build --release --locked --offline` | 首次被并发构建保护拒绝，未结束其他进程；空闲后构建，最后修正后重建。最终静态 CRT、路径映射、x64 PE32+、导入检查及版本探测通过。`target/release/ai-relay.exe` 8113664 字节，SHA256 `5DD2F9FF37CC772927B1011D1E794A45E6246159AE7827E1B6D34366A00EC45B`，版本 `2026.10.18`。未更新 `dist/` |
| 临时 `target/tmp/lan-consent-ui.ps1`，最终 Release 两次独立普通启动 | 通过。核验自有窗口、提示内容、默认未勾选、勾选再取消、仅本次、记住、停止后再启动、跨进程手动免提示、恢复提示及取消重启后原监听仍在；两次启动时无监听，配置字节不变且无备份。前两轮在第二次加载后遇到概览启停同时可用，拆分状态确认无弹窗且显示已停止；修正初始按钮后补真实回环端口检查，未把旧失败认作监听成功 |
| `powershell.exe -NoProfile -NonInteractive -File tools/smoke-auto-start-ui.ps1 -ExePath target/release/ai-relay.exe` | 声明预检及最终 Release 7 组 10 个临时场景通过，含非回环拦截、端口占用、配置不变与正常退出。`git diff --check` 通过，有 CRLF 归一化提示 |

## 限制与下一步

- 临时 UI 探针仅操作自己创建的进程，早期失败的两份临时夹具按保护策略保留，未提交脚本或测试数据。非回环测试不验证真实外网连通性；未实测跨 Windows 用户、不同系统版本、真实高 DPI 多屏、键鼠及读屏。下一步在隔离的 Windows 用户和不同 DPI 下补 A22。
- 记忆针对配置和目录，不感知所连接的网络变化；用户仍需自行检查白名单、防火墙及独立认证。无法识别的同名文件不会自动替换，写入失败请检查数据目录。未实现针对同用户恶意写入或跨文件断电的事务保证。
