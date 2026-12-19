use super::*;
use crate::ui::tests::NativeState;
use windows_sys::Win32::UI::Controls::{NMHDR, TCM_SETCURSEL, TCN_SELCHANGE};

fn assert_key_state(native: &NativeState, masked: bool, selection: (u32, u32)) {
    let settings = &native.state.settings;
    let mut start = 0u32;
    let mut end = 0u32;
    // SAFETY: Live same-thread native EDIT, sized writable selection outputs.
    unsafe {
        assert_eq!(SendMessageW(settings.key, 0x00d2, 0, 0) != 0, masked);
        SendMessageW(
            settings.key,
            EM_GETSEL,
            (&mut start as *mut u32) as WPARAM,
            (&mut end as *mut u32) as LPARAM,
        );
    }
    assert_eq!((start, end), selection);
    assert_eq!(
        text(settings.key_visibility),
        if masked {
            "显示上游 Key(&K)"
        } else {
            "隐藏上游 Key(&K)"
        }
    );
}

fn assert_preserved(native: &NativeState, draft: &Config, saved: &Config) {
    assert_eq!(native.state.settings.draft().unwrap(), *draft);
    assert_eq!(native.state.settings.config.as_ref(), Some(saved));
    assert!(native.state.controller.is_finished());
}

const REVEALED_SELECTION: (u32, u32) = (3, 16);

fn revealed_key_fixture() -> (NativeState, Config, Config) {
    let mut native = NativeState::new();
    let mut saved = Config::default();
    saved.proxy.auto_start = false;
    saved.upstream.url = "https://saved.invalid/v1".into();
    saved.keys.upstream_api_key = crate::config::SecretString::new("synthetic-saved-key");
    native.state.settings.populate(saved.clone());
    native.state.settings.busy = false;
    native.state.settings.enable();
    select_main_page(&mut native, 3);
    native.command(CATEGORY, Some(0));
    let key = native.state.settings.key;
    let reveal = native.control(KEY_VISIBILITY);
    set_text(key, "synthetic-未保存-🔑-upstream-key");
    set_text(native.state.settings.url, "https://draft.invalid/v2");
    set_text(native.control(2050), "4294967295");
    let draft = native.state.settings.draft().unwrap();
    assert_ne!(draft, saved);
    // SAFETY: Private hidden controls with the production command/viewport
    // routes, no timer or message pump. BM_CLICK starts from a masked, enabled
    // page; the later gate must hide this already-revealed draft, not just deny
    // a new reveal. No file worker, real clipboard or physical input is used.
    unsafe {
        assert_ne!(is_enabled(key), 0);
        assert_ne!(is_enabled(reveal), 0);
        SendMessageW(
            key,
            EM_SETSEL,
            REVEALED_SELECTION.0 as WPARAM,
            REVEALED_SELECTION.1 as LPARAM,
        );
        SendMessageW(reveal, BM_CLICK, 0, 0);
    }
    assert_key_state(&native, false, REVEALED_SELECTION);
    assert_preserved(&native, &draft, &saved);
    (native, saved, draft)
}

#[derive(Clone, Copy, Debug)]
enum DisableGate {
    Busy,
    ActionBusy,
    FileTask,
    MissingConfig,
}

