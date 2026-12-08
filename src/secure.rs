//! セキュリティ関連の処理：鍵の保管、セッションの暗号化、画像メタデータ除去、ファイル種別判定。

use std::path::Path;

use bytes::Bytes;
use img_parts::{ImageEXIF, jpeg::Jpeg, png::Png, webp::WebP};
use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk_store_encryption::StoreCipher;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

const KEYRING_SERVICE: &str = "ginzo";
/// 改名前（matrix-gui）のキーリングのサービス名。見つかれば新しい名前へ移す
const OLD_KEYRING_SERVICE: &str = "matrix-gui";
const KEYRING_USER: &str = "store-passphrase";

// ---------------------------------------------------------------------------
// OS キーリング（Secret Service: gnome-keyring / KWallet など）
// ---------------------------------------------------------------------------

/// キーリングが使えるかを、テスト用エントリの書き込み・読み出しで確かめる
pub fn keyring_available() -> bool {
    let probe = || -> keyring::Result<bool> {
        let e = keyring::Entry::new(KEYRING_SERVICE, "probe")?;
        e.set_password("ok")?;
        let ok = e.get_password()? == "ok";
        let _ = e.delete_credential();
        Ok(ok)
    };
    probe().unwrap_or(false)
}

pub fn keyring_get() -> anyhow::Result<Zeroizing<String>> {
    let e = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)?;
    match e.get_password() {
        Ok(p) => Ok(Zeroizing::new(p)),
        Err(keyring::Error::NoEntry) => {
            let old = keyring::Entry::new(OLD_KEYRING_SERVICE, KEYRING_USER)?;
            let p = Zeroizing::new(old.get_password()?);
            e.set_password(&p)?;
            let _ = old.delete_credential();
            Ok(p)
        }
        Err(err) => Err(err.into()),
    }
}

pub fn keyring_set(pass: &str) -> anyhow::Result<()> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)?.set_password(pass)?;
    Ok(())
}

pub fn keyring_delete() {
    for service in [KEYRING_SERVICE, OLD_KEYRING_SERVICE] {
        if let Ok(e) = keyring::Entry::new(service, KEYRING_USER) {
            let _ = e.delete_credential();
        }
    }
}

/// キーリングに入れるランダムなパスフレーズ（256 bit）
pub fn random_passphrase() -> anyhow::Result<Zeroizing<String>> {
    let mut buf = Zeroizing::new([0u8; 32]);
    getrandom::fill(buf.as_mut()).map_err(|e| anyhow::anyhow!("getrandom: {e}"))?;
    let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
    Ok(Zeroizing::new(hex))
}

/// lo..hi ミリ秒の一様乱数（送信タイミングをぼかす用）
pub fn random_ms(lo: u64, hi: u64) -> u64 {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    lo + u64::from_le_bytes(b) % (hi - lo).max(1)
}

// ---------------------------------------------------------------------------
// アカウント情報ファイル（アクセストークンは暗号化して保存）
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
pub enum KeySource {
    /// 鍵は OS キーリングにある
    Keyring,
    /// 起動時にユーザーが入力するパスフレーズ自体がストアの鍵（旧形式）
    UserPassphrase,
    /// ストアの鍵はランダム。それを起動時のパスフレーズで包んで保存している
    Wrapped,
}

#[derive(Serialize, Deserialize)]
pub struct Account {
    pub homeserver: String,
    pub user_id: String,
    pub key_source: KeySource,
    /// パスフレーズで保護された StoreCipher
    cipher: Vec<u8>,
    /// StoreCipher で暗号化した MatrixSession
    session: Vec<u8>,
    /// Wrapped のとき：StoreCipher で暗号化したストアの鍵
    #[serde(default)]
    wrapped_key: Option<Vec<u8>>,
    /// 偽パスフレーズの照合用データ（中身は空の StoreCipher）
    #[serde(default)]
    duress: Option<Vec<u8>>,
    /// 偽パスフレーズで暗号化した、サーバーからこの端末をログアウトするための情報
    #[serde(default)]
    duress_logout: Option<Vec<u8>>,
}

