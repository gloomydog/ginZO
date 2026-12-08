//! 複数アカウントの保管庫（vault.json）
//!
//! - 保管庫の鍵 V（StoreCipher）を、起動パスフレーズ（またはキーリングの鍵）で包んで保存する。
//!   パスフレーズを変えても V は変わらないので、中身を暗号化し直す必要は無い。
//! - アカウントごとに、セッション（アクセストークン等）とストアの鍵を V で暗号化して持つ。
//! - 偽パスフレーズ：D（StoreCipher）を偽パスフレーズで包んだものが照合用。
//!   D はランダムな鍵 K でも包んであり、K は V で暗号化してある。
//!   こうすると、通常の起動中でも（偽パスフレーズを知らずに）ログアウト用情報を最新に保てる。
//! - パスフレーズから鍵を作るのは Argon2id（メモリを大量に使うので GPU での総当たりに強い）。
//!   古い保管庫は PBKDF2（StoreCipher::export）なので、次に開いたときに包み直す。

use std::sync::Arc;

use anyhow::Context;
use matrix_sdk::authentication::{matrix::MatrixSession, oauth::OAuthSession};
use matrix_sdk_store_encryption::StoreCipher;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::secure::KeySource;

// Argon2id の強さ（64 MiB・3 回）。数百ミリ秒かかる（テストでは小さくする）
#[cfg(not(test))]
const ARGON2_M_KIB: u32 = 64 * 1024;
#[cfg(test)]
const ARGON2_M_KIB: u32 = 256;
const ARGON2_T: u32 = 3;
const ARGON2_P: u32 = 1;

/// StoreCipher をパスフレーズで包む方法
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub enum Wrap {
    /// 旧形式：StoreCipher::export（PBKDF2-SHA256 20 万回）
    #[default]
    Pbkdf2,
    /// キーリングのランダムな鍵（256 bit）。総当たりできないので KDF は要らない
    Raw,
    /// パスフレーズを Argon2id で鍵にする
    Argon2id { salt: Vec<u8>, m_kib: u32, t: u32, p: u32 },
}

impl Wrap {
    /// 新しく包むときの方法
    pub fn for_source(ks: KeySource) -> anyhow::Result<Self> {
        Ok(match ks {
            KeySource::Keyring => Wrap::Raw,
            _ => {
                let mut salt = vec![0u8; 32];
                getrandom::fill(&mut salt).map_err(|e| anyhow::anyhow!("random: {e}"))?;
                Wrap::Argon2id { salt, m_kib: ARGON2_M_KIB, t: ARGON2_T, p: ARGON2_P }
            }
        })
    }

    /// 今の基準より弱い包み方か
    pub fn outdated(&self, ks: KeySource) -> bool {
        match self {
            Wrap::Pbkdf2 => true,
            Wrap::Raw => ks != KeySource::Keyring,
            Wrap::Argon2id { m_kib, t, .. } => *m_kib < ARGON2_M_KIB || *t < ARGON2_T,
        }
    }

    fn argon2(pass: &str, salt: &[u8], m_kib: u32, t: u32, p: u32) -> anyhow::Result<Zeroizing<[u8; 32]>> {
        // ファイルを書き換えて巨大な値にされても、メモリを使い果たさないようにする
        if m_kib > 1024 * 1024 || t > 64 || p > 16 {
            anyhow::bail!("argon2: parameters out of range");
        }
        let params = argon2::Params::new(m_kib, t, p, Some(32)).map_err(|e| anyhow::anyhow!("argon2: {e}"))?;
        let a = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
        let mut key = Zeroizing::new([0u8; 32]);
        a.hash_password_into(pass.as_bytes(), salt, &mut key[..]).map_err(|e| anyhow::anyhow!("argon2: {e}"))?;
        Ok(key)
    }

    pub fn seal(&self, c: &StoreCipher, pass: &str) -> anyhow::Result<Vec<u8>> {
        Ok(match self {
            Wrap::Pbkdf2 => c.export(pass)?,
            Wrap::Raw => c.export_with_key(pass.as_bytes())?,
            Wrap::Argon2id { salt, m_kib, t, p } => c.export_with_key(&Self::argon2(pass, salt, *m_kib, *t, *p)?[..])?,
        })
    }

