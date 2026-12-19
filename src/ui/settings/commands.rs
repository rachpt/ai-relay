//! 设置页命令路由：保存/启动/停止/导入导出等确认与后台命令发送。
use super::*;
use crate::{
    app::controller::{Command, LanAction, LanConsent},
    config::{SecretStorage, StorageMode, lan_consent},
};

impl Settings {
    pub(super) fn send_command(
        &mut self,
        controller: &Controller,
        logs: &mut logs::Logs,
        command: Command,
    ) -> Result<(), String> {
        let action = match &command {
            Command::AutostartStatus
            | Command::AutostartEnable { .. }
            | Command::AutostartDisable => Some(EventKind::Autostart),
            Command::ConfigExport
            | Command::ConfigImportPreview { .. }
            | Command::ConfigImportConfirm { .. }
            | Command::ConfigRestorePreview { .. }
            | Command::ConfigRestoreConfirm { .. }
            | Command::ConfigMigrationPreview { .. }
            | Command::ConfigMigrationConfirm { .. } => Some(EventKind::ConfigFile),
            _ => None,
        };
        let lock = command.locks_settings()
            || matches!(
                &command,
                Command::ConfigImportConfirm {
                    confirmed: true,
                    ..
                } | Command::ConfigRestoreConfirm {
                    confirmed: true,
                    ..
                } | Command::ConfigMigrationConfirm { confirmed: true }
            );
        if lock && logs.applying_options() {
            return Err("正在应用日志设置，请完成后再操作。".into());
        }
        controller.send(command)?;
        if lock {
            logs.lock_options(true);
        }
        if action.is_some() {
            self.pending_action = action;
            self.enable();
        } else {
            self.disable();
        }
        Ok(())
    }

    pub(super) fn can_reuse_lan(&self, config: &Config) -> bool {
        self.lan_remembered
            && self.scope.is_some()
            && self
                .config
                .as_ref()
                .is_some_and(|saved| lan_consent::same_scope(saved, config))
    }
}

