//! 複数アカウントの保管庫（vault.json）
//!
//! - 保管庫の鍵 V（StoreCipher）を、起動パスフレーズ（またはキーリングの鍵）で包んで保存する。
//!   パスフレーズを変えても V は変わらないので、中身を暗号化し直す必要は無い。
//! - アカウントごとに、セッション（アクセストークン等）とストアの鍵を V で暗号化して持つ。
//! - 偽パスフレーズ：D（StoreCipher）を偽パスフレーズで包んだものが照合用。
//!   D はランダムな鍵 K でも包んであり、K は V で暗号化してある。
//!   こうすると、通常の起動中でも（偽パスフレーズを知らずに）ログアウト用情報を最新に保てる。

use std::sync::Arc;

use anyhow::Context;
use matrix_sdk::authentication::{matrix::MatrixSession, oauth::OAuthSession};
use matrix_sdk_store_encryption::StoreCipher;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::secure::KeySource;

/// 保存するセッション
#[derive(Serialize, Deserialize, Clone)]
pub enum StoredSession {
    /// パスワードでログイン（従来の API）
    Matrix(MatrixSession),
    /// OAuth 2.0 / OIDC でログイン（トークンは更新される）
    OAuth(OAuthSession),
}

impl StoredSession {
    pub fn user_id(&self) -> String {
        match self {
            StoredSession::Matrix(s) => s.meta.user_id.to_string(),
            StoredSession::OAuth(s) => s.user.meta.user_id.to_string(),
        }
    }
}

/// アカウントの秘密情報（V で暗号化して保存）
#[derive(Serialize, Deserialize)]
pub struct AccountSecret {
    pub session: StoredSession,
    pub store_key: String,
}