    pub fn open(&self, pass: &str, data: &[u8]) -> anyhow::Result<StoreCipher> {
        Ok(match self {
            Wrap::Pbkdf2 => StoreCipher::import(pass, data)?,
            Wrap::Raw => StoreCipher::import_with_key(pass.as_bytes(), data)?,
            Wrap::Argon2id { salt, m_kib, t, p } => {
                StoreCipher::import_with_key(&Self::argon2(pass, salt, *m_kib, *t, *p)?[..], data)?
            }
        })
    }
}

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
    /// by_pass の包み方
    #[serde(default)]
    wrap: Wrap,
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
    /// cipher の包み方
    #[serde(default)]
    wrap: Wrap,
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
        let wrap = Wrap::for_source(key_source)?;
        let vault =
            Vault { key_source, cipher: wrap.seal(&v, pass)?, wrap, accounts: Vec::new(), active: None, duress: None };
        Ok((vault, Unlocked { cipher: Arc::new(v) }))
    }

    /// パスフレーズが違えばエラー
    pub fn unlock(&self, pass: &str) -> anyhow::Result<Unlocked> {
        let v = self.wrap.open(pass, &self.cipher).map_err(|_| anyhow::anyhow!("Wrong passphrase"))?;
        Ok(Unlocked { cipher: Arc::new(v) })
    }

    /// 包むパスフレーズ（とその出どころ）を変える。中身はそのまま
    pub fn rewrap(&mut self, u: &Unlocked, key_source: KeySource, pass: &str) -> anyhow::Result<()> {
        let wrap = Wrap::for_source(key_source)?;
        self.cipher = wrap.seal(&u.cipher, pass)?;
        self.wrap = wrap;
        self.key_source = key_source;
        Ok(())
    }

    /// 古い（弱い）包み方なら、同じパスフレーズで包み直す。包み直したら true（保存が要る）
    pub fn upgrade_wrap(&mut self, u: &Unlocked, pass: &str) -> anyhow::Result<bool> {
        if !self.wrap.outdated(self.key_source) {
            return Ok(false);
        }
        self.rewrap(u, self.key_source, pass)?;
        Ok(true)
    }

    /// 偽パスフレーズが古い包み方のままか（偽パスフレーズを知らないと包み直せない）
    pub fn duress_outdated(&self) -> bool {
        self.duress.as_ref().is_some_and(|d| d.wrap.outdated(KeySource::Wrapped))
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
        self.duress.as_ref().is_some_and(|d| d.wrap.open(pass, &d.by_pass).is_ok())
    }

    pub fn set_duress(&mut self, u: &Unlocked, pass: Option<&str>) -> anyhow::Result<()> {
        let Some(pass) = pass else {
            self.duress = None;
            return Ok(());
        };
        let d = StoreCipher::new()?;
        let wrap = Wrap::for_source(KeySource::Wrapped)?;
        let mut k = Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut k[..]).map_err(|e| anyhow::anyhow!("random: {e}"))?;
        self.duress = Some(Duress {
            by_pass: wrap.seal(&d, pass)?,
            wrap,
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
        let Ok(dc) = d.wrap.open(pass, &d.by_pass) else { return Vec::new() };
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

    #[test]
    fn legacy_pbkdf2_vault_is_upgraded() {
        // 旧形式（wrap フィールドが無い = PBKDF2）の保管庫を作る
        let v = StoreCipher::new().unwrap();
        let mut vault = Vault {
            key_source: KeySource::Wrapped,
            cipher: v.export("pass").unwrap(),
            wrap: Wrap::Pbkdf2,
            accounts: Vec::new(),
            active: None,
            duress: None,
        };
        let mut json: serde_json::Value = serde_json::to_value(&vault).unwrap();
        json.as_object_mut().unwrap().remove("wrap");
        vault = serde_json::from_value(json).unwrap();
        assert_eq!(vault.wrap, Wrap::Pbkdf2);

        let u = vault.unlock("pass").unwrap();
        assert!(vault.upgrade_wrap(&u, "pass").unwrap());
        assert!(matches!(vault.wrap, Wrap::Argon2id { .. }));
        assert!(!vault.upgrade_wrap(&u, "pass").unwrap());
        let vault: Vault = serde_json::from_str(&serde_json::to_string(&vault).unwrap()).unwrap();
        assert!(vault.unlock("pass").is_ok());
        assert!(vault.unlock("wrong").is_err());
    }

    #[test]
    fn keyring_vault_uses_raw_key() {
        let (vault, _) = Vault::new(KeySource::Keyring, "0123456789abcdef").unwrap();
        assert_eq!(vault.wrap, Wrap::Raw);
        assert!(vault.unlock("0123456789abcdef").is_ok());
        assert!(vault.unlock("0123456789abcdee").is_err());
    }
}
