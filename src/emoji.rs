//! カスタム絵文字・ステッカー（MSC2545 イメージパック）と、絵文字の一覧。
//! ここは通信をしない部分だけ（パックの読み取り、HTML の組み立てと読み取り）。

use matrix_sdk::ruma::OwnedRoomId;
use serde_json::{Map, Value, json};

/// 自分のパック（アカウントデータ）
pub const USER_EMOTES: &str = "im.ponies.user_emotes";
/// ルームのパック（状態イベント。state_key ごとに 1 パック）
pub const ROOM_EMOTES: &str = "im.ponies.room_emotes";
/// どのルームのパックを全ルームで使うか（アカウントデータ）
pub const EMOTE_ROOMS: &str = "im.ponies.emote_rooms";
/// カスタム絵文字でのリアクションに付けるショートコード（MSC4027）
pub const REACTION_SHORTCODE: &str = "com.beeper.reaction.shortcode";

#[derive(Clone, PartialEq, Debug)]
pub enum PackSource {
    User,
    Room { room: OwnedRoomId, state_key: String },
}

#[derive(Clone, Debug)]
pub struct Emote {
    pub shortcode: String,
    /// mxc:// の URI
    pub url: String,
    pub body: Option<String>,
    /// 絵文字として使える（本文中・リアクション）
    pub emoticon: bool,
    /// ステッカーとして送れる
    pub sticker: bool,
    /// 画像の情報（w, h, mimetype, size）
    pub info: Option<Value>,
}

#[derive(Clone, Debug)]
pub struct Pack {
    pub source: PackSource,
    pub name: String,
    pub emotes: Vec<Emote>,
    /// 全ルームで使う設定になっている（ルームのパックのみ）
    pub global: bool,
}

/// ショートコードに使える文字か
pub fn valid_shortcode(s: &str) -> bool {
    !s.is_empty() && s.len() <= 100 && s.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '.')
}

/// パックの JSON を読む。古い形式（"emoticons": {":sc:": {url}}）にも対応する
pub fn parse_pack(v: &Value, source: PackSource, fallback_name: &str) -> Pack {
    let usage = |u: Option<&Value>| -> Option<(bool, bool)> {
        let a = u?.as_array()?;
        let has = |s: &str| a.iter().any(|x| x.as_str() == Some(s));
        Some((has("emoticon"), has("sticker")))
    };
    let pack_usage = usage(v.pointer("/pack/usage")).filter(|u| u.0 || u.1).unwrap_or((true, true));
    let name = v
        .pointer("/pack/display_name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback_name)
        .to_owned();
    let mut emotes = Vec::new();
    let images = v.get("images").and_then(Value::as_object);
    let legacy = v.get("emoticons").and_then(Value::as_object);
    for (key, img) in images.into_iter().chain(legacy).flatten() {
        let Some(url) = img.get("url").and_then(Value::as_str).filter(|u| u.starts_with("mxc://")) else {
            continue;
        };
        let shortcode = key.trim_matches(':').to_owned();
        if !valid_shortcode(&shortcode) || emotes.iter().any(|e: &Emote| e.shortcode == shortcode) {
            continue;
        }
        let (emoticon, sticker) = usage(img.get("usage")).filter(|u| u.0 || u.1).unwrap_or(pack_usage);
        emotes.push(Emote {
            shortcode,
            url: url.to_owned(),
            body: img.get("body").and_then(Value::as_str).map(str::to_owned),
            emoticon,
            sticker,
            info: img.get("info").cloned(),
        });
    }
    Pack { source, name, emotes, global: false }
}

/// 自分のパックに画像を加えた JSON を返す（既にあれば Err）
pub fn pack_with(mut v: Value, shortcode: &str, url: &str, info: Value, usage: Option<&[&str]>) -> Result<Value, ()> {
    if !v.is_object() {
        v = json!({});
    }
    let obj = v.as_object_mut().unwrap();
    let images = obj.entry("images").or_insert_with(|| Value::Object(Map::new()));
    if !images.is_object() {
        *images = Value::Object(Map::new());
    }
    let images = images.as_object_mut().unwrap();
    if images.contains_key(shortcode) {
        return Err(());
    }
    let mut img = json!({ "url": url, "info": info });
    if let Some(u) = usage {
        img["usage"] = json!(u);
    }
    images.insert(shortcode.to_owned(), img);
    Ok(v)
}

pub fn pack_without(mut v: Value, shortcode: &str) -> Value {
    if let Some(images) = v.get_mut("images").and_then(Value::as_object_mut) {
        images.remove(shortcode);
    }
    if let Some(old) = v.get_mut("emoticons").and_then(Value::as_object_mut) {
        old.remove(&format!(":{shortcode}:"));
        old.remove(shortcode);
    }
    v
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\n' => out.push_str("<br>"),
            c => out.push(c),
        }
    }
    out
}