fn assert_enable_remasks_revealed_key(gate: DisableGate) {
    let (mut native, saved, draft) = revealed_key_fixture();
    let key = native.state.settings.key;
    let reveal = native.control(KEY_VISIBILITY);
    // Keep a sender alive for the synthetic pending task; never spawn a file
    // dialog or poll the stopped controller to create these availability states.
    let (_sender, receiver) = std::sync::mpsc::channel();
    match gate {
        DisableGate::Busy => native.state.settings.busy = true,
        DisableGate::ActionBusy => {
            native.state.settings.pending_action = Some(EventKind::ConfigFile)
        }
        DisableGate::FileTask => native.state.settings.file_task = Some(receiver),
        DisableGate::MissingConfig => native.state.settings.config = None,
    }
    native.state.settings.enable();
    // SAFETY: Same-thread scalar queries of the private native controls.
    unsafe {
        assert_eq!(is_enabled(key), 0, "{gate:?} must disable the Key Edit");
        assert_eq!(
            is_enabled(reveal),
            0,
            "{gate:?} must disable the reveal button"
        );
    }
    assert_eq!(text(key), draft.keys.upstream_api_key.expose_secret());
    assert_key_state(&native, true, REVEALED_SELECTION);
    // A stale command must not undo enable()'s remask while the gate is active.
    native.command(KEY_VISIBILITY, None);
    assert_key_state(&native, true, REVEALED_SELECTION);
    if matches!(gate, DisableGate::MissingConfig) {
        assert!(native.state.settings.config.is_none());
        assert!(native.state.settings.draft().is_err());
        // draft() requires backing configuration. Restore only that snapshot,
        // never populate(): the exact native draft must still be present.
        native.state.settings.config = Some(saved.clone());
    }
    assert_preserved(&native, &draft, &saved);
    native.state.settings.busy = false;
    native.state.settings.pending_action = None;
    native.state.settings.file_task = None;
    native.state.settings.enable();
    // SAFETY: Removing a gate should re-enable both private controls, not reveal.
    unsafe {
        assert_ne!(is_enabled(key), 0);
        assert_ne!(is_enabled(reveal), 0);
    }
    assert_key_state(&native, true, REVEALED_SELECTION);
    assert_preserved(&native, &draft, &saved);
    native.command(KEY_VISIBILITY, None);
    assert_key_state(&native, false, REVEALED_SELECTION);
    assert_preserved(&native, &draft, &saved);
}

#[test]
fn native_enable_busy_remasks_revealed_key_without_losing_draft() {
    assert_enable_remasks_revealed_key(DisableGate::Busy);
}

#[test]
fn native_enable_action_busy_remasks_revealed_key_without_losing_draft() {
    assert_enable_remasks_revealed_key(DisableGate::ActionBusy);
}

#[test]
fn native_enable_file_task_remasks_revealed_key_without_losing_draft() {
    assert_enable_remasks_revealed_key(DisableGate::FileTask);
}

#[test]
fn native_enable_missing_config_remasks_revealed_key_without_losing_draft() {
    assert_enable_remasks_revealed_key(DisableGate::MissingConfig);
}

#[test]
fn native_modal_guard_keeps_revealed_key_enabled_without_toggling() {
    let (mut native, saved, draft) = revealed_key_fixture();
    let key = native.state.settings.key;
    let reveal = native.control(KEY_VISIBILITY);
    native.state.settings.modal = true;
    native.state.settings.enable();
    // SAFETY: modal is a command guard, not a native disable condition. Preserve
    // that existing distinction rather than imposing a new remask policy on it.
    unsafe {
        assert_ne!(is_enabled(key), 0);
        assert_ne!(is_enabled(reveal), 0);
    }
    assert_key_state(&native, false, REVEALED_SELECTION);
    native.command(KEY_VISIBILITY, None);
    assert_key_state(&native, false, REVEALED_SELECTION);
    assert_preserved(&native, &draft, &saved);
    native.state.settings.modal = false;
    native.command(KEY_VISIBILITY, None);
    assert_key_state(&native, true, REVEALED_SELECTION);
    assert_preserved(&native, &draft, &saved);
}

fn select_main_page(native: &mut NativeState, index: usize) {
    let hwnd = native.hwnd;
    let tab = native.state.tabs.handle;
    // SAFETY: Actual native Tab selection and synchronous production WM_NOTIFY
    // route. No borrow of State crosses SetFocus/layout/reentrant callbacks.
    unsafe {
        SendMessageW(tab, TCM_SETCURSEL, index, 0);
        let mut notification = NMHDR {
            hwndFrom: tab,
            idFrom: GetDlgCtrlID(tab) as usize,
            code: TCN_SELCHANGE,
        };
        SendMessageW(
            hwnd,
            WM_NOTIFY,
            notification.idFrom,
            (&mut notification as *mut NMHDR) as LPARAM,
        );
    }
    assert_eq!(native.state.tabs.active, index);
}

