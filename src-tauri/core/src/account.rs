//! 账户管理（1.3.2 account/get_status / login_offline / logout）。
//!
//! - accountId 为 36 位 UUID 不透明句柄，只来自 account/login_offline 或 account/get_status；
//! - 账户上下文持久化在 <config>/account.json，重启后仍有效；
//! - 不返回任何令牌（一代未接入正版登录，无令牌可返回、无令牌可销毁）；
//! - get_status / logout 无入参、无业务前置条件，不产生业务错误。

use crate::error::{ApiError, ErrorCode};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use uuid::Uuid;

/// 账户上下文文件名（<config>/account.json）。
pub const ACCOUNT_FILE: &str = "account.json";

/// account/get_status 出参（1.3.2）：不返回任何令牌。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatusOut {
    /// offline | microsoft（一代只有 offline）。
    pub mode: String,
    pub player_name: String,
    pub account_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountRecord {
    mode: String,
    player_name: String,
    account_id: String,
}

/// 账户服务：离线账户登录、状态查询、登出。
pub struct AccountService {
    config_dir: PathBuf,
    current: Mutex<Option<AccountRecord>>,
}

impl AccountService {
    pub fn load(config_dir: PathBuf) -> Self {
        let record = fs::read_to_string(config_dir.join(ACCOUNT_FILE))
            .ok()
            .and_then(|t| serde_json::from_str::<AccountRecord>(&t).ok());
        Self {
            config_dir,
            current: Mutex::new(record),
        }
    }

    /// account/login_offline(playerName) → { accountId }。
    ///
    /// playerName：3~16 字符，只允许字母、数字与下划线，首字符必须是字母；
    /// 同名重复只在本机生成不同 accountId，不联网校验。
    pub fn login_offline(&self, player_name: &str) -> Result<String, ApiError> {
        validate_player_name(player_name)?;
        let account_id = Uuid::new_v4().to_string();
        let rec = AccountRecord {
            mode: "offline".to_string(),
            player_name: player_name.to_string(),
            account_id: account_id.clone(),
        };
        // 先写盘再更新内存，写盘失败不留半截上下文。
        fs::create_dir_all(&self.config_dir).map_err(|e| {
            ApiError::new(ErrorCode::DiskFull, format!("账户目录创建失败：{e}"))
        })?;
        let text = serde_json::to_string_pretty(&rec).map_err(|e| {
            ApiError::new(ErrorCode::DiskFull, format!("账户序列化失败：{e}"))
        })?;
        fs::write(self.config_dir.join(ACCOUNT_FILE), text).map_err(|e| {
            ApiError::new(ErrorCode::DiskFull, format!("账户写盘失败：{e}"))
        })?;
        if let Ok(mut guard) = self.current.lock() {
            *guard = Some(rec);
        }
        Ok(account_id)
    }

    /// account/get_status → { mode, playerName, accountId }；
    /// 未登录时 mode=offline、playerName 与 accountId 均为空串。错误：无。
    pub fn get_status(&self) -> AccountStatusOut {
        let guard = match self.current.lock() {
            Ok(g) => g,
            Err(_) => {
                return AccountStatusOut {
                    mode: "offline".to_string(),
                    player_name: String::new(),
                    account_id: String::new(),
                }
            }
        };
        match guard.as_ref() {
            Some(r) => AccountStatusOut {
                mode: r.mode.clone(),
                player_name: r.player_name.clone(),
                account_id: r.account_id.clone(),
            },
            None => AccountStatusOut {
                mode: "offline".to_string(),
                player_name: String::new(),
                account_id: String::new(),
            },
        }
    }

    /// account/logout → 清空账户上下文（不删实例/世界/资源/配置，不改动句柄，不影响运行中进程）。
    /// 错误：无。
    pub fn logout(&self) {
        if let Ok(mut guard) = self.current.lock() {
            *guard = None;
        }
        let _ = fs::remove_file(self.config_dir.join(ACCOUNT_FILE));
    }
}

/// playerName 校验：3~16 字符，只允许大小写字母、数字与下划线，首字符必须是字母。
pub fn validate_player_name(player_name: &str) -> Result<(), ApiError> {
    let chars: Vec<char> = player_name.chars().collect();
    if chars.len() < 3 || chars.len() > 16 {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            "playerName 长度需为 3~16 个字符",
        ));
    }
    if !chars[0].is_ascii_alphabetic() {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            "playerName 首字符必须是字母",
        ));
    }
    if !chars
        .iter()
        .all(|c| c.is_ascii_alphanumeric() || *c == '_')
    {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            "playerName 只允许大小写字母、数字与下划线",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn status_is_empty_offline_before_login() {
        let d = TestDir::new("acct-empty");
        let svc = AccountService::load(d.path().to_path_buf());
        let st = svc.get_status();
        assert_eq!(st.mode, "offline");
        assert_eq!(st.player_name, "");
        assert_eq!(st.account_id, "");
    }

    #[test]
    fn login_offline_issues_uuid_and_status_reflects_it() {
        let d = TestDir::new("acct-login");
        let svc = AccountService::load(d.path().to_path_buf());
        let id = svc.login_offline("Steve_01").unwrap();
        assert_eq!(id.len(), 36);
        assert!(Uuid::parse_str(&id).is_ok());
        let st = svc.get_status();
        assert_eq!(st.mode, "offline");
        assert_eq!(st.player_name, "Steve_01");
        assert_eq!(st.account_id, id);
    }

    #[test]
    fn same_name_gets_different_account_id() {
        let d = TestDir::new("acct-dup");
        let svc = AccountService::load(d.path().to_path_buf());
        let a = svc.login_offline("Alex").unwrap();
        let b = svc.login_offline("Alex").unwrap();
        assert_ne!(a, b, "同名重复应生成不同 accountId");
    }

    #[test]
    fn invalid_player_names_are_rejected() {
        let d = TestDir::new("acct-bad");
        let svc = AccountService::load(d.path().to_path_buf());
        for bad in ["", "ab", "1abc", "_abc", "a b", "玩家名", "a".repeat(17).as_str(), "abc-def"] {
            assert_eq!(
                svc.login_offline(bad).unwrap_err().code,
                ErrorCode::InvalidArgument,
                "应拒绝非法 playerName：{bad:?}"
            );
        }
        // 边界：3 字符与 16 字符合法
        assert!(svc.login_offline("abc").is_ok());
        assert!(svc.login_offline(&"a".repeat(16)).is_ok());
    }

    #[test]
    fn status_persists_across_restart_and_logout_clears_it() {
        let d = TestDir::new("acct-persist");
        let id = {
            let svc = AccountService::load(d.path().to_path_buf());
            svc.login_offline("PersistUser").unwrap()
        };
        // 重启：重新 load 配置目录
        let svc2 = AccountService::load(d.path().to_path_buf());
        let st = svc2.get_status();
        assert_eq!(st.player_name, "PersistUser");
        assert_eq!(st.account_id, id);

        svc2.logout();
        let st = svc2.get_status();
        assert_eq!(st.mode, "offline");
        assert_eq!(st.player_name, "");
        assert_eq!(st.account_id, "");
        // 登出后重启仍为未登录
        let svc3 = AccountService::load(d.path().to_path_buf());
        assert_eq!(svc3.get_status().account_id, "");
    }
}