fn unescape_html(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

/// 本文の :shortcode: を探す。見つけたものを (開始, 終了, ショートコード) で返す
fn shortcodes(body: &str) -> Vec<(usize, usize, &str)> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(a) = body[i..].find(':').map(|p| p + i) {
        let Some(b) = body[a + 1..].find(':').map(|p| p + a + 1) else { break };
        let sc = &body[a + 1..b];
        if valid_shortcode(sc) {
            out.push((a, b + 1, sc));
            i = b + 1;
        } else {
            i = b;
        }
    }
    out
}

/// 本文中の :shortcode: をカスタム絵文字にした HTML。使っていなければ None
pub fn to_html<'a>(body: &str, find: impl Fn(&str) -> Option<&'a Emote>) -> Option<String> {
    let mut html = String::new();
    let mut last = 0;
    let mut used = false;
    for (a, b, sc) in shortcodes(body) {
        let Some(e) = find(sc) else { continue };
        used = true;
        html.push_str(&escape_html(&body[last..a]));
        let alt = escape_html(&format!(":{sc}:"));
        html.push_str(&format!(
            "<img data-mx-emoticon src=\"{}\" alt=\"{alt}\" title=\"{alt}\" height=\"32\">",
            escape_html(&e.url)
        ));
        last = b;
    }
    if !used {
        return None;
    }
    html.push_str(&escape_html(&body[last..]));
    Some(html)
}

/// 受け取った HTML からカスタム絵文字を拾う：(本文中の代替テキスト, mxc URI)
pub fn emotes_in_html(html: &str) -> Vec<(String, String)> {
    let lower = html.to_ascii_lowercase();
    let mut out: Vec<(String, String)> = Vec::new();
    let mut i = 0;
    while let Some(p) = lower[i..].find("<img").map(|p| p + i) {
        let end = lower[p..].find('>').map(|e| e + p).unwrap_or(lower.len());
        let tag = &html[p + 4..end];
        i = end;
        let attrs = attributes(tag);
        let get = |k: &str| attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        if get("data-mx-emoticon").is_none() {
            continue;
        }
        let Some(src) = get("src").filter(|s| s.starts_with("mxc://")) else { continue };
        let Some(alt) = get("alt").or(get("title")).filter(|a| !a.is_empty()) else { continue };
        if !out.iter().any(|(a, _)| a == alt) {
            out.push((alt.to_owned(), src.to_owned()));
        }
    }
    out
}

/// タグの属性（名前は小文字）
fn attributes(tag: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut s = tag.trim_end_matches('/');
    loop {
        s = s.trim_start();
        let name_end = s.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(s.len());
        if name_end == 0 {
            break;
        }
        let name = s[..name_end].to_ascii_lowercase();
        s = s[name_end..].trim_start();
        if let Some(rest) = s.strip_prefix('=') {
            let rest = rest.trim_start();
            let (val, after) = match rest.chars().next() {
                Some(q @ ('"' | '\'')) => match rest[1..].find(q) {
                    Some(e) => (&rest[1..e + 1], &rest[e + 2..]),
                    None => (&rest[1..], ""),
                },
                _ => {
                    let e = rest.find(char::is_whitespace).unwrap_or(rest.len());
                    (&rest[..e], &rest[e..])
                }
            };
            out.push((name, unescape_html(val)));
            s = after;
        } else {
            out.push((name, String::new()));
        }
    }
    out
}

/// 表示用に本文を文字と絵文字に分ける
pub enum Seg<'a> {
    Text(&'a str),
    Emote { alt: &'a str, url: &'a str },
}

pub fn split_body<'a>(body: &'a str, emotes: &'a [(String, String)]) -> Vec<Seg<'a>> {
    let mut out = Vec::new();
    let mut rest = body;
    loop {
        let hit = emotes
            .iter()
            .filter_map(|(alt, url)| rest.find(alt.as_str()).map(|p| (p, alt, url)))
            .min_by_key(|(p, alt, _)| (*p, usize::MAX - alt.len()));
        match hit {
            Some((p, alt, url)) => {
                if p > 0 {
                    out.push(Seg::Text(&rest[..p]));
                }
                out.push(Seg::Emote { alt: alt.as_str(), url: url.as_str() });
                rest = &rest[p + alt.len()..];
            }
            None => {
                if !rest.is_empty() {
                    out.push(Seg::Text(rest));
                }
                return out;
            }
        }
    }
}

/// リアクション用のすぐ押せる絵文字
pub const QUICK: &[&str] = &["👍", "❤️", "😂", "😮", "😢", "🎉", "🙏", "👀"];

