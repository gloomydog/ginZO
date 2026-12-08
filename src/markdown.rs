//! 送信するメッセージの本文を HTML（formatted_body）にする。
//! Markdown の書式・カスタム絵文字・メンションを HTML にし、入力された生の HTML は文字として扱う。
//! 1 行の改行もそのまま改行にする（チャットでは段落より改行が普通なので）。

use pulldown_cmark::{CowStr, Event, Options, Parser, Tag, TagEnd};

/// メンションのリンク先
pub fn mention_href(user_id: &str) -> String {
    format!("https://matrix.to/#/{user_id}")
}

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// 文字列の一部をメンション・カスタム絵文字の HTML にする。使ったら used を立てる
/// mentions: (本文に入れた表示名, ユーザー ID)
fn inline_html(
    text: &str,
    emote: &dyn Fn(&str) -> Option<String>,
    mentions: &[(String, String)],
    used: &mut bool,
) -> String {
    let mut out = String::new();
    let mut rest = text;
    loop {
        // いちばん先に出てくるメンション（同じ位置なら長い名前を優先）
        let hit = mentions
            .iter()
            .filter(|(name, _)| !name.is_empty())
            .filter_map(|(name, id)| rest.find(name.as_str()).map(|p| (p, name, id)))
            .min_by(|a, b| a.0.cmp(&b.0).then(b.1.len().cmp(&a.1.len())));
        let Some((p, name, id)) = hit else { break };
        out.push_str(&plain_part(&rest[..p], emote, used));
        out.push_str(&format!("<a href=\"{}\">{}</a>", escape(&mention_href(id)), escape(name)));
        *used = true;
        rest = &rest[p + name.len()..];
    }
    out.push_str(&plain_part(rest, emote, used));
    out
}

fn plain_part(s: &str, emote: &dyn Fn(&str) -> Option<String>, used: &mut bool) -> String {
    match emote(s) {
        Some(h) => {
            *used = true;
            h
        }
        None => escape(s),
    }
}

/// 本文を HTML にする。書式・絵文字・メンションのどれも無ければ None（プレーンテキストのまま送る）。
/// markdown が false なら書式は解釈せず、絵文字とメンションだけ HTML にする
pub fn to_html(
    body: &str,
    markdown: bool,
    emote: &dyn Fn(&str) -> Option<String>,
    mentions: &[(String, String)],
) -> Option<String> {
    let mut used = false;
    if !markdown {
        let html = body
            .split('\n')
            .map(|l| inline_html(l, emote, mentions, &mut used))
            .collect::<Vec<_>>()
            .join("<br>");
        return used.then_some(html);
    }
    let mut rich = false;
    let mut in_code = 0usize;
    let mut events = Vec::new();
    for ev in Parser::new_ext(body, Options::ENABLE_STRIKETHROUGH) {
        let ev = match ev {
            Event::Start(tag) => {
                match &tag {
                    Tag::Paragraph => {}
                    Tag::CodeBlock(_) => {
                        in_code += 1;
                        rich = true;
                    }
                    _ => rich = true,
                }
                // 画像は外部のサーバーから読ませることになるので、リンクとして出す
                match tag {
                    Tag::Image { link_type, dest_url, title, id } => {
                        Event::Start(Tag::Link { link_type, dest_url, title, id })
                    }
                    t => Event::Start(t),
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code = in_code.saturating_sub(1);
                Event::End(TagEnd::CodeBlock)
            }
            Event::End(TagEnd::Image) => Event::End(TagEnd::Link),
            Event::Text(s) if in_code == 0 => Event::Html(CowStr::from(inline_html(&s, emote, mentions, &mut used))),
            // 入力された HTML はタグとして通さず、そのまま文字で見せる
            Event::Html(s) | Event::InlineHtml(s) => Event::Text(s),
            Event::SoftBreak => Event::HardBreak,
            Event::Code(s) => {
                rich = true;
                Event::Code(s)
            }
            Event::FootnoteReference(s) | Event::InlineMath(s) | Event::DisplayMath(s) => Event::Text(s),
            e => e,
        };
        events.push(ev);
    }
    if !rich && !used {
        return None;
    }
    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, events.into_iter());
    let html = html.trim_end().to_owned();
    // 段落 1 つだけなら <p> を外す（多くのクライアントの送り方に合わせる）
    match html.strip_prefix("<p>").and_then(|h| h.strip_suffix("</p>")) {
        Some(inner) if !inner.contains("<p>") => Some(inner.to_owned()),
        _ => Some(html),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn plain_text_stays_plain() {
        assert_eq!(to_html("hello world", true, &none, &[]), None);
        assert_eq!(to_html("line 1\nline 2", true, &none, &[]), None);
        assert_eq!(to_html("こんにちは", true, &none, &[]), None);
    }

    #[test]
    fn formats_markdown() {
        assert_eq!(to_html("**bold** text", true, &none, &[]).unwrap(), "<strong>bold</strong> text");
        assert_eq!(to_html("use `x < y`", true, &none, &[]).unwrap(), "use <code>x &lt; y</code>");
        assert!(to_html("```\nfn a() {}\n```", true, &none, &[]).unwrap().contains("<pre><code>fn a() {}"));
        assert!(to_html("> quote", true, &none, &[]).unwrap().contains("<blockquote>"));
        assert_eq!(to_html("~~gone~~", true, &none, &[]).unwrap(), "<del>gone</del>");
    }

    #[test]
    fn raw_html_is_escaped() {
        let h = to_html("**x** <script>alert(1)</script>", true, &none, &[]).unwrap();
        assert!(!h.contains("<script>"));
        assert!(h.contains("&lt;script&gt;"));
        // 書式が無ければ HTML は作らない（本文にそのまま入る）
        assert_eq!(to_html("<b>hi</b>", true, &none, &[]), None);
    }

    #[test]
    fn newlines_become_breaks() {
        let h = to_html("*a*\nb", true, &none, &[]).unwrap();
        assert!(h.contains("<br />"), "{h}");
    }

    #[test]
    fn images_become_links() {
        let h = to_html("![x](https://example.org/a.png)", true, &none, &[]).unwrap();
        assert!(!h.contains("<img"), "{h}");
        assert!(h.contains("<a href=\"https://example.org/a.png\">x</a>"), "{h}");
    }

    #[test]
    fn mentions_become_links() {
        let m = vec![("Alice".to_owned(), "@alice:example.org".to_owned())];
        assert_eq!(
            to_html("hi Alice!", true, &none, &m).unwrap(),
            "hi <a href=\"https://matrix.to/#/@alice:example.org\">Alice</a>!"
        );
        // Markdown を使わないときも
        assert_eq!(
            to_html("Alice <b>", false, &none, &m).unwrap(),
            "<a href=\"https://matrix.to/#/@alice:example.org\">Alice</a> &lt;b&gt;"
        );
        // コードの中はリンクにしない
        assert_eq!(to_html("`Alice`", true, &none, &m).unwrap(), "<code>Alice</code>");
    }

    #[test]
    fn emotes_are_used() {
        let e = |s: &str| s.contains(":cat:").then(|| escape(s).replace(":cat:", "<img alt=\":cat:\">"));
        assert_eq!(to_html("a :cat:", true, &e, &[]).unwrap(), "a <img alt=\":cat:\">");
        assert_eq!(to_html("a :cat:", false, &e, &[]).unwrap(), "a <img alt=\":cat:\">");
    }
}