#[test]
fn gui_exit_masks_key_preserves_draft_on_cancel_and_rejects_nested_exit() {
    let (mut native, saved, draft) = revealed_key_fixture();
    let hwnd = native.hwnd;
    let state = &raw mut *native.state;
    let before = text(native.state.status_label);
    let mut prompted = false;
    // SAFETY: The test owns the window and boxed State. The injected reply replaces
    // only the modal dialog, not the draft check, masking or shutdown path.
    unsafe {
        request_gui_exit(hwnd, state, |owner, message| {
            prompted = true;
            assert_eq!(owner, hwnd);
            assert!(message.contains("未保存"));
            assert!(!message.contains("synthetic") && !message.contains("draft.invalid"));
            assert_ne!(SendMessageW((*state).settings.key, 0x00d2, 0, 0), 0);
            SendMessageW(hwnd, WM_COMMAND, EXIT_COMMAND as usize, 0);
            SendMessageW(hwnd, WM_COMMAND, DISCARD as usize, 0);
            SendMessageW(hwnd, WM_TIMER, 1, 0);
            assert!((*state).exiting.is_none());
            false
        });
    }
    assert!(prompted && !native.state.exit_prompt && native.state.exiting.is_none());
    assert_eq!(text(native.state.status_label), before);
    assert_key_state(&native, true, REVEALED_SELECTION);
    assert_preserved(&native, &draft, &saved);
    // SAFETY: Same isolated fixture; no real dialog or user files.
    unsafe { request_gui_exit(hwnd, state, |_, _| true) };
    assert!(native.state.exiting.is_some());
    assert_eq!(native.state.settings.config.as_ref(), Some(&saved));
}

#[test]
fn exit_detects_incomplete_input_but_ignores_reverted_edits_and_navigation() {
    let (mut native, saved, _) = revealed_key_fixture();
    native.command(DISCARD, None);
    native.command(CATEGORY, Some(3));
    let dirty = |n: &NativeState| n.state.settings.has_unsaved_changes(&n.state.logs);
    assert!(!dirty(&native));
    for value in ["", "99999"] {
        set_text(native.state.settings.port, value);
        assert!(dirty(&native));
    }
    set_text(native.state.settings.port, &saved.listen.port.to_string());
    assert!(!dirty(&native));
    native.command(THEME, Some(2));
    assert!(dirty(&native));
    native.command(THEME, Some(0));
    assert!(!dirty(&native));
    // SAFETY: Hidden native window with no timer; exit must not need a modal reply.
    unsafe {
        request_gui_exit(native.hwnd, &raw mut *native.state, |_, _| {
            panic!("clean exit")
        })
    };
    assert!(native.state.exiting.is_some());
}

#[test]
fn exit_distinguishes_applied_log_options_from_durable_settings() {
    let (mut native, saved, _) = revealed_key_fixture();
    native.command(DISCARD, None);
    let settings = &mut native.state.settings;
    let mut applied = saved.logging.clone();
    applied.retention_days += 1;
    settings.sync_logging(applied.clone());
    assert_eq!(settings.draft().unwrap().logging, applied);
    assert_eq!(settings.config.as_ref(), Some(&saved));
    assert!(settings.has_unsaved_changes(&native.state.logs));
    settings.sync_logging(saved.logging.clone());
    assert!(!settings.has_unsaved_changes(&native.state.logs));
    settings.sync_logging(applied.clone());
    native.state.logs.populate_options(&applied);
    native.command(THEME, Some(2));
    native.command(DISCARD, None);
    assert_eq!(native.state.theme.mode, saved.ui.theme);
    assert_eq!(
        text(native.control(2217)),
        saved.logging.retention_days.to_string()
    );
    assert_eq!(
        native
            .state
            .settings
            .draft_for_save(&native.state.logs)
            .unwrap(),
        saved
    );
    assert!(
        !native
            .state
            .settings
            .has_unsaved_changes(&native.state.logs)
    );
}

#[test]
fn hide_to_tray_keeps_dirty_draft_and_acknowledged_ipc_quit_needs_no_prompt() {
    let (mut native, saved, draft) = revealed_key_fixture();
    assert!(saved.ui.close_to_tray);
    native.state.close_notice_shown = true;
    native.state.tray_present = true;
    // SAFETY: Only the test window receives messages. No tray icon is registered;
    // reset the simulated presence before the production destroy handler runs.
    unsafe {
        SendMessageW(native.hwnd, WM_CLOSE, 0, 0);
        native.state.tray_present = false;
        assert!(native.state.exiting.is_none());
        assert_preserved(&native, &draft, &saved);
        let mut msg = MSG::default();
        assert_eq!(
            PeekMessageW(&mut msg, native.hwnd, WM_COMMAND, WM_COMMAND, PM_REMOVE),
            0
        );
        native.state.signals.quit.store(true, Ordering::Release);
        SendMessageW(native.hwnd, WM_TIMER, 1, 0);
        assert!(native.state.exiting.is_some());
        assert_eq!(IsWindow(native.hwnd), 0);
        native.hwnd = null_mut();
        assert_ne!(
            PeekMessageW(&mut msg, null_mut(), WM_QUIT, WM_QUIT, PM_REMOVE),
            0
        );
    }
}