/// 偽パスフレーズのときにサーバー側でログアウトするための情報
#[derive(Serialize, Deserialize)]
pub struct LogoutInfo {
    pub homeserver: String,
    pub access_token: String,
}

impl Drop for LogoutInfo {
    fn drop(&mut self) {
        self.access_token.zeroize();
    }
}

pub struct Opened {
    pub session: MatrixSession,
    /// sqlite ストアを開く鍵
    pub store_key: Zeroizing<String>,
}

impl Account {
    /// `pass` はこのファイルを開くパスフレーズ（キーリングの鍵か、ユーザーのパスフレーズ）。
    /// Wrapped 以外では `store_key` と同じでなければならない
    #[cfg(test)]
    pub fn seal(
        homeserver: &str,
        session: &MatrixSession,
        key_source: KeySource,
        pass: &str,
        store_key: &str,
    ) -> anyhow::Result<Self> {
        if key_source != KeySource::Wrapped && pass != store_key {
            anyhow::bail!("internal error: key mismatch");
        }
        let cipher = StoreCipher::new()?;
        let wrapped_key = match key_source {
            KeySource::Wrapped => Some(cipher.encrypt_value(&store_key)?),
            _ => None,
        };
        Ok(Self {
            homeserver: homeserver.to_owned(),
            user_id: session.meta.user_id.to_string(),
            key_source,
            session: cipher.encrypt_value(session)?,
            cipher: cipher.export(pass)?,
            wrapped_key,
            duress: None,
            duress_logout: None,
        })
    }

    /// パスフレーズが違えばここでエラーになる
    pub fn open(&self, pass: &str) -> anyhow::Result<Opened> {
        let cipher = StoreCipher::import(pass, &self.cipher)
            .map_err(|_| anyhow::anyhow!("Wrong passphrase"))?;
        let session = cipher.decrypt_value(&self.session)?;
        let store_key = match &self.wrapped_key {
            Some(w) => Zeroizing::new(cipher.decrypt_value::<String>(w)?),
            None => Zeroizing::new(pass.to_owned()),
        };
        Ok(Opened { session, store_key })
    }

    pub fn is_duress(&self, pass: &str) -> bool {
        self.duress.as_ref().is_some_and(|d| StoreCipher::import(pass, d).is_ok())
    }

    pub fn has_duress(&self) -> bool {
        self.duress.is_some()
    }

    #[cfg(test)]
    pub fn set_duress(&mut self, pass: Option<&str>, logout: Option<&LogoutInfo>) -> anyhow::Result<()> {
        match pass {
            Some(p) => {
                let c = StoreCipher::new()?;
                self.duress_logout = logout.map(|l| c.encrypt_value(l)).transpose()?;
                self.duress = Some(c.export(p)?);
            }
            None => {
                self.duress = None;
                self.duress_logout = None;
            }
        }
        Ok(())
    }

    /// 偽パスフレーズのとき、ログアウト用の情報を取り出す
    pub fn duress_logout(&self, pass: &str) -> Option<LogoutInfo> {
        let c = StoreCipher::import(pass, self.duress.as_ref()?).ok()?;
        c.decrypt_value(self.duress_logout.as_ref()?).ok()
    }
}

// ---------------------------------------------------------------------------
// 画像メタデータ（EXIF / XMP / IPTC / コメント）の除去
// ---------------------------------------------------------------------------

pub enum Stripped {
    /// 除去済み（無劣化。向き情報だけは残す）
    Done(Vec<u8>),
    /// 対応していない形式なのでそのまま
    Unsupported,
}

