//! 見た目の部品：アイコン、吹き出し、日付の区切りなど。

use std::sync::Arc;

use chrono::{DateTime, Local, TimeZone};
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Frame, Layout, Margin, RichText, Sense, Stroke, Ui,
    vec2,
};

/// 色のテーマ：(本体の色, 影の色)。0 なら標準の青
static ACCENT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn set_accent(c: Option<(Color32, Color32)>) {
    let v = c.map_or(0, |(a, b)| {
        1 << 48 | u64::from(u32::from_be_bytes([0, a.r(), a.g(), a.b()])) << 24 | u64::from(u32::from_be_bytes([0, b.r(), b.g(), b.b()]))
    });
    ACCENT.store(v, std::sync::atomic::Ordering::Relaxed);
}

pub fn accent() -> Option<(Color32, Color32)> {
    let v = ACCENT.load(std::sync::atomic::Ordering::Relaxed);
    if v == 0 {
        return None;
    }
    let c = |x: u64| Color32::from_rgb((x >> 16) as u8, (x >> 8) as u8, x as u8);
    Some((c(v >> 24 & 0xFF_FFFF), c(v & 0xFF_FFFF)))
}

/// 2 色を t（0〜1）で混ぜる
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// 明るい色か（上に載せる文字を黒にするか白にするか）
pub fn is_light(c: Color32) -> bool {
    0.299 * f32::from(c.r()) + 0.587 * f32::from(c.g()) + 0.114 * f32::from(c.b()) > 150.0
}

/// ユーザー ID から決まる色（名前とアイコンの背景に使う）
pub fn user_color(id: &str, dark: bool) -> Color32 {
    const DARK: [Color32; 8] = [
        Color32::from_rgb(120, 180, 255),
        Color32::from_rgb(110, 210, 150),
        Color32::from_rgb(240, 160, 90),
        Color32::from_rgb(220, 130, 220),
        Color32::from_rgb(240, 200, 90),
        Color32::from_rgb(110, 200, 220),
        Color32::from_rgb(250, 130, 140),
        Color32::from_rgb(170, 160, 250),
    ];
    const LIGHT: [Color32; 8] = [
        Color32::from_rgb(30, 100, 200),
        Color32::from_rgb(20, 130, 70),
        Color32::from_rgb(190, 90, 20),
        Color32::from_rgb(160, 50, 160),
        Color32::from_rgb(150, 110, 0),
        Color32::from_rgb(10, 120, 140),
        Color32::from_rgb(200, 40, 60),
        Color32::from_rgb(90, 70, 200),
    ];
    let h = id.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ u32::from(b));
    let i = (h % 8) as usize;
    if dark { DARK[i] } else { LIGHT[i] }
}

/// 表示名が無いときの短い名前（@alice:example.org → alice）
pub fn short_name(user_id: &str) -> &str {
    user_id.trim_start_matches('@').split(':').next().unwrap_or(user_id)
}

/// 丸いアイコン。画像が無ければ頭文字を色付きの丸に描く
pub fn avatar(ui: &mut Ui, key: &str, name: &str, img: Option<&Arc<[u8]>>, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    paint_avatar(ui, rect, key, name, img, size / 2.0);
    resp
}

/// rect にアイコンを描く。radius が rect の半分なら丸、小さければ角丸の四角
pub fn paint_avatar(ui: &Ui, rect: egui::Rect, key: &str, name: &str, img: Option<&Arc<[u8]>>, radius: f32) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let cr = CornerRadius::same(radius.min(127.0) as u8);
    match img {
        Some(bytes) => {
            egui::Image::from_bytes(format!("bytes://avatar/{key}"), egui::load::Bytes::Shared(bytes.clone()))
                .corner_radius(cr)
                .paint_at(ui, rect);
        }
        None => {
            let dark = ui.visuals().dark_mode;
            // 透明度を下げずに暗くする（gamma_multiply だと半透明になる）
            let k = if dark { 0.55 } else { 0.85 };
            let c = user_color(key, dark);
            let bg = Color32::from_rgb(
                (f32::from(c.r()) * k) as u8,
                (f32::from(c.g()) * k) as u8,
                (f32::from(c.b()) * k) as u8,
            );
            ui.painter().rect_filled(rect, cr, bg);
            let initial: String = name
                .trim_start_matches(['@', '#', '!'])
                .chars()
                .next()
                .map(|c| c.to_uppercase().collect())
                .unwrap_or_default();
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                initial,
                FontId::proportional(rect.height() * 0.48),
                Color32::WHITE,
            );
        }
    }
}