#[test]
fn storage_wrap_reveals_only_focus_visible_before_resize() {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetFocus() -> HWND;
    }
    let mut native = NativeState::new();
    native.state.settings.populate(Config::default());
    native.state.settings.busy = false;
    native.state.settings.enable();
    native.state.settings.set_font(native.state.font.0);
    native.state.show_page(3);
    native.command(CATEGORY, Some(4));
    // SAFETY: Show only the offscreen fixture without activating it.
    unsafe { ShowWindow(native.hwnd, SW_SHOWNOACTIVATE) };
    let load = native.control(LOAD);
    let view = &native.state.viewport;
    let host = view.handle;
    // Resize the child host, not the desktop-constrained top-level window. At
    // exactly 688 DIP, any vertical scrollbar forces the actions onto two rows.
    let width = layout::FORM_WIDTH_DIP + 2 * 24;
    let threshold = native.state.page_height(0, 3, width);
    let arrange = |height| {
        view.layout(96, width, height, 3);
        let available = view.prepare(96, native.state.page_height(height, 3, width), 3);
        let page = native.state.page_height(height, 3, available);
        let content = native.state.content_width(available);
        native.state.settings.layout(96, content, page);
        view.arrange(96, page, 3);
    };
    // SAFETY: Only set focus on the fixture's own thread and dispatch its
    // viewport's reveal. No physical input or foreground request is needed.
    unsafe {
        let dispatch = || {
            let mut msg = MSG::default();
            assert_ne!(
                PeekMessageW(
                    &mut msg,
                    host,
                    viewport::REVEAL,
                    viewport::REVEAL,
                    PM_REMOVE
                ),
                0
            );
            assert_eq!(msg.wParam, load as WPARAM);
            DispatchMessageW(&msg);
        };
        arrange(threshold + 1);
        assert_eq!(native.rect(load).top, native.rect(native.control(SAVE)).top);
        SetFocus(load);
        dispatch(); // Consume WM_SETFOCUS's reveal before testing the resize.
        let captured = view
            .visible_focus()
            .expect("reload visible before wrapping");
        assert_eq!(captured, load);

        arrange(threshold - 1);
        let mut client = RECT::default();
        assert_ne!(GetClientRect(host, &mut client), 0);
        assert!(native.rect(load).top >= client.bottom);
        assert_eq!(view.visible_focus(), None);
        viewport::reveal(captured);
        assert_eq!(GetScrollPos(host, SB_VERT), 0);
        dispatch();
        assert_eq!(view.visible_focus(), Some(load));
        let rect = native.rect(load);
        assert!(rect.top >= 0 && rect.bottom <= client.bottom);

        assert_eq!(native.scroll(SB_TOP), 0);
        assert_eq!(GetFocus(), load);
        assert_eq!(view.visible_focus(), None);
        assert_eq!(GetScrollPos(host, SB_VERT), 0);
        viewport::scroll_to(host, native.rect(load).top - client.bottom + 1);
        assert_eq!(native.rect(load).top, client.bottom - 1);
        assert_eq!(view.visible_focus(), None);
        SetFocus(native.state.tabs.handle);
        assert_eq!(GetFocus(), native.state.tabs.handle);
        assert_eq!(view.visible_focus(), None);
    }
}

