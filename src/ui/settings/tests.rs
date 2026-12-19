#[path = "tests/lifecycle.rs"]
mod lifecycle_tests;
#[path = "tests/numeric.rs"]
mod numeric_tests;
#[path = "tests/secret.rs"]
mod secret_tests;

use super::draft::field_value;
use super::*;
use crate::{config::Config, windows::Font};
use windows_sys::Win32::{
    Foundation::SIZE,
    Graphics::Gdi::{
        ClientToScreen, CreateCompatibleDC, DT_CALCRECT, DT_EDITCONTROL, DT_NOPREFIX, DT_WORDBREAK,
        DeleteDC, DrawTextW, GetTextExtentPoint32W, HDC, HFONT, SelectObject,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::Controls::{EM_GETRECT, TCM_GETITEMCOUNT, TCM_GETITEMRECT},
};

#[test]
fn directory_action_requires_initialized_scope_and_idle_controller() {
    let mut settings = Settings::default();
    assert!(!settings.data_directory_available());
    settings.scope = Some(std::env::temp_dir());
    assert!(!settings.data_directory_available());
    settings.locked = true;
    assert!(settings.data_directory_available());
    settings.busy = true;
    assert!(!settings.data_directory_available());
    settings.busy = false;
    settings.pending_action = Some(EventKind::ConfigFile);
    assert!(!settings.data_directory_available());
    settings.pending_action = None;
    let (_sender, receiver) = std::sync::mpsc::channel();
    settings.file_task = Some(receiver);
    assert!(!settings.data_directory_available());
    settings.file_task = None;
    settings.scope = None;
    assert!(!settings.data_directory_available());
}

struct NativeSettings {
    parent: HWND,
    settings: Settings,
}
impl NativeSettings {
    fn new() -> Self {
        static REGISTER: std::sync::Once = std::sync::Once::new();
        // SAFETY: This test creates/destroys its own hidden windows on this thread.
        // The process-lifetime class has no state; its procedure only routes Choices.
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = windows_sys::w!("AIRelay.Settings.Tests");
            REGISTER.call_once(|| {
                let class = WNDCLASSW {
                    lpfnWndProc: Some(settings_test_proc),
                    hInstance: instance,
                    lpszClassName: class,
                    ..Default::default()
                };
                assert_ne!(RegisterClassW(&class), 0);
            });
            let parent = CreateWindowExW(
                0,
                class,
                null(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                1600,
                1800,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            assert!(!parent.is_null());
            let mut native = Self {
                parent,
                settings: Settings::default(),
            };
            native.settings.create(parent, instance).unwrap();
            native.settings.populate(Config::default());
            native.settings.busy = false;
            native.settings.enable();
            native.settings.show_page(3);
            native
        }
    }
}
impl Drop for NativeSettings {
    fn drop(&mut self) {
        // SAFETY: Parent and all children belong to this test's creating thread.
        unsafe { DestroyWindow(self.parent) };
    }
}
unsafe extern "system" fn settings_test_proc(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    // SAFETY: The window manager supplies the live notification for this call.
    unsafe {
        if message == WM_NOTIFY && choices::notify(l) {
            return 0;
        }
        if message == WM_COMMAND && w >> 16 == 0 {
            let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Settings;
            if !pointer.is_null() && w as u32 == KEY_VISIBILITY {
                (*pointer).toggle_key_visibility();
                PostMessageW(hwnd, WM_APP + 120, w, l);
                return 0;
            }
        }
        DefWindowProcW(hwnd, message, w, l)
    }
}
fn native_rect(control: HWND) -> RECT {
    let mut rect = RECT::default();
    // SAFETY: The test owns this live child and provides a writable rectangle.
    assert_ne!(unsafe { GetWindowRect(control, &mut rect) }, 0);
    rect
}
fn visible(control: HWND) -> bool {
    // Parent stays hidden to avoid affecting the desktop; inspect the child's own style.
    // SAFETY: The test owns this live child on the current thread.
    unsafe { GetWindowLongPtrW(control, GWL_STYLE) as u32 & WS_VISIBLE != 0 }
}

#[test]
fn native_auto_start_checkbox_keeps_saved_preference_and_login_separate() {
    let mut native = NativeSettings::new();
    let settings = &mut native.settings;
    assert!(settings.config.as_ref().unwrap().proxy.auto_start);
    // SAFETY: Test-owned hidden controls, scalar checkbox messages only; no system Startup access.
    unsafe {
        assert_eq!(GetDlgCtrlID(settings.auto_start) as u32, AUTO_START);
        assert_eq!(
            text(settings.auto_start),
            "打开软件后自动启动代理（使用已保存配置）"
        );
        assert_eq!(GetDlgCtrlID(settings.login) as u32, LOGIN);
        let login = SendMessageW(settings.login, BM_GETCHECK, 0, 0);
        for enabled in [true, false] {
            let mut saved = Config::default();
            saved.proxy.auto_start = enabled;
            settings.populate(saved.clone());
            assert_eq!(
                SendMessageW(settings.auto_start, BM_GETCHECK, 0, 0),
                isize::from(enabled)
            );
            select(settings.category, 4);
            settings.show_page(3);
            assert!(visible(settings.auto_start));
            assert_eq!(settings.draft().unwrap(), saved);
            // 隐藏父窗口不参与真实点击；直接设置草稿勾选状态，验证读取与切页保留。
            SendMessageW(settings.auto_start, BM_SETCHECK, usize::from(!enabled), 0);
            for category in [0, 5, 4] {
                select(settings.category, category);
                settings.show_page(3);
                assert_eq!(visible(settings.auto_start), category == 4);
                let draft = settings.draft().unwrap();
                assert_eq!(draft.proxy.auto_start, !enabled);
                assert_eq!(draft.system, saved.system);
                assert_eq!(SendMessageW(settings.login, BM_GETCHECK, 0, 0), login);
                assert_eq!(settings.config.as_ref(), Some(&saved));
            }
            settings.populate(saved.clone());
            assert_eq!(settings.draft().unwrap(), saved);
        }
    }
}

#[test]
fn lan_overview_waits_for_loaded_settings_before_enabling_start() {
    let mut native = super::super::tests::NativeState::new();
    let state = &mut *native.state;
    let buttons = || {
        // SAFETY: NativeState owns both live child windows on this thread.
        unsafe {
            (
                is_enabled(state.tabs.start) != 0,
                is_enabled(state.tabs.stop) != 0,
            )
        }
    };
    assert_eq!(buttons(), (false, false));
    let mut saved = Config::default();
    saved.listen.address = std::net::Ipv4Addr::UNSPECIFIED.into();
    state.settings.populate(saved);
    state.settings.lan_remembered = true;
    state.settings.busy = false;
    state.settings.sync_overview(&state.tabs);
    assert_eq!(buttons(), (true, false));
}

#[test]
fn lan_remembered_uses_saved_values_and_reset_is_available_only_for_the_saved_scope() {
    let mut native = NativeSettings::new();
    let settings = &mut native.settings;
    let mut saved = Config::default();
    saved.listen.address = std::net::Ipv4Addr::UNSPECIFIED.into();
    settings.populate(saved.clone());
    settings.scope = Some(std::env::temp_dir());
    select(settings.category, 1);
    settings.show_page(3);
    // SAFETY: NativeSettings owns this parent and its controls on the test thread.
    let reset = unsafe { GetDlgItem(native.parent, FORGET_LAN as i32) };
    assert!(!reset.is_null() && visible(reset));
    let enabled = || {
        // SAFETY: The test owns the live button and only queries its enabled state.
        unsafe { is_enabled(reset) != 0 }
    };
    assert!(!settings.can_reuse_lan(&saved) && !enabled());
    settings.lan_remembered = true;
    settings.enable();
    assert!(enabled());
    select(settings.theme, 2);
    assert!(settings.can_reuse_lan(&settings.draft().unwrap()));
    set_text(settings.port, "8081");
    assert!(!settings.can_reuse_lan(&settings.draft().unwrap()));
    assert!(settings.can_reuse_lan(settings.config.as_ref().unwrap()));
    settings.busy = true;
    settings.enable();
    assert!(!enabled());
    settings.busy = false;
    settings.scope = None;
    settings.enable();
    assert!(!enabled() && !settings.can_reuse_lan(&saved));
}

#[test]
fn login_startup_probe_cannot_replace_proxy_launch_result() {
    use super::events::proxy_status;
    use crate::app::controller::EventKind;
    for message in [
        "配置已加载；正在使用已保存配置自动启动代理……",
        "配置已加载；已关闭打开软件后自动启动代理，可手动启动。",
        "操作失败：无法监听指定 IP 和端口，请检查地址、端口占用及权限。",
        "配置已加载；非回环监听需要手动启动并确认风险，未自动启动。",
        "操作失败：保存应用不得改变登录自启；请单独操作。",
        "操作失败：历史保留策略已独立变更；旧草稿不能覆盖或触发清理。",
    ] {
        let status = proxy_status(EventKind::Settings, false, message).unwrap();
        assert!(status.starts_with("代理状态：已停止\r\n"));
        assert!(status.ends_with(message));
    }
    let running = "代理运行中；实际监听回环地址，使用已保存配置。";
    assert_eq!(
        proxy_status(EventKind::Operation, true, running).unwrap(),
        format!("代理状态：运行中\r\n{running}")
    );
    for kind in [
        EventKind::Autostart,
        EventKind::HistoryPolicy,
        EventKind::ConfigFile,
    ] {
        assert!(proxy_status(kind, false, "操作失败").is_none());
        assert!(proxy_status(kind, true, "操作完成").is_none());
    }
}

#[test]
fn rollback_and_chained_load_lock_drafts_until_the_matching_completion() {
    use crate::app::controller::Command;
    use std::sync::mpsc;
    let mut native = super::super::tests::NativeState::new();
    let (_tx, rx) = mpsc::channel();
    native.state.controller = Controller::spawn(
        Options {
            config_dir: Some(native.directory.clone()),
            ..Options::default()
        },
        rx,
        Arc::new(Signals::default()),
    )
    .unwrap();
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    let receive = |controller: &Controller| loop {
        if let Ok(event) = controller.events.try_recv() {
            break event;
        }
        assert!(Instant::now() < deadline, "controller did not reply");
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let loaded = receive(&native.state.controller);
    native.state.settings.populate(loaded.config.unwrap());
    native.state.settings.busy = false;
    for command in [Command::Rollback { confirmed: true }, Command::Load] {
        let state = &mut *native.state;
        state
            .settings
            .send_command(&state.controller, &mut state.logs, command)
            .unwrap();
        assert!(state.settings.busy && state.logs.options_locked());
        events::finish_operation(&mut state.settings, &mut state.logs, EventKind::Operation);
        assert!(state.settings.busy && state.logs.options_locked());
        let event = receive(&state.controller);
        assert_eq!(event.kind, EventKind::Settings);
        events::finish_operation(&mut state.settings, &mut state.logs, event.kind);
        assert!(!state.settings.busy && !state.logs.options_locked());
    }
    assert!(!native.state.settings_pending());
    native.state.settings.pending_action = Some(EventKind::Autostart);
    assert!(native.state.settings_pending());
    native.state.settings.pending_action = None;
    native.state.logs.lock_options(true);
    set_text(native.state.settings.port, "");
    let state = &raw mut *native.state;
    // SAFETY: The fixture owns both the stable state and private HWND. Replace only the dialog.
    unsafe {
        request_gui_exit(native.hwnd, state, |_, _| {
            panic!("must wait for the commit")
        });
        assert!((*state).exit_after_settings.is_some() && (*state).exiting.is_none());
        (*state).exit_after_settings = Some(Instant::now());
        request_gui_exit(native.hwnd, state, |_, message| {
            assert!(message.contains("不能撤销"));
            false
        });
        assert!((*state).exit_after_settings.is_none() && (*state).exiting.is_none());
        request_gui_exit(native.hwnd, state, |_, _| panic!("still locked"));
        (*state).logs.lock_options(false);
        SendMessageW(native.hwnd, WM_TIMER, 1, 0);
        let mut msg = MSG::default();
        assert_ne!(
            PeekMessageW(&mut msg, native.hwnd, WM_COMMAND, WM_COMMAND, PM_REMOVE),
            0
        );
        assert_eq!(msg.wParam, EXIT_COMMAND as usize);
        request_gui_exit(native.hwnd, state, |_, message| {
            assert!(message.contains("退出将丢弃"));
            false
        });
        assert!((*state).exit_after_settings.is_none() && (*state).exiting.is_none());
    }
    native.state.controller.request_exit();
    while !native.state.controller.is_finished() {
        assert!(Instant::now() < deadline, "controller shutdown timed out");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn unrelated_results_do_not_unlock_an_inflight_settings_draft() {
    use crate::app::controller::EventKind;
    let mut native = super::super::tests::NativeState::new();
    let state = &mut *native.state;
    for done in [EventKind::Settings, EventKind::ConfigFile] {
        state.settings.pending_action = (done == EventKind::ConfigFile).then_some(done);
        state.settings.disable();
        state.logs.lock_options(true);
        for other in [
            EventKind::Operation,
            EventKind::HistoryPolicy,
            EventKind::Autostart,
            EventKind::Overflow,
        ] {
            events::finish_operation(&mut state.settings, &mut state.logs, other);
            assert!(state.settings.busy && state.logs.options_locked());
        }
        events::finish_operation(&mut state.settings, &mut state.logs, done);
        assert!(!state.settings.busy && !state.logs.options_locked());
    }
}

struct MeasureDc(HDC);
impl Drop for MeasureDc {
    fn drop(&mut self) {
        // SAFETY: This private DC is released before the test-owned font, even on panic.
        unsafe { DeleteDC(self.0) };
    }
}

impl MeasureDc {
    fn new(font: HFONT) -> Self {
        // SAFETY: The test keeps the font alive until after this private DC is released.
        unsafe {
            let dc = Self(CreateCompatibleDC(null_mut()));
            assert!(!dc.0.is_null());
            assert!(!SelectObject(dc.0, font).is_null());
            dc
        }
    }

    fn assert_line(&self, caption: &str, width: i32, height: i32) {
        let label = wide(caption);
        let mut extent = SIZE::default();
        // SAFETY: The DC borrows the test font; label and output live through the call.
        assert_ne!(
            unsafe {
                GetTextExtentPoint32W(self.0, label.as_ptr(), label.len() as i32 - 1, &mut extent)
            },
            0
        );
        assert!(
            extent.cx <= width && extent.cy <= height,
            "{caption:?} needs {}×{} px, available {width}×{height}",
            extent.cx,
            extent.cy
        );
    }

    fn assert_caption(&self, control: HWND, rect: RECT, dpi: u32) {
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        // SAFETY: Only test-owned labels and buttons are read. Measurement uses
        // their assigned font, without ellipsis or a clipped drawing rectangle.
        unsafe {
            let mut class = [0u16; 32];
            let len = GetClassNameW(control, class.as_mut_ptr(), class.len() as i32);
            assert!(len > 0);
            let class = String::from_utf16_lossy(&class[..len as usize]);
            if class.eq_ignore_ascii_case("BUTTON") {
                let inset = if GetDlgCtrlID(control) as u32 == KEY_VISIBILITY {
                    scale(42, dpi)
                } else if GetWindowLongPtrW(control, GWL_STYLE) as u32 & BS_TYPEMASK as u32
                    == BS_AUTOCHECKBOX as u32
                {
                    scale(38, dpi) + scale(9, dpi)
                } else {
                    2 * scale(8, dpi)
                };
                self.assert_line(&text(control).replace('&', ""), width - inset, height);
            } else if class.eq_ignore_ascii_case("STATIC") {
                let caption = text(control);
                if height <= scale(32, dpi) {
                    self.assert_line(&caption, width, height);
                } else {
                    let mut bounds = RECT {
                        right: width,
                        ..Default::default()
                    };
                    assert!(
                        DrawTextW(
                            self.0,
                            wide(&caption).as_ptr(),
                            -1,
                            &mut bounds,
                            DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX | DT_EDITCONTROL
                        ) > 0
                    );
                    assert!(
                        bounds.right <= width && bounds.bottom <= height,
                        "DPI {dpi}: {caption:?} needs {}×{} px, available {width}×{height}",
                        bounds.right,
                        bounds.bottom
                    );
                }
            }
        }
    }
}

#[test]
fn native_categories_fit_common_dpi_without_overlapping_or_losing_drafts() {
    let fonts = [96, 120, 144, 168, 192].map(|dpi| (dpi, Font::new(dpi).unwrap()));
    let mut native = NativeSettings::new();
    let settings = &mut native.settings;
    set_text(settings.url, "https://draft.invalid/v1");
    let token = settings
        .fields
        .iter()
        .find(|(_, _, field)| *field == "client_token")
        .unwrap()
        .0;
    set_text(token, "synthetic-unsaved-client-token");
    set_text(
        settings.directory,
        "实际数据目录：测试数据／AI Relay／临时设置与历史记录／便携预览／配置备份与日志\r\n配置版本：1；切换存储模式请求后台迁移检查，拒绝时不会改文件。",
    );
    set_text(
        settings.login_status,
        "系统实际自启：与当前路径不一致／来源不明；配置持久化 未启用",
    );
    select(settings.theme, 2);
    let saved = settings.config.clone().unwrap();
    let draft = settings.draft().unwrap();
    assert_ne!(draft, saved);
    let appearance = theme::Theme::new(ThemeMode::Light).unwrap();
    // SAFETY: All controls/rectangles belong to this test thread; no State or modal calls.
    unsafe {
        for (dpi, font) in &fonts {
            let dpi = *dpi;
            settings.set_font(font.0);
            let measure = MeasureDc::new(font.0);
            choices::apply(settings.category, appearance.kind, appearance.palette, dpi);
            choices::apply(settings.theme, appearance.kind, appearance.palette, dpi);
            for content_width in [528, 576, 679, 680, 687, 688, 696, 952, 1440, 696] {
                for category in 0..6 {
                    select(settings.category, category);
                    settings.show_page(3);
                    settings.layout(dpi, scale(content_width, dpi), scale(820, dpi));
                    let narrow = content_width < 688;
                    let actions_y = [
                        260,
                        318,
                        450,
                        if content_width < 680 { 614 } else { 362 },
                        if narrow { 546 } else { 470 },
                        418,
                    ][category];

                    let expected_ids = (2040..=2055).chain([2063, 2064]).collect::<Vec<_>>();
                    assert_eq!(
                        settings
                            .fields
                            .iter()
                            .map(|(control, _, _)| GetDlgCtrlID(*control) as u32)
                            .collect::<Vec<_>>(),
                        expected_ids
                    );
                    let document_bottom = settings.document_bottom(dpi, scale(content_width, dpi));
                    assert_eq!(
                        document_bottom,
                        scale(actions_y + if narrow { 76 } else { 32 }, dpi)
                    );

                    let mut origin = windows_sys::Win32::Foundation::POINT::default();
                    assert_ne!(ClientToScreen(native.parent, &mut origin), 0);
                    let category_rect = native_rect(settings.category);
                    assert_eq!(category_rect.left - origin.x, scale(24, dpi));
                    assert_eq!(category_rect.top - origin.y, scale(56, dpi));
                    assert_eq!(
                        category_rect.right - category_rect.left,
                        scale(content_width.min(688), dpi)
                    );
                    assert_eq!(category_rect.bottom - category_rect.top, scale(32, dpi));
                    let button = |id: u32| native_rect(GetDlgItem(native.parent, id as i32));
                    let save = button(SAVE);
                    assert_eq!(save.top - origin.y, scale(actions_y, dpi));
                    assert_eq!(save.left, category_rect.left);
                    assert_eq!(button(LOAD).bottom, origin.y + document_bottom);
                    if !narrow {
                        assert_eq!(button(LOAD).right, category_rect.right);
                    }
                    let group_rects: Vec<_> = settings
                        .groups
                        .iter()
                        .filter(|(_, group)| *group == category)
                        .map(|&(control, _)| native_rect(control))
                        .collect();
                    let first = group_rects.iter().map(|rect| rect.top).min().unwrap();
                    assert_eq!(first - category_rect.bottom, scale(12, dpi));
                    let last = if category == 0 {
                        // The native closed combo height varies; reserve the same
                        // 30 DIP slot as the other three rows, not its list height.
                        assert_eq!(
                            native_rect(settings.injection).top - origin.y,
                            scale(214, dpi)
                        );
                        origin.y + scale(244, dpi)
                    } else {
                        group_rects.iter().map(|rect| rect.bottom).max().unwrap()
                    };
                    assert_eq!(save.top - last, scale(16, dpi));
                    if category == 1 {
                        let reset = button(FORGET_LAN);
                        assert!(visible(GetDlgItem(native.parent, FORGET_LAN as i32)));
                        assert_eq!((reset.left, reset.bottom), (category_rect.left, last));
                        assert_eq!(reset.right - reset.left, scale(220, dpi));
                    }
                    if category == 4 {
                        let login = native_rect(settings.login);
                        let query = button(LOGIN_QUERY);
                        assert_eq!(login.left, category_rect.left);
                        assert_eq!(query.right - query.left, scale(148, dpi));
                        if narrow {
                            assert_eq!(
                                (login.right, query.left),
                                (category_rect.right, login.left)
                            );
                            assert_eq!(query.top - login.top, scale(38, dpi));
                        } else {
                            assert_eq!((query.top, query.right), (login.top, category_rect.right));
                            assert_eq!(query.left - login.right, scale(16, dpi));
                        }
                        for (index, id) in [ROLLBACK, EXPORT, IMPORT, RESTORE, DISCARD, 2038]
                            .into_iter()
                            .enumerate()
                        {
                            let file = button(id);
                            let column = if narrow { index % 2 } else { index % 4 };
                            let action = button(SAVE + column as u32);
                            assert_eq!((file.left, file.right), (action.left, action.right));
                            let y = if narrow {
                                424 + index as i32 / 2 * 38
                            } else {
                                386 + index as i32 / 4 * 38
                            };
                            assert_eq!(file.top - origin.y, scale(y, dpi));
                            assert_eq!(file.bottom - file.top, scale(30, dpi));
                        }
                    }
                    let controls: Vec<_> = settings
                        .controls
                        .iter()
                        .filter(|(control, ..)| visible(*control))
                        .map(|&(control, ..)| (control, native_rect(control)))
                        .collect();
                    for (index, &(control, rect)) in controls.iter().enumerate() {
                        let id = GetDlgCtrlID(control) as u32;
                        assert!(rect.right > rect.left && rect.bottom > rect.top);
                        assert!(rect.left >= origin.x + scale(24, dpi));
                        assert!(rect.right <= category_rect.right);
                        assert!(rect.bottom <= origin.y + document_bottom);
                        measure.assert_caption(control, rect, dpi);
                        if matches!(id, SAVE | START | STOP | LOAD) {
                            let index = (id - SAVE) as usize;
                            let (x, y, w) = if narrow {
                                (
                                    [24, 236][index % 2],
                                    actions_y + (index / 2) as i32 * 44,
                                    196,
                                )
                            } else {
                                (
                                    [24, 188, 400, 564][index],
                                    actions_y,
                                    [148, 196, 148, 148][index],
                                )
                            };
                            assert_eq!(
                                (rect.left - origin.x, rect.top - origin.y),
                                (scale(x, dpi), scale(y, dpi))
                            );
                            assert_eq!(
                                (rect.right - rect.left, rect.bottom - rect.top),
                                (scale(w, dpi), scale(32, dpi))
                            );
                        }
                        for &(other, other_rect) in &controls[index + 1..] {
                            assert!(
                                rect.right <= other_rect.left
                                    || other_rect.right <= rect.left
                                    || rect.bottom <= other_rect.top
                                    || other_rect.bottom <= rect.top,
                                "DPI {dpi}, width {content_width}, category {category}: ID {id}, HWND {control:p}, rect {:?}, source {:?} overlaps ID {}, HWND {other:p}, rect {:?}, source {:?}",
                                (rect.left, rect.top, rect.right, rect.bottom),
                                settings.controls.iter().find(|row| row.0 == control),
                                GetDlgCtrlID(other),
                                (
                                    other_rect.left,
                                    other_rect.top,
                                    other_rect.right,
                                    other_rect.bottom
                                ),
                                settings.controls.iter().find(|row| row.0 == other)
                            );
                        }
                    }
                    for &(control, group) in &settings.groups {
                        assert_eq!(visible(control), group == category);
                    }
                    assert_eq!(text(settings.url), "https://draft.invalid/v1");
                    assert_eq!(text(token), "synthetic-unsaved-client-token");
                    assert_eq!(selected(settings.theme), 2);
                    assert_eq!(settings.draft().unwrap(), draft);
                    assert_eq!(settings.config.as_ref(), Some(&saved));
                }
            }
        }
        settings.show_page(0);
        assert!(
            settings
                .controls
                .iter()
                .all(|(control, ..)| !visible(*control))
        );
        settings.show_page(3);
        assert!(visible(settings.category));
        assert_eq!(selected(settings.category), 5);
    }
}

#[test]
fn native_field_widths_follow_type_and_network_reflows_without_recreating_edits() {
    let fonts = [96, 120, 144, 168, 192].map(|dpi| (dpi, Font::new(dpi).unwrap()));
    let mut native = NativeSettings::new();
    let settings = &mut native.settings;
    let handles: Vec<_> = settings.controls.iter().map(|row| row.0).collect();
    for (dpi, font) in &fonts {
        let dpi = *dpi;
        settings.set_font(font.0);
        let px = |dip| scale(dip, dpi);
        let mut origin = POINT::default();
        // SAFETY: Private parent HWND and writable origin on this thread.
        assert_ne!(unsafe { ClientToScreen(native.parent, &mut origin) }, 0);
        for content_width in [528, 552, 679, 680, 687, 688, 696, 1440, 528] {
            let form_width = px(content_width.min(688));
            let available = form_width - px(112);
            settings.layout(dpi, px(content_width), px(900));
            let width = |control| {
                let rect = native_rect(control);
                rect.right - rect.left
            };
            let usage = native_rect(settings.usage);
            assert_eq!(width(settings.usage), px(content_width));
            assert_eq!(usage.left - origin.x, px(24));
            assert_eq!(usage.top - origin.y, px(110));
            assert_eq!(usage.bottom - origin.y, px(900) - px(56));
            let category = native_rect(settings.category);
            assert_eq!(width(settings.category), form_width);
            assert_eq!(width(settings.url), available);
            assert_eq!(native_rect(settings.url).right, category.right);
            for (index, (edit, y)) in [
                (settings.url, 100),
                (settings.ip, 138),
                (settings.key, 176),
                (settings.injection, 214),
                (settings.storage, 100),
                (settings.secrets, 138),
            ]
            .into_iter()
            .enumerate()
            {
                let label = native_rect(settings.base_labels[index]);
                let field = native_rect(edit);
                assert_eq!(label.left, category.left);
                assert_eq!(label.right - label.left, px(100));
                assert_eq!(field.left - label.right, px(12));
                assert_eq!(field.left - origin.x, px(136));
                assert_eq!(field.top - origin.y, px(y));
                assert_eq!(label.top - field.top, px(4));
                if index < 3 {
                    assert_eq!(field.bottom - field.top, px(30));
                } else {
                    let mut dropped = RECT::default();
                    // SAFETY: The native combo writes only to this live RECT. No list is opened.
                    unsafe {
                        SendMessageW(
                            edit,
                            CB_GETDROPPEDCONTROLRECT,
                            0,
                            (&raw mut dropped) as LPARAM,
                        )
                    };
                    assert!(dropped.bottom - dropped.top > field.bottom - field.top);
                }
            }
            assert_eq!(width(settings.injection), px(320).min(available));
            assert_eq!(width(settings.storage), px(320).min(available));
            assert_eq!(width(settings.secrets), px(440).min(available));
            let ip = native_rect(settings.ip);
            let port = native_rect(settings.port);
            let number = settings
                .numbers
                .iter()
                .find(|number| number.control == settings.port)
                .unwrap();
            let label = native_rect(number.label);
            let hint = native_rect(number.hint);
            assert_eq!(width(settings.ip), px(256).min(available - px(320)));
            assert_eq!((port.top, port.bottom), (ip.top, ip.bottom));
            assert_eq!(label.left - ip.right, px(8));
            assert_eq!(label.right - label.left, px(32));
            assert_eq!(port.left - label.right, px(4));
            assert_eq!(width(settings.port), px(64));
            assert_eq!(hint.left - port.right, px(8));
            assert_eq!(
                (hint.top, hint.bottom),
                (port.top + px(4), port.top + px(28))
            );
            assert_eq!(hint.right - hint.left, px(204));
            assert_eq!(hint.right, category.right);
            let key = native_rect(settings.key);
            let reveal = native_rect(settings.key_visibility);
            assert_eq!(key.right + px(8), reveal.left);
            assert_eq!((reveal.top, reveal.bottom), (key.top, key.bottom));
            assert_eq!(width(settings.key_visibility), px(148));
            assert_eq!(reveal.right, category.right);
            let list = settings
                .fields
                .iter()
                .find(|(_, _, name)| *name == "whitelist")
                .unwrap()
                .0;
            let ports = settings
                .fields
                .iter()
                .find(|(_, _, name)| *name == "connect_allowed_ports")
                .unwrap()
                .0;
            assert_eq!(width(list), form_width - px(224));
            assert_eq!(native_rect(list).right, category.right);
            assert_eq!(native_rect(ports).left, native_rect(list).left);
            assert_eq!(width(ports), px(220));
            for &(control, _, name) in &settings.fields {
                if matches!(
                    name,
                    "whitelist" | "client_token" | "allowed_origins" | "connect_allowed_ports"
                ) {
                    let rect = native_rect(control);
                    assert_eq!(rect.left - origin.x, px(248));
                    assert_eq!(rect.bottom - rect.top, px(30));
                    if control != ports {
                        assert_eq!(rect.right, category.right);
                    }
                }
            }
            let network: Vec<_> = settings
                .numbers
                .iter()
                .filter(|field| field.spec.section == "network")
                .collect();
            let columns = if content_width >= 680 { 2 } else { 1 };
            let column_width = ((form_width - px(24) * (columns - 1)) / columns).min(px(400));
            assert_eq!(network.len(), 6);
            for (index, number) in network.iter().enumerate() {
                let col = index as i32 % columns;
                let row = index as i32 / columns;
                let left = category.left + col * (column_width + px(24));
                let top = origin.y + px(100 + row * 84);
                let label = native_rect(number.label);
                let field = native_rect(number.control);
                let hint = native_rect(number.hint);
                assert_eq!(
                    (label.left, label.top, label.right, label.bottom),
                    (left, top, left + column_width, top + px(22))
                );
                assert_eq!((field.left, field.top), (left, top + px(24)));
                assert_eq!(
                    (width(number.control), field.bottom - field.top),
                    (px(148), px(30))
                );
                assert_eq!(
                    (hint.left, hint.top, hint.right, hint.bottom),
                    (
                        left,
                        top + px(56),
                        left + column_width,
                        top + px(56) + px(22)
                    )
                );
                assert!(hint.top > field.bottom);
                if let Some(next) = network.get(index + columns as usize) {
                    assert!(hint.bottom + px(5) <= native_rect(next.label).top);
                }
            }
            let first = native_rect(network[0].control);
            let second = native_rect(network[1].control);
            if content_width >= layout::NETWORK_TWO_COLUMNS_DIP {
                assert_eq!(first.top, second.top);
                assert!(first.right < second.left);
                assert!(settings.document_bottom(dpi, scale(content_width, dpi)) > 0);
            } else {
                assert_eq!(first.left, second.left);
                assert!(first.bottom < second.top);
            }
            assert_eq!(
                settings
                    .controls
                    .iter()
                    .map(|row| row.0)
                    .collect::<Vec<_>>(),
                handles
            );
        }
    }
}

#[test]
fn native_compact_reflow_keeps_combo_focus_and_session_editor_unbounded() {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetFocus() -> HWND;
    }
    let font = Font::new(144).unwrap();
    let mut native = NativeSettings::new();
    let settings = &mut native.settings;
    settings.set_font(font.0);
    settings.layout(144, scale(688, 144), scale(820, 144));
    select(settings.injection, 2);
    // SAFETY: Only the hidden test window's enabled dropdown receives focus.
    unsafe {
        SetFocus(settings.injection);
        assert_eq!(GetFocus(), settings.injection);
        for width in [528, 680, 687, 688, 1440] {
            settings.layout(144, scale(width, 144), scale(820, 144));
            assert_eq!(GetFocus(), settings.injection);
            assert_eq!(selected(settings.injection), 2);
            assert_eq!(
                SendMessageW(settings.injection, CB_GETDROPPEDSTATE, 0, 0),
                0
            );
        }
    }
    settings.show_page(1);
    settings.show_session(true);
    settings.layout(144, scale(952, 144), scale(820, 144));
    let editor = native_rect(settings.usage);
    assert!(visible(settings.usage) && !visible(settings.category));
    assert_eq!(editor.right - editor.left, scale(952, 144));
}

#[test]
fn native_numeric_ranges_and_rejection_hints_fit_one_line_at_minimum_widths() {
    let fonts = [96, 120, 144, 168, 192].map(|dpi| (dpi, Font::new(dpi).unwrap()));
    let mut native = NativeSettings::new();
    let settings = &mut native.settings;
    for (dpi, font) in &fonts {
        let dpi = *dpi;
        settings.set_font(font.0);
        let measure = MeasureDc::new(font.0);
        for (category, width) in [(0, 528), (3, 528), (3, 680)] {
            select(settings.category, category);
            settings.show_page(3);
            settings.layout(dpi, scale(width, dpi), scale(820, dpi));
            let numbers: Vec<_> = settings
                .numbers
                .iter()
                .filter(|number| visible(number.control))
                .collect();
            assert_eq!(numbers.len(), if category == 0 { 1 } else { 6 });
            for number in numbers {
                assert!(visible(number.hint));
                let hint = native_rect(number.hint);
                let check = |expected: &str| {
                    assert_eq!(text(number.hint), expected);
                    measure.assert_line(expected, hint.right - hint.left, hint.bottom - hint.top);
                };
                let max = number.spec.max.to_string();
                set_text(number.control, &max);
                check(number.spec.hint);
                let mut format = RECT::default();
                // SAFETY: The private native EDIT writes its formatting rectangle synchronously.
                unsafe { SendMessageW(number.control, EM_GETRECT, 0, (&raw mut format) as LPARAM) };
                measure.assert_line(&max, format.right - format.left, format.bottom - format.top);
                set_text(number.control, "");
                check(if category == 0 {
                    "必填：1–65535"
                } else {
                    "必填；请输入范围内整数"
                });
                set_text(number.control, &"9".repeat(max.len()));
                check(number.spec.error);
                set_text(number.control, "x");
                check("未接受输入：仅限数字 0–9。");
                let busy = "未粘贴：剪贴板正忙，请重试。";
                // SAFETY: The attached numeric subclass consumes this one-shot test
                // result instead of opening the desktop clipboard.
                numeric::test_clipboard(Err(busy));
                unsafe { SendMessageW(number.control, WM_PASTE, 0, 0) };
                check(busy);
            }
        }
    }
}

#[test]
fn narrow_listen_row_wraps_the_hint_instead_of_collapsing_the_ip_edit() {
    let mut native = NativeSettings::new();
    let settings = &mut native.settings;
    let hint = settings
        .numbers
        .iter()
        .find(|n| n.control == settings.port)
        .unwrap()
        .hint;
    // SAFETY: Only read the test-owned reload button and parent client origin.
    let mut origin = POINT::default();
    let load = unsafe {
        assert_ne!(ClientToScreen(native.parent, &mut origin), 0);
        GetDlgItem(native.parent, LOAD as i32)
    };
    for dpi in [96, 120, 144, 168, 192, 202] {
        let px = |n| scale(n, dpi);
        for width in [px(528), px(528) - 1, px(388), px(320), px(528) + 1] {
            let bottom = settings.document_bottom(dpi, width);
            settings.layout(dpi, width, px(680));
            let ip = native_rect(settings.ip);
            let port = native_rect(settings.port);
            let hint = native_rect(hint);
            let key = native_rect(settings.key);
            assert!(ip.right - ip.left >= px(96) - 2);
            assert!(port.left > ip.right && port.top == ip.top);
            assert!(hint.right - hint.left >= px(204) - 1);
            assert!(hint.bottom < key.top);
            assert_eq!(hint.top > port.bottom, width < px(528));
            assert_eq!(
                key.top - origin.y,
                px(if width < px(528) { 204 } else { 176 })
            );
            assert_eq!(native_rect(load).bottom - origin.y, bottom);
        }
    }
}

#[test]
fn narrow_notes_fit_and_move_only_the_following_rows() {
    let fonts = [96, 144, 192].map(|dpi| (dpi, Font::new(dpi).unwrap()));
    let mut native = NativeSettings::new();
    let settings = &mut native.settings;
    let mut origin = POINT::default();
    // SAFETY: The fixture's parent and its private child IDs remain live throughout.
    assert_ne!(unsafe { ClientToScreen(native.parent, &mut origin) }, 0);
    let button = |id: u32| native_rect(unsafe { GetDlgItem(native.parent, id as i32) });
    let cases: [(usize, &[u32]); 3] =
        [(1, &[FORGET_LAN]), (2, &[SAVE]), (5, &[2063, LOG_SETTINGS])];
    for (dpi, font) in &fonts {
        let dpi = *dpi;
        settings.set_font(font.0);
        let measure = MeasureDc::new(font.0);
        for (category, followers) in cases {
            select(settings.category, category);
            settings.show_page(3);
            for width in [688, 320, 388, 688] {
                let width = scale(width, dpi);
                let bottom = settings.document_bottom(dpi, width);
                settings.layout(dpi, width, scale(820, dpi));
                let mut notes = Vec::new();
                for &(control, ..) in &settings.controls {
                    if !visible(control) {
                        continue;
                    }
                    let rect = native_rect(control);
                    measure.assert_caption(control, rect, dpi);
                    if rect.bottom - rect.top > scale(32, dpi) {
                        notes.push(rect);
                    }
                }
                assert_eq!(notes.len(), followers.len());
                if category == 1 && width == scale(320, dpi) {
                    assert!(notes[0].bottom - notes[0].top > scale(48, dpi));
                }
                for (note, &next) in notes.iter().zip(followers) {
                    let gap = if next == SAVE { 16 } else { 8 };
                    assert_eq!(button(next).top - note.bottom, scale(gap, dpi));
                }
                assert_eq!(button(LOAD).bottom - origin.y, bottom);
                assert_eq!(
                    native_rect(settings.category).top - origin.y,
                    scale(56, dpi)
                );
            }
        }
    }
}

#[test]
fn long_storage_text_expands_and_shrinks_the_document_without_clipping() {
    let fonts = [96, 144, 192].map(|dpi| (dpi, Font::new(dpi).unwrap()));
    let mut native = NativeSettings::new();
    let settings = &mut native.settings;
    select(settings.category, 4);
    settings.show_page(3);
    let mut origin = POINT::default();
    // SAFETY: This fixture owns the parent, the two STATICs and all buttons.
    let (rollback, load) = unsafe {
        assert_ne!(ClientToScreen(native.parent, &mut origin), 0);
        for control in [settings.directory, settings.login_status] {
            assert_eq!(
                GetWindowLongPtrW(control, GWL_STYLE) as u32 & layout::NOTE_STYLE,
                layout::NOTE_STYLE
            );
        }
        (
            GetDlgItem(native.parent, ROLLBACK as i32),
            GetDlgItem(native.parent, LOAD as i32),
        )
    };
    let chinese = "目录".repeat(110);
    let ascii = "W".repeat(230);
    let error = "查询失败；".repeat(32);
    for (dpi, font) in &fonts {
        let dpi = *dpi;
        let px = |dip| scale(dip, dpi);
        settings.set_font(font.0);
        let measure = MeasureDc::new(font.0);
        for width in [320, 528, 688, 1440] {
            let baseline = px(if width < 688 { 622 } else { 502 });
            for (component, message) in [
                ("短目录", "正常"),
                (chinese.as_str(), "正常"),
                (ascii.as_str(), error.as_str()),
                ("短目录", error.as_str()),
                ("短目录", "正常"),
            ] {
                let path = format!("实际数据目录：X:\\测试 & 样例\\{component}\r\n配置版本：1");
                set_text(settings.directory, &path);
                set_text(settings.login_status, message);
                let bottom = settings.document_bottom(dpi, px(width));
                settings.layout(dpi, px(width), px(820));
                assert_eq!(text(settings.directory), path);
                let directory = native_rect(settings.directory);
                let status = native_rect(settings.login_status);
                measure.assert_caption(settings.directory, directory, dpi);
                measure.assert_caption(settings.login_status, status, dpi);
                assert_eq!(directory.top - origin.y, px(214));
                assert_eq!(native_rect(settings.login).top - directory.bottom, px(8));
                assert_eq!(native_rect(rollback).top - status.bottom, px(8));
                let directory_extra = directory.bottom - directory.top - px(74);
                let status_extra = status.bottom - status.top - px(44);
                assert_eq!(directory_extra > 0, component != "短目录");
                assert_eq!(status_extra > 0, message != "正常");
                assert_eq!(bottom, baseline + directory_extra + status_extra);
                assert_eq!(native_rect(load).bottom - origin.y, bottom);
            }
        }
    }
}

#[test]
fn fractional_dpi_last_column_reaches_the_actual_form_edge() {
    let mut native = NativeSettings::new();
    let settings = &mut native.settings;
    select(settings.category, 4);
    settings.show_page(3);
    for dpi in [96, 144, 192, 202] {
        for width in [688, 1024] {
            settings.layout(dpi, scale(width, dpi), scale(820, dpi));
            let form = native_rect(settings.category);
            for id in [LOGIN_QUERY, RESTORE, LOAD] {
                // SAFETY: These three buttons are live children of the private test parent.
                let rect = native_rect(unsafe { GetDlgItem(native.parent, id as i32) });
                assert_eq!(rect.left - form.left, scale(564, dpi) - scale(24, dpi));
                assert_eq!(rect.right, form.right, "DPI {dpi}, control {id}");
            }
        }
    }
}

#[test]
fn native_settings_measure_and_arrange_agree_one_pixel_either_side_of_breakpoints() {
    let mut native = NativeSettings::new();
    let settings = &mut native.settings;
    let mut origin = POINT::default();
    // SAFETY: Owner-thread hidden fixture and live child IDs, no focus changes.
    unsafe {
        assert_ne!(ClientToScreen(native.parent, &mut origin), 0);
        let load = GetDlgItem(native.parent, LOAD as i32);
        let stop = GetDlgItem(native.parent, STOP as i32);
        for dpi in [96, 120, 144, 168, 192] {
            let px = |dip| scale(dip, dpi);
            for category in [3, 4] {
                select(settings.category, category);
                settings.show_page(3);
                for width in [
                    px(688),
                    px(680) - 1,
                    px(680),
                    px(680) + 1,
                    px(688) - 1,
                    px(688) + 1,
                ] {
                    // Viewport measurement precedes layout and cannot depend on its cached width.
                    let bottom = settings.document_bottom(dpi, width);
                    let narrow = width < px(688);
                    let y = match category {
                        3 if width < px(680) => 614,
                        3 => 362,
                        _ if narrow => 546,
                        _ => 470,
                    };
                    assert_eq!(bottom, px(y + if narrow { 76 } else { 32 }));
                    settings.layout(dpi, width, px(820));
                    assert_eq!(
                        native_rect(stop).top - origin.y,
                        px(y + if narrow { 44 } else { 0 })
                    );
                    assert_eq!(native_rect(load).bottom - origin.y, bottom);
                    assert_eq!(
                        native_rect(settings.category).right - origin.x,
                        px(24) + width.min(px(688))
                    );
                    assert_eq!(native_rect(settings.usage).right - origin.x, px(24) + width);
                }
            }
        }
    }
}

fn assert_native_choice_labels_fit(control: HWND, count: usize, dpi: u32) {
    // SAFETY: The test owns this live Tab and its font; buffers match the native
    // messages' contracts. The private DC borrows the font only until cleanup.
    unsafe {
        let mut bounds = RECT::default();
        assert_ne!(GetClientRect(control, &mut bounds), 0);
        assert_eq!(
            SendMessageW(control, TCM_GETITEMCOUNT, 0, 0),
            count as isize
        );
        let font = SendMessageW(control, WM_GETFONT, 0, 0) as HFONT;
        assert!(!font.is_null());
        let dc = MeasureDc::new(font);
        let mut previous_right = 0;
        let mut row_top = None;
        for index in 0..count {
            let mut item = RECT::default();
            assert_ne!(
                SendMessageW(
                    control,
                    TCM_GETITEMRECT,
                    index,
                    (&mut item as *mut RECT) as LPARAM
                ),
                0
            );
            assert!(item.left >= previous_right && item.right > item.left);
            assert!(item.right <= bounds.right);
            assert!(item.top >= 0 && item.bottom <= bounds.bottom);
            assert_eq!(*row_top.get_or_insert(item.top), item.top);
            previous_right = item.right;
            let length = SendMessageW(control, CB_GETLBTEXTLEN, index, 0);
            assert!((1..=32).contains(&length));
            let mut label = vec![0u16; length as usize + 1];
            assert_eq!(
                SendMessageW(control, CB_GETLBTEXT, index, label.as_mut_ptr() as LPARAM),
                length
            );
            let mut extent = SIZE::default();
            assert_ne!(
                GetTextExtentPoint32W(dc.0, label.as_ptr(), length as i32, &mut extent),
                0
            );
            // Conservative budget for Choices' track, surface and label insets.
            assert!(
                extent.cx <= item.right - item.left - scale(8, dpi),
                "DPI {dpi}, item {index}: label exceeds the segmented text width"
            );
            assert!(extent.cy <= item.bottom - item.top - scale(4, dpi));
        }
    }
}

#[test]
fn native_segmented_choices_cap_widths_and_fit_dpi_fonts() {
    // Fonts outlive the native controls that borrow them, including on assertion failure.
    let fonts = [96, 120, 144, 168, 192].map(|dpi| (dpi, Font::new(dpi).unwrap()));
    let mut native = NativeSettings::new();
    let settings = &mut native.settings;
    select(settings.category, 5);
    settings.show_page(3);
    let appearance = theme::Theme::new(ThemeMode::Light).unwrap();
    // SAFETY: Hidden, test-owned controls; all layout/font queries stay on this thread.
    unsafe {
        for (dpi, font) in &fonts {
            let dpi = *dpi;
            settings.set_font(font.0);
            for control in [settings.category, settings.theme] {
                choices::apply(control, appearance.kind, appearance.palette, dpi);
            }
            for content_width in [528, 567, 568, 569, 576, 687, 688, 689, 1440, 528] {
                settings.layout(dpi, scale(content_width, dpi), scale(820, dpi));
                let mut origin = windows_sys::Win32::Foundation::POINT::default();
                assert_ne!(ClientToScreen(native.parent, &mut origin), 0);
                let form = native_rect(settings.url);
                assert_eq!(form.left - origin.x, scale(136, dpi));
                assert_eq!(
                    form.right - origin.x,
                    scale(24 + content_width.min(688), dpi)
                );
                for (control, x, y, cap, height, count) in [
                    (settings.category, 24, 56, 688, 32, 6),
                    (settings.theme, 136, 100, 456, 32, 3),
                ] {
                    let rect = native_rect(control);
                    assert!(visible(control));
                    assert_eq!(rect.left - origin.x, scale(x, dpi));
                    assert_eq!(rect.top - origin.y, scale(y, dpi));
                    assert_eq!(
                        rect.right - rect.left,
                        (scale(content_width, dpi) - scale(x - 24, dpi))
                            .max(1)
                            .min(scale(cap, dpi))
                    );
                    assert_eq!(rect.bottom - rect.top, scale(height, dpi));
                    assert_native_choice_labels_fit(control, count, dpi);
                }
            }
        }
    }
}

#[test]
fn native_category_selection_keeps_original_command_and_combo_compatibility() {
    let native = NativeSettings::new();
    let category = native.settings.category;
    let appearance = theme::Theme::new(ThemeMode::Light).unwrap();
    // SAFETY: Owner-thread native controls and writable message/item buffers.
    unsafe {
        assert_eq!(GetDlgCtrlID(category) as u32, CATEGORY);
        assert_eq!(SendMessageW(category, CB_GETCOUNT, 0, 0), 6);
        assert_eq!(SendMessageW(category, TCM_GETITEMCOUNT, 0, 0), 6);
        let mut class = [0u16; 32];
        let count = GetClassNameW(category, class.as_mut_ptr(), class.len() as i32);
        assert_eq!(
            String::from_utf16_lossy(&class[..count as usize]),
            "SysTabControl32"
        );
        for dpi in [96, 144, 192] {
            choices::apply(category, appearance.kind, appearance.palette, dpi);
            native
                .settings
                .layout(dpi, scale(696, dpi), scale(820, dpi));
            let mut previous_right = 0;
            let mut row_top = None;
            for index in 0..6 {
                let mut item = RECT::default();
                assert_ne!(
                    SendMessageW(
                        category,
                        TCM_GETITEMRECT,
                        index,
                        (&mut item as *mut RECT) as LPARAM
                    ),
                    0
                );
                assert!(item.left >= previous_right);
                assert!(item.right <= scale(688, dpi));
                assert!(item.top >= 0 && item.bottom <= scale(32, dpi));
                assert_eq!(*row_top.get_or_insert(item.top), item.top);
                previous_right = item.right;
                select(category, (index + 1) % 6);
                let mut message = MSG::default();
                assert_eq!(
                    PeekMessageW(
                        &mut message,
                        native.parent,
                        WM_COMMAND,
                        WM_COMMAND,
                        PM_REMOVE
                    ),
                    0
                );
                let point = (((item.left + item.right) / 2) as u32
                    | ((((item.top + item.bottom) / 2) as u32) << 16))
                    as LPARAM;
                SendMessageW(category, WM_LBUTTONDOWN, 1, point);
                SendMessageW(category, WM_LBUTTONUP, 0, point);
                assert_eq!(selected(category), index);
                assert_ne!(
                    PeekMessageW(
                        &mut message,
                        native.parent,
                        WM_COMMAND,
                        WM_COMMAND,
                        PM_REMOVE
                    ),
                    0
                );
                assert_eq!(message.wParam, (CATEGORY | (CBN_SELCHANGE << 16)) as WPARAM);
                assert_eq!(message.lParam, category as LPARAM);
            }
            select(category, 0);
            SendMessageW(category, WM_KEYDOWN, 0x27, 0);
            assert_eq!(selected(category), 1);
            let mut message = MSG::default();
            assert_ne!(
                PeekMessageW(
                    &mut message,
                    native.parent,
                    WM_COMMAND,
                    WM_COMMAND,
                    PM_REMOVE
                ),
                0
            );
            assert_eq!(message.wParam, (CATEGORY | (CBN_SELCHANGE << 16)) as WPARAM);
            assert_eq!(message.lParam, category as LPARAM);
        }
    }
}

#[test]
fn access_and_protocol_fields_round_trip_without_losing_secrets() {
    let config = Config::default();
    let mut value = toml::Value::try_from(&config).unwrap();
    for (section, field, input, checked) in [
        (
            "access",
            "whitelist",
            "[\"127.0.0.1\", \"::1\", \"192.0.2.0/24\"]",
            false,
        ),
        ("access", "client_token_enabled", "", true),
        (
            "access",
            "client_token",
            "synthetic-local-client-token",
            false,
        ),
        ("proxy", "forward_enabled", "", true),
        ("proxy", "rewrite_forward_to_upstream", "", false),
        ("proxy", "connect_enabled", "", true),
        ("proxy", "connect_allowed_ports", "[443, 8443]", false),
        ("cors", "enabled", "", true),
        (
            "cors",
            "allowed_origins",
            "[\"https://client.invalid\"]",
            false,
        ),
        ("cors", "allow_credentials", "", true),
        ("network", "max_active_requests", "17", false),
    ] {
        let target = value.get_mut(section).unwrap().get_mut(field).unwrap();
        *target = field_value(target, section, field, input, checked).unwrap();
    }
    let actual: Config = value.try_into().unwrap();
    actual.validate_for_save().unwrap();
    assert_eq!(actual.access.whitelist.len(), 3);
    assert!(actual.access.client_token_enabled);
    assert_eq!(
        actual.access.client_token.expose_secret(),
        "synthetic-local-client-token"
    );
    assert!(actual.proxy.forward_enabled && actual.proxy.connect_enabled);
    assert!(!actual.proxy.rewrite_forward_to_upstream);
    assert_eq!(actual.proxy.connect_allowed_ports, [443, 8443]);
    assert!(actual.cors.enabled && actual.cors.allow_credentials);
    assert_eq!(actual.network.max_active_requests, 17);
}

#[test]
fn window_checkboxes_round_trip_without_changing_proxy_preferences() {
    let original = Config::default();
    let mut value = toml::Value::try_from(&original).unwrap();
    for field in ["close_to_tray", "remember_window_geometry"] {
        let target = value.get_mut("ui").unwrap().get_mut(field).unwrap();
        *target = field_value(target, "ui", field, "", false).unwrap();
    }
    let actual: Config = value.try_into().unwrap();
    assert!(!actual.ui.close_to_tray);
    assert!(!actual.ui.remember_window_geometry);
    for section in ["proxy", "listen", "upstream", "network", "access", "cors"] {
        let before = toml::Value::try_from(&original).unwrap();
        let after = toml::Value::try_from(&actual).unwrap();
        assert_eq!(before.get(section), after.get(section));
    }
}

#[test]
fn invalid_field_input_is_rejected_without_echoing_the_input() {
    let array = toml::Value::Array(vec![]);
    for (field, input) in [
        ("whitelist", "[\"synthetic-private-value\"]"),
        ("connect_allowed_ports", "[65536]"),
        ("connect_allowed_ports", "[\"443\"]"),
        ("allowed_origins", "[1]"),
        ("allowed_origins", "[]\nextra = 'synthetic-private-value'"),
    ] {
        let error = field_value(&array, "access", field, input, false).unwrap_err();
        assert!(!error.contains("synthetic-private-value"));
    }
    let integer = toml::Value::Integer(1);
    for input in ["-1", "4294967296", "1.5", ""] {
        assert!(field_value(&integer, "network", "max_active_requests", input, false).is_err());
    }
}