/// 左端のスペース列のボタン（角丸アイコン。選択中は左に印）
pub fn space_button(ui: &mut Ui, selected: bool, key: &str, name: &str, img: Option<&Arc<[u8]>>) -> egui::Response {
    let size = 40.0;
    let (outer, resp) = ui.allocate_exact_size(vec2(ui.available_width(), size + 8.0), Sense::click());
    let rect = egui::Rect::from_center_size(outer.center(), vec2(size, size));
    if selected || resp.hovered() {
        let bar_h = if selected { size * 0.8 } else { size * 0.35 };
        let bar = egui::Rect::from_center_size(egui::pos2(outer.left() + 2.0, outer.center().y), vec2(4.0, bar_h));
        ui.painter().rect_filled(bar, 2.0, ui.visuals().text_color());
    }
    paint_avatar(ui, rect, key, name, img, if selected { 12.0 } else { 20.0 });
    resp.on_hover_text(name)
}

/// 吹き出し。自分のものは右寄せ・色付き、相手のものは左寄せ
pub fn bubble(ui: &mut Ui, own: bool, highlight: bool, max_w: f32, add: impl FnOnce(&mut Ui)) -> egui::Response {
    let dark = ui.visuals().dark_mode;
    // 背景を透かしているときは吹き出しも少し透かす（文字は不透明のまま）
    let alpha = f32::from(ui.visuals().panel_fill.a()) / 255.0;
    let fill = match (own, dark, accent()) {
        (true, true, Some((_, shade))) => shade,
        (true, false, Some((main, _))) => mix(Color32::WHITE, main, 0.24),
        (true, true, None) => Color32::from_rgb(36, 84, 148),
        (true, false, None) => Color32::from_rgb(210, 229, 255),
        (false, true, _) => Color32::from_rgb(46, 48, 54),
        (false, false, _) => Color32::from_rgb(232, 234, 239),
    }
    .gamma_multiply((alpha + 1.0) / 2.0);
    let radius = if own {
        CornerRadius { nw: 14, ne: 4, sw: 14, se: 14 }
    } else {
        CornerRadius { nw: 4, ne: 14, sw: 14, se: 14 }
    };
    // 吹き出し全体でクリックを受ける（中のボタン・画像が優先）
    ui.scope_builder(egui::UiBuilder::new().sense(Sense::click()), |ui| {
        let hovered = ui.response().hovered();
        let stroke = if highlight {
            Stroke::new(2.0, ui.visuals().selection.stroke.color)
        } else if hovered {
            Stroke::new(1.0, ui.visuals().widgets.hovered.bg_stroke.color)
        } else {
            Stroke::NONE
        };
        Frame::new()
            .fill(fill)
            .stroke(stroke)
            .corner_radius(radius)
            .inner_margin(Margin::symmetric(11, 7))
            .show(ui, |ui| {
                ui.set_max_width(max_w);
                if own && dark {
                    // 色の濃い吹き出しの上では文字を明るくして読みやすくする
                    ui.visuals_mut().override_text_color = Some(Color32::from_rgb(238, 243, 252));
                }
                let align = if own { Align::Max } else { Align::Min };
                ui.with_layout(Layout::top_down(align), add);
            });
    })
    .response
}

pub fn local_time(ts: u64) -> DateTime<Local> {
    Local.timestamp_millis_opt(ts as i64).single().unwrap_or_else(Local::now)
}

pub fn same_day(a: u64, b: u64) -> bool {
    local_time(a).date_naive() == local_time(b).date_naive()
}

pub fn clock(ts: u64) -> String {
    local_time(ts).format("%H:%M").to_string()
}

/// 日付の区切り線（Today / Yesterday / 2026-12-01 (Tue)）
pub fn date_divider(ui: &mut Ui, ts: u64) {
    let d = local_time(ts).date_naive();
    let today = Local::now().date_naive();
    let label = if d == today {
        "Today".to_owned()
    } else if today.pred_opt() == Some(d) {
        "Yesterday".to_owned()
    } else {
        d.format("%Y-%m-%d (%a)").to_string()
    };
    ui.add_space(10.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    let painter = ui.painter();
    let color = ui.visuals().weak_text_color();
    let galley = painter.layout_no_wrap(label, FontId::proportional(11.5), color);
    let c = rect.center();
    let half = galley.size().x / 2.0 + 10.0;
    let stroke = Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color);
    painter.hline(rect.left()..=c.x - half, c.y, stroke);
    painter.hline(c.x + half..=rect.right(), c.y, stroke);
    painter.galley(c - galley.size() / 2.0, galley, color);
    ui.add_space(4.0);
}