#[test]
fn storage_reflow_reaches_the_last_action_and_clamps_after_shorter_text() {
    let mut native = NativeState::new();
    native.state.settings.set_font(native.state.font.0);
    native.state.show_page(3);
    native.command(CATEGORY, Some(4));
    let directory = native.state.settings.directory;
    let short = text(directory);
    let before = native.scroll(SB_BOTTOM);
    let original = native.rect(native.control(LOAD));
    let long = format!("实际数据目录：X:\\{}", "测试目录\\".repeat(200));
    set_text(directory, &long);
    native.state.layout(native.hwnd, true);
    assert!(native.scroll(SB_BOTTOM) > before);
    let tail = native.rect(native.control(LOAD));
    let footer = native.rect(native.state.status_label);
    assert_eq!(footer.top - tail.bottom, viewport::BOTTOM_PADDING);
    assert!(tail.top >= 0);

    set_text(directory, &short);
    native.state.layout(native.hwnd, true);
    // SAFETY: Read the test viewport without sending another scroll command.
    let offset = unsafe { GetScrollPos(native.state.viewport.handle, SB_VERT) };
    assert_eq!(offset, before);
    assert_eq!(native.rect(native.control(LOAD)).bottom, original.bottom);
}

#[test]
fn native_dpi_transitions_keep_drafts_fonts_and_gdi_handles_stable() {
    use windows_sys::Win32::System::Threading::{
        GR_GDIOBJECTS, GetCurrentProcess, GetGuiResources,
    };
    const CHILD: &str = "AI_RELAY_SETTINGS_DPI_GDI_AUDIT_CHILD";
    if std::env::var_os(CHILD).is_none() {
        // GetGuiResources counts every test thread in this process.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                concat!(
                    "ui::settings::tests::lifecycle_tests::",
                    "native_dpi_transitions_keep_drafts_fonts_and_gdi_handles_stable"
                ),
                "--test-threads=1",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"),
            "isolated settings DPI audit failed: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let (mut native, saved, draft) = revealed_key_fixture();
    native.command(KEY_VISIBILITY, None);
    let hwnd = native.hwnd;
    let mut baseline = None;
    // SAFETY: Only the hidden test window receives synchronous DPI messages.
    // The suggested rectangle lives until return and no system display settings change.
    unsafe {
        for _ in 0..4 {
            for dpi in [144, 192, 96] {
                let suggested = RECT {
                    left: 0,
                    top: 0,
                    right: scale(800, dpi),
                    bottom: scale(600, dpi),
                };
                SendMessageW(
                    hwnd,
                    WM_DPICHANGED,
                    (dpi | (dpi << 16)) as WPARAM,
                    (&raw const suggested) as LPARAM,
                );
                let mut msg = MSG::default();
                for kind in [WM_SIZE, theme::REFRESH] {
                    while PeekMessageW(&mut msg, hwnd, kind, kind, PM_REMOVE) != 0 {
                        DispatchMessageW(&msg);
                    }
                }
                assert_eq!(native.state.dpi, dpi);
                assert_eq!(native.state.layout_size.2, dpi);
                assert_eq!(
                    SendMessageW(native.state.settings.key, WM_GETFONT, 0, 0) as HFONT,
                    native.state.font.0
                );
                assert_eq!(
                    SendMessageW(native.state.brand_label, WM_GETFONT, 0, 0) as HFONT,
                    native.state.heading_font.0
                );
                let key = native.rect(native.state.settings.key);
                let reveal = native.rect(native.control(KEY_VISIBILITY));
                assert!(
                    key.left < key.right && key.right <= reveal.left && reveal.left < reveal.right
                );
                // Exercise the storage note measurement DC at every new DPI.
                native.command(CATEGORY, Some(4));
                native.command(CATEGORY, Some(0));
                assert_preserved(&native, &draft, &saved);
                assert_key_state(&native, true, REVEALED_SELECTION);
            }
            windows_sys::Win32::Graphics::Gdi::GdiFlush();
            let handles = GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS);
            assert_ne!(handles, 0);
            assert_eq!(*baseline.get_or_insert(handles), handles);
        }
    }
}

#[test]
fn invalid_reload_masks_and_retains_draft_until_recovery() {
    let (mut native, saved, draft) = revealed_key_fixture();
    let state = &mut native.state;
    state.settings.scope = Some(std::env::temp_dir());
    state.settings.invalidated = true;
    state.settings.enable();
    state.settings.sync_overview(&state.tabs);
    assert!(!state.settings.has_config());
    assert!(state.settings.has_unsaved_changes(&state.logs));
    // SAFETY: Only inspecting enabled states on the fixture's own controls.
    unsafe {
        assert_eq!(is_enabled(native.control(SAVE)), 0);
        assert_eq!(is_enabled(native.control(KEY_VISIBILITY)), 0);
        assert_eq!(is_enabled(native.state.tabs.start), 0);
        assert_ne!(is_enabled(native.control(RESTORE)), 0);
        assert_ne!(is_enabled(native.control(LOAD)), 0);
    }
    native.command(KEY_VISIBILITY, None);
    assert_key_state(&native, true, REVEALED_SELECTION);
    assert_preserved(&native, &draft, &saved);
    native.state.settings.populate(saved);
    assert!(native.state.settings.has_config());
    assert!(
        !native
            .state
            .settings
            .has_unsaved_changes(&native.state.logs)
    );
}