/// 再エンコードせずにメタデータのセグメント／チャンクだけを取り除く
pub fn strip_metadata(data: &[u8]) -> anyhow::Result<Stripped> {
    let bytes = Bytes::copy_from_slice(data);
    let out = match infer::get(data).map(|t| t.mime_type()) {
        Some("image/jpeg") => {
            let mut jpeg = Jpeg::from_bytes(bytes)?;
            let orientation = orientation_exif(jpeg.exif());
            jpeg.segments_mut().retain(|s| {
                let m = s.marker();
                let c = s.contents();
                match m {
                    // APP0 (JFIF) と APP14 (Adobe: 色変換に必要) は残す
                    0xE0 | 0xEE => true,
                    // APP2 は ICC プロファイルだけ残す（MPF・FlashPix などは捨てる）
                    0xE2 => c.starts_with(b"ICC_PROFILE\0"),
                    // それ以外の APPn（EXIF/XMP/IPTC 等）とコメントは捨てる
                    0xE1..=0xEF | 0xFE => false,
                    _ => true,
                }
            });
            jpeg.set_exif(orientation);
            jpeg.encoder().bytes().to_vec()
        }
        Some("image/png") => {
            let mut png = Png::from_bytes(bytes)?;
            let orientation = orientation_exif(png.exif());
            for kind in [*b"eXIf", *b"tEXt", *b"zTXt", *b"iTXt", *b"tIME"] {
                png.remove_chunks_by_type(kind);
            }
            png.set_exif(orientation);
            png.encoder().bytes().to_vec()
        }
        Some("image/webp") => {
            let mut webp = WebP::from_bytes(bytes)?;
            let orientation = orientation_exif(webp.exif());
            webp.remove_chunks_by_id(*b"XMP ");
            webp.set_exif(orientation);
            webp.encoder().bytes().to_vec()
        }
        _ => return Ok(Stripped::Unsupported),
    };
    Ok(Stripped::Done(out))
}

/// 元の EXIF から向きだけを取り出し、向きタグ 1 個だけの最小 EXIF を作る。
/// 向きが無い／回転なしなら EXIF ごと無くす
fn orientation_exif(exif: Option<Bytes>) -> Option<Bytes> {
    let o = image::metadata::Orientation::from_exif_chunk(&exif?)?.to_exif();
    if o == 1 {
        return None;
    }
    // TIFF ヘッダ (II, 42, IFD0 の位置 8) + IFD0 (エントリ 1 個) + 次 IFD なし
    let mut v = Vec::with_capacity(26);
    v.extend_from_slice(b"II*\0");
    v.extend_from_slice(&8u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // エントリ数
    v.extend_from_slice(&0x0112u16.to_le_bytes()); // Orientation
    v.extend_from_slice(&3u16.to_le_bytes()); // SHORT
    v.extend_from_slice(&1u32.to_le_bytes()); // 個数
    v.extend_from_slice(&u16::from(o).to_le_bytes());
    v.extend_from_slice(&[0, 0]); // 4 バイトに詰める
    v.extend_from_slice(&0u32.to_le_bytes()); // 次の IFD なし
    Some(Bytes::from(v))
}

// ---------------------------------------------------------------------------
// 受信ファイルの扱い
// ---------------------------------------------------------------------------

/// 中身から判定した種別が画像・動画・音声なら、正しい拡張子を返す。
/// それ以外（HTML、スクリプト、実行ファイル、.desktop など）は開かせない
pub fn openable_extension(data: &[u8]) -> Option<&'static str> {
    use infer::MatcherType::{Audio, Image, Video};
    let t = infer::get(data)?;
    matches!(t.matcher_type(), Image | Video | Audio).then(|| t.extension())
}

/// プレビューとして UI でデコードしてよい画像か（巨大画像によるメモリ枯渇を防ぐ）
pub fn preview_ok(data: &[u8]) -> bool {
    const MAX_BYTES: usize = 25 << 20;
    const MAX_SIDE: u32 = 8192;
    const MAX_PIXELS: u64 = 40_000_000;
    if data.len() > MAX_BYTES {
        return false;
    }
    let Ok(r) = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format() else {
        return false;
    };
    if r.format().is_none() {
        return false;
    }
    match r.into_dimensions() {
        Ok((w, h)) => w <= MAX_SIDE && h <= MAX_SIDE && u64::from(w) * u64::from(h) <= MAX_PIXELS,
        Err(_) => false,
    }
}

// ---------------------------------------------------------------------------
// クリップボード（秘密の値）
// ---------------------------------------------------------------------------

/// 秘密をクリップボードに置いておく時間
pub const SECRET_CLIP_SECS: u64 = 30;

