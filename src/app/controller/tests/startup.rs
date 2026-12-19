use super::super::{
    Command, ConfigResponse, Controller, Event, EventKind, HistoryResponse, LanAction, LanConsent,
};
use crate::{
    app::{
        self, Options,
        instance::{Action, Control, Reply, Request, Signals},
    },
    config::{self, Config},
};
use std::{
    fs, io,
    net::{SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(15);

struct StartupFixture {
    directory: PathBuf,
    address: SocketAddr,
    reservation: Option<TcpListener>,
    upstream: TcpListener,
    original_config: Option<Vec<u8>>,
    controller: Option<Controller>,
    ipc: Option<mpsc::SyncSender<Control>>,
    signals: Arc<Signals>,
}

impl StartupFixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = reservation.local_addr().unwrap();
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        upstream.set_nonblocking(true).unwrap();
        let temporary = std::env::temp_dir().canonicalize().unwrap();
        assert!(temporary.is_absolute());
        for _ in 0..128 {
            let directory = temporary.join(format!(
                "ai-relay-controller-startup-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&directory) {
                Ok(()) => {
                    return Self {
                        directory,
                        address,
                        reservation: Some(reservation),
                        upstream,
                        original_config: None,
                        controller: None,
                        ipc: None,
                        signals: Arc::new(Signals::default()),
                    };
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("cannot create isolated startup directory: {error}"),
            }
        }
        panic!("cannot allocate a new startup test directory");
    }

    fn config(&self) -> Config {
        let mut config = Config::default();
        config.listen.port = self.address.port();
        config.upstream.url = format!("http://{}", self.upstream.local_addr().unwrap());
        config.network.shutdown_grace_secs = 1;
        config
    }

    fn lan_config(&self) -> Config {
        let mut config = self.config();
        config.listen.address = std::net::Ipv4Addr::UNSPECIFIED.into();
        config
            .access
            .whitelist
            .push("127.0.0.1/32".parse().unwrap());
        config.access.client_token_enabled = true;
        config.access.client_token = config::SecretString::new("synthetic-test-client");
        config
    }

    fn lan(&self, config: &Config, action: LanAction, consent: LanConsent) -> Event {
        self.controller()
            .send(Command::ConfirmLanStart {
                directory: self.directory.clone(),
                config: Box::new(config.clone()),
                plaintext_confirmed: false,
                action,
                consent,
            })
            .unwrap();
        self.next_event(EventKind::Settings)
    }

    fn save(&mut self, config: &Config) {
        assert!(self.controller.is_none() && self.original_config.is_none());
        let path = self.directory.join("config.toml");
        config::save_config_atomic(&path, config).unwrap();
        self.original_config = Some(fs::read(path).unwrap());
    }

    fn write_config(&mut self, bytes: &[u8]) {
        assert!(self.controller.is_none() && self.original_config.is_none());
        fs::write(self.directory.join("config.toml"), bytes).unwrap();
        self.original_config = Some(bytes.to_vec());
    }

    fn spawn(&mut self, command: app::Command, background: bool) {
        assert!(self.controller.is_none());
        let (sender, receiver) = mpsc::sync_channel(4);
        self.ipc = Some(sender);
        drop(self.reservation.take());
        self.controller = Some(
            Controller::spawn(
                Options {
                    config_dir: Some(self.directory.clone()),
                    background,
                    command,
                },
                receiver,
                Arc::clone(&self.signals),
            )
            .unwrap(),
        );
    }

    fn controller(&self) -> &Controller {
        self.controller.as_ref().unwrap()
    }

    fn event(&self) -> Event {
        self.next_event(EventKind::Operation)
    }

    fn next_event(&self, kind: EventKind) -> Event {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Ok(event) = self.controller().events.try_recv() {
                assert_eq!(event.directory.as_ref(), Some(&self.directory));
                assert!(event.directory_locked);
                assert_eq!(event.kind, kind, "{}", event.message);
                return event;
            }
            assert!(
                !self.controller().is_finished(),
                "worker exited before event"
            );
            assert!(Instant::now() < deadline, "startup event timed out");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn control(&self, action: Action) -> Reply {
        let (reply, received) = mpsc::sync_channel(1);
        self.ipc
            .as_ref()
            .unwrap()
            .try_send(Control {
                request: Request {
                    version: 1,
                    action,
                    directory: None,
                },
                reply,
            })
            .unwrap();
        received.recv_timeout(WAIT).unwrap()
    }

    fn launch_saved(&mut self, auto_start: bool) -> Config {
        let mut saved = self.config();
        saved.proxy.auto_start = auto_start;
        self.save(&saved);
        self.spawn(app::Command::Launch, false);
        assert_eq!(
            self.next_event(EventKind::Settings).config.as_ref(),
            Some(&saved)
        );
        if auto_start {
            self.expect_running();
        }
        saved
    }

    fn apply(&self, draft: &Config) -> Event {
        self.controller()
            .send(Command::SaveAndApply {
                config: Box::new(draft.clone()),
                plaintext_confirmed: false,
            })
            .unwrap();
        self.next_event(EventKind::Settings)
    }

    fn expect_running(&self) {
        let event = self.event();
        assert!(event.running, "{}", event.message);
        assert!(event.message.contains("监听"), "{}", event.message);
    }

    fn assert_listening(&self) {
        let reply = self.control(Action::Status);
        assert!(reply.ok && reply.running, "{reply:?}");
        // 只建立并关闭回环 TCP 连接，不发送 HTTP、POST 或任何凭据。
        drop(TcpStream::connect_timeout(&self.address, Duration::from_millis(250)).unwrap());
        assert!(!self.controller().is_finished());
        assert!(!self.signals.quit.load(Ordering::Acquire));
        self.assert_config_unchanged();
    }

    fn assert_stopped(&self) {
        // Status 只有在内部 next 启动命令处理完毕后才会收到回复，可作启动完成屏障。
        let reply = self.control(Action::Status);
        assert!(reply.ok && !reply.running, "{reply:?}");
        assert!(
            TcpStream::connect_timeout(&self.address, Duration::from_millis(100)).is_err(),
            "unexpected listener at {}",
            self.address
        );
        assert!(!self.controller().is_finished());
        assert!(!self.signals.quit.load(Ordering::Acquire));
        self.assert_config_unchanged();
    }

    fn assert_no_events(&self) {
        match self.controller().events.try_recv() {
            Ok(event) => panic!(
                "unexpected event: running={}, {}",
                event.running, event.message
            ),
            Err(mpsc::TryRecvError::Empty) => {}
            Err(error) => panic!("event queue failed: {error}"),
        }
    }

    fn assert_config_unchanged(&self) {
        let path = self.directory.join("config.toml");
        match &self.original_config {
            Some(bytes) => assert_eq!(&fs::read(path).unwrap(), bytes),
            None => assert_eq!(fs::read(path).unwrap_err().kind(), io::ErrorKind::NotFound),
        }
        assert_eq!(
            fs::symlink_metadata(self.directory.join("config.toml.bak"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound,
            "startup must not create a configuration backup"
        );
    }

    fn wait_for_exit(&self) -> bool {
        let Some(controller) = &self.controller else {
            return true;
        };
        controller.request_exit();
        let deadline = Instant::now() + WAIT;
        while !controller.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        controller.is_finished()
    }

    fn finish(&mut self) {
        assert!(self.wait_for_exit(), "controller shutdown timed out");
        drop(self.controller.take());
        drop(self.ipc.take());
        self.assert_config_unchanged();
        match self.upstream.accept() {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => panic!("cannot inspect local upstream: {error}"),
            Ok(_) => panic!("startup unexpectedly connected to the upstream"),
        }
    }
}

impl Drop for StartupFixture {
    fn drop(&mut self) {
        // 断言 panic 同样先取消并等待；超时保留目录，不能与悬空 worker 竞争删除。
        if !self.wait_for_exit() {
            if thread::panicking() {
                eprintln!(
                    "controller shutdown timed out; retained {}",
                    self.directory.display()
                );
            } else {
                panic!(
                    "controller shutdown timed out; retained {}",
                    self.directory.display()
                );
            }
            return;
        }
        drop(self.controller.take());
        drop(self.ipc.take());
        if let Err(error) = fs::remove_dir_all(&self.directory) {
            if thread::panicking() {
                eprintln!("startup fixture cleanup failed: {error}");
            } else {
                panic!("startup fixture cleanup failed: {error}");
            }
        }
    }
}

#[test]
fn launch_starts_saved_proxy_with_implicit_or_explicit_auto_start() {
    for omit_proxy in [true, false] {
        let mut fixture = StartupFixture::new();
        let saved = fixture.config();
        if omit_proxy {
            let text = format!(
                "# Keep this legacy layout unchanged.\r\nschema_version = 1\r\n\
                 [upstream]\r\nurl = \"{}\"\r\n\
                 [listen]\r\naddress = \"127.0.0.1\"\r\nport = {}\r\n\
                 [network]\r\nshutdown_grace_secs = 1\r\n",
                saved.upstream.url, saved.listen.port
            );
            fixture.write_config(text.as_bytes());
        } else {
            assert!(saved.proxy.auto_start);
            fixture.save(&saved);
        }
        fixture.spawn(app::Command::Launch, false);
        let loaded = fixture.next_event(EventKind::Settings);
        assert_eq!(loaded.config.as_ref(), Some(&saved));
        assert!(!loaded.running);
        assert!(loaded.message.contains("正在"), "{}", loaded.message);
        assert!(loaded.message.contains("已保存"), "{}", loaded.message);
        assert!(loaded.message.contains("自动启动"), "{}", loaded.message);
        // 不发送 GUI/IPC Start：必须由普通 Launch 的 Load 分支真正启动。
        fixture.expect_running();
        fixture.assert_listening();
        fixture.finish();
    }
}

#[test]
fn launch_preserves_opt_out_but_manual_and_ipc_start_still_work() {
    let mut fixture = StartupFixture::new();
    let mut saved = fixture.config();
    saved.proxy.auto_start = false;
    fixture.save(&saved);
    fixture.spawn(app::Command::Launch, false);
    let loaded = fixture.next_event(EventKind::Settings);
    assert_eq!(loaded.config.as_ref(), Some(&saved));
    assert!(!loaded.running);
    assert!(loaded.message.contains("关闭"), "{}", loaded.message);
    assert!(loaded.message.contains("自动启动"), "{}", loaded.message);
    fixture.assert_stopped();
    fixture.assert_no_events();

    // 兼容参数是未配置的默认草稿；手动启动也只能使用已保存会话。
    fixture
        .controller()
        .send(Command::Start(Box::default()))
        .unwrap();
    fixture.expect_running();
    fixture.assert_listening();

    let reply = fixture.control(Action::Stop);
    assert!(reply.ok && !reply.running, "{reply:?}");
    let stopping = fixture.event();
    assert!(stopping.running && stopping.message.contains("停止"));
    let stopped = fixture.event();
    assert!(!stopped.running && stopped.message.contains("停止"));
    fixture.assert_stopped();

    for action in [Action::Start, Action::Restart] {
        let reply = fixture.control(action);
        assert!(reply.ok && reply.running, "{reply:?}");
        fixture.expect_running();
        fixture.assert_listening();
    }
    fixture.finish();
}

#[test]
fn launch_without_usable_saved_config_never_listens_or_rewrites_config() {
    #[derive(Clone, Copy)]
    enum Input {
        Missing,
        Corrupt,
        EmptyUpstream,
    }

    for input in [Input::Missing, Input::Corrupt, Input::EmptyUpstream] {
        let mut fixture = StartupFixture::new();
        let expected = match input {
            Input::Missing => Some(Config::default()),
            Input::Corrupt => {
                fixture.write_config(b"# Do not overwrite this broken file.\nschema_version = [\n");
                None
            }
            Input::EmptyUpstream => {
                let mut saved = fixture.config();
                saved.upstream.url.clear();
                fixture.save(&saved);
                Some(saved)
            }
        };
        fixture.spawn(app::Command::Launch, matches!(input, Input::Corrupt));
        let loaded = fixture.next_event(EventKind::Settings);
        assert!(!loaded.running, "{}", loaded.message);
        assert_eq!(loaded.config, expected);
        match input {
            Input::Missing => assert!(
                loaded.message.contains("首次") || loaded.message.contains("未配置"),
                "{}",
                loaded.message
            ),
            Input::Corrupt => assert!(loaded.message.contains("失败"), "{}", loaded.message),
            Input::EmptyUpstream => assert!(
                loaded.message.contains("上游") && loaded.message.contains("未配置"),
                "{}",
                loaded.message
            ),
        }
        fixture.assert_stopped();
        fixture.assert_no_events();
        assert_eq!(
            fixture.signals.show.load(Ordering::Acquire),
            matches!(input, Input::Corrupt)
        );
        fixture.finish();
    }
}

fn seed_history(directory: &std::path::Path) {
    let mut service = crate::history::HistoryService::start(directory).unwrap();
    let handle = service.handle();
    for _ in 0..3 {
        assert_eq!(
            handle.try_record(super::test_record(&handle)),
            crate::history::TryRecord::Queued
        );
    }
    assert_eq!(service.stats().unwrap().records, 3);
    service.shutdown().unwrap();
}

#[test]
fn history_policy_for_another_directory_cannot_delete_records_or_rewrite_config() {
    let mut fixture = StartupFixture::new();
    let other = StartupFixture::new();
    seed_history(&fixture.directory);
    fixture.launch_saved(false);
    fixture
        .controller()
        .send(Command::HistoryConfigure {
            directory: other.directory.clone(),
            retention_days: 1,
            max_records: 1,
            confirmed: true,
        })
        .unwrap();
    let rejected = fixture.next_event(EventKind::HistoryPolicy);
    assert!(rejected.message.contains("目录已改变"));
    assert!(matches!(
        fixture.controller().history_events.try_recv(),
        Ok(HistoryResponse::Error { .. })
    ));
    fixture.controller().send(Command::HistoryStorage).unwrap();
    assert!(
        matches!(super::history_response(&fixture.controller().history_events), HistoryResponse::Storage { stats, .. } if stats.records == 3)
    );
    fixture.finish();
}

#[test]
fn reload_distinguishes_rejected_invalid_and_accepted_with_log_failure() {
    let mut fixture = StartupFixture::new();
    let mut saved = fixture.launch_saved(true);
    let reload = || {
        fixture.controller().send(Command::Load).unwrap();
        fixture.next_event(EventKind::Settings)
    };
    let rejected = reload();
    assert!(rejected.config_valid && rejected.running && rejected.config.is_none());
    assert!(fixture.control(Action::Stop).ok);
    fixture.event();
    fixture.event();
    let path = fixture.directory.join("config.toml");
    fs::write(&path, b"schema_version = [").unwrap();
    let invalid = reload();
    assert!(!invalid.config_valid && !invalid.running && invalid.config.is_none());
    fs::remove_file(&path).unwrap();
    saved.upstream.url.push_str("/updated");
    config::save_config_atomic(&path, &saved).unwrap();
    fs::create_dir(fixture.directory.join("logs/ai-relay.1.log")).unwrap();
    let partial = reload();
    assert!(partial.config_valid && !partial.running && partial.message.contains("日志"));
    assert_eq!(partial.config.as_ref(), Some(&saved));
    assert_eq!(config::load_config(&path).unwrap(), saved);
    assert!(!fixture.control(Action::Status).running);
    fixture.assert_no_events();
}

#[test]
fn ipc_progress_cannot_evict_a_committed_settings_snapshot() {
    let mut fixture = StartupFixture::new();
    let mut draft = fixture.launch_saved(false);
    draft.upstream.url.push_str("/updated");
    fixture
        .controller()
        .send(Command::SaveAndApply {
            config: Box::new(draft.clone()),
            plaintext_confirmed: false,
        })
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while fixture.controller().events.pending_len().0 == 0 {
        assert!(Instant::now() < deadline, "commit response timeout");
        thread::sleep(Duration::from_millis(5));
    }
    for _ in 0..6 {
        assert!(fixture.control(Action::Stop).ok);
    }
    assert!(!fixture.control(Action::Status).running);
    assert_eq!(fixture.controller().events.pending_len(), (8, 5));
    fixture.next_event(EventKind::Overflow);
    let committed = fixture.next_event(EventKind::Settings);
    assert_eq!(committed.config.as_ref(), Some(&draft));
    assert_eq!(
        config::load_config(&fixture.directory.join("config.toml")).unwrap(),
        draft
    );
    for _ in 0..7 {
        assert!(!fixture.event().running);
    }
    fixture.assert_no_events();
}

#[test]
fn corrupt_startup_allows_confirmed_restore_without_overwriting_the_backup() {
    let mut fixture = StartupFixture::new();
    let mut config = fixture.config();
    config.proxy.auto_start = false;
    config.history.max_records = 1;
    seed_history(&fixture.directory);
    let path = fixture.directory.join("config.toml");
    let backup = fixture.directory.join("config.toml.bak");
    config::save_config_atomic(&backup, &config).unwrap();
    let original_backup = fs::read(&backup).unwrap();
    let damaged = b"schema_version = [\n";
    fixture.write_config(damaged);
    fixture.spawn(app::Command::Launch, false);
    let failed = fixture.next_event(EventKind::Settings);
    assert!(!failed.running && failed.config.is_none());
    let file_command = |command| {
        let controller = fixture.controller();
        controller.send(command).unwrap();
        assert!(!fixture.next_event(EventKind::ConfigFile).running);
        controller.config_events.try_recv().unwrap()
    };
    assert!(matches!(
        file_command(Command::ConfigRestorePreview { backup: backup.clone() }),
        ConfigResponse::RestorePreview { backup: source, target, history_change: Some(policy) }
        if source == backup && target == path && policy == config.history
    ));
    assert!(matches!(
        file_command(Command::ConfigRestoreConfirm { confirmed: true, confirmed_history: None }),
        ConfigResponse::Error(message) if message.contains("历史")
    ));
    assert_eq!(fs::read(&path).unwrap(), damaged);
    let mut untouched = crate::history::HistoryService::start(&fixture.directory).unwrap();
    assert_eq!(untouched.stats().unwrap().records, 3);
    untouched.shutdown().unwrap();
    assert!(matches!(
        file_command(Command::ConfigRestorePreview {
            backup: backup.clone()
        }),
        ConfigResponse::RestorePreview { .. }
    ));
    fixture
        .controller()
        .send(Command::ConfigRestoreConfirm {
            confirmed: true,
            confirmed_history: Some(config.history.clone()),
        })
        .unwrap();
    let restored = fixture.next_event(EventKind::ConfigFile);
    assert_eq!(restored.config.as_ref(), Some(&config));
    assert!(restored.config_valid && !restored.running);
    let ConfigResponse::Restored {
        retained: Some(retained),
    } = fixture.controller().config_events.try_recv().unwrap()
    else {
        panic!("restore should retain the original damaged file");
    };
    fixture.controller().send(Command::HistoryStorage).unwrap();
    assert!(
        matches!(super::history_response(&fixture.controller().history_events), HistoryResponse::Storage { stats, .. } if stats.records == 1)
    );
    assert_eq!(fs::read(retained).unwrap(), damaged);
    assert_eq!(fs::read(&backup).unwrap(), original_backup);
    assert_eq!(config::load_config(&path).unwrap(), config);
    fixture.controller().send(Command::Load).unwrap();
    assert_eq!(
        fixture.next_event(EventKind::Settings).config.as_ref(),
        Some(&config)
    );
}

#[test]
fn rejected_migration_does_not_replace_draft_or_change_directory() {
    let mut fixture = StartupFixture::new();
    fixture.launch_saved(false);
    fixture
        .controller()
        .send(Command::ConfigMigrationConfirm { confirmed: true })
        .unwrap();
    let rejected = fixture.next_event(EventKind::ConfigFile);
    assert!(matches!(
        fixture.controller().config_events.try_recv(),
        Ok(ConfigResponse::Error(_))
    ));
    assert!(
        rejected.config.is_none(),
        "failed migration cannot repopulate settings"
    );
    fixture.finish();
}

#[test]
fn committed_history_policy_survives_backup_publication_failure_and_next_apply() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    let mut fixture = StartupFixture::new();
    let mut draft = fixture.launch_saved(false);
    draft.upstream.url.push_str("/draft");
    let backup = fixture.directory.join("config.toml.bak");
    fs::write(&backup, b"older backup").unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&backup)
        .unwrap();
    fixture
        .controller()
        .send(Command::HistoryConfigure {
            directory: fixture.directory.clone(),
            retention_days: 30,
            max_records: 80,
            confirmed: true,
        })
        .unwrap();
    let event = fixture.next_event(EventKind::HistoryPolicy);
    assert!(event.config.is_none(), "network draft must stay intact");
    drop(lock);
    assert_eq!(fs::read(&backup).unwrap(), b"older backup");
    let path = fixture.directory.join("config.toml");
    assert_eq!(
        config::load_config(&path).unwrap().history.retention_days,
        30
    );
    let result = fixture.controller().history_events.try_recv().unwrap();
    let HistoryResponse::PolicyChanged {
        report,
        backup_warning: Some(warning),
        ..
    } = result
    else {
        panic!("saved policy and warning must reach settings on backup failure");
    };
    assert!(warning.contains("备份发布失败") && warning.contains("旧配置保留于"));
    assert!(event.message.contains(&warning));
    draft.history.retention_days = report.options.retention_days;
    draft.history.max_records = report.options.max_records;
    let applied = fixture.apply(&draft);
    assert!(applied.running, "{}", applied.message);
    assert_eq!(config::load_config(&path).unwrap(), draft);
}

#[test]
fn rejected_apply_preserves_draft_and_running_configuration() {
    let mut fixture = StartupFixture::new();
    let mut draft = fixture.launch_saved(true);
    draft.upstream.url.clear();
    draft.proxy.auto_start = false;
    assert!(draft.validate_for_save().is_ok());
    assert!(draft.validate_for_start().is_err());
    let mut lan_draft = draft.clone();
    lan_draft.listen.address = "0.0.0.0".parse().unwrap();
    for command in [
        Command::SaveAndApply {
            config: Box::new(draft),
            plaintext_confirmed: false,
        },
        Command::ConfirmLanStart {
            directory: fixture.directory.clone(),
            config: Box::new(lan_draft),
            plaintext_confirmed: false,
            action: LanAction::SaveAndApply,
            consent: LanConsent::Remember,
        },
    ] {
        fixture.controller().send(command).unwrap();
        let rejected = fixture.next_event(EventKind::Settings);
        assert!(
            rejected.message.contains("校验失败"),
            "{}",
            rejected.message
        );
        assert!(rejected.running);
        assert!(rejected.config.is_none(), "must not repopulate the draft");
        fixture.assert_config_unchanged();
    }
    fixture.finish();
}

#[test]
fn external_edit_rejects_apply_without_replacing_draft_or_disk() {
    let mut fixture = StartupFixture::new();
    let saved = fixture.launch_saved(false);
    let path = fixture.directory.join("config.toml");
    let mut external = saved.clone();
    external.network.connect_timeout_secs += 1;
    config::save_config_atomic(&path, &external).unwrap();
    let mut draft = saved;
    draft.upstream.url.push_str("/draft");
    let rejected = fixture.apply(&draft);
    assert!(rejected.message.contains("外部"));
    assert!(!rejected.running);
    assert_eq!(config::load_config(&path).unwrap(), external);
    assert!(rejected.config.is_none(), "must not repopulate the draft");
}

#[test]
fn unchanged_apply_with_blocked_backup_is_not_a_commit() {
    let mut fixture = StartupFixture::new();
    let saved = fixture.launch_saved(true);
    // A directory in the backup slot is rejected before atomic replacement.
    fs::create_dir(fixture.directory.join("config.toml.bak")).unwrap();
    let failed = fixture.apply(&saved);
    assert!(failed.running, "{}", failed.message);
    assert!(failed.message.contains("保存失败"));
    assert!(failed.config.is_none());
    assert_eq!(
        config::load_config(&fixture.directory.join("config.toml")).unwrap(),
        saved
    );
}

#[test]
fn committed_apply_with_log_failure_returns_the_new_snapshot() {
    let mut fixture = StartupFixture::new();
    fs::write(fixture.directory.join("logs"), b"not a directory").unwrap();
    fixture.spawn(app::Command::Launch, false);
    assert_eq!(
        fixture.next_event(EventKind::Settings).config,
        Some(Config::default())
    );
    let draft = fixture.config();
    let failed = fixture.apply(&draft);
    assert!(
        !failed.running && failed.message.contains("日志"),
        "{}",
        failed.message
    );
    assert_eq!(failed.config.as_ref(), Some(&draft));
    assert_eq!(
        config::load_config(&fixture.directory.join("config.toml")).unwrap(),
        draft
    );
}

#[test]
fn committed_apply_with_occupied_port_returns_the_new_snapshot_and_can_roll_back() {
    let mut fixture = StartupFixture::new();
    let saved = fixture.launch_saved(false);
    let mut draft = saved.clone();
    draft.listen.port = fixture.upstream.local_addr().unwrap().port();
    let failed = fixture.apply(&draft);
    assert!(!failed.running && failed.message.contains("启动失败"));
    assert!(failed.message.contains("Rollback"));
    assert_eq!(failed.config.as_ref(), Some(&draft));
    let path = fixture.directory.join("config.toml");
    assert_eq!(config::load_config(&path).unwrap(), draft);
    fixture
        .controller()
        .send(Command::Rollback { confirmed: true })
        .unwrap();
    let restored = fixture.next_event(EventKind::Settings);
    assert!(restored.running, "{}", restored.message);
    assert_eq!(restored.config.as_ref(), Some(&saved));
    assert_eq!(config::load_config(&path).unwrap(), saved);
}

#[test]
fn lan_remembered_is_manual_only_across_launches_and_can_be_revoked_while_running() {
    let mut fixture = StartupFixture::new();
    let saved = fixture.lan_config();
    fixture.save(&saved);
    fixture.spawn(app::Command::Launch, false);
    assert!(!fixture.next_event(EventKind::Settings).lan_remembered);
    let rejected = fixture.lan(&saved, LanAction::Start, LanConsent::Reuse);
    assert!(!rejected.running && !rejected.lan_remembered);
    let started = fixture.lan(&saved, LanAction::Start, LanConsent::Remember);
    assert!(
        started.running && started.lan_remembered,
        "{}",
        started.message
    );
    fixture.assert_listening();
    fixture.finish();

    fixture.spawn(app::Command::Launch, true);
    let loaded = fixture.next_event(EventKind::Settings);
    assert!(loaded.lan_remembered && !loaded.running);
    assert!(loaded.message.contains("手动"));
    fixture.assert_stopped();
    for action in [Action::Start, Action::Restart] {
        let reply = fixture.control(action);
        assert!(!reply.ok && !reply.running);
        assert!(!fixture.event().running);
    }
    for action in [LanAction::Start, LanAction::Restart] {
        let event = fixture.lan(&saved, action, LanConsent::Reuse);
        assert!(event.running && event.lan_remembered, "{}", event.message);
        assert!(event.config.is_none());
        fixture.assert_listening();
    }
    let denied = fixture.control(Action::Restart);
    assert!(!denied.ok && denied.running);
    assert!(fixture.event().running);
    fixture
        .controller()
        .send(Command::ForgetLanConsent {
            directory: fixture.directory.clone(),
        })
        .unwrap();
    let revoked = fixture.next_event(EventKind::Settings);
    assert!(revoked.running && !revoked.lan_remembered && revoked.config.is_none());
    let denied = fixture.lan(&saved, LanAction::Restart, LanConsent::Reuse);
    assert!(denied.running && denied.message.contains("风险"));
    fixture.assert_listening();
    fixture.finish();
    fixture.spawn(app::Command::Launch, false);
    assert!(!fixture.next_event(EventKind::Settings).lan_remembered);
    fixture.assert_stopped();
    fixture.finish();
}

#[test]
fn lan_apply_keeps_cosmetic_changes_but_never_reuses_or_revives_a_changed_scope() {
    let mut fixture = StartupFixture::new();
    let mut saved = fixture.lan_config();
    fixture.spawn(app::Command::Launch, false);
    assert!(!fixture.next_event(EventKind::Settings).lan_remembered);
    let apply = |config: &Config, consent| fixture.lan(config, LanAction::SaveAndApply, consent);
    let first = apply(&saved, LanConsent::Remember);
    assert!(first.running && first.lan_remembered, "{}", first.message);
    saved.ui.theme = config::ThemeMode::Dark;
    saved.logging.access_log = false;
    let cosmetic = apply(&saved, LanConsent::Reuse);
    assert!(
        cosmetic.running && cosmetic.lan_remembered,
        "{}",
        cosmetic.message
    );
    let mut changed = saved.clone();
    changed.access.client_token = config::SecretString::new("synthetic-changed-client");
    let denied = apply(&changed, LanConsent::Reuse);
    assert!(denied.running && denied.lan_remembered && denied.config.is_none());
    assert_eq!(
        config::load_config(&fixture.directory.join("config.toml")).unwrap(),
        saved
    );
    let once = apply(&changed, LanConsent::Once);
    assert!(once.running && !once.lan_remembered, "{}", once.message);
    assert!(
        !fixture
            .directory
            .join(config::lan_consent::FILE_NAME)
            .exists()
    );
    let restored = apply(&saved, LanConsent::Once);
    assert!(restored.running && !restored.lan_remembered);
    assert!(!config::lan_consent::remembered(&fixture.directory, &saved));
}

#[test]
fn lan_reuse_checks_disk_and_saved_snapshot_before_stopping_or_saving() {
    let mut fixture = StartupFixture::new();
    let saved = fixture.lan_config();
    fixture.save(&saved);
    fixture.spawn(app::Command::Launch, false);
    fixture.next_event(EventKind::Settings);
    let started = fixture.lan(&saved, LanAction::Start, LanConsent::Remember);
    assert!(started.running && started.lan_remembered);
    let mut draft = saved.clone();
    draft.listen.port = fixture.upstream.local_addr().unwrap().port();
    let stale = fixture.lan(&draft, LanAction::Restart, LanConsent::Remember);
    assert!(stale.running && stale.message.contains("草稿"));
    fixture.assert_listening();
    let path = fixture.directory.join(config::lan_consent::FILE_NAME);
    fs::write(&path, b"unrecognized").unwrap();
    let denied = fixture.lan(&saved, LanAction::Restart, LanConsent::Reuse);
    assert!(denied.running && !denied.lan_remembered && denied.message.contains("失效"));
    fixture.assert_listening();
    let explicit = fixture.lan(&saved, LanAction::Restart, LanConsent::Remember);
    assert!(explicit.running && !explicit.lan_remembered && explicit.message.contains("未能记住"));
    assert_eq!(fs::read(path).unwrap(), b"unrecognized");
    fixture.assert_listening();
    fixture.finish();
}

#[test]
fn lan_scope_change_rechecks_a_record_that_was_locked_during_load() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut fixture = StartupFixture::new();
    let saved = fixture.lan_config();
    fixture.save(&saved);
    config::lan_consent::remember(&fixture.directory, &saved).unwrap();
    let path = fixture.directory.join(config::lan_consent::FILE_NAME);
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    fixture.spawn(app::Command::Launch, false);
    assert!(!fixture.next_event(EventKind::Settings).lan_remembered);
    drop(lock);
    let mut draft = saved.clone();
    draft.upstream.url.push_str("/changed");
    let applied = fixture.lan(&draft, LanAction::SaveAndApply, LanConsent::Once);
    assert!(
        applied.running && !applied.lan_remembered,
        "{}",
        applied.message
    );
    assert!(!path.exists());
}

#[test]
fn lan_locked_revocation_after_transfer_reports_actual_config_and_retained_path() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    for restore in [false, true] {
        let mut fixture = StartupFixture::new();
        let saved = fixture.lan_config();
        fixture.save(&saved);
        config::lan_consent::remember(&fixture.directory, &saved).unwrap();
        let mut next = fixture.config();
        next.proxy.auto_start = false;
        let (preview, confirm) = if restore {
            let backup = fixture.directory.join("config.toml.bak");
            config::save_config_atomic(&backup, &next).unwrap();
            (
                Command::ConfigRestorePreview { backup },
                Command::ConfigRestoreConfirm {
                    confirmed: true,
                    confirmed_history: None,
                },
            )
        } else {
            (
                Command::ConfigImportPreview {
                    text: config::export_redacted_config(&next).unwrap(),
                },
                Command::ConfigImportConfirm {
                    confirmed: true,
                    plaintext_confirmed: false,
                },
            )
        };
        fixture.spawn(app::Command::Launch, false);
        assert!(fixture.next_event(EventKind::Settings).lan_remembered);
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(fixture.directory.join(config::lan_consent::FILE_NAME))
            .unwrap();
        let controller = fixture.controller();
        controller.send(preview).unwrap();
        fixture.next_event(EventKind::ConfigFile);
        assert!(matches!(
            controller.config_events.try_recv().unwrap(),
            ConfigResponse::RestorePreview { .. } | ConfigResponse::ImportPreview { .. }
        ));
        controller.send(confirm).unwrap();
        let event = fixture.next_event(EventKind::ConfigFile);
        assert!(!event.running && !event.lan_remembered);
        assert_eq!(event.config, Some(next.clone()));
        assert_eq!(
            config::load_config(&fixture.directory.join("config.toml")).unwrap(),
            next
        );
        let ConfigResponse::CommittedWarning(warning) =
            controller.config_events.try_recv().unwrap()
        else {
            panic!("missing warning about the old authorization");
        };
        assert!(warning.contains("未能撤销"));
        if restore {
            let retained = warning.split_once("保留副本：").unwrap().1;
            assert_eq!(
                fs::read(retained).unwrap(),
                fixture.original_config.as_ref().unwrap().as_slice()
            );
        }
        drop(lock);
    }
}

#[test]
fn lan_failed_bind_never_remembers_confirmation() {
    let mut fixture = StartupFixture::new();
    let mut saved = fixture.lan_config();
    // Windows 允许通配地址与特定地址共享端口，改用未分配给本机的文档专用地址。
    saved.listen.address = "2001:db8::a1:fe1a".parse().unwrap();
    fixture.save(&saved);
    fixture.spawn(app::Command::Launch, false);
    fixture.next_event(EventKind::Settings);
    let failed = fixture.lan(&saved, LanAction::Start, LanConsent::Remember);
    assert!(
        !failed.running && !failed.lan_remembered,
        "{}",
        failed.message
    );
    assert!(failed.message.contains("监听"));
    assert!(
        !fixture
            .directory
            .join(config::lan_consent::FILE_NAME)
            .exists()
    );
    fixture.finish();
}

#[test]
fn lan_record_is_bound_to_directory_and_risk_fields_and_rejects_invalid_data() {
    use config::lan_consent::{FILE_NAME, forget, remember, remembered};
    let fixture = StartupFixture::new();
    let directory = &fixture.directory;
    let config = fixture.lan_config();
    remember(directory, &config).unwrap();
    assert!(remembered(directory, &config));
    let path = directory.join(FILE_NAME);
    let record = fs::read(&path).unwrap();
    let secret = config.access.client_token.expose_secret().as_bytes();
    assert!(!record.windows(secret.len()).any(|part| part == secret));
    let other = StartupFixture::new();
    fs::write(other.directory.join(FILE_NAME), &record).unwrap();
    assert!(!remembered(&other.directory, &config));
    assert!(forget(&other.directory, &config).is_err());
    let changes: &[fn(&mut Config)] = &[
        |c| c.listen.address = std::net::Ipv6Addr::UNSPECIFIED.into(),
        |c| c.listen.port = c.listen.port.saturating_sub(1),
        |c| c.upstream.url.push_str("/changed"),
        |c| c.keys.upstream_api_key = config::SecretString::new("synthetic-key"),
        |c| c.access.whitelist.clear(),
        |c| c.access.client_token_enabled = false,
        |c| c.access.client_token = config::SecretString::new("synthetic-other-client"),
        |c| c.proxy.forward_enabled = true,
        |c| c.proxy.connect_enabled = true,
        |c| c.proxy.connect_allowed_ports.push(8443),
        |c| c.cors.enabled = true,
        |c| c.network.max_active_requests += 1,
        |c| c.storage.secrets = config::SecretStorage::Plaintext,
    ];
    for change in changes {
        let mut changed = config.clone();
        change(&mut changed);
        assert!(!config::lan_consent::same_scope(&config, &changed));
        assert!(!remembered(directory, &changed));
        assert!(forget(directory, &changed).is_err());
    }
    assert_eq!(fs::read(&path).unwrap(), record);
    for damaged in [
        Vec::new(),
        record[..record.len() / 2].to_vec(),
        vec![0; 65_537],
    ] {
        fs::write(&path, &damaged).unwrap();
        assert!(!remembered(directory, &config));
        assert!(forget(directory, &config).is_err());
        assert!(remember(directory, &config).is_err());
        assert_eq!(fs::read(&path).unwrap(), damaged);
    }
}

#[test]
fn launch_and_cli_never_bind_unconfirmed_non_loopback_config() {
    for command in [
        app::Command::Launch,
        app::Command::Start,
        app::Command::Restart,
    ] {
        let mut fixture = StartupFixture::new();
        let mut saved = fixture.config();
        saved.listen.address = "0.0.0.0".parse().unwrap();
        saved.proxy.auto_start = command == app::Command::Launch;
        fixture.save(&saved);
        fixture.spawn(command, command != app::Command::Launch);
        let loaded = fixture.next_event(EventKind::Settings);
        assert!(!loaded.running);
        assert_eq!(loaded.config.as_ref(), Some(&saved));
        if command == app::Command::Launch {
            assert!(loaded.message.contains("非回环"), "{}", loaded.message);
            assert!(loaded.message.contains("手动"), "{}", loaded.message);
            assert!(loaded.message.contains("风险"), "{}", loaded.message);
            fixture.assert_stopped();
            fixture.assert_no_events();
            // 已有主实例的 CLI 同样不能绕过 GUI 风险确认。
            for action in [Action::Start, Action::Restart] {
                let reply = fixture.control(action);
                assert!(!reply.ok && !reply.running, "{reply:?}");
                assert!(reply.message.contains("非回环") && reply.message.contains("风险"));
                let failed = fixture.event();
                assert!(!failed.running);
                assert!(failed.message.contains("非回环") && failed.message.contains("风险"));
            }
        } else {
            let failed = fixture.event();
            assert!(!failed.running);
            assert!(failed.message.contains("非回环") && failed.message.contains("风险"));
        }
        fixture.assert_stopped();
        fixture.assert_no_events();
        assert!(fixture.signals.show.load(Ordering::Acquire));
        fixture.finish();
    }
}

#[test]
fn occupied_port_reports_failure_shows_gui_and_does_not_retry_when_released() {
    let mut fixture = StartupFixture::new();
    let occupied = fixture.reservation.take().unwrap();
    let saved = fixture.config();
    fixture.save(&saved);
    fixture.spawn(app::Command::Launch, true);
    let loaded = fixture.next_event(EventKind::Settings);
    assert!(!loaded.running);
    assert_eq!(loaded.config.as_ref(), Some(&saved));
    assert!(loaded.message.contains("自动启动"), "{}", loaded.message);
    let failed = fixture.event();
    assert!(!failed.running);
    assert!(failed.message.contains("失败"), "{}", failed.message);
    assert!(failed.message.contains("监听") || failed.message.contains("端口"));
    assert!(fixture.signals.show.load(Ordering::Acquire));
    let reply = fixture.control(Action::Status);
    assert!(reply.ok && !reply.running, "{reply:?}");
    fixture.assert_config_unchanged();

    drop(occupied);
    // 保持端口空闲，跨越多个命令轮询和至少一个概览 tick；不靠再次占用端口阻止重试。
    let deadline = Instant::now() + Duration::from_millis(1200);
    loop {
        fixture.assert_stopped();
        fixture.assert_no_events();
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    fixture
        .controller()
        .send(Command::Start(Box::default()))
        .unwrap();
    fixture.expect_running();
    fixture.assert_listening();
    fixture.finish();
}

#[test]
fn initial_cli_start_and_restart_override_saved_auto_start_opt_out() {
    for command in [app::Command::Start, app::Command::Restart] {
        let mut fixture = StartupFixture::new();
        let mut saved = fixture.config();
        saved.proxy.auto_start = false;
        fixture.save(&saved);
        fixture.spawn(command, true);
        let loaded = fixture.next_event(EventKind::Settings);
        assert!(!loaded.running);
        assert_eq!(loaded.config.as_ref(), Some(&saved));
        fixture.expect_running();
        fixture.assert_listening();
        assert!(!fixture.signals.show.load(Ordering::Acquire));
        assert!(fixture.control(Action::Stop).ok);
        fixture.event();
        assert!(!fixture.event().running);
        fixture.controller().send(Command::Load).unwrap();
        let reload = fixture.next_event(EventKind::Settings);
        assert_eq!(reload.config.as_ref(), Some(&saved));
        fixture.assert_stopped();
        fixture.assert_no_events();
        fixture.finish();
    }
}