#[test]
fn native_failed_load_keeps_backup_recovery_reachable_without_enabling_save() {
    let mut native = NativeState::new();
    assert!(!native.state.settings.has_config());
    native.state.settings.locked = true;
    native.state.settings.scope = Some(std::env::temp_dir());
    native.state.settings.busy = false;
    native.state.settings.enable();
    select_main_page(&mut native, 3);
    let enabled = |control| {
        // SAFETY: Only query controls owned by this test's hidden window.
        unsafe { is_enabled(control) != 0 }
    };
    assert!(!visible(native.control(RESTORE)));
    assert!(enabled(native.control(CATEGORY)));
    native.command(CATEGORY, Some(4));
    assert!(visible(native.control(RESTORE)));
    assert!(enabled(native.control(RESTORE)));
    assert!(enabled(native.control(LOAD)));
    for id in [
        SAVE,
        START,
        STORAGE,
        KEY_VISIBILITY,
        LOGIN,
        IMPORT,
        EXPORT,
        ROLLBACK,
    ] {
        assert!(!enabled(native.control(id)), "{id}");
    }
    native.state.settings.pending_action = Some(EventKind::ConfigFile);
    native.state.settings.enable();
    assert!(!enabled(native.control(CATEGORY)));
    assert!(!enabled(native.control(RESTORE)));
}

