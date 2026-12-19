//! 设置页控件创建、分类布局与启用状态。
use super::layout::{BUTTON_COLUMNS, FIELD_X, FIRST_ROW, FORM_WIDTH_DIP, NOTE_STYLE, ROW_STEP};
use super::*;
use crate::config::{Config, InjectionMode, SecretStorage, StorageMode};
use windows_sys::Win32::{Foundation::HINSTANCE, Graphics::Gdi::HFONT};

// All rows use document DIPs. The viewport applies its own header/scroll offset.
const fn field_y(index: i32) -> i32 {
    FIRST_ROW + index * ROW_STEP
}

struct FormLayout {
    category: usize,
    actions_y: i32,
    // Unshifted document top and extra height in pixels. Only overflowing
    // notes grow, so ordinary layouts keep their original DIP anchors.
    growth: Vec<(i32, i32)>,
}

impl FormLayout {
    fn extra_height(&self) -> i32 {
        self.growth.iter().map(|&(_, extra)| extra).sum()
    }
}

impl Settings {
    #[allow(clippy::too_many_arguments)]
    fn control(
        &mut self,
        parent: HWND,
        instance: HINSTANCE,
        class: &str,
        title: &str,
        style: u32,
        id: u32,
        row: (i32, i32, i32, i32),
    ) -> Result<HWND, String> {
        let edit_frame = class.eq_ignore_ascii_case("EDIT") && style & WS_BORDER != 0;
        let class = wide(class);
        let title = wide(title);
        // SAFETY: Strings live for synchronous creation, parent/module are live; child ID is not a pointer.
        let control = unsafe {
            CreateWindowExW(
                if edit_frame { WS_EX_CLIENTEDGE } else { 0 },
                class.as_ptr(),
                title.as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                0,
                0,
                0,
                0,
                parent,
                id as usize as HMENU,
                instance,
                null(),
            )
        };
        if control.is_null() {
            return Err(last_error("创建设置控件"));
        }
        self.controls.push((control, row.0, row.1, row.2, row.3));
        if String::from_utf16_lossy(&class[..class.len() - 1]) == "EDIT" {
            // SAFETY: Live EDIT; message limits user input without retaining a pointer.
            unsafe {
                SendMessageW(
                    control,
                    EM_SETLIMITTEXT,
                    if id == USAGE { 128 * 1024 } else { 16384 },
                    0,
                );
            }
        }
        Ok(control)
    }
    pub fn create(&mut self, hwnd: HWND, instance: HINSTANCE) -> Result<(), String> {
        for (index, (caption, group, row)) in [
            ("上游 URL", 0, 0),
            ("监听 IP", 0, 1),
            ("上游 Key", 0, 2),
            ("密钥注入模式", 0, 3),
            ("配置存储目录", 4, 0),
            ("密钥保存方式", 4, 1),
        ]
        .into_iter()
        .enumerate()
        {
            self.base_labels[index] = self.control(
                hwnd,
                instance,
                "STATIC",
                caption,
                0,
                0,
                (24, field_y(row) + 4, 100, 24),
            )?;
            self.groups.push((self.base_labels[index], group));
        }
        let edit = WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL as u32;
        self.url = self.control(
            hwnd,
            instance,
            "EDIT",
            "",
            edit,
            0,
            (FIELD_X, field_y(0), FORM_WIDTH_DIP, 30),
        )?;
        self.ip = self.control(
            hwnd,
            instance,
            "EDIT",
            "127.0.0.1",
            edit,
            0,
            (FIELD_X, field_y(1), 256, 30),
        )?;
        let port_label = self.control(
            hwnd,
            instance,
            "STATIC",
            "端口",
            0,
            0,
            (400, field_y(1) + 4, 32, 24),
        )?;
        self.port = self.control(
            hwnd,
            instance,
            "EDIT",
            "8080",
            edit | ES_NUMBER as u32,
            0,
            (436, field_y(1), layout::PORT_WIDTH, 30),
        )?;
        let port_hint = self.control(
            hwnd,
            instance,
            "STATIC",
            numeric::PORT.hint,
            0,
            0,
            (508, field_y(1) + 4, FORM_WIDTH_DIP, 24),
        )?;
        let port = numeric::NumberControl {
            control: self.port,
            label: port_label,
            hint: port_hint,
            spec: numeric::PORT,
        };
        numeric::attach(port)?;
        self.numbers.push(port);
        self.key = self.control(
            hwnd,
            instance,
            "EDIT",
            "",
            edit | ES_PASSWORD as u32,
            0,
            (FIELD_X, field_y(2), FORM_WIDTH_DIP, 30),
        )?;
        self.key_visibility = self.control(
            hwnd,
            instance,
            "BUTTON",
            "显示上游 Key(&K)",
            WS_TABSTOP | BS_PUSHBUTTON as u32,
            KEY_VISIBILITY,
            (564, field_y(2), 148, 30),
        )?;
        self.hide_secrets();
        self.injection = self.control(
            hwnd,
            instance,
            "COMBOBOX",
            "",
            WS_TABSTOP | CBS_DROPDOWNLIST as u32 | WS_VSCROLL,
            0,
            (FIELD_X, field_y(3), 320, 180),
        )?;
        self.groups.extend(
            [
                self.url,
                self.ip,
                port_label,
                self.port,
                port_hint,
                self.key,
                self.key_visibility,
                self.injection,
            ]
            .map(|control| (control, 0)),
        );
        self.storage = self.control(
            hwnd,
            instance,
            "COMBOBOX",
            "",
            WS_TABSTOP | CBS_DROPDOWNLIST as u32 | WS_VSCROLL,
            STORAGE,
            (FIELD_X, field_y(0), 320, 180),
        )?;
        self.secrets = self.control(
            hwnd,
            instance,
            "COMBOBOX",
            "",
            WS_TABSTOP | CBS_DROPDOWNLIST as u32 | WS_VSCROLL,
            0,
            (FIELD_X, field_y(1), 440, 180),
        )?;
        for (control, items) in [
            (
                self.injection,
                vec![
                    "off — 不注入",
                    "always — 覆盖认证头",
                    "missing — 客户端无认证时注入",
                ],
            ),
            (
                self.storage,
                vec!["标准目录（推荐）", "软件目录（portable）"],
            ),
            (
                self.secrets,
                vec![
                    "DPAPI 当前用户保护（不保证跨机器／用户）",
                    "明文保存（需逐次确认风险）",
                ],
            ),
        ] {
            for item in items {
                let item = wide(item);
                // SAFETY: Live combo copies the NUL-terminated string synchronously.
                unsafe {
                    SendMessageW(control, CB_ADDSTRING, 0, item.as_ptr() as isize);
                }
            }
            select(control, 0);
        }
        self.auto_start = self.control(
            hwnd,
            instance,
            "BUTTON",
            "打开软件后自动启动代理（使用已保存配置）",
            WS_TABSTOP | BS_AUTOCHECKBOX as u32,
            AUTO_START,
            (24, field_y(2), FORM_WIDTH_DIP, 30),
        )?;
        self.directory = self.control(
            hwnd,
            instance,
            "STATIC",
            "数据目录：正在加载……",
            NOTE_STYLE,
            0,
            (24, field_y(3), FORM_WIDTH_DIP, 74),
        )?;
        self.groups.extend(
            [self.storage, self.secrets, self.auto_start, self.directory]
                .map(|control| (control, 4)),
        );
        for ((caption, id), (x, w)) in [
            ("保存并应用", SAVE),
            ("启动已保存配置", START),
            ("停止代理", STOP),
            ("重新加载", LOAD),
        ]
        .into_iter()
        .zip(BUTTON_COLUMNS)
        {
            self.control(
                hwnd,
                instance,
                "BUTTON",
                caption,
                WS_TABSTOP | BS_PUSHBUTTON as u32,
                id,
                (x, 0, w, layout::ACTION_HEIGHT),
            )?;
        }
        let theme_label = self.control(
            hwnd,
            instance,
            "STATIC",
            "外观主题",
            0,
            0,
            (24, FIRST_ROW + 4, 100, 24),
        )?;
        self.theme = choices::create(hwnd, THEME, &["◐ 跟随系统", "☀ 浅色", "☾ 深色"])?;
        self.controls
            .push((self.theme, FIELD_X, FIRST_ROW, 456, 32));
        select(self.theme, 0);
        let theme_note = self.control(
            hwnd,
            instance,
            "STATIC",
            "主题立即预览；保存并应用后持久化。登录自启与配置导入导出位于“启动、存储与配置文件”分类。\n导出默认不含凭据；切换分类不会保存或丢失草稿。",
            NOTE_STYLE,
            0,
            (24, 140, FORM_WIDTH_DIP, 68),
        )?;
        self.groups
            .extend([(theme_label, 5), (self.theme, 5), (theme_note, 5)]);
        self.login = self.control(
            hwnd,
            instance,
            "BUTTON",
            "登录 Windows 后自动启动（当前用户，非系统服务）",
            WS_TABSTOP | BS_AUTOCHECKBOX as u32,
            LOGIN,
            (24, 296, 524, 30),
        )?;
        self.login_status = self.control(
            hwnd,
            instance,
            "STATIC",
            "系统实际自启状态：尚未查询（不会自动修改 Startup）",
            NOTE_STYLE,
            0,
            (24, 334, FORM_WIDTH_DIP, 44),
        )?;
        self.groups
            .extend([(self.login, 4), (self.login_status, 4)]);
        for (caption, id, column, y) in [
            ("查询实际状态", LOGIN_QUERY, 3, 296),
            ("回滚上次应用…", ROLLBACK, 0, 386),
            ("导出脱敏配置…", EXPORT, 1, 386),
            ("导入配置…", IMPORT, 2, 386),
            ("恢复备份…", RESTORE, 3, 386),
            ("放弃草稿", DISCARD, 0, 386 + ROW_STEP),
            ("打开数据目录", 2038, 1, 386 + ROW_STEP),
        ] {
            let (x, w) = BUTTON_COLUMNS[column];
            let button = self.control(
                hwnd,
                instance,
                "BUTTON",
                caption,
                WS_TABSTOP,
                id,
                (x, y, w, 30),
            )?;
            self.groups.push((button, 4));
        }
        self.usage = self.control(
            hwnd,
            instance,
            "EDIT",
            "当前程序会话统计（非账单 / 未持久化）：等待后台快照……",
            WS_TABSTOP
                | WS_BORDER
                | WS_VSCROLL
                | WS_HSCROLL
                | (ES_READONLY | ES_MULTILINE | ES_AUTOVSCROLL | ES_AUTOHSCROLL) as u32,
            USAGE,
            (24, 620, 706, 200),
        )?;
        self.create_categories(hwnd, instance)?;
        self.busy = true;
        self.enable();
        Ok(())
    }
    pub fn show_page(&mut self, page: usize) {
        if page != 3 || selected(self.category) != 0 {
            self.hide_secrets();
        }
        self.page = page;
        let mut shows = ShowBatch::with_capacity(self.controls.len());
        for &(control, ..) in &self.controls {
            let visible = if control == self.usage {
                false
            } else {
                page == 3
                    && self
                        .groups
                        .iter()
                        .find(|(h, _)| *h == control)
                        .is_none_or(|(_, category)| *category == selected(self.category))
            };
            shows.add(control, visible);
        }
        shows.commit();
    }
    pub fn show_session(&self, visible: bool) {
        // SAFETY: Live usage child; no modal dispatch.
        unsafe {
            ShowWindow(self.usage, if visible { SW_SHOW } else { SW_HIDE });
        }
    }
    fn measure_form(&self, dpi: u32, width: i32, width_dip: i32) -> FormLayout {
        let category = selected(self.category);
        let mut form = FormLayout {
            category,
            actions_y: FIRST_ROW,
            growth: Vec::new(),
        };
        if category == 3 {
            form.actions_y = layout::network_actions_y(width_dip);
            return form;
        }
        for &row in &self.controls {
            if !self.groups.contains(&(row.0, category)) {
                continue;
            }
            let (x, y, w, h) = self.form_row(width_dip, row);
            // Only the full-width multiline STATICs can expand. Never measure
            // the contents of edits, the shared session editor or hidden groups.
            if x == 24 && w == FORM_WIDTH_DIP && h > layout::ACTION_HEIGHT {
                let extra = layout::note_height(row.0, width) - scale(h, dpi);
                if extra > 0 {
                    form.growth.push((scale(y, dpi), extra));
                }
            }
            // Combo rows reserve dropdown space, not the closed control's height.
            form.actions_y = form.actions_y.max(y + if h == 180 { 30 } else { h });
        }
        form.actions_y += layout::ACTION_GAP;
        form
    }
    pub(in crate::ui) fn document_bottom(&self, dpi: u32, content_width: i32) -> i32 {
        let (width, width_dip) = layout::form_width(content_width, dpi);
        let form = self.measure_form(dpi, width, width_dip);
        let mut last_y = form.actions_y;
        if width_dip < FORM_WIDTH_DIP {
            last_y += layout::WRAPPED_ACTION_STEP;
        }
        scale(last_y, dpi) + scale(layout::ACTION_HEIGHT, dpi) + form.extra_height()
    }