/// 回復キーなどの秘密をクリップボードに入れる。
/// クリップボード履歴（Klipper など）に残さないよう印を付け、
/// SECRET_CLIP_SECS 秒後にまだ同じ中身なら消す（その間に別のものをコピーしていれば触らない）
pub fn copy_secret(text: &str) -> anyhow::Result<()> {
    use arboard::SetExtLinux;
    let secret = Zeroizing::new(text.to_owned());
    let (tx, rx) = std::sync::mpsc::channel();
    // X11 ではクリップボードを持つ Clipboard を生かしておく必要があるので、消すまでこのスレッドが持つ
    std::thread::spawn(move || {
        let mut cb = match arboard::Clipboard::new()
            .and_then(|mut cb| cb.set().exclude_from_history().text(secret.as_str()).map(|_| cb))
        {
            Ok(cb) => cb,
            Err(e) => {
                let _ = tx.send(Err(e));
                return;
            }
        };
        let _ = tx.send(Ok(()));
        std::thread::sleep(std::time::Duration::from_secs(SECRET_CLIP_SECS));
        let still = cb.get_text().map(Zeroizing::new).is_ok_and(|t| *t == *secret);
        if still {
            let _ = cb.clear();
        }
    });
    rx.recv()?.map_err(|e| anyhow::anyhow!("clipboard: {e}"))
}

/// サーバーから来た URL をブラウザで開く。https（と手元の http://localhost）以外は開かない
/// （file:// や独自スキームのハンドラーを起動させないため）
pub fn open_url(url: &str) -> anyhow::Result<()> {
    let u = matrix_sdk::reqwest::Url::parse(url)?;
    let local = matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if !(u.scheme() == "https" || (u.scheme() == "http" && local)) {
        anyhow::bail!("refusing to open a non-https link");
    }
    crate::sandbox::open_url(u.as_str())
}

/// メッセージ中のリンクをブラウザで開く。http と https だけ（file:// などは開かない）
pub fn open_link(url: &str) -> anyhow::Result<()> {
    crate::sandbox::open_url(url)
}

/// パス区切りや制御文字を除いた安全なファイル名
pub fn safe_name(name: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let base: String = base.chars().filter(|c| !c.is_control()).collect();
    if base.is_empty() || base.starts_with('.') { format!("file{base}") } else { base }
}