#[test]
fn native_window_routes_mask_hide_minimize_close_and_reveal_without_saving_drafts() {
    let mut native = NativeState::new();
    let mut saved = Config::default();
    saved.ui.theme = ThemeMode::Dark;
    // Use the close-to-exit branch: it posts an Exit command, which is removed
    // below without dispatch. No fake tray, modal notice or real Startup access.
    saved.ui.close_to_tray = false;
    saved.proxy.auto_start = false;
    saved.upstream.url = "https://saved.invalid/v1".into();
    saved.keys.upstream_api_key = crate::config::SecretString::new("synthetic-saved-upstream-key");
    native.state.settings.populate(saved.clone());
    native.state.settings.busy = false;
    native.state.settings.enable();
    select_main_page(&mut native, 3);
    native.command(CATEGORY, Some(0));
    let key = native.state.settings.key;
    let reveal = native.control(KEY_VISIBILITY);
    let hwnd = native.hwnd;
    set_text(key, "synthetic-未保存-🔑-upstream-key");
    set_text(native.state.settings.url, "https://draft.invalid/v2");
    set_text(native.control(2050), "4294967295");
    let draft = native.state.settings.draft().unwrap();
    assert_ne!(draft, saved);
    assert_eq!(draft.network.connect_timeout_secs, u32::MAX);
    let selection = (3, 16);
    // SAFETY: Owned, off-screen fixture registered with production window_proc;
    // the controller is stopped and no message pump/timer is run. Scalar hide /
    // minimize messages test the actual handlers, not desktop window-manager or
    // physical-keyboard acceptance. Child BM_CLICK traverses viewport forwarding.
    unsafe {
        assert_eq!(GetParent(reveal), native.state.viewport.handle);
        assert_eq!(IsWindowVisible(hwnd), 0);
        assert_ne!(is_enabled(reveal), 0);
        SendMessageW(key, EM_SETSEL, selection.0 as WPARAM, selection.1 as LPARAM);
        assert_key_state(&native, true, selection);
        SendMessageW(reveal, BM_CLICK, 0, 0);
        assert_key_state(&native, false, selection);
        assert_preserved(&native, &draft, &saved);

        SendMessageW(hwnd, WM_SHOWWINDOW, 0, 0);
        assert_key_state(&native, true, selection);
        assert_preserved(&native, &draft, &saved);
        SendMessageW(hwnd, WM_SHOWWINDOW, 1, 0);
        assert_key_state(&native, true, selection);
        native.command(KEY_VISIBILITY, None);
        assert_key_state(&native, false, selection);
        SendMessageW(hwnd, WM_SIZE, SIZE_MINIMIZED as WPARAM, 0);
        assert_key_state(&native, true, selection);
        assert_preserved(&native, &draft, &saved);
        SendMessageW(hwnd, WM_SIZE, SIZE_RESTORED as WPARAM, 0);
        assert_key_state(&native, true, selection);

        native.command(KEY_VISIBILITY, None);
        assert_key_state(&native, false, selection);
        SendMessageW(hwnd, WM_CLOSE, 0, 0);
        assert_key_state(&native, true, selection);
        assert_preserved(&native, &draft, &saved);
        assert_ne!(IsWindow(hwnd), 0);
        assert!(native.state.exiting.is_none());
        let mut exit = MSG::default();
        assert_ne!(
            PeekMessageW(&mut exit, hwnd, WM_COMMAND, WM_COMMAND, PM_REMOVE),
            0
        );
        assert_eq!(exit.wParam as u32, crate::ui::EXIT_COMMAND);
        assert_eq!(exit.lParam, 0);
        assert_eq!(
            PeekMessageW(&mut exit, hwnd, WM_COMMAND, WM_COMMAND, PM_REMOVE),
            0
        );

        // Direct WM_COMMAND cannot bypass each real availability guard, even if
        // a stale click has already entered the main window's message queue.
        for gate in 0..5 {
            let (_sender, receiver) = std::sync::mpsc::channel();
            match gate {
                0 => native.state.settings.busy = true,
                1 => native.state.settings.pending_action = Some(EventKind::ConfigFile),
                2 => native.state.settings.file_task = Some(receiver),
                3 => native.state.settings.modal = true,
                _ => native.state.settings.config = None,
            }
            native.state.settings.enable();
            if gate != 3 {
                assert_eq!(is_enabled(reveal), 0);
            }
            native.command(KEY_VISIBILITY, None);
            assert_key_state(&native, true, selection);
            native.state.settings.busy = false;
            native.state.settings.pending_action = None;
            native.state.settings.file_task = None;
            native.state.settings.modal = false;
            native.state.settings.config = Some(saved.clone());
            native.state.settings.enable();
            assert_ne!(is_enabled(reveal), 0);
            assert_preserved(&native, &draft, &saved);
            native.command(KEY_VISIBILITY, None);
            assert_key_state(&native, false, selection);
            native.command(KEY_VISIBILITY, None);
            assert_key_state(&native, true, selection);
        }
        EnableWindow(reveal, 0);
        native.command(KEY_VISIBILITY, None);
        assert_key_state(&native, true, selection);
        native.state.settings.enable();

        native.command(KEY_VISIBILITY, None);
        native.command(CATEGORY, Some(1));
        assert_key_state(&native, true, selection);
        native.command(KEY_VISIBILITY, None);
        assert_key_state(&native, true, selection);
        native.command(CATEGORY, Some(0));
        assert_preserved(&native, &draft, &saved);
        native.command(KEY_VISIBILITY, None);
        select_main_page(&mut native, 0);
        assert_key_state(&native, true, selection);
        native.command(KEY_VISIBILITY, None);
        assert_key_state(&native, true, selection);
        select_main_page(&mut native, 3);
        assert_key_state(&native, true, selection);
        assert_preserved(&native, &draft, &saved);

        native.command(KEY_VISIBILITY, None);
        native.state.exiting = Some(Instant::now());
        native.command(KEY_VISIBILITY, None);
        assert_key_state(&native, false, selection);
        SendMessageW(hwnd, WM_CLOSE, 0, 0);
        assert_key_state(&native, true, selection);
        native.command(KEY_VISIBILITY, None);
        assert_key_state(&native, true, selection);
        native.state.exiting = None;
        assert_preserved(&native, &draft, &saved);

        native.command(KEY_VISIBILITY, None);
        native.command(DISCARD, None);
        assert_ne!(SendMessageW(key, 0x00d2, 0, 0), 0);
        assert_preserved(&native, &saved, &saved);
        assert_eq!(text(key), saved.keys.upstream_api_key.expose_secret());
    }
}
