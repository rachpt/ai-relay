//! 手动非回环操作：在停止原代理或写配置前校验授权，不改变无人值守的启动路径。
use std::path::Path;

use super::super::types::{LanAction, LanConsent};
use super::{Config, Session, lan_consent, same_directory};

impl Session {
    fn lan_directory(&self, requested: &Path) -> Result<&Path, String> {
        self.selection
            .as_ref()
            .filter(|s| self.valid && same_directory(&s.directory, requested))
            .map(|s| s.directory.as_path())
            .ok_or_else(|| "配置目录已改变或未成功加载；请重新加载后确认风险。".into())
    }

    pub(in crate::app::controller) fn check_lan_request(
        &mut self,
        directory: &Path,
        config: &Config,
        action: LanAction,
        consent: LanConsent,
    ) -> Result<(), String> {
        self.lan_directory(directory)?;
        if config.listen.address.is_loopback() {
            return Err("回环监听不使用局域网授权。".into());
        }
        if action != LanAction::SaveAndApply {
            self.check_baseline()?;
            if self.saved.as_ref() != Some(config) {
                return Err("已保存配置已改变；风险确认失效，不使用草稿启动。".into());
            }
        }
        // 初始化日志也可能触发清理。先核对，再停服或初始化；实际启动前还会复核。
        if consent == LanConsent::Reuse {
            self.check_remembered(config)?;
        }
        Ok(())
    }

    pub(super) fn check_remembered(&mut self, config: &Config) -> Result<(), String> {
        if !self.lan_remembered
            || !self
                .saved
                .as_ref()
                .is_some_and(|saved| lan_consent::same_scope(saved, config))
        {
            return Err("未记住此配置，请重新确认非回环监听风险。".into());
        }
        self.lan_remembered = self
            .selection
            .as_ref()
            .is_some_and(|s| lan_consent::remembered(&s.directory, config));
        if !self.lan_remembered {
            return Err("非回环监听风险确认已失效，请再次操作并确认。".into());
        }
        Ok(())
    }

    pub(super) fn remember_lan(&mut self, config: &Config) -> &'static str {
        // 首次保存可能选择了另一数据目录，只绑定提交并实际监听成功的结果。
        self.lan_remembered = self
            .selection
            .as_ref()
            .is_some_and(|s| lan_consent::remember(&s.directory, config).is_ok());
        if self.lan_remembered {
            "已记住此配置的手动监听确认。"
        } else {
            "未能记住风险确认，请检查数据目录权限及 lan-consent.dat。"
        }
    }

    pub(in crate::app::controller) fn forget_lan(
        &mut self,
        directory: &Path,
    ) -> Result<String, String> {
        let directory = self.lan_directory(directory)?;
        let config = self
            .saved
            .as_ref()
            .filter(|_| self.lan_remembered)
            .ok_or("当前配置没有已记住的风险确认。")?;
        if lan_consent::forget(directory, config).is_err() {
            self.lan_remembered = lan_consent::remembered(directory, config);
            return Err("恢复风险提示失败，请检查数据目录权限及 lan-consent.dat。".into());
        }
        self.lan_remembered = false;
        Ok("已恢复非回环监听风险提示，不影响当前代理和未保存的设置。".into())
    }
}
