//! 受け取ったメッセージの HTML（formatted_body）を、画面に描くための構造にする。
//! 使うタグだけを解釈し、それ以外のタグは捨てて中の文字だけ残す。スクリプトや外部の画像は扱わない。

/// 文字の書式
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    /// http(s) のリンク先
    pub link: Option<String>,
    /// メンション（matrix.to のユーザーへのリンク）
    pub mention: Option<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Inline {
    Text(String, Style),
    /// カスタム絵文字 (代替テキスト, mxc URI)
    Emote { alt: String, url: String },
    Break,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Block {
    Para(Vec<Inline>),
    Heading(u8, Vec<Inline>),
    Code(String),
    Quote(Vec<Block>),
    List { ordered: bool, start: u64, items: Vec<Vec<Block>> },
    Rule,
}

/// これより大きい HTML は解釈しない（本文をそのまま出す）
const MAX_LEN: usize = 64 * 1024;
/// 入れ子の深さの上限
const MAX_DEPTH: usize = 16;

enum Tok {
    Open(String, Vec<(String, String)>),
    Close(String),
    Text(String),
}

/// 文字参照（&amp; &#39; など）を戻す
pub fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest[1..].find(';').map(|e| e + 1).filter(|e| *e <= 12);
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            let c = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                _ => {
                    let n = if let Some(h) = name.strip_prefix("#x").or(name.strip_prefix("#X")) {
                        u32::from_str_radix(h, 16).ok()
                    } else {
                        name.strip_prefix('#').and_then(|d| d.parse().ok())
                    };
                    n.and_then(char::from_u32)
                }
            };
            c.map(|c| (c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn attributes(tag: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut s = tag;
    loop {
        s = s.trim_start();
        if s.is_empty() {
            break;
        }
        let name_end = s.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(s.len());
        let name = s[..name_end].to_ascii_lowercase();
        s = s[name_end..].trim_start();
        let value = if let Some(r) = s.strip_prefix('=') {
            let r = r.trim_start();
            let (v, rest) = match r.chars().next() {
                Some(q @ ('"' | '\'')) => {
                    let body = &r[1..];
                    let e = body.find(q).unwrap_or(body.len());
                    (&body[..e], body.get(e + 1..).unwrap_or(""))
                }
                _ => {
                    let e = r.find(char::is_whitespace).unwrap_or(r.len());
                    (&r[..e], &r[e..])
                }
            };
            s = rest;
            decode_entities(v)
        } else {
            String::new()
        };
        if !name.is_empty() {
            out.push((name, value));
        }
        if name_end == 0 && !s.starts_with('=') {
            // 解釈できない文字は 1 文字飛ばす
            let mut ch = s.chars();
            ch.next();
            s = ch.as_str();
        }
    }
    out
}

fn tokenize(html: &str) -> Vec<Tok> {
    let mut toks = Vec::new();
    let mut rest = html;
    while !rest.is_empty() {
        match rest.find('<') {
            Some(0) => {
                // コメント
                if let Some(r) = rest.strip_prefix("<!--") {
                    rest = r.find("-->").map(|e| &r[e + 3..]).unwrap_or("");
                    continue;
                }
                let Some(end) = rest.find('>') else {
                    toks.push(Tok::Text(decode_entities(rest)));
                    break;
                };
                let inner = &rest[1..end];
                rest = &rest[end + 1..];
                if let Some(name) = inner.strip_prefix('/') {
                    toks.push(Tok::Close(name.trim().to_ascii_lowercase()));
                } else {
                    let inner = inner.trim_end_matches('/');
                    let name_end = inner.find(char::is_whitespace).unwrap_or(inner.len());
                    let name = inner[..name_end].to_ascii_lowercase();
                    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                        toks.push(Tok::Text(decode_entities(&format!("<{inner}>"))));
                        continue;
                    }
                    toks.push(Tok::Open(name, attributes(&inner[name_end..])));
                }
            }
            Some(i) => {
                toks.push(Tok::Text(decode_entities(&rest[..i])));
                rest = &rest[i..];
            }
            None => {
                toks.push(Tok::Text(decode_entities(rest)));
                break;
            }
        }
    }
    toks
}

struct Parser {
    toks: Vec<Tok>,
    i: usize,
}

const BLOCKS: &[&str] = &["p", "div", "blockquote", "ul", "ol", "li", "pre", "h1", "h2", "h3", "h4", "h5", "h6", "hr", "table", "tr", "details", "summary"];

fn get<'a>(attrs: &'a [(String, String)], k: &str) -> Option<&'a str> {
    attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
}