pub unsafe fn handle_command(hwnd: HWND, state: *mut State, id: u32) {
    // SAFETY: Caller supplies the stable UI-owned State pointer; no references cross modal calls.
    unsafe {
        if id == KEY_VISIBILITY {
            if !(*state).settings.modal
                && !(*state).settings.busy
                && (*state).settings.pending_action.is_none()
                && (*state).settings.file_task.is_none()
                && (*state).settings.has_config()
            {
                (*state).settings.toggle_key_visibility();
            }
            return;
        }
        if id == 2038 {
            if let Err(error) = (*state).controller.send(Command::OpenDataDirectory) {
                show_error(hwnd, &error);
            }
            return;
        }
        if id == LOG_SETTINGS {
            SetFocus((*state).tabs.handle);
            (*state).show_page(2);
            return;
        }
        if id == CATEGORY {
            // Choices posts the notification. Another tab may already be active;
            // invalidate the form, not the log page or the shared session editor.
            (*state).page_geometry[3] = false;
            (*state).page_positioned[3] = false;
            if (*state).tabs.active == 3 {
                (*state).settings.show_page(3);
                (*state).layout(hwnd, false);
            }
            return;
        }
        if id == THEME {
            (*state).theme.mode = (*state).settings.theme_mode();
            PostMessageW(hwnd, theme::REFRESH, 0, 0);
            return;
        }
        if (*state).settings.modal {
            return;
        }
        if id == STORAGE && (*state).settings.locked {
            if (*state).settings.busy
                || (*state).settings.pending_action.is_some()
                || (*state).settings.file_task.is_some()
            {
                select((*state).settings.storage, (*state).settings.storage_index);
                return;
            }
            select((*state).settings.storage, (*state).settings.storage_index);
            if (*state).settings.has_config() {
                let mode = if (*state).settings.storage_index == 0 {
                    StorageMode::Portable
                } else {
                    StorageMode::Standard
                };
                if let Err(error) = (*state).settings.send_command(
                    &(*state).controller,
                    &mut (*state).logs,
                    Command::ConfigMigrationPreview { mode },
                ) {
                    show_error(hwnd, &error);
                }
            }
            (*state).settings.enable();
            (*state).settings.sync_overview(&(*state).tabs);
            return;
        }
        if [
            LOGIN,
            LOGIN_QUERY,
            ROLLBACK,
            EXPORT,
            IMPORT,
            RESTORE,
            DISCARD,
        ]
        .contains(&id)
        {
            if (*state).settings.busy
                || (*state).settings.pending_action.is_some()
                || (*state).settings.file_task.is_some()
                || (!(*state).settings.has_config() && !matches!(id, RESTORE | LOGIN_QUERY))
            {
                return;
            }
            let command = match id {
                DISCARD => {
                    if (*state).logs.applying_options() {
                        set_text(
                            (*state).status_label,
                            "正在应用日志设置，请完成后再放弃草稿。",
                        );
                        return;
                    }
                    if let Some(config) = (*state).settings.config.clone() {
                        if (*state).settings.applied_logging.is_some() {
                            set_text(
                                (*state).status_label,
                                "已放弃草稿。已应用的日志设置仍在本次运行中生效；如需立即恢复，请到实时日志页重新应用。未写入配置。",
                            );
                        }
                        (*state).logs.populate_options(&config.logging);
                        (*state).theme.mode = config.ui.theme;
                        (*state).settings.populate(config);
                    }
                    return;
                }
                IMPORT | RESTORE => {
                    (*state).settings.file(
                        if id == IMPORT {
                            super::files::Task::Import
                        } else {
                            super::files::Task::Restore
                        },
                        (*state).status_label,
                    );
                    return;
                }
                EXPORT => Command::ConfigExport,
                LOGIN_QUERY => Command::AutostartStatus,
                LOGIN => {
                    let enable = SendMessageW((*state).settings.login, BM_GETCHECK, 0, 0) != 0;
                    (*state).settings.modal = true;
                    let accepted = confirm(
                        hwnd,
                        if enable {
                            "确认启用／修复当前用户登录自启？将修改系统 Startup 快捷方式，使用当前程序与已保存配置路径，并后台运行。"
                        } else {
                            "确认关闭本应用可识别的登录自启快捷方式？不删除来源不明的启动项。"
                        },
                    );
                    (*state).settings.modal = false;
                    // Restore verified state while awaiting the actual system result.
                    SendMessageW(
                        (*state).settings.login,
                        BM_SETCHECK,
                        usize::from((*state).settings.actual_login == Some(true)),
                        0,
                    );
                    if !accepted || (*state).exiting.is_some() {
                        return;
                    }
                    if enable {
                        Command::AutostartEnable { confirmed: true }
                    } else {
                        Command::AutostartDisable
                    }
                }
                _ => {
                    (*state).settings.modal = true;
                    let accepted = confirm(
                        hwnd,
                        "回滚将覆盖当前已保存配置并尝试重新启动代理。当前草稿不会保存；旧凭据也可能恢复。确认执行？",
                    );
                    (*state).settings.modal = false;
                    if !accepted || (*state).exiting.is_some() {
                        return;
                    }
                    Command::Rollback { confirmed: true }
                }
            };
            if let Err(error) =
                (*state)
                    .settings
                    .send_command(&(*state).controller, &mut (*state).logs, command)
            {
                show_error(hwnd, &error);
            }
            return;
        }
        if ![SAVE, START, overview::RESTART, STOP, LOAD, FORGET_LAN].contains(&id)
            || (*state).settings.busy
            || (*state).settings.pending_action.is_some()
            || (*state).settings.file_task.is_some()
            || (!(*state).settings.has_config() && !matches!(id, LOAD | STOP))
        {
            return;
        }
        struct ModalGuard(*mut State);
        impl Drop for ModalGuard {
            fn drop(&mut self) {
                // SAFETY: State stays alive until the command callback returns.
                unsafe {
                    (*self.0).settings.modal = false;
                }
            }
        }
        (*state).settings.modal = true;
        let _modal = ModalGuard(state);
        let command = if id == STOP {
            Command::Stop
        } else if id == LOAD {
            (*state).settings.hide_secrets();
            if (*state).logs.applying_options() {
                set_text(
                    (*state).status_label,
                    "正在应用日志设置，请完成后再重新加载。",
                );
                return;
            }
            Command::Load
        } else if id == FORGET_LAN {
            let Some(directory) = (*state).settings.scope.clone() else {
                return;
            };
            if !(*state).settings.lan_remembered {
                return;
            }
            Command::ForgetLanConsent { directory }
        } else {
            let (config, action) = if id == SAVE {
                match (*state).settings.draft_for_save(&(*state).logs) {
                    Ok(config) => (config, LanAction::SaveAndApply),
                    Err(error) => {
                        show_error(hwnd, &error);
                        return;
                    }
                }
            } else {
                let Some(config) = (*state).settings.config.clone() else {
                    return;
                };
                let action = if id == overview::RESTART {
                    LanAction::Restart
                } else {
                    LanAction::Start
                };
                (config, action)
            };
            let lan = if config.listen.address.is_loopback() {
                None
            } else {
                // 后台和最小化窗口不能靠延迟投递的命令静默开启对外监听。
                if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 || is_enabled(hwnd) == 0 {
                    return;
                }
                let Some(directory) = (*state).settings.scope.clone() else {
                    show_error(hwnd, "当前数据目录尚未确定，不能确认非回环监听。");
                    return;
                };
                let consent = if (*state).settings.can_reuse_lan(&config) {
                    LanConsent::Reuse
                } else {
                    (*state).settings.hide_secrets();
                    let Some(consent) = lan::prompt(hwnd, &config, action) else {
                        return;
                    };
                    consent
                };
                Some((directory, consent))
            };
            if (*state).exiting.is_some() {
                return;
            }
            if id == SAVE {
                if (config.proxy.forward_enabled
                    || config.proxy.connect_enabled
                    || config.cors.enabled)
                    && !confirm(
                        hwnd,
                        "正向代理／CONNECT／CORS 可能扩大网络访问范围或跨域访问权限。请检查白名单、独立客户端认证、CONNECT 允许端口及 Origin。关闭正向改写后将访问客户端指定目标；CONNECT 不解密 TLS。确认保存并应用？",
                    )
                {
                    return;
                }
                let has_secrets = !config.keys.upstream_api_key.is_empty()
                    || !config.access.client_token.is_empty();
                if (*state).exiting.is_some()
                    || (has_secrets
                        && config.storage.secrets == SecretStorage::Plaintext
                        && !confirm(
                            hwnd,
                            "密钥和客户端令牌将以明文写入配置及后续备份。能够读取这些文件的人可使用凭据。请勿分享或提交仓库。确认明文保存？",
                        ))
                {
                    return;
                }
            }
            if (*state).exiting.is_some() {
                return;
            }
            if let Some((directory, consent)) = lan {
                Command::ConfirmLanStart {
                    directory,
                    config: Box::new(config),
                    plaintext_confirmed: id == SAVE,
                    action,
                    consent,
                }
            } else {
                match action {
                    LanAction::Start => Command::Start(Box::new(config)),
                    LanAction::Restart => Command::Restart,
                    LanAction::SaveAndApply => Command::SaveAndApply {
                        config: Box::new(config),
                        plaintext_confirmed: true,
                    },
                }
            }
        };
        match (*state)
            .settings
            .send_command(&(*state).controller, &mut (*state).logs, command)
        {
            Ok(()) => {
                (*state).settings.sync_overview(&(*state).tabs);
                set_text(
                    (*state).status_label,
                    match id {
                        START => "代理启动中：后台初始化 TLS 与监听……",
                        overview::RESTART => "代理重启中：仅使用已保存配置，不应用草稿。",
                        FORGET_LAN => "正在恢复非回环监听风险提示……",
                        STOP => "代理停止中：等待请求结束……",
                        SAVE => "后台保存并应用中（运行中将受控重启；失败后可明确确认回滚）……",
                        _ => "后台重新加载配置中……",
                    },
                );
            }
            Err(error) => show_error(hwnd, &error),
        }
    }
}
