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

/// 保管庫の形式の番号。古い ginZO が読むと壊れる変更（項目の追加も含む：古い版は知らない項目を
/// 捨てて保存する）をしたら 1 つ上げ、その形式の見本を src/testdata/vault-v<番号>.json に足す。
/// 0 は番号を付ける前（0.4.1 まで）の形式
pub const VERSION: u64 = 1;

/// 新しい ginZO が作った保管庫（この版で開いたり上書きしたりしてはいけない）
#[derive(Debug)]
pub struct NewerVault;

impl std::fmt::Display for NewerVault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::t("Your data was saved by a newer version of ginZO. Please update ginZO to open it."))
    }
}

impl std::error::Error for NewerVault {}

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
    /// 形式の番号（VERSION）。無いファイルは 0
    #[serde(default)]
    version: u64,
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
    /// vault.json の中身を読む。この版より新しい形式なら NewerVault
    pub fn parse(json: &str) -> anyhow::Result<Self> {
        Self::check_version(json)?;
        let mut v: Self = serde_json::from_str(json)?;
        // 古い形式はここで今の形に直す（0 → 1 は番号が付いただけ）。次に保存するとき新しい番号になる
        v.version = VERSION;
        Ok(v)
    }

    /// 番号だけを見る（新しい形式は、ほかの項目を読めるとは限らないので先に調べる）。
    /// 壊れていて番号を読めないファイルは、ここでは問題にしない
    pub fn check_version(json: &str) -> Result<(), NewerVault> {
        #[derive(Deserialize)]
        struct Head {
            #[serde(default)]
            version: u64,
        }
        match serde_json::from_str::<Head>(json) {
            Ok(h) if h.version > VERSION => Err(NewerVault),
            _ => Ok(()),
        }
    }

    pub fn new(key_source: KeySource, pass: &str) -> anyhow::Result<(Self, Unlocked)> {
        let v = StoreCipher::new()?;
        let wrap = Wrap::for_source(key_source)?;
        let vault = Vault {
            version: VERSION,
            key_source,
            cipher: wrap.seal(&v, pass)?,
            wrap,
            accounts: Vec::new(),
            active: None,
            duress: None,
        };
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
            version: 0,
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

    fn oauth_session(token: &str) -> StoredSession {
        StoredSession::OAuth(
            serde_json::from_value(serde_json::json!({
                "client_id": "CLIENT",
                "user_id": "@bob:example.org",
                "device_id": "DEVICE2",
                "access_token": token,
                "refresh_token": "refresh-1"
            }))
            .unwrap(),
        )
    }

    /// テスト用の保管庫を作り直す: GINZO_FIXTURE=<ファイル> cargo test -- --ignored write_vault_fixture
    /// 形式を変えて VERSION を上げたときだけ使い、古い版のファイルは残しておくこと
    #[test]
    #[ignore]
    fn write_vault_fixture() {
        let (mut vault, u) = Vault::new(KeySource::Wrapped, "fixture-pass").unwrap();
        let a = AccountSecret { session: session("tok-1"), store_key: "STOREKEY-A".into() };
        let b = AccountSecret { session: oauth_session("tok-2"), store_key: "STOREKEY-B".into() };
        vault.put(&u, "accounts/a", "https://example.org", &a).unwrap();
        vault.put(&u, "accounts/b", "https://example.org", &b).unwrap();
        vault.set_revocation("accounts/b", Some("https://example.org/revoke".into()));
        vault.active = Some("accounts/b".into());
        vault.set_duress(&u, Some("fixture-duress")).unwrap();
        vault.set_duress_logout(&u, &[info("tok-1")]).unwrap();
        std::fs::write(std::env::var("GINZO_FIXTURE").unwrap(), serde_json::to_string(&vault).unwrap()).unwrap();
    }

    /// これまでに配った形式の保管庫が、今の版でも全部開けること
    #[test]
    fn opens_every_released_format() {
        for json in [include_str!("testdata/vault-v0.json"), include_str!("testdata/vault-v1.json")] {
            let vault = Vault::parse(json).unwrap();
            // 保存し直すと今の番号が付き、中身は変わらない
            let saved = serde_json::to_string(&vault).unwrap();
            assert_eq!(serde_json::from_str::<serde_json::Value>(&saved).unwrap()["version"], VERSION);
            for vault in [vault, Vault::parse(&saved).unwrap()] {
                let u = vault.unlock("fixture-pass").unwrap();
                assert_eq!(vault.active.as_deref(), Some("accounts/b"));
                assert_eq!(vault.accounts.len(), 2);
                assert!(vault.accounts[1].oauth);
                assert_eq!(vault.accounts[1].revocation_endpoint.as_deref(), Some("https://example.org/revoke"));

                let a = vault.secret(&u, "accounts/a").unwrap();
                assert_eq!(a.store_key, "STOREKEY-A");
                let StoredSession::Matrix(m) = &a.session else { panic!("not a password session") };
                assert_eq!(m.tokens.access_token, "tok-1");

                let b = vault.secret(&u, "accounts/b").unwrap();
                assert_eq!(b.store_key, "STOREKEY-B");
                let StoredSession::OAuth(o) = &b.session else { panic!("not an OAuth session") };
                assert_eq!(o.user.tokens.access_token, "tok-2");
                assert_eq!(o.user.tokens.refresh_token.as_deref(), Some("refresh-1"));

                assert!(vault.is_duress("fixture-duress"));
                assert_eq!(vault.duress_logout("fixture-duress")[0].access_token, "tok-1");
            }
        }
    }

    #[test]
    fn refuses_newer_format() {
        let newer = VERSION + 1;
        // ほかの項目の形が変わっていても「新しい版」と分かる
        let json = format!(r#"{{"version":{newer},"cipher":"changed"}}"#);
        assert!(Vault::parse(&json).err().unwrap().is::<NewerVault>());
        assert!(Vault::check_version(&json).is_err());
        // 壊れたファイルは「新しい版」とは言わない
        assert!(!Vault::parse("{broken").err().unwrap().is::<NewerVault>());
        assert!(Vault::check_version("{broken").is_ok());
    }
}
