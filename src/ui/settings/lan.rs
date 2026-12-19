//! 非回环监听的手动风险确认。这里只收集选择，不读取或保存授权。
use crate::app::controller::{LanAction, LanConsent};
use crate::config::Config;
use crate::windows::wide;
use std::{mem::size_of, net::SocketAddr, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, S_OK},
    UI::{
        Controls::{
            TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TD_WARNING_ICON, TDCBF_CANCEL_BUTTON,
            TDCBF_OK_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION, TDF_POSITION_RELATIVE_TO_WINDOW,
            TaskDialogIndirect,
        },
        WindowsAndMessaging::{IDCANCEL, IDOK},
    },
};
use windows_sys::core::{BOOL, HRESULT};
use windows_sys::w;

pub(super) fn prompt(hwnd: HWND, config: &Config, action: LanAction) -> Option<LanConsent> {
    let question = action_question(action);
    let warning = risk_summary(config);
    let instruction = wide(question);
    let content = wide(&warning);
    let dialog = TASKDIALOGCONFIG {
        hwndParent: hwnd,
        pszMainInstruction: instruction.as_ptr(),
        pszContent: content.as_ptr(),
        ..dialog_defaults()
    };
    let mut button = IDCANCEL;
    let mut checked = 0;
    // SAFETY: 在父窗口所属的 UI 线程同步调用，不跨模态消息循环借用窗口状态。
    // 结构体和以 NUL 结尾的 UTF-16 文本在返回前有效，两个输出独立可写，无单选项。
    let hr = unsafe { TaskDialogIndirect(&dialog, &mut button, null_mut(), &mut checked) };
    consent(hr, button, checked, || {
        super::confirm(
            hwnd,
            &format!(
                "{question}\r\n\r\n{warning}\r\n\r\n仅确认本次操作，不记住此选择。CLI 和自动启动不复用。"
            ),
        )
    })
}

fn action_question(action: LanAction) -> &'static str {
    match action {
        LanAction::Start => "确认使用已保存配置启动代理？",
        LanAction::Restart => "确认使用已保存配置重启代理？",
        LanAction::SaveAndApply => "确认保存并应用当前配置？",
    }
}

fn risk_summary(config: &Config) -> String {
    let address = SocketAddr::new(config.listen.address, config.listen.port);
    let whitelist = if config.access.whitelist.is_empty() {
        "未启用（不额外限制来源）"
    } else {
        "已启用"
    };
    let auth = if config.access.client_token_enabled {
        "已启用"
    } else {
        "未启用"
    };
    format!(
        "监听地址：{address}\r\nIP 白名单：{whitelist}\r\n客户端认证：{auth}\r\n\r\n\
         非回环监听可能向局域网或公网开放代理。请用防火墙和 IP 白名单限制来源，并启用客户端认证。"
    )
}

fn dialog_defaults() -> TASKDIALOGCONFIG {
    TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW,
        dwCommonButtons: TDCBF_OK_BUTTON | TDCBF_CANCEL_BUTTON,
        nDefaultButton: IDCANCEL,
        pszWindowTitle: w!("AI Relay 风险确认"),
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: TD_WARNING_ICON,
        },
        pszVerificationText: w!("记住此配置，下次手动操作不再询问"),
        pszFooter: w!(
            "勾选后，仅对当前用户在此配置目录下的手动操作生效。CLI 和自动启动不复用。\r\n\
             可在“设置 → 访问控制”中恢复提示。"
        ),
        ..Default::default()
    }
}

fn consent(
    hr: HRESULT,
    button: i32,
    checked: BOOL,
    confirm_once: impl FnOnce() -> bool,
) -> Option<LanConsent> {
    // 调用失败时输出不可信；取消或关闭则是有效答复，不能再弹回退框。
    if hr < 0 {
        return confirm_once().then_some(LanConsent::Once);
    }
    if hr != S_OK || button != IDOK {
        return None;
    }
    Some(if checked == 0 {
        LanConsent::Once
    } else {
        LanConsent::Remember
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SecretString;
    use windows_sys::Win32::{
        Foundation::{E_FAIL, S_FALSE},
        UI::{Controls::TDF_VERIFICATION_FLAG_CHECKED, WindowsAndMessaging::IDNO},
    };

    #[test]
    fn dialog_defaults_to_cancel_without_remembering() {
        let dialog = dialog_defaults();
        let default_button = dialog.nDefaultButton;
        assert_eq!(default_button, IDCANCEL);
        assert_ne!(dialog.dwCommonButtons & TDCBF_CANCEL_BUTTON, 0);
        assert_ne!(dialog.dwCommonButtons & TDCBF_OK_BUTTON, 0);
        assert!(!dialog.pszVerificationText.is_null());
        assert_eq!(dialog.dwFlags & TDF_VERIFICATION_FLAG_CHECKED, 0);
    }

    #[test]
    fn only_explicit_ok_can_remember_and_cancellation_never_reprompts() {
        let unexpected = || panic!("已收到对话框答复，不应再次询问");
        assert_eq!(consent(S_OK, IDOK, 0, unexpected), Some(LanConsent::Once));
        assert_eq!(
            consent(S_OK, IDOK, 1, unexpected),
            Some(LanConsent::Remember)
        );
        for button in [IDCANCEL, IDNO, 0] {
            assert_eq!(consent(S_OK, button, 1, unexpected), None);
        }
        assert_eq!(consent(S_FALSE, IDOK, 1, unexpected), None);
    }

    #[test]
    fn failed_dialog_ignores_outputs_and_can_only_confirm_once() {
        assert_eq!(consent(E_FAIL, IDOK, 1, || false), None);
        assert_eq!(consent(E_FAIL, IDOK, 1, || true), Some(LanConsent::Once));
    }

    #[test]
    fn question_distinguishes_saved_config_from_pending_changes() {
        assert!(action_question(LanAction::Start).contains("已保存配置启动"));
        assert!(action_question(LanAction::Restart).contains("已保存配置重启"));
        assert!(action_question(LanAction::SaveAndApply).contains("保存并应用"));
    }

    #[test]
    fn summary_shows_socket_and_independent_access_flags_without_secrets() {
        let mut config = Config::default();
        config.listen.address = std::net::Ipv4Addr::UNSPECIFIED.into();
        config.listen.port = 4321;
        config
            .access
            .whitelist
            .push("192.0.2.0/24".parse().unwrap());
        let summary = risk_summary(&config);
        assert!(summary.contains("0.0.0.0:4321"));
        assert!(summary.contains("白名单：已启用"));
        assert!(summary.contains("客户端认证：未启用"));

        config.upstream.url = "https://synthetic.invalid/v1".into();
        config.keys.upstream_api_key = SecretString::new("synthetic-key");
        config.access.client_token = SecretString::new("synthetic-token");
        assert_eq!(risk_summary(&config), summary);

        config.listen.address = "2001:db8::1".parse().unwrap();
        config.access.whitelist.clear();
        config.access.client_token_enabled = true;
        let summary = risk_summary(&config);
        assert!(summary.contains("[2001:db8::1]:4321"));
        assert!(summary.contains("白名单：未启用"));
        assert!(summary.contains("客户端认证：已启用"));
        assert!(!summary.contains("synthetic"));
    }
}
