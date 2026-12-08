//! プロセスの守り：コアダンプの禁止、Landlock によるファイルアクセスの制限、
//! そしてブラウザ・画像ビューアを起動する「起動係」プロセス。
//!
//! Landlock の制限は子プロセスにも引き継がれる。xdg-open をそのまま呼ぶと、
//! 起動したブラウザまで制限されて動かなくなる。そこで制限をかける前に自分自身を
//! `--opener` で起動しておき、外部アプリはそのプロセスに起動してもらう。
//! 起動係は渡された URL やファイルをもう一度確かめてから開くので、
//! 本体が乗っ取られても任意のファイルやスキームは開かせない。

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Mutex, OnceLock};

/// 起動係への入力（本体のプロセスだけが持つ）
static OPENER: OnceLock<Mutex<Option<(ChildStdin, Child)>>> = OnceLock::new();
/// Landlock がかかっているか
static SANDBOXED: OnceLock<bool> = OnceLock::new();

pub const OPENER_ARG: &str = "--opener";

// ---------------------------------------------------------------------------
// コアダンプ・ptrace の禁止
// ---------------------------------------------------------------------------

/// クラッシュしてもメモリ（鍵・トークン）がコアダンプに残らないようにする。
/// 同じユーザーの他のプロセスから ptrace や /proc/<pid>/mem で読まれることも防ぐ
pub fn harden_process() {
    #[cfg(target_os = "linux")]
    unsafe {
        let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        libc::setrlimit(libc::RLIMIT_CORE, &zero);
        if libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) != 0 {
            eprintln!("prctl(PR_SET_DUMPABLE) failed");
        }
    }
}

// ---------------------------------------------------------------------------
// 起動係
// ---------------------------------------------------------------------------

/// 起動係を立ち上げる（Landlock の前、スレッドを作る前に呼ぶ）
pub fn start_opener() {
    let exe = if Path::new("/proc/self/exe").exists() {
        PathBuf::from("/proc/self/exe")
    } else {
        match std::env::current_exe() {
            Ok(p) => p,
            Err(_) => return,
        }
    };
    match Command::new(exe).arg(OPENER_ARG).stdin(Stdio::piped()).spawn() {
        Ok(mut child) => {
            let stdin = child.stdin.take();
            let _ = OPENER.set(Mutex::new(stdin.map(|s| (s, child))));
        }
        Err(e) => eprintln!("could not start the opener: {e}"),
    }
}

/// 起動係の本体。本体から 1 行ずつ「U <url>」「F <path>」を受け取って開く。
/// 本体が終わると標準入力が閉じるので、ここも終わる
pub fn opener_main() {
    harden_process();
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let res = match line.split_once(' ') {
            Some(("U", url)) => check_url(url).and_then(|u| xdg_open(u.as_str())),
            Some(("F", path)) => check_file(Path::new(path)).and_then(|p| xdg_open(&p)),
            _ => Err(anyhow::anyhow!("bad request")),
        };
        if let Err(e) = res {
            eprintln!("opener: {e}");
        }
    }
}