/// 選べる Unicode 絵文字（よく使うもの）
pub const EMOJI: &[&str] = &[
    "😀", "😃", "😄", "😁", "😆", "😅", "🤣", "😂", "😉", "😊", "😇", "🥰", "😍", "🤩", "😘",
    "😋", "😛", "😜", "🤪", "😝", "🤗", "🤭", "🤫", "🤔", "🤐", "🤨", "😑", "😏", "😒",
    "🙄", "😬", "😌", "😔", "😪", "😴", "😷", "🤒", "🤕", "🤢", "🤮", "🥵", "🥶", "🥴", "😵", "🤯",
    "🤠", "🥳", "😎", "🤓", "🧐", "😕", "😟", "🙁", "😮", "😯", "😲", "😳", "🥺", "😦", "😧", "😨",
    "😰", "😥", "😢", "😭", "😱", "😖", "😣", "😞", "😓", "😩", "😫", "🥱", "😤", "😡", "😠", "🤬",
    "😈", "👿", "💀", "💩", "🤡", "👻", "👽", "🤖", "😺", "😸", "😹", "😻", "😼", "😽", "🙀", "😿",
    "👍", "👎", "👌", "✌️", "🤞", "🤟", "🤘", "🤙", "👈", "👉", "👆", "👇", "☝️", "✋", "🤚", "🖐️",
    "🖖", "👋", "👏", "🙌", "👐", "🤲", "🙏", "🤝", "💪", "👀", "🧠", "🫶", "❤️", "🧡", "💛", "💚",
    "💙", "💜", "🖤", "🤍", "🤎", "💔", "❣️", "💕", "💞", "💓", "💗", "💖", "💘", "💝", "💯", "💢",
    "💥", "💫", "💦", "💨", "💬", "💭", "💤", "🔥", "✨", "⭐", "🌟", "🎉", "🎊", "🎁", "🏆", "🥇",
    "✅", "❌", "⚠️", "❓", "❗", "➕", "➖", "🆗", "🆒", "🆕", "🐶", "🐕", "🐱", "🐭", "🐹", "🐰",
    "🦊", "🐻", "🐼", "🐨", "🐯", "🦁", "🐮", "🐷", "🐸", "🐵", "🐔", "🐧", "🐦", "🦆", "🦉", "🐺",
    "🍎", "🍊", "🍋", "🍌", "🍉", "🍇", "🍓", "🍑", "🍒", "🍍", "🥝", "🍅", "🍕", "🍔", "🍟", "🌭",
    "🍣", "🍙", "🍜", "🍰", "🎂", "🍩", "🍪", "🍫", "🍺", "🍻", "🍷", "☕", "🍵", "🌸", "🌈", "☀️",
];

/// 異体字セレクタ（U+FE0F）を除いた表示用の文字列（フォントが持たないことがある）
pub fn display(key: &str) -> String {
    key.replace('\u{fe0f}', "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_roundtrip_and_html() {
        let v = pack_with(json!({}), "blobcat", "mxc://ex.org/abc", json!({"w": 64}), None).unwrap();
        assert!(pack_with(v.clone(), "blobcat", "mxc://ex.org/x", json!({}), None).is_err());
        let p = parse_pack(&v, PackSource::User, "Mine");
        assert_eq!(p.emotes.len(), 1);
        assert!(p.emotes[0].emoticon && p.emotes[0].sticker);
        let html = to_html("hi :blobcat: & :nope: <b>", |s| p.emotes.iter().find(|e| e.shortcode == s)).unwrap();
        assert_eq!(
            html,
            "hi <img data-mx-emoticon src=\"mxc://ex.org/abc\" alt=\":blobcat:\" title=\":blobcat:\" height=\"32\"> &amp; :nope: &lt;b&gt;"
        );
        let found = emotes_in_html(&html);
        assert_eq!(found, vec![(":blobcat:".to_owned(), "mxc://ex.org/abc".to_owned())]);
        let segs = split_body("hi :blobcat:!", &found);
        assert_eq!(segs.len(), 3);
        assert!(to_html("no emotes here: at all", |_| None).is_none());
        let v = pack_without(v, "blobcat");
        assert!(parse_pack(&v, PackSource::User, "Mine").emotes.is_empty());
    }

    #[test]
    fn pack_usage_and_legacy() {
        let v = json!({
            "pack": { "display_name": "Cats", "usage": ["sticker"] },
            "images": { "a": { "url": "mxc://s/a" }, "b": { "url": "mxc://s/b", "usage": ["emoticon"] }, "bad": { "url": "https://x" } },
            "emoticons": { ":old:": { "url": "mxc://s/old" } }
        });
        let p = parse_pack(&v, PackSource::User, "x");
        assert_eq!(p.name, "Cats");
        assert_eq!(p.emotes.len(), 3);
        let a = p.emotes.iter().find(|e| e.shortcode == "a").unwrap();
        assert!(!a.emoticon && a.sticker);
        let b = p.emotes.iter().find(|e| e.shortcode == "b").unwrap();
        assert!(b.emoticon && !b.sticker);
        assert!(p.emotes.iter().any(|e| e.shortcode == "old"));
    }

    #[test]
    fn element_style_html() {
        let html = r#"<img data-mx-emoticon="" src="mxc://m.org/x" alt=":wave:" title=":wave:" height="32" /> hello"#;
        assert_eq!(emotes_in_html(html), vec![(":wave:".to_owned(), "mxc://m.org/x".to_owned())]);
        assert!(emotes_in_html(r#"<img src="mxc://m.org/x" alt=":wave:">"#).is_empty());
    }
}