/// 本人だけが読めるディレクトリを作る
pub fn private_dir(p: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(p)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// 本人だけが読めるファイルを書く。
/// 同じディレクトリの一時ファイルに書いてディスクへ確実に書き出し、rename で置き換える
/// （途中でクラッシュや停電があっても、古い中身か新しい中身のどちらかが必ず残る）
pub fn private_write(p: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = p.file_name().ok_or(std::io::Error::other("no file name"))?;
    let mut rnd = [0u8; 8];
    getrandom::fill(&mut rnd).map_err(|e| std::io::Error::other(e.to_string()))?;
    let tmp = dir.join(format!(
        ".{}.{}.tmp",
        name.to_string_lossy(),
        rnd.iter().map(|b| format!("{b:02x}")).collect::<String>()
    ));
    let mut opts = std::fs::OpenOptions::new();
    // create_new：既存のファイルやシンボリックリンクを上書きしない
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let result = (|| {
        let mut f = opts.open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, p)?;
        // rename 自体もディスクに残るよう、ディレクトリも同期する
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> MatrixSession {
        serde_json::from_value(serde_json::json!({
            "user_id": "@alice:example.org",
            "device_id": "DEVICE",
            "access_token": "secret-token"
        }))
        .unwrap()
    }

    #[test]
    fn wrapped_account_and_duress() {
        let mut acc =
            Account::seal("https://example.org", &session(), KeySource::Wrapped, "real-pass", "STOREKEY").unwrap();
        let info = LogoutInfo { homeserver: "https://example.org".into(), access_token: "secret-token".into() };
        acc.set_duress(Some("duress-pass"), Some(&info)).unwrap();
        let json = serde_json::to_string(&acc).unwrap();
        assert!(!json.contains("secret-token") && !json.contains("STOREKEY"));

        let acc: Account = serde_json::from_str(&json).unwrap();
        let o = acc.open("real-pass").unwrap();
        assert_eq!(o.store_key.as_str(), "STOREKEY");
        assert_eq!(o.session.tokens.access_token, "secret-token");
        assert!(acc.open("duress-pass").is_err());
        assert!(acc.is_duress("duress-pass"));
        assert!(!acc.is_duress("real-pass"));
        assert!(!acc.is_duress("wrong"));
        assert_eq!(acc.duress_logout("duress-pass").unwrap().access_token, "secret-token");
        assert!(acc.duress_logout("real-pass").is_none());
    }

    #[test]
    fn keyring_account_key_is_passphrase() {
        let acc = Account::seal("https://example.org", &session(), KeySource::Keyring, "K", "K").unwrap();
        assert_eq!(acc.open("K").unwrap().store_key.as_str(), "K");
        assert!(Account::seal("https://example.org", &session(), KeySource::Keyring, "K", "X").is_err());
    }

    #[test]
    fn orientation_roundtrip() {
        let mut exif = Vec::new();
        exif.extend_from_slice(b"II*\0");
        exif.extend_from_slice(&8u32.to_le_bytes());
        exif.extend_from_slice(&1u16.to_le_bytes());
        exif.extend_from_slice(&0x0112u16.to_le_bytes());
        exif.extend_from_slice(&3u16.to_le_bytes());
        exif.extend_from_slice(&1u32.to_le_bytes());
        exif.extend_from_slice(&6u16.to_le_bytes());
        exif.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        let out = orientation_exif(Some(Bytes::from(exif))).unwrap();
        assert_eq!(
            image::metadata::Orientation::from_exif_chunk(&out),
            Some(image::metadata::Orientation::Rotate90)
        );
    }

    /// 本物のクリップボードを使うので通常は実行しない: cargo test -- --ignored secret_clipboard
    #[test]
    #[ignore]
    fn secret_clipboard_is_cleared() {
        let secret = format!("EsTest-{}", random_ms(0, u64::MAX));
        copy_secret(&secret).unwrap();
        let mut cb = arboard::Clipboard::new().unwrap();
        assert_eq!(cb.get_text().unwrap(), secret);
        std::thread::sleep(std::time::Duration::from_secs(SECRET_CLIP_SECS + 2));
        assert_ne!(cb.get_text().unwrap_or_default(), secret);
    }

    #[test]
    fn private_write_replaces_atomically() {
        let dir = std::env::temp_dir().join(format!("ginzo-test-{}", random_ms(0, u64::MAX)));
        private_dir(&dir).unwrap();
        let p = dir.join("vault.json");
        private_write(&p, b"old").unwrap();
        private_write(&p, b"new").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // 一時ファイルが残っていない
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_html_and_scripts() {
        assert_eq!(openable_extension(b"<!DOCTYPE html><html></html>"), None);
        assert_eq!(openable_extension(b"#!/bin/sh\nrm -rf ~\n"), None);
        assert_eq!(openable_extension(b"[Desktop Entry]\nExec=sh\n"), None);
        assert_eq!(openable_extension(b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0"), None);
    }

    #[test]
    fn strips_jpeg_metadata() {
        // 1x1 の JPEG を作り、GPS 入り EXIF 風の APP1 とコメントを差し込む
        let img = image::RgbImage::new(1, 1);
        let mut jpg = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut jpg), image::ImageFormat::Jpeg)
            .unwrap();
        let mut with_meta = jpg[..2].to_vec();
        let secret = b"Exif\0\0II*\0SECRET-GPS-35.6895N";
        with_meta.extend_from_slice(&[0xFF, 0xE1]);
        with_meta.extend_from_slice(&((secret.len() + 2) as u16).to_be_bytes());
        with_meta.extend_from_slice(secret);
        let com = b"SECRET-COMMENT";
        with_meta.extend_from_slice(&[0xFF, 0xFE]);
        with_meta.extend_from_slice(&((com.len() + 2) as u16).to_be_bytes());
        with_meta.extend_from_slice(com);
        with_meta.extend_from_slice(&jpg[2..]);

        let Stripped::Done(out) = strip_metadata(&with_meta).unwrap() else { panic!() };
        let hay = String::from_utf8_lossy(&out);
        assert!(!hay.contains("SECRET"));
        image::load_from_memory(&out).expect("still a valid JPEG");
    }
}