/// 連続する空白を 1 つにする（HTML と同じ扱い）
fn collapse(s: &str, prev_space: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = prev_space;
    for c in s.chars() {
        if c.is_whitespace() && c != '\u{a0}' {
            if !space {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(c);
            space = false;
        }
    }
    out
}

impl Parser {
    /// stop のどれかの終了タグ（または親の終了タグ）まで、ブロックの並びを読む
    fn blocks(&mut self, stop: &[&str], depth: usize) -> Vec<Block> {
        let mut out = Vec::new();
        let mut cur: Vec<Inline> = Vec::new();
        let mut styles: Vec<(String, Style)> = Vec::new();
        let flush = |cur: &mut Vec<Inline>, out: &mut Vec<Block>| {
            // 前後の空白・改行を落とす
            while matches!(cur.last(), Some(Inline::Break)) {
                cur.pop();
            }
            if let Some(Inline::Text(t, _)) = cur.last_mut() {
                let n = t.trim_end().len();
                t.truncate(n);
            }
            while matches!(cur.first(), Some(Inline::Break)) {
                cur.remove(0);
            }
            if let Some(Inline::Text(t, _)) = cur.first_mut() {
                *t = t.trim_start().to_owned();
            }
            cur.retain(|x| !matches!(x, Inline::Text(t, _) if t.is_empty()));
            if !cur.is_empty() {
                out.push(Block::Para(std::mem::take(cur)));
            }
        };
        while self.i < self.toks.len() {
            let i = self.i;
            self.i += 1;
            let style = styles.last().map(|s| s.1.clone()).unwrap_or_default();
            match &self.toks[i] {
                Tok::Text(t) => {
                    let prev_space = match cur.last() {
                        None | Some(Inline::Break) => true,
                        Some(Inline::Text(p, _)) => p.ends_with(' '),
                        Some(Inline::Emote { .. }) => false,
                    };
                    let t = collapse(t, prev_space);
                    if !t.is_empty() {
                        cur.push(Inline::Text(t, style));
                    }
                }
                Tok::Close(name) => {
                    if stop.contains(&name.as_str()) {
                        break;
                    }
                    if BLOCKS.contains(&name.as_str()) {
                        flush(&mut cur, &mut out);
                        continue;
                    }
                    if let Some(p) = styles.iter().rposition(|(n, _)| n == name) {
                        styles.truncate(p);
                    }
                }
                // 閉じタグの無い <li> の次の <li>：ここで項目を終え、list に返す
                Tok::Open(name, _) if name == "li" && stop.contains(&"li") => {
                    self.i -= 1;
                    break;
                }
                Tok::Open(name, attrs) => {
                    let name = name.clone();
                    let attrs = attrs.clone();
                    let deep = depth >= MAX_DEPTH;
                    match name.as_str() {
                        "br" => cur.push(Inline::Break),
                        "mx-reply" => self.skip_until("mx-reply"),
                        "p" | "div" | "tr" | "table" | "details" | "summary" => flush(&mut cur, &mut out),
                        "hr" => {
                            flush(&mut cur, &mut out);
                            out.push(Block::Rule);
                        }
                        "pre" => {
                            flush(&mut cur, &mut out);
                            let mut code = self.raw_text_until("pre");
                            if code.ends_with('\n') {
                                code.pop();
                            }
                            out.push(Block::Code(code));
                        }
                        h if !deep && h.len() == 2 && h.starts_with('h') && h.as_bytes()[1].is_ascii_digit() => {
                            flush(&mut cur, &mut out);
                            let level = h.as_bytes()[1] - b'0';
                            let inner = self.blocks(&[h], depth + 1);
                            let mut inl = Vec::new();
                            for b in inner {
                                if let Block::Para(mut x) = b {
                                    if !inl.is_empty() {
                                        inl.push(Inline::Break);
                                    }
                                    inl.append(&mut x);
                                }
                            }
                            if !inl.is_empty() {
                                out.push(Block::Heading(level.clamp(1, 6), inl));
                            }
                        }
                        "blockquote" if !deep => {
                            flush(&mut cur, &mut out);
                            let inner = self.blocks(&["blockquote"], depth + 1);
                            out.push(Block::Quote(inner));
                        }
                        "ul" | "ol" if !deep => {
                            flush(&mut cur, &mut out);
                            let start = get(&attrs, "start").and_then(|s| s.parse().ok()).unwrap_or(1);
                            let items = self.list(&name, depth + 1);
                            out.push(Block::List { ordered: name == "ol", start, items });
                        }
                        "img" => {
                            let alt = get(&attrs, "alt").or(get(&attrs, "title")).unwrap_or("").to_owned();
                            match get(&attrs, "src") {
                                Some(src) if src.starts_with("mxc://") && get(&attrs, "data-mx-emoticon").is_some() => {
                                    cur.push(Inline::Emote { alt, url: src.to_owned() });
                                }
                                // 外部の画像は読み込まず、代替テキストだけ出す
                                _ if !alt.is_empty() => cur.push(Inline::Text(alt, style)),
                                _ => {}
                            }
                        }
                        _ => {
                            let mut s = style;
                            match name.as_str() {
                                "b" | "strong" => s.bold = true,
                                "i" | "em" => s.italic = true,
                                "code" => s.code = true,
                                "del" | "s" | "strike" => s.strike = true,
                                "a" => {
                                    let href = get(&attrs, "href").unwrap_or("");
                                    if let Some(u) = href.strip_prefix("https://matrix.to/#/").filter(|u| u.starts_with('@')) {
                                        s.mention = Some(u.split(['?', '/']).next().unwrap_or(u).to_owned());
                                    } else if href.starts_with("https://") || href.starts_with("http://") {
                                        s.link = Some(href.to_owned());
                                    }
                                }
                                _ => {}
                            }
                            // 閉じないタグ（li などの扱いは list で）で増え続けないよう上限を置く
                            if styles.len() < 64 {
                                styles.push((name, s));
                            }
                        }
                    }
                }
            }
        }
        flush(&mut cur, &mut out);
        out
    }

    /// ul / ol の中身：li ごとにブロックを読む
    fn list(&mut self, tag: &str, depth: usize) -> Vec<Vec<Block>> {
        let mut items = Vec::new();
        while self.i < self.toks.len() {
            let i = self.i;
            self.i += 1;
            match &self.toks[i] {
                Tok::Open(n, _) if n == "li" => {
                    let item = self.blocks(&["li", tag], depth + 1);
                    items.push(item);
                    // 閉じタグ無しで親の </ul> に当たったときは、それで終わり
                    if matches!(self.toks.get(self.i - 1), Some(Tok::Close(n)) if n == tag) {
                        break;
                    }
                }
                Tok::Close(n) if n == tag => break,
                _ => {}
            }
            if items.len() >= 200 {
                self.skip_until(tag);
                break;
            }
        }
        items
    }

    fn skip_until(&mut self, tag: &str) {
        while self.i < self.toks.len() {
            let i = self.i;
            self.i += 1;
            if matches!(&self.toks[i], Tok::Close(n) if n == tag) {
                break;
            }
        }
    }

    /// pre の中の文字（タグは捨てる）
    fn raw_text_until(&mut self, tag: &str) -> String {
        let mut out = String::new();
        while self.i < self.toks.len() {
            let i = self.i;
            self.i += 1;
            match &self.toks[i] {
                Tok::Close(n) if n == tag => break,
                Tok::Text(t) => out.push_str(t),
                Tok::Open(n, _) if n == "br" => out.push('\n'),
                _ => {}
            }
        }
        out
    }
}

/// HTML を描画用の構造にする。大きすぎる・中身が無いときは None
pub fn parse(html: &str) -> Option<Vec<Block>> {
    if html.len() > MAX_LEN {
        return None;
    }
    let mut p = Parser { toks: tokenize(html), i: 0 };
    let mut blocks = Vec::new();
    // 余った閉じタグで止まっても、最後まで読む
    while p.i < p.toks.len() {
        blocks.extend(p.blocks(&[], 0));
    }
    (!blocks.is_empty()).then_some(blocks)
}

/// 書式の無い 1 段落だけか（それなら本文をそのまま出せばよい）
pub fn is_plain(blocks: &[Block]) -> bool {
    match blocks {
        [Block::Para(inl)] => inl.iter().all(|i| match i {
            Inline::Text(_, s) => *s == Style::default(),
            Inline::Break => true,
            Inline::Emote { .. } => false,
        }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Inline {
        Inline::Text(s.into(), Style::default())
    }

    #[test]
    fn inline_styles() {
        let b = parse("a <strong>b</strong> <em>c</em> <code>x&lt;y</code>").unwrap();
        let [Block::Para(inl)] = &b[..] else { panic!("{b:?}") };
        assert_eq!(inl[0], text("a "));
        assert_eq!(inl[1], Inline::Text("b".into(), Style { bold: true, ..Default::default() }));
        assert_eq!(inl[3], Inline::Text("c".into(), Style { italic: true, ..Default::default() }));
        assert_eq!(inl[5], Inline::Text("x<y".into(), Style { code: true, ..Default::default() }));
    }

    #[test]
    fn blocks_and_lists() {
        let b = parse("<h3>Title</h3><ul><li>one</li><li>two</li></ul><blockquote><p>q</p></blockquote><pre><code>fn a() {\n}\n</code></pre>").unwrap();
        assert_eq!(b[0], Block::Heading(3, vec![text("Title")]));
        assert_eq!(b[1], Block::List { ordered: false, start: 1, items: vec![vec![Block::Para(vec![text("one")])], vec![Block::Para(vec![text("two")])]] });
        assert_eq!(b[2], Block::Quote(vec![Block::Para(vec![text("q")])]));
        assert_eq!(b[3], Block::Code("fn a() {\n}".into()));
    }

    #[test]
    fn reply_fallback_and_scripts_are_dropped() {
        let b = parse("<mx-reply><blockquote>old</blockquote></mx-reply>new<script>alert(1)</script>").unwrap();
        // script は解釈しないタグなので、中の文字が残るだけ（実行はしない）
        assert_eq!(b, vec![Block::Para(vec![text("new"), text("alert(1)")])]);
    }

    #[test]
    fn links_mentions_and_images() {
        let b = parse("<a href=\"https://matrix.to/#/@alice:example.org\">Alice</a> <a href=\"javascript:x\">bad</a> <a href=\"https://e.org\">ok</a> <img src=\"https://evil.example/t.png\" alt=\"pic\"><img data-mx-emoticon src=\"mxc://e.org/c\" alt=\":c:\">").unwrap();
        let [Block::Para(inl)] = &b[..] else { panic!() };
        assert!(matches!(&inl[0], Inline::Text(t, s) if t == "Alice" && s.mention.as_deref() == Some("@alice:example.org")));
        assert!(matches!(&inl[2], Inline::Text(t, s) if t == "bad" && s.link.is_none()));
        assert!(matches!(&inl[4], Inline::Text(t, s) if t == "ok" && s.link.as_deref() == Some("https://e.org")));
        assert!(matches!(&inl[6], Inline::Text(t, _) if t == "pic"));
        assert!(matches!(&inl[7], Inline::Emote { url, .. } if url == "mxc://e.org/c"));
    }

    #[test]
    fn breaks_and_plain() {
        let b = parse("line1<br />line2").unwrap();
        assert_eq!(b, vec![Block::Para(vec![text("line1"), Inline::Break, text("line2")])]);
        assert!(is_plain(&b));
        assert!(!is_plain(&parse("<b>x</b>").unwrap()));
    }

    #[test]
    fn broken_html_does_not_panic() {
        for h in ["<b>unclosed", "</ul></li>x", "<ul><li>a<li>b</ul>c", "<a href='x", "<<>>&#xffffffff;&bogus;", "<ol start=3><li>x</ol>", &"<blockquote>".repeat(100)] {
            let _ = parse(h);
        }
        let b = parse("<ul><li>a<li>b</ul>c").unwrap();
        assert!(matches!(&b[0], Block::List { items, .. } if items.len() == 2));
        assert_eq!(parse("&amp;&#39;&#x41;&nbsp;b").unwrap(), vec![Block::Para(vec![text("&'A\u{a0}b")])]);
    }
}
