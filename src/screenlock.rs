//! OS の画面ロック・スリープを検知する（D-Bus のシグナルを見るだけ）。
//!
//! - システムバス（logind）：Session.Lock、LockedHint が true になった、PrepareForSleep(true)
//! - セッションバス：org.freedesktop.ScreenSaver / org.gnome.ScreenSaver などの ActiveChanged(true)
//!
//! デスクトップ環境によって出るシグナルが違うので、どれか 1 つでも来たらロックする。

use std::collections::HashMap;

use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::MatchRule;

const SCREENSAVERS: [&str; 4] =
    ["org.freedesktop.ScreenSaver", "org.gnome.ScreenSaver", "org.mate.ScreenSaver", "org.cinnamon.ScreenSaver"];

/// 画面ロック・スリープのたびに `on_lock` を呼ぶスレッドを立てる
pub fn watch(on_lock: impl Fn() + Send + Clone + 'static) {
    let f = on_lock.clone();
    let _ = std::thread::Builder::new().name("lock-logind".into()).spawn(move || {
        if let Err(e) = watch_logind(&f) {
            eprintln!("screen lock (logind): {e}");
        }
    });
    let _ = std::thread::Builder::new().name("lock-screensaver".into()).spawn(move || {
        if let Err(e) = watch_screensaver(&on_lock) {
            eprintln!("screen lock (screensaver): {e}");
        }
    });
}

fn watch_logind(on_lock: &dyn Fn()) -> zbus::Result<()> {
    let conn = Connection::system()?;
    // 自分のログインセッション（他のユーザーのセッションのロックでは反応しない）
    let session = own_session(&conn);
    let rule = MatchRule::builder().msg_type(Type::Signal).sender("org.freedesktop.login1")?.build();
    for msg in MessageIterator::for_match_rule(rule, &conn, None)? {
        let Ok(msg) = msg else { continue };
        let h = msg.header();
        let (Some(iface), Some(member)) = (h.interface(), h.member()) else { continue };
        let ours = match (&session, h.path()) {
            (Some(s), Some(p)) => s.as_str() == p.as_str(),
            (None, _) => true,
            _ => false,
        };
        let lock = match (iface.as_str(), member.as_str()) {
            ("org.freedesktop.login1.Manager", "PrepareForSleep") => msg.body().deserialize::<bool>().unwrap_or(false),
            ("org.freedesktop.login1.Session", "Lock") => ours,
            ("org.freedesktop.DBus.Properties", "PropertiesChanged") => {
                ours && msg
                    .body()
                    .deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
                    .is_ok_and(|(i, changed, _)| i == "org.freedesktop.login1.Session" && locked_hint(&changed))
            }
            _ => false,
        };
        if lock {
            on_lock();
        }
    }
    Ok(())
}

/// 自分のログインセッションのオブジェクトパス。
/// デスクトップから起動したアプリは systemd のユーザースコープにいて PID からは引けないことが多いので、
/// PID → $XDG_SESSION_ID → ユーザーの表示セッション（User.Display）の順に試す
fn own_session(conn: &Connection) -> Option<OwnedObjectPath> {
    const DEST: Option<&str> = Some("org.freedesktop.login1");
    const MANAGER: Option<&str> = Some("org.freedesktop.login1.Manager");
    let by_pid = || {
        conn.call_method(DEST, "/org/freedesktop/login1", MANAGER, "GetSessionByPID", &(std::process::id()))
            .ok()?
            .body()
            .deserialize::<OwnedObjectPath>()
            .ok()
    };
    let by_env = || {
        let id = std::env::var("XDG_SESSION_ID").ok()?;
        conn.call_method(DEST, "/org/freedesktop/login1", MANAGER, "GetSession", &(id.as_str()))
            .ok()?
            .body()
            .deserialize::<OwnedObjectPath>()
            .ok()
    };
    let by_user = || {
        let user = conn
            .call_method(DEST, "/org/freedesktop/login1", MANAGER, "GetUser", &(unsafe { libc::getuid() }))
            .ok()?
            .body()
            .deserialize::<OwnedObjectPath>()
            .ok()?;
        let v = conn
            .call_method(DEST, user.as_str(), Some("org.freedesktop.DBus.Properties"), "Get", &("org.freedesktop.login1.User", "Display"))
            .ok()?
            .body()
            .deserialize::<OwnedValue>()
            .ok()?;
        let (_, path): (String, OwnedObjectPath) = v.try_into().ok()?;
        (path.as_str() != "/").then_some(path)
    };
    by_pid().or_else(by_env).or_else(by_user)
}

fn locked_hint(changed: &HashMap<String, OwnedValue>) -> bool {
    changed.get("LockedHint").is_some_and(|v| matches!(&**v, Value::Bool(true)))
}

fn watch_screensaver(on_lock: &dyn Fn()) -> zbus::Result<()> {
    let conn = Connection::session()?;
    let rule = MatchRule::builder().msg_type(Type::Signal).member("ActiveChanged")?.build();
    for msg in MessageIterator::for_match_rule(rule, &conn, None)? {
        let Ok(msg) = msg else { continue };
        let ours = msg.header().interface().is_some_and(|i| SCREENSAVERS.contains(&i.as_str()));
        if ours && msg.body().deserialize::<bool>().unwrap_or(false) {
            on_lock();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 実際の logind に問い合わせるので通常は実行しない: cargo test -- --ignored finds_own_session
    #[test]
    #[ignore]
    fn finds_own_session() {
        let conn = Connection::system().unwrap();
        let s = own_session(&conn).expect("session");
        assert!(s.as_str().starts_with("/org/freedesktop/login1/session/"));
        // $XDG_SESSION_ID が無くても見つかる
        unsafe { std::env::remove_var("XDG_SESSION_ID") };
        assert_eq!(own_session(&conn), Some(s));
    }

    #[test]
    fn locked_hint_only_when_true() {
        let mut m = HashMap::new();
        assert!(!locked_hint(&m));
        m.insert("LockedHint".to_owned(), OwnedValue::from(false));
        assert!(!locked_hint(&m));
        m.insert("LockedHint".to_owned(), OwnedValue::from(true));
        assert!(locked_hint(&m));
    }
}

#[cfg(test)]
mod bus_tests {
    /// 本物のセッションバスに偽のシグナルを流すので通常は実行しない: cargo test -- --ignored screensaver_signal
    #[test]
    #[ignore]
    fn screensaver_signal_triggers_lock() {
        let (tx, rx) = std::sync::mpsc::channel();
        super::watch(move || {
            let _ = tx.send(());
        });
        std::thread::sleep(std::time::Duration::from_millis(500));
        // 非アクティブ（false）では反応しない
        let send = |v: &str| {
            std::process::Command::new("dbus-send")
                .args(["--session", "--type=signal", "/org/freedesktop/ScreenSaver", "org.freedesktop.ScreenSaver.ActiveChanged", v])
                .status()
                .unwrap()
        };
        send("boolean:false");
        assert!(rx.recv_timeout(std::time::Duration::from_secs(1)).is_err());
        send("boolean:true");
        assert!(rx.recv_timeout(std::time::Duration::from_secs(3)).is_ok());
    }
}