impl Drop for AccountSecret {
    fn drop(&mut self) {
        self.store_key.zeroize();
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct AccountEntry {
    /// ストアのディレクトリ名（data_dir からの相対パス）
    pub dir: String,
    pub user_id: String,
    pub homeserver: String,
    #[serde(default)]
    pub oauth: bool,
    /// OAuth のとき：トークン失効のエンドポイント
    #[serde(default)]
    pub revocation_endpoint: Option<String>,
    secret: Vec<u8>,
}

/// 偽パスフレーズが使われたときに、サーバー側でセッションを終わらせるための情報
#[derive(Serialize, Deserialize, Clone)]
pub struct LogoutInfo {
    pub homeserver: String,
    pub access_token: String,
    /// OAuth のとき：リフレッシュトークンを失効させる
    #[serde(default)]
    pub revoke: Option<Revoke>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Revoke {
    pub endpoint: String,
    pub client_id: String,
    pub refresh_token: String,
}

impl Drop for LogoutInfo {
    fn drop(&mut self) {
        self.access_token.zeroize();
        if let Some(r) = self.revoke.as_mut() {
            r.refresh_token.zeroize();
        }
    }
}

#[derive(Serialize, Deserialize, Default)]
struct Duress {
    /// D を偽パスフレーズで包んだもの（照合にも使う）
    by_pass: Vec<u8>,
    /// D をランダムな鍵 K で包んだもの
    by_k: Vec<u8>,
    /// K を V で暗号化したもの
    k: Vec<u8>,
    /// D で暗号化した Vec<LogoutInfo>
    #[serde(default)]
    logout: Option<Vec<u8>>,
}

#[derive(Serialize, Deserialize)]
pub struct Vault {
    pub key_source: KeySource,
    /// V をパスフレーズで包んだもの
    cipher: Vec<u8>,
    pub accounts: Vec<AccountEntry>,
    /// 最後に使ったアカウント
    #[serde(default)]
    pub active: Option<String>,
    #[serde(default)]
    duress: Option<Duress>,
}

/// 開いた保管庫（V を持つ）
#[derive(Clone)]
pub struct Unlocked {
    pub cipher: Arc<StoreCipher>,
}

impl Vault {
    pub fn new(key_source: KeySource, pass: &str) -> anyhow::Result<(Self, Unlocked)> {
        let v = StoreCipher::new()?;
        let vault =
            Vault { key_source, cipher: v.export(pass)?, accounts: Vec::new(), active: None, duress: None };
        Ok((vault, Unlocked { cipher: Arc::new(v) }))
    }

    /// パスフレーズが違えばエラー
    pub fn unlock(&self, pass: &str) -> anyhow::Result<Unlocked> {
        let v = StoreCipher::import(pass, &self.cipher).map_err(|_| anyhow::anyhow!("Wrong passphrase"))?;
        Ok(Unlocked { cipher: Arc::new(v) })
    }

    /// 包むパスフレーズ（とその出どころ）を変える。中身はそのまま
    pub fn rewrap(&mut self, u: &Unlocked, key_source: KeySource, pass: &str) -> anyhow::Result<()> {
        self.cipher = u.cipher.export(pass)?;
        self.key_source = key_source;
        Ok(())
    }

    pub fn secret(&self, u: &Unlocked, dir: &str) -> anyhow::Result<AccountSecret> {
        let e = self.accounts.iter().find(|a| a.dir == dir).context("unknown account")?;
        Ok(u.cipher.decrypt_value(&e.secret)?)
    }

    /// アカウントを追加する（同じユーザーがあれば置き換える）。置き換えた古いエントリを返す
    pub fn put(
        &mut self,
        u: &Unlocked,
        dir: &str,
        homeserver: &str,
        secret: &AccountSecret,
    ) -> anyhow::Result<Option<AccountEntry>> {
        let user_id = secret.session.user_id();
        let entry = AccountEntry {
            dir: dir.to_owned(),
            user_id: user_id.clone(),
            homeserver: homeserver.to_owned(),
            oauth: matches!(secret.session, StoredSession::OAuth(_)),
            revocation_endpoint: None,
            secret: u.cipher.encrypt_value(secret)?,
        };
        let old = self.accounts.iter().position(|a| a.user_id == user_id || a.dir == dir).map(|i| self.accounts.remove(i));
        self.accounts.push(entry);
        Ok(old)
    }

    /// トークンが更新されたときなどに、セッションだけ書き換える
    pub fn update_session(&mut self, u: &Unlocked, dir: &str, session: StoredSession) -> anyhow::Result<()> {
        let mut s = self.secret(u, dir)?;
        s.session = session;
        let e = self.accounts.iter_mut().find(|a| a.dir == dir).context("unknown account")?;
        e.secret = u.cipher.encrypt_value(&s)?;
        Ok(())
    }

    pub fn set_revocation(&mut self, dir: &str, endpoint: Option<String>) {
        if let Some(e) = self.accounts.iter_mut().find(|a| a.dir == dir) {
            e.revocation_endpoint = endpoint;
        }
    }

    pub fn remove(&mut self, dir: &str) -> Option<AccountEntry> {
        let i = self.accounts.iter().position(|a| a.dir == dir)?;
        if self.active.as_deref() == Some(dir) {
            self.active = None;
        }
        Some(self.accounts.remove(i))
    }

    // ---- 偽パスフレーズ ----

    pub fn has_duress(&self) -> bool {
        self.duress.is_some()
    }

    pub fn is_duress(&self, pass: &str) -> bool {
        self.duress.as_ref().is_some_and(|d| StoreCipher::import(pass, &d.by_pass).is_ok())
    }

    pub fn set_duress(&mut self, u: &Unlocked, pass: Option<&str>) -> anyhow::Result<()> {
        let Some(pass) = pass else {
            self.duress = None;
            return Ok(());
        };
        let d = StoreCipher::new()?;
        let mut k = Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut k[..]).map_err(|e| anyhow::anyhow!("random: {e}"))?;
        self.duress = Some(Duress {
            by_pass: d.export(pass)?,
            by_k: d.export_with_key(&k[..])?,
            k: u.cipher.encrypt_value(&k.to_vec())?,
            logout: None,
        });
        Ok(())
    }

    /// 偽パスフレーズ用のログアウト情報を最新にする（通常の起動中に呼ぶ）
    pub fn set_duress_logout(&mut self, u: &Unlocked, infos: &[LogoutInfo]) -> anyhow::Result<()> {
        let Some(d) = self.duress.as_mut() else { return Ok(()) };
        let k: Zeroizing<Vec<u8>> = Zeroizing::new(u.cipher.decrypt_value(&d.k)?);
        let dc = StoreCipher::import_with_key(&k, &d.by_k)?;
        d.logout = Some(dc.encrypt_value(&infos.to_vec())?);
        Ok(())
    }

    /// 偽パスフレーズのとき、ログアウト情報を取り出す
    pub fn duress_logout(&self, pass: &str) -> Vec<LogoutInfo> {
        let Some(d) = &self.duress else { return Vec::new() };
        let Ok(dc) = StoreCipher::import(pass, &d.by_pass) else { return Vec::new() };
        d.logout.as_ref().and_then(|l| dc.decrypt_value(l).ok()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(token: &str) -> StoredSession {
        StoredSession::Matrix(
            serde_json::from_value(serde_json::json!({
                "user_id": "@alice:example.org",
                "device_id": "DEVICE",
                "access_token": token
            }))
            .unwrap(),
        )
    }

    fn info(token: &str) -> LogoutInfo {
        LogoutInfo { homeserver: "https://example.org".into(), access_token: token.into(), revoke: None }
    }

    #[test]
    fn accounts_rewrap_and_duress() {
        let (mut vault, u) = Vault::new(KeySource::Wrapped, "real-pass").unwrap();
        let secret = AccountSecret { session: session("tok-1"), store_key: "STOREKEY".into() };
        vault.put(&u, "accounts/a", "https://example.org", &secret).unwrap();
        vault.set_duress(&u, Some("duress-pass")).unwrap();
        vault.set_duress_logout(&u, &[info("tok-1")]).unwrap();

        // パスフレーズを変えても中身と偽パスフレーズの情報はそのまま使える
        vault.rewrap(&u, KeySource::Wrapped, "new-pass").unwrap();
        let json = serde_json::to_string(&vault).unwrap();
        assert!(!json.contains("tok-1") && !json.contains("STOREKEY"));
        let vault: Vault = serde_json::from_str(&json).unwrap();
        assert!(vault.unlock("real-pass").is_err());
        let mut vault = vault;
        let u = vault.unlock("new-pass").unwrap();
        assert_eq!(vault.secret(&u, "accounts/a").unwrap().store_key, "STOREKEY");

        // 通常起動中にトークンが変わっても、偽パスフレーズ用の情報を更新できる
        vault.update_session(&u, "accounts/a", session("tok-2")).unwrap();
        vault.set_duress_logout(&u, &[info("tok-2")]).unwrap();
        assert!(vault.is_duress("duress-pass"));
        assert!(!vault.is_duress("new-pass"));
        assert!(vault.unlock("duress-pass").is_err());
        assert_eq!(vault.duress_logout("duress-pass")[0].access_token, "tok-2");
        assert!(vault.duress_logout("wrong").is_empty());
    }
}
