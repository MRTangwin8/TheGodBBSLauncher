//! 账号列表持久化：accounts.json，令牌字段用 Vault 加密。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use super::vault::Vault;
use super::{Account, AccountKind, Secret};
use crate::engine::{Error, Result};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountsFile {
    #[serde(default)]
    accounts: Vec<Account>,
    #[serde(default)]
    selected: Option<String>,
    /// 账号 id → 加密后的 Secret JSON
    #[serde(default)]
    secrets: HashMap<String, String>,
}

pub struct AccountStore {
    path: PathBuf,
    vault: Vault,
    data: AccountsFile,
    locks: HashMap<String, AccountLocks>,
}

// 等待皮肤下载时，启动游戏仍然可以刷新登录。
#[derive(Clone, Default)]
pub struct AccountLocks {
    pub refresh: Arc<Mutex<()>>,
    pub skin: Arc<Mutex<()>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountList {
    pub accounts: Vec<Account>,
    pub selected: Option<String>,
}

impl AccountStore {
    pub fn load(path: PathBuf, vault: Vault) -> Self {
        let data = crate::engine::fsutil::read_json(&path).unwrap_or_default();
        Self { path, vault, data, locks: HashMap::new() }
    }

    fn save_data(&self, data: &AccountsFile) -> Result<()> {
        crate::engine::fsutil::write_atomic(&self.path, serde_json::to_string_pretty(data)?)?;
        Ok(())
    }

    pub fn list(&self) -> AccountList {
        AccountList { accounts: self.data.accounts.clone(), selected: self.data.selected.clone() }
    }

    pub fn selected(&self) -> Option<&Account> {
        let id = self.data.selected.as_ref()?;
        self.get(id)
    }

    pub fn get(&self, id: &str) -> Option<&Account> {
        self.data.accounts.iter().find(|a| a.id == id)
    }

    pub fn microsoft_locks(&mut self, id: &str) -> Result<AccountLocks> {
        if !self.get(id).is_some_and(|a| a.kind == AccountKind::Microsoft) {
            return Err(Error::coded("auth.msRequired", &[], "请选择已登录的微软账号"));
        }
        Ok(self.locks.entry(id.to_owned()).or_default().clone())
    }

    // 网络请求期间可能已经切换、删除或重新登录，不能用 upsert 覆盖用户的选择。
    pub fn update_session(&mut self, id: &str, name: &str, uuid: &str, secret: &Secret) -> Result<()> {
        let account = self.data.accounts.iter_mut().find(|a| a.id == id)
            .ok_or_else(|| Error::coded("auth.msLost", &[], "正版登录信息丢失，请重新登录"))?;
        let sealed = self.vault.encrypt(&serde_json::to_string(secret)?)?;
        account.name = name.to_owned();
        account.uuid = uuid.to_owned();
        self.data.secrets.insert(id.to_owned(), sealed);
        // 刷新后旧的 refresh token 可能已经作废，写盘失败时也要在内存里留住新令牌。
        self.save_data(&self.data)
    }

    /// 新增或更新（同类型、同 UUID、同服务器视为同一个账号），并设为当前账号
    pub fn upsert(&mut self, mut account: Account, secret: Option<&Secret>) -> Result<Account> {
        // 先加密：失败时账号列表保持原样
        let sealed = secret.map(|s| serde_json::to_string(s).map_err(Error::from).and_then(|j| self.vault.encrypt(&j))).transpose()?;
        let mut next = self.data.clone();
        if let Some(existing) = next
            .accounts
            .iter_mut()
            .find(|a| a.kind == account.kind && a.uuid == account.uuid && a.server == account.server)
        {
            account.id = existing.id.clone();
            *existing = account.clone();
        } else {
            next.accounts.push(account.clone());
        }
        if let Some(blob) = sealed {
            next.secrets.insert(account.id.clone(), blob);
        }
        next.selected = Some(account.id.clone());
        self.save_data(&next)?;
        self.data = next;
        Ok(account)
    }

    pub fn remove(&mut self, id: &str) -> Result<()> {
        let mut next = self.data.clone();
        next.accounts.retain(|a| a.id != id);
        next.secrets.remove(id);
        if next.selected.as_deref() == Some(id) {
            next.selected = next.accounts.first().map(|a| a.id.clone());
        }
        self.save_data(&next)?;
        self.data = next;
        self.locks.remove(id);
        Ok(())
    }

    /// 离线账号改名。UUID 不变，单人存档里的背包、位置都还认得；离线服务器按名字算 UUID，会当成新玩家
    pub fn rename_offline(&mut self, id: &str, name: &str) -> Result<Account> {
        let mut next = self.data.clone();
        let account = next
            .accounts
            .iter_mut()
            .find(|a| a.id == id && a.kind == AccountKind::Offline)
            .ok_or_else(|| Error::Other("找不到这个离线账号".into()))?;
        account.name = name.to_string();
        let account = account.clone();
        self.save_data(&next)?;
        self.data = next;
        Ok(account)
    }