fn xdg_open(arg: impl AsRef<std::ffi::OsStr>) -> anyhow::Result<()> {
    let mut child = Command::new("xdg-open").arg(arg).stdin(Stdio::null()).spawn()?;
    // 終わったら回収する（ゾンビを残さない）
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// 開いてよい URL か（http/https でホストがあるものだけ。file:// や独自スキームは開かない）
pub fn check_url(url: &str) -> anyhow::Result<matrix_sdk::reqwest::Url> {
    let u = matrix_sdk::reqwest::Url::parse(url)?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() {
        anyhow::bail!("refusing to open this link");
    }
    Ok(u)
}

/// 開いてよいファイルか（メディアの一時置き場にあり、中身が画像・動画・音声のものだけ）
fn check_file(p: &Path) -> anyhow::Result<PathBuf> {
    let real = std::fs::canonicalize(p)?;
    let base = std::fs::canonicalize(crate::backend::media_dir())?;
    if !real.starts_with(&base) || !real.is_file() {
        anyhow::bail!("refusing to open a file outside the media folder");
    }
    let mut head = vec![0u8; 8192];
    let n = std::io::Read::read(&mut std::fs::File::open(&real)?, &mut head)?;
    let ext = crate::secure::openable_extension(&head[..n]).ok_or(anyhow::anyhow!("not a media file"))?;
    if real.extension().and_then(|e| e.to_str()) != Some(ext) {
        anyhow::bail!("file extension does not match its content");
    }
    Ok(real)
}

fn send(kind: char, arg: &str) -> anyhow::Result<()> {
    if arg.contains(['\n', '\r']) {
        anyhow::bail!("invalid argument");
    }
    if let Some(m) = OPENER.get() {
        let mut g = m.lock().unwrap();
        if let Some((stdin, _)) = g.as_mut() {
            if writeln!(stdin, "{kind} {arg}").and_then(|_| stdin.flush()).is_ok() {
                return Ok(());
            }
            *g = None;
        }
    }
    // 起動係が無いとき：Landlock がかかっていなければ直接開く
    if sandboxed() {
        anyhow::bail!("the helper process that opens links is not running");
    }
    match kind {
        'U' => xdg_open(check_url(arg)?.as_str()),
        _ => xdg_open(check_file(Path::new(arg))?),
    }
}

/// ブラウザで URL を開く
pub fn open_url(url: &str) -> anyhow::Result<()> {
    send('U', check_url(url)?.as_str())
}

/// メディアの一時ファイルを既定のアプリで開く
pub fn open_file(path: &Path) -> anyhow::Result<()> {
    send('F', path.to_str().ok_or(anyhow::anyhow!("invalid path"))?)
}

// ---------------------------------------------------------------------------
// Landlock
// ---------------------------------------------------------------------------

pub fn sandboxed() -> bool {
    SANDBOXED.get().copied().unwrap_or(false)
}

/// 書き込みを許すディレクトリ（存在するものだけ）
pub fn writable_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut v = vec![crate::backend::data_dir(), crate::backend::media_dir()];
    if let Some(r) = std::env::var_os("XDG_RUNTIME_DIR") {
        v.push(PathBuf::from(r));
    }
    v.push(PathBuf::from("/tmp"));
    if let Some(c) = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| home.as_ref().map(|h| h.join(".cache"))) {
        v.push(c);
    }
    v.extend(user_dirs(home.as_deref()));
    v.retain(|p| p.is_absolute() && p.is_dir());
    v
}

/// 保存先に書き込めるか（Landlock で禁止される場所なら、わかりやすいエラーにする）
pub fn check_save_path(p: &Path) -> anyhow::Result<()> {
    if !sandboxed() {
        return Ok(());
    }
    let parent = p.parent().and_then(|d| std::fs::canonicalize(d).ok());
    let ok = parent.is_some_and(|parent| {
        writable_dirs()
            .iter()
            .filter_map(|d| std::fs::canonicalize(d).ok())
            .any(|d| parent.starts_with(d))
    });
    if ok {
        Ok(())
    } else {
        anyhow::bail!(
            "{}",
            crate::i18n::t("For security, ginZO can only save files into Downloads, Documents, Pictures, Videos, Music or Desktop.")
        )
    }
}

/// 保存先として許す XDG ユーザーディレクトリ（ダウンロード・ドキュメント・ピクチャなど）。
/// 名前は言語によって違うので ~/.config/user-dirs.dirs を読む
pub fn user_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let Some(home) = home else { return Vec::new() };
    const KEYS: [(&str, &str); 6] = [
        ("XDG_DOWNLOAD_DIR", "Downloads"),
        ("XDG_DOCUMENTS_DIR", "Documents"),
        ("XDG_PICTURES_DIR", "Pictures"),
        ("XDG_VIDEOS_DIR", "Videos"),
        ("XDG_MUSIC_DIR", "Music"),
        ("XDG_DESKTOP_DIR", "Desktop"),
    ];
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    let text = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    KEYS.iter()
        .map(|(key, default)| {
            text.lines()
                .filter_map(|l| l.trim().strip_prefix(key)?.trim_start().strip_prefix('='))
                .map(|v| v.trim().trim_matches('"'))
                .map(|v| match v.strip_prefix("$HOME") {
                    Some(rest) => home.join(rest.trim_start_matches('/')),
                    None => PathBuf::from(v),
                })
                .last()
                .unwrap_or_else(|| home.join(default))
        })
        // ホームそのもの（未設定の XDG_*_DIR=$HOME/）は許さない
        .filter(|p| p != home)
        .collect()
}