/// 左の一覧の 1 行（アイコン＋名前）。行全体がクリックできる
pub fn list_row(
    ui: &mut Ui,
    selected: bool,
    key: &str,
    name: &str,
    img: Option<&Arc<[u8]>>,
    badge: &str,
    unread: usize,
) -> egui::Response {
    let h = 40.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    let v = ui.visuals();
    if selected {
        ui.painter().rect_filled(rect, 8.0, v.selection.bg_fill);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, v.widgets.hovered.weak_bg_fill);
    }
    let text_color = if selected { v.selection.stroke.color } else { v.text_color() };
    let inner = rect.shrink2(vec2(6.0, 4.0));
    // 右端の印の場所を先に確保し、名前はその手前で省略表示する
    let badge_w = if badge.is_empty() { 0.0 } else { 22.0 };
    // 未読数の丸（名前と印のあいだ）
    let count = match unread {
        0 => None,
        1..=99 => Some(unread.to_string()),
        _ => Some("99+".to_owned()),
    };
    let pill_font = FontId::proportional(11.0);
    let pill_w = count.as_ref().map_or(0.0, |c| {
        let w = ui.painter().layout_no_wrap(c.clone(), pill_font.clone(), Color32::WHITE).size().x;
        (w + 10.0).max(18.0)
    });
    let badge_w = badge_w + if pill_w > 0.0 { pill_w + 4.0 } else { 0.0 };
    let av = egui::Rect::from_min_size(egui::pos2(inner.left(), inner.center().y - 15.0), vec2(30.0, 30.0));
    paint_avatar(ui, av, key, name, img, 15.0);
    let text_rect = egui::Rect::from_min_max(
        egui::pos2(av.right() + 8.0, inner.top()),
        egui::pos2(inner.right() - badge_w, inner.bottom()),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new().max_rect(text_rect).layout(Layout::left_to_right(Align::Center)),
    );
    let mut label = RichText::new(name).color(text_color);
    if count.is_some() {
        label = label.strong();
    }
    child.add(egui::Label::new(label).selectable(false).truncate());
    if let Some(c) = &count {
        let right = inner.right() - if badge.is_empty() { 0.0 } else { 22.0 };
        let pill = egui::Rect::from_min_size(egui::pos2(right - pill_w, inner.center().y - 9.0), vec2(pill_w, 18.0));
        ui.painter().rect_filled(pill, 9.0, Color32::from_rgb(220, 70, 60));
        ui.painter().text(pill.center(), egui::Align2::CENTER_CENTER, c, pill_font, Color32::WHITE);
    }
    if !badge.is_empty() {
        ui.painter().text(
            egui::pos2(inner.right() - 11.0, inner.center().y),
            egui::Align2::CENTER_CENTER,
            badge,
            FontId::proportional(11.0),
            ui.visuals().weak_text_color(),
        );
    }
    resp.on_hover_text(name)
}

/// オン／オフのスイッチ
pub fn toggle(ui: &mut Ui, on: &mut bool) -> egui::Response {
    let size = vec2(ui.spacing().interact_size.y * 1.9, ui.spacing().interact_size.y);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool(resp.id, *on);
        let v = ui.style().interact_selectable(&resp, *on);
        let radius = rect.height() / 2.0;
        let fill = if *on { ui.visuals().selection.bg_fill } else { v.bg_fill };
        ui.painter().rect(rect, radius, fill, v.bg_stroke, egui::StrokeKind::Inside);
        let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
        ui.painter().circle(egui::pos2(x, rect.center().y), radius * 0.75, Color32::WHITE, Stroke::NONE);
    }
    resp
}

/// 設定の 1 行：左に名前と説明、右に操作部品
pub fn setting_row(ui: &mut Ui, title: &str, desc: &str, control: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        let text_w = (ui.available_width() - 160.0).max(160.0);
        ui.vertical(|ui| {
            ui.set_width(text_w);
            ui.label(RichText::new(title).strong());
            if !desc.is_empty() {
                ui.add(egui::Label::new(RichText::new(desc).weak()).wrap());
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), control);
    });
}

/// 設定のまとまりを囲む枠
pub fn card(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.add_space(4.0);
    ui.label(RichText::new(title).size(15.0).strong());
    ui.add_space(2.0);
    Frame::new()
        // ライトモードでは入力欄（白）が埋もれないよう少し濃い灰色にする
        .fill(if ui.visuals().dark_mode { ui.visuals().faint_bg_color } else { Color32::from_gray(236) })
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            add(ui);
        });
    ui.add_space(8.0);
}
