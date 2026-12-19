# 集成测试

此目录包含配置持久化、代理转发、用量观察、历史统计和日志的跨模块测试。控制器、Win32 控件与 IPC 的模块测试在 `src/` 中。

在 Windows x64 项目根目录运行 `cargo test --locked -- --test-threads=1`，避免原生窗口测试并行争抢焦点。只验证 CONNECT 及用量观察时可运行 `cargo test --locked --test proxy_features --test proxy_usage --test usage_observer`。依赖已缓存时可在 `--` 前加 `--offline`。

- 使用本地模拟上游及虚构密钥，不请求真实模型服务。
- 使用临时目录与动态空闲端口，避免改写用户配置及抢占固定端口。
- 不在普通测试中启用真实登录自启、修改防火墙或系统代理。
- 需要真实 Windows 会话、GUI 或用户授权的测试应单独标识并明确运行方式。
- 测试不得因缺环境静默跳过后仍宣称对应功能通过验收。

## 专项验证

- 恢复与草稿保护：`cargo test --lib --locked --offline -- corrupt_startup_allows history_policy_for_another_directory reload_distinguishes ipc_progress_cannot rollback_and_chained_load invalid_reload_masks --test-threads=1`。临时历史库验证未确认策略不清理、按目录拒绝；控制器和原生控件覆盖回执溢出、加载失败和退出等待。
- 手动非回环确认：`cargo test --lib --locked --offline -- lan_ ui::settings::lan:: launch_and_cli_never_bind_unconfirmed_non_loopback_config --test-threads=1`。使用临时目录、当前用户 DPAPI、动态端口和虚构凭据；成功监听用例短暂绑定通配地址，白名单仅允许回环，测试连接只走回环。不等同交互桌面的真实弹窗、跨用户或系统登录验收。

- 10 万条三级分组／Token 排序／全量导出与并发写入：`cargo test --locked --test history_reader load_100k -- --nocapture --test-threads=1`。比较前后使用相同 profile、机器和数据生成逻辑；不要把 Debug 单次耗时当成 Release 指标。
- 混合负载：`cargo test --locked --test proxy_soak -- --ignored --nocapture`。默认 10 秒，使用同一代理、回环模拟上游、HTTP POST 与取消 SSE，每轮等待资源回收。仅测试进程读取 `AI_RELAY_SOAK_SECS`（1–86400）和 `AI_RELAY_SOAK_CONNECT`（0/1）；Windows 输出句柄和私有提交字节采样，包含客户端与模拟上游，不是单独的 GUI 进程指标。以下为 `sh` 下显式启用 CONNECT 的 24 小时验证命令，需独立安排时间并检查采样趋势，短测不替代：

```sh
AI_RELAY_SOAK_SECS=86400 AI_RELAY_SOAK_CONNECT=1 cargo test --release --locked --test proxy_soak -- --ignored --nocapture
```

- 退出确认：先构建，再在无其他实例的 Windows 交互桌面运行 `powershell.exe -NoProfile -NonInteractive -File tools/smoke-draft-exit-ui.ps1 -ExePath target/release/ai-relay.exe`。仅在自建临时目录验证关闭、默认否、取消保留、无效输入和确认退出；`-ValidateOnly` 只编译辅助声明。不要与其他原生窗口测试并行。