/// Landlock でファイルアクセスを制限する（スレッドを作る前に呼ぶ。以降のスレッドと子プロセスに効く）
/// - 読み取り：どこでも（フォント・ライブラリ・送るファイルの選択のため）
/// - 実行：/usr の下だけ（ホームに置かれたプログラムは実行できない）
/// - 書き込み：データ、メディアの一時置き場、キャッシュ、/tmp、ダウンロードなどのユーザーディレクトリ、/dev だけ
///   （~/.bashrc や ~/.config/autostart、~/.ssh への書き込みで居座られるのを防ぐ）
pub fn restrict() {
    if std::env::var_os("GINZO_NO_SANDBOX").is_some() {
        eprintln!("sandbox disabled by GINZO_NO_SANDBOX");
        let _ = SANDBOXED.set(false);
        return;
    }
    let ok = match landlock_rules() {
        Ok(true) => true,
        Ok(false) => {
            eprintln!("Landlock is not supported by this kernel; running without the sandbox");
            false
        }
        Err(e) => {
            eprintln!("Landlock: {e}; running without the sandbox");
            false
        }
    };
    let _ = SANDBOXED.set(ok);
}

fn landlock_rules() -> anyhow::Result<bool> {
    use landlock::{
        ABI, Access, AccessFs, BitFlags, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus,
    };
    let abi = ABI::V5;
    let all = AccessFs::from_all(abi);
    let read: BitFlags<AccessFs> = AccessFs::ReadFile | AccessFs::ReadDir;
    let write = all & !BitFlags::from(AccessFs::Execute);

    let mut rules: Vec<(PathBuf, BitFlags<AccessFs>)> = vec![
        (PathBuf::from("/"), read),
        (PathBuf::from("/usr"), read | AccessFs::Execute),
        (PathBuf::from("/dev"), write),
    ];
    for d in ["/opt", "/nix/store", "/snap"] {
        rules.push((PathBuf::from(d), read | AccessFs::Execute));
    }
    rules.extend(writable_dirs().into_iter().map(|d| (d, write)));

    let mut rs = Ruleset::default().handle_access(all)?.create()?;
    for (path, access) in rules {
        if let Ok(fd) = PathFd::new(&path) {
            rs = rs.add_rule(PathBeneath::new(fd, access))?;
        }
    }
    let status = rs.restrict_self()?;
    Ok(status.ruleset != RulesetStatus::NotEnforced)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_urls() {
        assert!(check_url("https://example.org/a").is_ok());
        assert!(check_url("http://example.org/").is_ok());
        assert!(check_url("file:///etc/passwd").is_err());
        assert!(check_url("javascript:alert(1)").is_err());
        assert!(check_url("x-scheme-handler://foo").is_err());
    }

    /// Landlock はかけたスレッドにだけ効くので、別スレッドで確かめる（他のテストに影響しない）
    #[test]
    fn landlock_blocks_home_writes() {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return };
        let tmp = std::env::temp_dir();
        let r = std::thread::spawn(move || {
            if !matches!(landlock_rules(), Ok(true)) {
                return None; // Landlock の無いカーネルでは確かめない
            }
            let name = format!(".ginzo-landlock-test-{}", crate::secure::random_ms(0, u64::MAX));
            let home_ok = std::fs::write(home.join(&name), b"x").is_ok();
            let _ = std::fs::remove_file(home.join(&name));
            let tmp_ok = std::fs::write(tmp.join(&name), b"x").is_ok();
            let _ = std::fs::remove_file(tmp.join(&name));
            let exec_home = std::process::Command::new(home.join("no-such-binary")).status().map_err(|e| e.kind());
            Some((home_ok, tmp_ok, exec_home))
        })
        .join()
        .unwrap();
        if let Some((home_ok, tmp_ok, exec_home)) = r {
            assert!(!home_ok, "writing to $HOME must be blocked");
            assert!(tmp_ok, "writing to /tmp must be allowed");
            assert!(exec_home.is_err());
        }
    }

    #[test]
    fn user_dirs_from_config() {
        let home = std::env::temp_dir().join(format!("ginzo-home-{}", crate::secure::random_ms(0, u64::MAX)));
        let cfg = home.join("cfg");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(
            cfg.join("user-dirs.dirs"),
            "# comment\nXDG_DOWNLOAD_DIR=\"$HOME/ダウンロード\"\nXDG_DESKTOP_DIR=\"$HOME/\"\nXDG_MUSIC_DIR=\"/mnt/music\"\n",
        )
        .unwrap();
        // SAFETY: テストの中でだけ環境変数を変える
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &cfg) };
        let dirs = user_dirs(Some(&home));
        unsafe { std::env::remove_var("XDG_CONFIG_HOME") };
        assert!(dirs.contains(&home.join("ダウンロード")));
        assert!(dirs.contains(&PathBuf::from("/mnt/music")));
        assert!(dirs.contains(&home.join("Documents")));
        assert!(!dirs.contains(&home));
        std::fs::remove_dir_all(&home).unwrap();
    }
}