    pub fn layout(&self, dpi: u32, content_width: i32, height: i32) {
        let (width, width_dip) = layout::form_width(content_width, dpi);
        let form = self.measure_form(dpi, width, width_dip);
        self.layout_width.set(width_dip);
        let extra_height = form.extra_height();
        let mut moves = MoveBatch::with_capacity(self.controls.len());
        for &row in &self.controls {
            let control = row.0;
            if control == self.usage {
                // The statistics session editor shares our HWND list, not the form cap.
                moves.add(
                    control,
                    scale(24, dpi),
                    scale(110, dpi),
                    content_width,
                    (viewport::content_bottom(dpi, height) - scale(110, dpi)).max(scale(120, dpi)),
                );
                continue;
            }
            // SAFETY: Owned live child; querying its ID neither dispatches nor mutates state.
            let id = unsafe { GetDlgCtrlID(control) as u32 };
            if let Some((x, y, w, h)) = self.action_geometry(dpi, width, id, form.actions_y) {
                moves.add(control, x, y + extra_height, w, h);
                continue;
            }
            let (x, top, w, mut h) = self.row_geometry(dpi, width, row);
            let mut y = top;
            if !form.growth.is_empty() && self.groups.contains(&(control, form.category)) {
                for &(start, extra) in &form.growth {
                    if top == start {
                        h += extra;
                    } else if top > start {
                        y += extra;
                    }
                }
            }
            moves.add(control, x, y, w, h);
        }
        moves.commit();
    }
    pub fn set_font(&self, font: HFONT) {
        for &(control, ..) in &self.controls {
            // SAFETY: Font remains owned by parent State until replaced/destroyed.
            unsafe {
                SendMessageW(control, WM_SETFONT, font as usize, 0);
            }
        }
    }
    pub(super) fn enable(&self) {
        if self.busy
            || self.pending_action.is_some()
            || self.file_task.is_some()
            || !self.has_config()
        {
            self.hide_secrets();
        }
        for &(control, ..) in &self.controls {
            // SAFETY: Owner-thread live controls, no State reentry from child EnableWindow.
            unsafe {
                let id = GetDlgCtrlID(control) as u32;
                let enabled = id == USAGE
                    || (!self.busy
                        && self.pending_action.is_none()
                        && self.file_task.is_none()
                        && match id {
                            STOP => self.running,
                            START => self.has_config() && !self.running,
                            LOAD => !self.running,
                            // 配置损坏时仍需切到“启动存储”选择备份，不能先要求成功加载。
                            CATEGORY => self.has_config() || self.scope.is_some(),
                            RESTORE => !self.running && self.scope.is_some(),
                            LOGIN_QUERY => self.scope.is_some(),
                            FORGET_LAN => self.lan_remembered && self.scope.is_some(),
                            2038 => self.data_directory_available(),
                            LOG_SETTINGS => true,
                            _ => self.has_config(),
                        });
                EnableWindow(control, i32::from(enabled));
            }
        }
    }
    pub fn disable(&mut self) {
        self.hide_secrets();
        self.busy = true;
        self.enable();
    }
    pub(super) fn populate(&mut self, config: Config) {
        self.hide_secrets();
        self.applied_logging = None;
        select(
            self.theme,
            match config.ui.theme {
                ThemeMode::System => 0,
                ThemeMode::Light => 1,
                ThemeMode::Dark => 2,
            },
        );
        // SAFETY: Queue parent refresh after this Settings borrow has ended.
        unsafe {
            PostMessageW(GetParent(self.theme), theme::REFRESH, 0, 0);
        }
        set_text(self.url, &config.upstream.url);
        set_text(self.ip, &config.listen.address.to_string());
        set_text(self.port, &config.listen.port.to_string());
        set_text(self.key, config.keys.upstream_api_key.expose_secret());
        select(
            self.injection,
            match config.keys.injection_mode {
                InjectionMode::Off => 0,
                InjectionMode::Always => 1,
                InjectionMode::Missing => 2,
            },
        );
        self.storage_index = usize::from(config.storage.mode == StorageMode::Portable);
        select(self.storage, self.storage_index);
        select(
            self.secrets,
            usize::from(config.storage.secrets == SecretStorage::Plaintext),
        );
        // SAFETY: Live checkbox, no pointer arguments.
        unsafe {
            SendMessageW(
                self.auto_start,
                BM_SETCHECK,
                usize::from(config.proxy.auto_start),
                0,
            );
        }
        if let Ok(value) = toml::Value::try_from(&config) {
            for &(control, section, field) in &self.fields {
                if let Some(value) = value.get(section).and_then(|v| v.get(field)) {
                    if let Some(value) = value.as_bool() {
                        // SAFETY: Live checkbox, no pointer arguments.
                        unsafe {
                            SendMessageW(control, BM_SETCHECK, usize::from(value), 0);
                        }
                    } else {
                        set_text(
                            control,
                            value
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| value.to_string())
                                .as_str(),
                        );
                    }
                }
            }
        }
        self.config = Some(config);
        self.invalidated = false;
    }
    pub fn create_categories(&mut self, hwnd: HWND, instance: HINSTANCE) -> Result<(), String> {
        self.category = choices::create(
            hwnd,
            CATEGORY,
            &[
                "上游监听",
                "访问控制",
                "代理CORS",
                "网络上限",
                "启动存储",
                "外观日志",
            ],
        )?;
        self.controls
            .push((self.category, 24, 56, FORM_WIDTH_DIP, 32));
        select(self.category, 0);
        for (group, fields) in [
            (
                1,
                vec![
                    ("IP/CIDR 白名单（TOML 数组）", "access", "whitelist", false),
                    ("启用独立客户端认证", "access", "client_token_enabled", true),
                    ("客户端令牌", "access", "client_token", false),
                ],
            ),
            (
                2,
                vec![
                    ("启用 HTTP 正向代理", "proxy", "forward_enabled", true),
                    (
                        "正向请求改写至上游",
                        "proxy",
                        "rewrite_forward_to_upstream",
                        true,
                    ),
                    ("启用 CONNECT 隧道", "proxy", "connect_enabled", true),
                    (
                        "CONNECT 端口（如 [443]）",
                        "proxy",
                        "connect_allowed_ports",
                        false,
                    ),
                    ("启用 CORS", "cors", "enabled", true),
                    (
                        "Origin（TOML 字符串数组）",
                        "cors",
                        "allowed_origins",
                        false,
                    ),
                    ("CORS 允许凭据", "cors", "allow_credentials", true),
                ],
            ),
            (
                3,
                numeric::NETWORK
                    .into_iter()
                    .map(|spec| (spec.caption, spec.section, spec.field, false))
                    .collect(),
            ),
        ] {
            for (index, (caption, section, field, checkbox)) in fields.into_iter().enumerate() {
                let number = numeric::find(section, field);
                let caption = number.map_or(caption, |spec| spec.caption);
                let y = if number.is_some() {
                    FIRST_ROW + index as i32 * layout::NETWORK_ROW_DIP
                } else {
                    field_y(index as i32)
                };
                let label = if checkbox {
                    null_mut()
                } else {
                    self.control(
                        hwnd,
                        instance,
                        "STATIC",
                        caption,
                        0,
                        0,
                        (24, y + 4, 212, 24),
                    )?
                };
                let control = self.control(
                    hwnd,
                    instance,
                    if checkbox { "BUTTON" } else { "EDIT" },
                    if checkbox { caption } else { "" },
                    WS_TABSTOP
                        | if checkbox {
                            BS_AUTOCHECKBOX as u32
                        } else {
                            WS_BORDER
                                | ES_AUTOHSCROLL as u32
                                | if number.is_some() {
                                    ES_NUMBER as u32
                                } else {
                                    0
                                }
                                | if field == "client_token" {
                                    ES_PASSWORD as u32
                                } else {
                                    0
                                }
                        },
                    2040 + self.fields.len() as u32,
                    if checkbox {
                        (24, y, FORM_WIDTH_DIP, 30)
                    } else if number.is_some() {
                        (24, y + 24, 148, 30)
                    } else {
                        let cap = if field == "connect_allowed_ports" {
                            220
                        } else {
                            FORM_WIDTH_DIP
                        };
                        (248, y, cap, 30)
                    },
                )?;
                self.groups.push((control, group));
                if !label.is_null() {
                    self.groups.push((label, group));
                }
                self.fields.push((control, section, field));
                if let Some(spec) = number {
                    let hint = self.control(
                        hwnd,
                        instance,
                        "STATIC",
                        spec.hint,
                        0,
                        0,
                        (
                            24,
                            y + layout::NETWORK_HINT_Y,
                            400,
                            layout::NETWORK_HINT_HEIGHT,
                        ),
                    )?;
                    self.groups.push((hint, group));
                    let number = numeric::NumberControl {
                        control,
                        label,
                        hint,
                        spec,
                    };
                    numeric::attach(number)?;
                    self.numbers.push(number);
                } else {
                    self.field_rows.push((label, control));
                }
            }
        }
        for (group, caption) in [
            (
                1,
                "空白名单不限制来源；回环免白名单但不免客户端认证。\n令牌独立于上游 Key，使用 Proxy-Authorization: Bearer，验证后移除。",
            ),
            (
                2,
                "正向代理与 CONNECT 默认关闭。关闭改写时不向非可信目标注入上游 Key；CONNECT 不解密 TLS、不注入 Key。CORS 请限制 Origin，不能同时使用 * 和凭据许可。",
            ),
        ] {
            let (y, height) = if group == 1 {
                (field_y(3), 48)
            } else {
                (field_y(7), 68)
            };
            let note = self.control(
                hwnd,
                instance,
                "STATIC",
                caption,
                NOTE_STYLE,
                0,
                (24, y, FORM_WIDTH_DIP, height),
            )?;
            self.groups.push((note, group));
        }
        let forget_lan = self.control(
            hwnd,
            instance,
            "BUTTON",
            "恢复非回环监听风险提示",
            WS_TABSTOP,
            FORGET_LAN,
            (24, field_y(3) + 48 + 8, 220, 32),
        )?;
        self.groups.push((forget_lan, 1));
        let note = self.control(
            hwnd,
            instance,
            "STATIC",
            "窗口选项通过“保存并应用”生效；记忆位置只在实际数据目录加载后写入。取消“关闭到托盘”后，关闭窗口会停止代理并退出。日志完整设置使用下方入口。",
            NOTE_STYLE,
            0,
            (24, 294, FORM_WIDTH_DIP, 68),
        )?;
        let shortcut = self.control(
            hwnd,
            instance,
            "BUTTON",
            "打开日志设置",
            WS_TABSTOP,
            LOG_SETTINGS,
            (24, 370, 220, 32),
        )?;
        self.groups.extend([(note, 5), (shortcut, 5)]);
        for (id, caption, field, y) in [
            (
                2063,
                "关闭窗口时隐藏到托盘（不停止代理）",
                "close_to_tray",
                216,
            ),
            (
                2064,
                "记忆窗口位置、尺寸与最大化状态",
                "remember_window_geometry",
                254,
            ),
        ] {
            let control = self.control(
                hwnd,
                instance,
                "BUTTON",
                caption,
                WS_TABSTOP | BS_AUTOCHECKBOX as u32,
                id,
                (24, y, FORM_WIDTH_DIP, 32),
            )?;
            self.groups.push((control, 5));
            self.fields.push((control, "ui", field));
        }
        self.reorder_navigation();
        Ok(())
    }
}