    pub fn select(&mut self, id: &str) -> Result<()> {
        if !self.data.accounts.iter().any(|a| a.id == id) {
            return Err(Error::Other("账号不存在".into()));
        }
        let mut next = self.data.clone();
        next.selected = Some(id.to_string());
        self.save_data(&next)?;
        self.data = next;
        Ok(())
    }

    pub fn secret(&self, id: &str) -> Result<Option<Secret>> {
        match self.data.secrets.get(id) {
            Some(blob) => Ok(Some(serde_json::from_str(&self.vault.decrypt(blob)?)?)),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acc(name: &str, uuid: &str) -> Account {
        Account { id: uuid::Uuid::new_v4().to_string(), kind: AccountKind::Microsoft, name: name.into(), uuid: uuid.into(), server: None, server_name: None }
    }

    #[test]
    fn skin_changes_require_an_existing_microsoft_account() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = AccountStore::load(dir.path().join("accounts.json"), Vault::from_key(&[1; 32]));
        for kind in [AccountKind::Offline, AccountKind::Yggdrasil] {
            let a = store.upsert(Account { kind, ..acc("Player", "uuid") }, None).unwrap();
            assert!(matches!(store.microsoft_locks(&a.id), Err(Error::Coded { key: "auth.msRequired", .. })));
        }
        assert!(store.microsoft_locks("missing").is_err());
    }

    #[test]
    fn refreshed_profile_persists_uuid_without_reselecting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.json");
        let mut s = AccountStore::load(path.clone(), Vault::from_key(&[1; 32]));
        let a = s.upsert(Account { kind: AccountKind::Yggdrasil, ..acc("A", "u1") }, None).unwrap();
        let b = s.upsert(acc("B", "u2"), None).unwrap();
        let secret = Secret { expires_at: 123, ..Default::default() };
        s.update_session(&a.id, "C", "u3", &secret).unwrap();
        let saved = AccountStore::load(path, Vault::from_key(&[1; 32]));
        let updated = saved.get(&a.id).unwrap();
        assert_eq!((&*updated.name, &*updated.uuid), ("C", "u3"));
        assert_eq!(saved.secret(&a.id).unwrap().unwrap().expires_at, 123);
        assert_eq!(saved.selected().unwrap().id, b.id);
    }

    #[test]
    fn persists_and_encrypts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let secret = Secret { access_token: "tok-123".into(), ..Default::default() };
        let mut s = AccountStore::load(path.clone(), Vault::from_key(&[1; 32]));
        let a = s.upsert(acc("Alex", "u1"), Some(&secret)).unwrap();
        // 同一个人重新登录：更新而不是新增
        let renamed = s.upsert(acc("Alex2", "u1"), None).unwrap();
        assert_eq!(renamed.id, a.id);
        assert_eq!(s.list().accounts.len(), 1);

        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("tok-123"), "令牌不能明文落盘");

        let s2 = AccountStore::load(path, Vault::from_key(&[1; 32]));
        assert_eq!(s2.selected().unwrap().name, "Alex2");
        assert_eq!(s2.secret(&a.id).unwrap().unwrap().access_token, "tok-123");
    }

    #[test]
    fn renames_offline_accounts_only_and_keeps_uuid() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.json");
        let mut s = AccountStore::load(path.clone(), Vault::from_key(&[1; 32]));
        let ms = s.upsert(acc("Alex", "u1"), None).unwrap();
        let off = s.upsert(Account { kind: AccountKind::Offline, ..acc("Steve", "u2") }, None).unwrap();
        let r = s.rename_offline(&off.id, "Herobrine").unwrap();
        assert_eq!((r.name.as_str(), r.uuid.as_str(), r.id.as_str()), ("Herobrine", "u2", off.id.as_str()));
        assert!(s.rename_offline(&ms.id, "X_Y_Z").is_err(), "正版账号的名字不能在启动器里改");
        let reloaded = AccountStore::load(path, Vault::from_key(&[1; 32]));
        assert_eq!(reloaded.list().accounts.iter().find(|a| a.id == off.id).unwrap().name, "Herobrine");
    }

    #[test]
    fn removing_selected_picks_another() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = AccountStore::load(dir.path().join("a.json"), Vault::from_key(&[1; 32]));
        let a = s.upsert(acc("A", "u1"), None).unwrap();
        let b = s.upsert(acc("B", "u2"), None).unwrap();
        s.remove(&b.id).unwrap();
        assert_eq!(s.list().selected.as_deref(), Some(a.id.as_str()));
    }

    #[test]
    fn failed_account_writes_leave_memory_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let mut s = AccountStore::load(path, Vault::from_key(&[1; 32]));
        let a = s.upsert(acc("A", "u1"), None).unwrap();
        let b = s.upsert(acc("B", "u2"), None).unwrap();
        s.path = dir.path().to_path_buf();
        assert!(s.select(&a.id).is_err());
        assert_eq!(s.list().selected.as_deref(), Some(b.id.as_str()));
        assert!(s.remove(&a.id).is_err());
        assert!(s.get(&a.id).is_some());
    }
}
