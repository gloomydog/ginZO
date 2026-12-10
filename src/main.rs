#![recursion_limit = "256"]

mod backend;
mod demo;
mod emoji;
mod i18n;
mod markdown;
mod richtext;
mod net;
mod sandbox;
mod screenlock;
mod secure;
mod vault;
mod widgets;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc as std_mpsc;

use i18n::{t, tf};
use backend::{Alert, AlertKind, Cmd, Ev, InviteEntry, MediaKind, Member, Msg, Reaction, RoomEntry, Trust, VerifyUi};
use emoji::{Emote, Pack, PackSource};
use net::{Accent, Settings, Theme};
use eframe::egui::{self, FontData, FontFamily};
use eframe::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
use matrix_sdk::ruma::{OwnedDeviceId, OwnedEventId, OwnedRoomId, OwnedUserId};
use tokio::sync::mpsc;
use zeroize::{Zeroize, Zeroizing};

/// アプリのアイコン（ウィンドウ・ログイン画面）
const ICON_PNG: &[u8] = include_bytes!("../assets/icon-256.png");

/// 色のテーマのアイコン（犬の色違い）
fn accent_icon(a: Accent) -> (&'static str, &'static [u8]) {
    match a {
        Accent::Classic => ("bytes://app-icon.png", ICON_PNG),
        Accent::Red => ("bytes://shiba-red.png", include_bytes!("../assets/themes/shiba-red-256.png")),
        Accent::Blue => ("bytes://shiba-blue.png", include_bytes!("../assets/themes/shiba-blue-256.png")),
        Accent::Brown => ("bytes://shiba-brown.png", include_bytes!("../assets/themes/shiba-brown-256.png")),
        Accent::Green => ("bytes://shiba-green.png", include_bytes!("../assets/themes/shiba-green-256.png")),
        Accent::Purple => ("bytes://shiba-purple.png", include_bytes!("../assets/themes/shiba-purple-256.png")),
    }
}

/// 色のテーマの (本体の色, 影の色)。アイコンの毛の色から取った
fn accent_colors(a: Accent) -> Option<(egui::Color32, egui::Color32)> {
    use egui::Color32 as C;
    Some(match a {
        Accent::Classic => return None,
        Accent::Red => (C::from_rgb(0xC0, 0x2A, 0x30), C::from_rgb(0x74, 0x19, 0x1D)),
        Accent::Blue => (C::from_rgb(0x2B, 0x54, 0xB8), C::from_rgb(0x1A, 0x32, 0x6F)),
        Accent::Brown => (C::from_rgb(0x92, 0x5E, 0x2E), C::from_rgb(0x58, 0x38, 0x1B)),
        Accent::Green => (C::from_rgb(0x8D, 0xBE, 0x2D), C::from_rgb(0x55, 0x73, 0x1B)),
        Accent::Purple => (C::from_rgb(0x84, 0x42, 0xAC), C::from_rgb(0x50, 0x28, 0x68)),
    })
}

fn accent_name(a: Accent) -> &'static str {
    match a {
        Accent::Classic => t("Classic"),
        Accent::Red => t("Red"),
        Accent::Blue => t("Blue"),
        Accent::Brown => t("Brown"),
        Accent::Green => t("Green"),
        Accent::Purple => t("Purple"),
    }
}

/// 上のバー・左のスペース列・入力欄のバーの枠。色のテーマではテーマの色で塗る
fn bar_frame(ui: &egui::Ui, opacity: f32) -> egui::Frame {
    let f = egui::Frame::side_top_panel(ui.style());
    match widgets::accent() {
        Some((main, shade)) => {
            let fill = if ui.visuals().dark_mode {
                shade
            } else {
                widgets::mix(egui::Color32::WHITE, main, 0.38)
            };
            f.fill(fill.gamma_multiply(opacity.clamp(0.3, 1.0)))
        }
        None => f,
    }
}

/// 白い文字を載せるボタンの色
fn accent_button() -> egui::Color32 {
    widgets::accent().map_or(egui::Color32::from_rgb(40, 110, 200), |(main, shade)| widgets::mix(shade, main, 0.45))
}

/// いま使っている色のテーマ（ロゴの描画用）
static ACCENT_NOW: std::sync::Mutex<Accent> = std::sync::Mutex::new(Accent::Classic);
/// デスクトップの .desktop ファイル（ginzo.desktop）と合わせる ID
const APP_ID: &str = "ginzo";

/// ウィンドウ・通知に使うデスクトップ ID。Flatpak の中では .desktop が
/// アプリ ID（io.github.gloomydog.ginZO）の名前で入るので、FLATPAK_ID に合わせる
pub(crate) fn desktop_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| std::env::var("FLATPAK_ID").unwrap_or_else(|_| APP_ID.to_owned()))
}
/// 画面に出すアプリ名
const APP_NAME: &str = "ginZO";

fn main() -> eframe::Result {
    // 外部アプリ（ブラウザ・画像ビューア）を起動する係として呼ばれたとき
    if std::env::args_os().nth(1).is_some_and(|a| a == sandbox::OPENER_ARG) {
        sandbox::opener_main();
        return Ok(());
    }
    // スレッドを作る前に：コアダンプ禁止 → 起動係を起こす → Landlock でファイルアクセスを制限
    sandbox::harden_process();
    if std::env::var_os("GINZO_DEMO").is_none() {
        backend::migrate_old_data_dir();
        if let Err(e) = secure::private_dir(&backend::data_dir()) {
            eprintln!("data dir: {e}");
        }
        sandbox::start_opener();
        sandbox::restrict();
    }
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1100.0, 760.0])
        .with_min_inner_size([640.0, 420.0])
        .with_app_id(desktop_id())
        .with_transparent(true);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON_PNG) {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let (ev_tx, ev_rx) = std_mpsc::channel();

    eframe::run_native(
        APP_NAME,
        eframe::NativeOptions {
            // 背景を透かせるように、透過可能なウィンドウを作る（不透明度 100% なら見た目は普通）
            viewport,
            ..Default::default()
        },
        Box::new(move |cc| {
            load_cjk_font(&cc.egui_ctx);
            egui_extras::install_image_loaders(&cc.egui_ctx);
            // GINZO_DEMO=1：サンプルデータで画面だけ表示（サーバーにもローカルデータにも触れない）
            if std::env::var_os("GINZO_DEMO").is_some() {
                let mut app = App::new(cmd_tx, ev_rx);
                app.demo();
                return Ok(Box::new(app));
            }
            let ctx = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                // チャットの通信には 2 スレッドで足りる（CPU 数ぶん作るとメモリが増える）
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(backend::run(cmd_rx, ev_tx, ctx));
            });
            Ok(Box::new(App::new(cmd_tx, ev_rx)))
        }),
    )
}

/// アプリのロゴ（柴犬）。暗いテーマでは黒い顔が沈まないよう、明るい円の上に描く
fn app_logo(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let accent = ACCENT_NOW.lock().map(|a| *a).unwrap_or_default();
    // 白黒のアイコンは暗い背景だと見えにくいので、明るい丸を敷く
    if ui.visuals().dark_mode && accent == Accent::Classic {
        ui.painter().circle_filled(rect.center(), size * 0.5, egui::Color32::from_gray(232));
    }
    let (uri, bytes) = accent_icon(accent);
    egui::Image::from_bytes(uri, bytes)
        .fit_to_exact_size(rect.size() * 0.92)
        .paint_at(ui, egui::Rect::from_center_size(rect.center(), rect.size() * 0.92));
}

/// 言語の切り替え（English / 日本語）。変わったら true
fn language_picker(ui: &mut egui::Ui, lang: &mut i18n::Language) -> bool {
    let before = *lang;
    for (l, label) in [(i18n::Language::English, "English"), (i18n::Language::Japanese, "日本語")] {
        if ui.add_sized([90.0, 28.0], egui::Button::selectable(*lang == l, label)).clicked() {
            *lang = l;
        }
    }
    *lang != before
}

/// egui の標準フォントには日本語が無いので、システムの CJK フォントを読み込む
/// 太字のフォント（FontFamily::Name("bold")）を読み込めたか
static BOLD_FONT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// システムのフォントファイルを割り当てて使う（使う字形のページだけがメモリに載る）
fn map_font(path: &str) -> Option<&'static [u8]> {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: システムのフォントファイルは実行中に書き換えられない前提。
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    Some(&Box::leak(Box::new(map))[..])
}

/// 書式付きメッセージの太字用。英字の太字と CJK の太字を "bold" の系列に入れる
fn load_bold_font(ctx: &egui::Context) {
    const LATIN: &[&str] = &[
        "/usr/share/fonts/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/google-noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Bold.ttf",
    ];
    const CJK: &[&str] = &[
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Bold.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJKjp-Bold.otf",
    ];
    let mut any = false;
    for (name, list) in [("bold-latin", LATIN), ("bold-cjk", CJK)] {
        if let Some(bytes) = list.iter().find_map(|p| map_font(p)) {
            ctx.add_font(FontInsert::new(
                name,
                FontData::from_static(bytes),
                vec![InsertFontFamily { family: FontFamily::Name("bold".into()), priority: FontPriority::Lowest }],
            ));
            any = true;
        }
    }
    BOLD_FONT.store(any, std::sync::atomic::Ordering::Relaxed);
}

fn load_cjk_font(ctx: &egui::Context) {
    load_bold_font(ctx);
    const CANDIDATES: &[&str] = &[
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", // Debian/Ubuntu
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",      // Arch
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc", // Fedora
        "/usr/share/fonts/noto-cjk/NotoSansCJKjp-Regular.otf",
        "/usr/share/fonts/truetype/fonts-japanese-gothic.ttf",
    ];
    for path in CANDIDATES {
        let Ok(file) = std::fs::File::open(path) else { continue };
        // 20MB 近いフォントを読み込まず、ファイルを割り当てて使う（使う字形のページだけがメモリに載る）
        // SAFETY: システムのフォントファイルは実行中に書き換えられない前提。
        let Ok(map) = (unsafe { memmap2::Mmap::map(&file) }) else { continue };
        let bytes: &'static [u8] = &Box::leak(Box::new(map))[..];
        {
            ctx.add_font(FontInsert::new(
                "cjk",
                FontData::from_static(bytes),
                vec![
                    InsertFontFamily { family: FontFamily::Proportional, priority: FontPriority::Lowest },
                    InsertFontFamily { family: FontFamily::Monospace, priority: FontPriority::Lowest },
                ],
            ));
            return;
        }
    }
    eprintln!("No CJK font found (install Noto Sans CJK)");
}

#[derive(Default)]
struct RoomView {
    msgs: Vec<Msg>,
    seen: HashSet<OwnedEventId>,
    /// さらに遡るためのトークン。None で終端
    prev: Option<String>,
    history_requested: bool,
    at_start: bool,
    /// 対象より先に届いた編集・削除
    pending_edits: HashMap<OwnedEventId, Msg>,
    pending_deletes: HashSet<OwnedEventId>,
    /// 対象より先に届いたリアクション・投票の回答・締め切り
    pending_reactions: HashMap<OwnedEventId, Vec<Msg>>,
}

impl RoomView {
    /// 新しいメッセージを取り込む。編集・削除は対象のメッセージに反映する
    fn ingest(&mut self, msgs: Vec<Msg>, older: bool) {
        let mut plain = Vec::new();
        let mut actions = Vec::new();
        // 復号できなかった表示は、あとから復号できた版が届いたら差し替える。付いていたリアクションは引き継ぐ
        let mut unlocked: Vec<(OwnedEventId, Vec<Reaction>)> = Vec::new();
        for m in msgs {
            if !self.seen.insert(m.event_id.clone()) {
                let old = self.msgs.iter().position(|o| o.event_id == m.event_id && o.trust == Trust::Locked && !o.deleted);
                let Some(i) = old.filter(|_| m.trust != Trust::Locked) else { continue };
                unlocked.push((m.event_id.clone(), self.msgs.remove(i).reactions));
            }
            if m.edit_of.is_some() || m.redacts.is_some() || m.reaction.is_some() || m.vote.is_some() || m.ends_poll.is_some() {
                actions.push(m);
            } else {
                plain.push(m);
            }
        }
        let ids: Vec<OwnedEventId> = plain.iter().map(|m| m.event_id.clone()).collect();
        if older {
            self.msgs.splice(0..0, plain);
        } else {
            self.msgs.extend(plain);
        }
        if !unlocked.is_empty() {
            for (id, reactions) in unlocked {
                if let Some(m) = self.msgs.iter_mut().find(|m| m.event_id == id) {
                    m.reactions = reactions;
                }
            }
            self.msgs.sort_by_key(|m| m.ts);
        }
        for id in ids {
            if let Some(e) = self.pending_edits.remove(&id) {
                self.apply(e);
            }
            if self.pending_deletes.remove(&id) {
                self.mark_deleted(&id);
            }
            for r in self.pending_reactions.remove(&id).unwrap_or_default() {
                self.apply(r);
            }
        }
        for a in actions {
            self.apply(a);
        }
    }

    fn apply(&mut self, a: Msg) {
        if let Some(t) = a.redacts.clone() {
            if !self.remove_reaction(&t) && !self.mark_deleted(&t) {
                self.pending_deletes.insert(t);
            }
            return;
        }
        if let Some((target, key, shortcode)) = a.reaction.clone() {
            // 先に取り消し（削除）が届いていたリアクションは数えない
            if self.pending_deletes.remove(&a.event_id) {
                return;
            }
            match self.msgs.iter_mut().find(|m| m.event_id == target) {
                Some(m) if !m.deleted => {
                    let by = (a.sender_id.clone(), a.event_id.clone());
                    match m.reactions.iter_mut().find(|r| r.key == key) {
                        Some(r) => {
                            // 同じ人の同じリアクションは 1 回だけ数える
                            if !r.by.iter().any(|(u, _)| u == &a.sender_id) {
                                r.by.push(by);
                            }
                            if r.shortcode.is_none() {
                                r.shortcode = shortcode;
                            }
                        }
                        None => m.reactions.push(Reaction { key, shortcode, by: vec![by] }),
                    }
                }
                Some(_) => {}
                None => self.pending_reactions.entry(target).or_default().push(a),
            }
            return;
        }
        // 投票の回答・締め切り
        if let Some(target) = a.vote.clone().map(|v| v.0).or(a.ends_poll.clone()) {
            match self.msgs.iter_mut().find(|m| m.event_id == target) {
                Some(m) => {
                    let sender_ok = a.ends_poll.is_none() || a.sender_id == m.sender_id;
                    if let Some(p) = m.poll.as_mut().filter(|_| !m.deleted && sender_ok) {
                        match a.vote {
                            Some((_, picks)) => p.add_vote(a.sender_id, a.ts, picks),
                            None => {
                                // 締め切りは投票を作った人のものだけ。締め切り後の回答は数えない
                                if p.ended.is_none_or(|e| a.ts < e) {
                                    p.ended = Some(a.ts);
                                    p.votes.retain(|_, (t, _)| *t <= a.ts);
                                }
                            }
                        }
                    }
                }
                None => self.pending_reactions.entry(target).or_default().push(a),
            }
            return;
        }
        let Some(t) = a.edit_of.clone() else { return };
        match self.msgs.iter_mut().find(|m| m.event_id == t) {
            Some(m) => {
                // 本人の編集だけ、新しいものだけ反映する
                if m.sender_id == a.sender_id && !m.deleted && m.edited.is_none_or(|e| e <= a.ts) {
                    m.body = a.body;
                    m.rich = a.rich;
                    m.emotes = a.emotes;
                    m.edited = Some(a.ts);
                    // 投票の編集：回答と締め切りは残して、質問と選択肢を入れ替える
                    if let (Some(old), Some(new)) = (m.poll.as_mut(), a.poll) {
                        let (votes, ended) = (std::mem::take(&mut old.votes), old.ended);
                        **old = *new;
                        old.votes = votes;
                        old.ended = ended;
                    }
                }
            }
            None => {
                if self.pending_edits.get(&t).is_none_or(|p| p.ts <= a.ts) {
                    self.pending_edits.insert(t, a);
                }
            }
        }
    }

    /// リアクションの取り消し。見つかれば true
    fn remove_reaction(&mut self, id: &OwnedEventId) -> bool {
        for m in &mut self.msgs {
            for r in &mut m.reactions {
                if let Some(i) = r.by.iter().position(|(_, e)| e == id) {
                    r.by.remove(i);
                    m.reactions.retain(|r| !r.by.is_empty());
                    return true;
                }
            }
        }
        false
    }

    fn mark_deleted(&mut self, id: &OwnedEventId) -> bool {
        match self.msgs.iter_mut().find(|m| &m.event_id == id) {
            Some(m) => {
                m.deleted = true;
                m.body.clear();
                m.media = None;
                m.reactions.clear();
                m.emotes.clear();
                m.rich = None;
                true
            }
            None => false,
        }
    }
}

/// 引用表示用の短い本文
fn snippet(m: &Msg) -> String {
    if m.deleted {
        return t("Message deleted").into();
    }
    if m.sticker {
        return format!("{} {}", t("Sticker"), m.media.as_ref().map(|x| x.filename.as_str()).unwrap_or(""));
    }
    if let Some(media) = &m.media {
        return format!("📎 {}", media.filename);
    }
    if let Some(p) = &m.poll {
        return format!("📊 {}", p.question);
    }
    let line = m.body.lines().next().unwrap_or("");
    let mut out: String = line.chars().take(90).collect();
    if line.chars().count() > 90 || m.body.lines().count() > 1 {
        out.push('…');
    }
    out
}

/// メッセージに対する操作
enum MsgAct {
    Reply(OwnedEventId),
    /// リアクションを選ぶ小窓を開く（画面上の位置）
    Pick(OwnedEventId, egui::Pos2),
    /// 付ける（自分が付け済みなら取り消す）
    React(OwnedEventId, String, Option<String>),
    Edit(OwnedEventId),
    Delete(OwnedEventId),
    Copy(String),
    /// 別のルームへ転送するダイアログを開く
    Forward(OwnedEventId),
    /// ピン留めする（false で外す）
    Pin(OwnedEventId, bool),
    /// 送信者を無視する（確認を出す）
    Ignore(OwnedUserId),
    /// 送信者と 1 対 1 で話す
    Dm(OwnedUserId),
    /// 投票の選択肢を押した (投票, 選択肢の ID)
    Vote(OwnedEventId, String),
    EndPoll(OwnedEventId),
}

/// 送信者の表示名とアイコン
#[derive(Default)]
struct Profile {
    name: Option<String>,
    avatar: Option<Arc<[u8]>>,
}

/// プレビュー画像の取得状態
enum Preview {
    Loading,
    Ready(Arc<[u8]>),
    None,
}

/// コマンドパレットで選べる操作
#[derive(Clone)]
enum Action {
    Room(OwnedRoomId),
    SendFile,
    Join,
    Leave,
    Verify,
    Settings,
    Alerts,
    ToggleLowMeta,
    Help,
    Logout,
    Space(Option<OwnedRoomId>),
    NewSpace,
    NewRoom,
    Restore,
    Lock,
    Devices,
    SwitchAccount(String),
    AddAccount,
    NewPoll,
    /// 1 対 1 の会話を始める（ユーザー検索）
    StartChat,
    /// 表示中のルームに招待する
    Invite,
    /// ルームの設定（名前・トピック・メンバー・権限）
    RoomSettings,
    /// 公開ルームを探す
    Explore,
    /// 読み込み済みのメッセージを検索
    Search,
}

/// 右上に一定時間だけ出す通知
struct Toast {
    text: String,
    error: bool,
    /// 消える時刻（egui の時計）
    until: f64,
}

#[derive(Clone, Copy, PartialEq)]
enum SettingsTab {
    Account,
    Appearance,
    Notifications,
    Privacy,
    Security,
    Devices,
    Network,
    Emoji,
}

/// 絵文字を選ぶ小窓の対象
#[derive(Clone, PartialEq)]
enum PickFor {
    /// メッセージへのリアクション
    Message(OwnedEventId),
    /// 入力欄に入れる（ステッカーはそのまま送る）
    Composer,
}

struct Picker {
    target: PickFor,
    pos: egui::Pos2,
    query: String,
    /// 開いたフレーム（同じクリックで閉じないように）
    opened: u64,
}

/// 作成・追加のダイアログ
enum Dialog {
    NewSpace { name: String, topic: String, public: bool, picks: HashSet<OwnedRoomId> },
    NewRoom { name: String, topic: String, public: bool, encrypted: bool, in_space: bool },
    AddToSpace { space: OwnedRoomId, picks: HashSet<OwnedRoomId> },
    /// メッセージの転送先を選ぶ（text は編集後の本文）
    Forward { from: OwnedRoomId, event_id: OwnedEventId, text: Option<String>, query: String, pick: Option<OwnedRoomId> },
    NewPoll { question: String, answers: Vec<String>, disclosed: bool },
    /// ユーザーを探して招待する（room が None なら 1 対 1 の会話を始める）
    /// edited は最後に入力した時刻、searched は最後に検索した語
    FindUser { room: Option<OwnedRoomId>, query: String, pick: Option<Member>, edited: f64, searched: String, focus: bool },
    /// 公開ルームを探す。searched は最後に検索した「サーバー\n語」
    Explore { query: String, server: String, edited: f64, searched: String, focus: bool },
    /// 貼り付けた画像を送る前の確認
    PasteImage { room: OwnedRoomId, png: Arc<[u8]>, uri: String, size: [usize; 2] },
}

/// ルームの設定画面
struct AdminUi {
    room: OwnedRoomId,
    data: Option<Box<backend::RoomAdmin>>,
    name: String,
    topic: String,
    filter: String,
    confirm: Option<AdminConfirm>,
}

/// メンバーへの操作の確認
struct AdminConfirm {
    user: OwnedUserId,
    name: String,
    kind: AdminKind,
    reason: String,
}

#[derive(Clone, Copy, PartialEq)]
enum AdminKind {
    Kick,
    Ban,
    Unban,
    Power(i64),
}

/// メッセージ検索
struct SearchUi {
    query: String,
    /// 読み込み済みの全ルームから探す
    all: bool,
    focus: bool,
}

/// 権限レベルの呼び名
fn role_name(p: Option<i64>) -> String {
    match p {
        None => t("Owner").into(),
        Some(p) if p >= 100 => t("Admin").into(),
        Some(p) if p >= 50 => t("Moderator").into(),
        Some(p) if p <= 0 => String::new(),
        Some(p) => tf("Level {}", &[&p]),
    }
}

/// クリップボードの画像を PNG にする
fn encode_png(img: &egui::ColorImage) -> Option<Vec<u8>> {
    let [w, h] = img.resolution();
    if w == 0 || h == 0 || w * h > 50_000_000 {
        return None;
    }
    let raw: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
    let buf = image::RgbaImage::from_raw(w as u32, h as u32, raw)?;
    let mut out = Vec::new();
    buf.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(out)
}

/// 入力中の @ メンションの候補
struct MentionPopup {
    /// 入力欄での @ の位置（バイト）とカーソルの位置（バイト）
    at: usize,
    end: usize,
    items: Vec<Member>,
    sel: usize,
}

/// 背景色だけ透かした見た目を作る
fn apply_look(ctx: &egui::Context, s: &Settings) {
    let a = s.opacity.clamp(0.3, 1.0);
    let fade = |c: egui::Color32, a: f32| c.gamma_multiply(a);
    let accent = accent_colors(s.accent);
    widgets::set_accent(accent);
    if let Ok(mut now) = ACCENT_NOW.lock() {
        *now = s.accent;
    }
    for (theme, mut v) in [
        (egui::Theme::Dark, egui::Visuals::dark()),
        (egui::Theme::Light, egui::Visuals::light()),
    ] {
        if let Some((main, shade)) = accent {
            use widgets::mix;
            let dark = theme == egui::Theme::Dark;
            let sel = if dark { mix(shade, main, 0.45) } else { main };
            v.selection.bg_fill = sel;
            v.selection.stroke.color = if widgets::is_light(sel) { egui::Color32::from_gray(20) } else { egui::Color32::WHITE };
            v.hyperlink_color = if dark { mix(main, egui::Color32::WHITE, 0.4) } else { mix(main, egui::Color32::BLACK, 0.25) };
            // 背景にもほんの少しだけ色を混ぜる
            let tint = if dark { shade } else { main };
            let k = if dark { 0.10 } else { 0.05 };
            // 半透明の色（faint_bg_color など）に混ぜると不透明な黒になるので、不透明な色だけに混ぜる
            let tinted = |c: egui::Color32, k: f32| if c.a() == 255 { mix(c, tint, k) } else { c };
            v.panel_fill = tinted(v.panel_fill, k);
            v.window_fill = tinted(v.window_fill, k);
            v.faint_bg_color = tinted(v.faint_bg_color, k);
            v.extreme_bg_color = tinted(v.extreme_bg_color, k * 0.6);
        }
        v.panel_fill = fade(v.panel_fill, a);
        v.window_fill = fade(v.window_fill, (a + 0.2).min(1.0));
        v.extreme_bg_color = fade(v.extreme_bg_color, (a + 0.1).min(1.0));
        v.faint_bg_color = fade(v.faint_bg_color, a);
        ctx.set_visuals_of(theme, v);
    }
    ctx.set_theme(match s.theme {
        Theme::System => egui::ThemePreference::System,
        Theme::Dark => egui::ThemePreference::Dark,
        Theme::Light => egui::ThemePreference::Light,
    });
}

struct Palette {
    query: String,
    sel: usize,
    focus: bool,
}

/// 大文字小文字を無視した部分列一致（"gnrl" で "General" に当たる）
fn fuzzy(hay: &str, needle: &str) -> bool {
    let mut h = hay.chars().flat_map(char::to_lowercase);
    needle.chars().flat_map(char::to_lowercase).all(|c| h.any(|x| x == c))
}

const HELP: &[(&str, &str)] = &[
    ("Ctrl+K", "Command palette (rooms and actions)"),
    ("Alt+↑ / Alt+↓", "Previous / next room"),
    ("Ctrl+,", "Settings"),
    ("Ctrl+F", "Search messages"),
    ("Ctrl+V", "Paste an image to send it"),
    ("Esc", "Close palette or window"),
    ("/me <text>", "Send an action message"),
    ("/join <#alias:server>", "Join a room"),
    ("/leave", "Leave the current room"),
    ("/invite @user:server", "Invite someone to the current room"),
    ("/dm @user:server", "Start an encrypted one-to-one chat"),
    ("/file", "Send an image, video or file"),
    ("/poll [question | option | option …]", "Create a poll"),
    ("/plain <text>", "Send without Markdown formatting"),
    ("@name", "Mention someone (Tab or Enter to pick)"),
    ("/verify", "Verify this device"),
    ("/lowmeta on|off", "Low-metadata mode"),
    ("/settings, /alerts, /help", "Open windows"),
    ("//text", "Send text starting with /"),
];

/// 自分のパックに加える画像の用途（表示名, MSC2545 の usage）
const EMOTE_USAGES: [(&str, Option<&'static [&'static str]>); 3] = [
    ("Emoji and sticker", None),
    ("Emoji only", Some(&["emoticon"])),
    ("Sticker only", Some(&["sticker"])),
];

#[derive(PartialEq)]
enum Screen {
    Starting,
    Login,
    Unlock,
    Main,
}

struct App {
    cmd_tx: mpsc::UnboundedSender<Cmd>,
    ev_rx: std_mpsc::Receiver<Ev>,
    screen: Screen,
    hs: String,
    user: String,
    pass: String,
    /// 最初の画面：選択肢か、パスワードでのログインか
    password_login: bool,
    /// ログイン中のアカウント
    accounts: Vec<backend::AccountInfo>,
    /// 別のアカウントを追加している（ログイン画面から戻れる）
    adding_account: bool,
    /// 同期方式（Network タブに表示）
    sync_mode: Option<String>,
    /// 「この端末を検証して」の案内を今回は閉じた
    verify_prompt_dismissed: bool,
    /// ブラウザでのサインインを待っている（開いた URL）
    oauth_wait: Option<String>,
    /// キーリングが無いときに使うパスフレーズ（確認用と 2 つ）
    passphrase: String,
    passphrase2: String,
    keyring: bool,
    me: String,
    own_verified: Option<bool>,
    status: String,
    rooms: Vec<RoomEntry>,
    views: HashMap<OwnedRoomId, RoomView>,
    /// 最近開いたルーム（古いものから）。メッセージを保持するのは直近のいくつかだけ
    recent_rooms: Vec<OwnedRoomId>,
    /// 次のフレームで画像キャッシュから捨てる URI
    forget_uris: Vec<String>,
    selected: Option<OwnedRoomId>,
    input: String,
    verify: Option<VerifyUi>,
    previews: HashMap<OwnedEventId, Preview>,
    settings: Settings,
    /// (起動時ロックあり, 偽パスフレーズあり, キーリングあり)
    security: (bool, bool, bool),
    tls: Option<Result<String, String>>,
    alerts: Vec<Alert>,
    show_alerts: bool,
    show_settings: bool,
    show_help: bool,
    lock_pass: [String; 2],
    duress_pass: [String; 2],
    palette: Option<Palette>,
    focus_input: bool,
    /// 偽パスフレーズで開いた見せかけの画面
    decoy: bool,
    profiles: HashMap<OwnedUserId, Profile>,
    profile_requested: HashSet<OwnedUserId>,
    room_avatars: HashMap<OwnedRoomId, Option<Arc<[u8]>>>,
    own_name: Option<String>,
    own_avatar: Option<Arc<[u8]>>,
    /// 左端で選んでいるスペース（None はすべてのルーム）
    space: Option<OwnedRoomId>,
    dialog: Option<Dialog>,
    /// 画面に反映済みの見た目（テーマと不透明度）
    applied_look: Option<(Theme, u32, Accent)>,
    /// スライダー操作が終わったら保存する
    settings_dirty: bool,
    toasts: Vec<Toast>,
    settings_tab: SettingsTab,
    /// 回復キー入力欄・鍵ファイルのパスフレーズ入力欄
    recovery_key: String,
    import_pass: String,
    /// 鍵の書き出しに使うパスフレーズ（確認用と 2 つ）
    export_pass: [String; 2],
    /// (復元済みか, 状態の説明, サーバーにバックアップがあるか)
    recovery: Option<(bool, String, bool)>,
    restoring: bool,
    /// 返信先 (イベント, 名前, 引用)
    reply_to: Option<(OwnedEventId, String, String)>,
    /// 編集中のメッセージ
    editing: Option<OwnedEventId>,
    confirm_delete: Option<(OwnedRoomId, OwnedEventId)>,
    /// 次のフレームでクリップボードへ
    copy: Option<String>,
    duress_remote: bool,
    lock_requested: bool,
    /// 開く前に確認しているリンク
    pending_link: Option<String>,
    /// ロック中（会話の表示データは消してある）
    locked: bool,
    last_activity: f64,
    unlock_pass: String,
    unlock_error: String,
    unlocking: bool,
    /// 作成直後の回復キー（保存を確認するまで表示）
    new_recovery_key: Option<Zeroizing<String>>,
    devices: Option<Vec<backend::DeviceRow>>,
    devices_requested: bool,
    /// 削除しようとしている端末 (ID, 表示名, パスワード, パスワードが必要と分かった)
    remove_device: Option<(OwnedDeviceId, String, String, bool)>,
    /// 署名鍵を作るためのパスワードの入力欄（サーバーが求めたときだけ開く）
    identity_pass: Option<Zeroizing<String>>,
    /// handle() から通知を出すための時計
    now: f64,
    /// ルームごとの絵文字パック（自分のパック・全ルーム用・そのルームのもの）
    packs: HashMap<OwnedRoomId, Vec<Pack>>,
    packs_requested: HashSet<OwnedRoomId>,
    /// 自分のパックと全ルーム用のパック（設定画面用）
    user_packs: Option<Vec<Pack>>,
    user_packs_requested: bool,
    /// カスタム絵文字の画像（mxc URI ごと）
    emote_imgs: HashMap<String, Preview>,
    picker: Option<Picker>,
    /// フォントで描ける Unicode 絵文字（最初に小窓を開いたときに調べる）
    emoji_ok: Option<(Vec<&'static str>, Vec<&'static str>)>,
    /// 今のフレーム番号
    frame: u64,
    /// 追加する絵文字のショートコードと用途（0: 両方, 1: 絵文字のみ, 2: ステッカーのみ）
    new_emote: (String, u8),
    /// ルームごとの未読メッセージ（イベント → 時刻）
    unread: HashMap<OwnedRoomId, HashMap<OwnedEventId, u64>>,
    /// 端末内に保存している既読位置
    markers: backend::ReadMarkers,
    /// ウィンドウにフォーカスがある
    focused: bool,
    /// 次のフレームでウィンドウを前に出す（通知が押された）
    raise_window: bool,
    /// 編集中の表示名（None は編集していない）
    name_edit: Option<String>,
    /// (登録済みのメール・電話番号, 変更はこの URL のページで)
    threepids: Option<(Vec<backend::ThreePid>, Option<String>)>,
    threepids_requested: bool,
    /// 入力欄：メールアドレス、国コード、電話番号、SMS のコード、パスワード
    tp_email: String,
    tp_country: String,
    tp_phone: String,
    tp_code: String,
    tp_password: String,
    tp_step: Option<backend::ThreePidStep>,
    /// 届いている招待
    invites: Vec<InviteEntry>,
    /// メンション補完用のメンバー（ルームごと）
    members: HashMap<OwnedRoomId, Vec<Member>>,
    members_requested: HashSet<OwnedRoomId>,
    mention: Option<MentionPopup>,
    /// Esc で閉じたメンション候補（この @ の位置では出し直さない）
    mention_dismissed: Option<usize>,
    /// 入力欄に入れたメンション (表示名, ユーザー)
    mentions: Vec<(String, OwnedUserId)>,
    /// 送らずに別のルームへ移ったときの下書き（メモリ上だけ。ロックで消す）
    drafts: HashMap<OwnedRoomId, (String, Vec<(String, OwnedUserId)>)>,
    /// 無視しているユーザー
    ignored: Vec<OwnedUserId>,
    confirm_ignore: Option<OwnedUserId>,
    /// ユーザー検索の結果（検索した語, 結果）
    user_results: Option<(String, Vec<Member>)>,
    room_admin: Option<AdminUi>,
    /// 公開ルームの検索結果
    public_rooms: Option<(String, Result<Vec<backend::PublicRoom>, String>)>,
    search: Option<SearchUi>,
    /// このメッセージまでスクロールする
    jump_to: Option<OwnedEventId>,
    /// 目立たせるメッセージと、やめる時刻
    flash: Option<(OwnedEventId, f64)>,
    paste_seq: u64,
    /// ピン留めされたメッセージ（読み込んだときのピンの並びと一緒に）
    pinned: HashMap<OwnedRoomId, (Vec<OwnedEventId>, Option<Vec<Msg>>)>,
    show_pinned: bool,
}

impl App {
    fn new(cmd_tx: mpsc::UnboundedSender<Cmd>, ev_rx: std_mpsc::Receiver<Ev>) -> Self {
        Self {
            cmd_tx,
            ev_rx,
            screen: Screen::Starting,
            hs: "https://matrix.org".into(),
            user: String::new(),
            pass: String::new(),
            password_login: false,
            accounts: Vec::new(),
            adding_account: false,
            sync_mode: None,
            verify_prompt_dismissed: false,
            oauth_wait: None,
            passphrase: String::new(),
            passphrase2: String::new(),
            keyring: true,
            me: String::new(),
            own_verified: None,
            status: String::new(),
            rooms: Vec::new(),
            views: HashMap::new(),
            recent_rooms: Vec::new(),
            forget_uris: Vec::new(),
            selected: None,
            input: String::new(),
            verify: None,
            previews: HashMap::new(),
            settings: Settings::default(),
            security: (false, false, true),
            tls: None,
            alerts: Vec::new(),
            show_alerts: false,
            show_settings: false,
            show_help: false,
            lock_pass: Default::default(),
            duress_pass: Default::default(),
            palette: None,
            focus_input: false,
            decoy: false,
            profiles: HashMap::new(),
            profile_requested: HashSet::new(),
            room_avatars: HashMap::new(),
            own_name: None,
            own_avatar: None,
            space: None,
            dialog: None,
            applied_look: None,
            settings_dirty: false,
            toasts: Vec::new(),
            settings_tab: SettingsTab::Appearance,
            recovery_key: String::new(),
            import_pass: String::new(),
            export_pass: [String::new(), String::new()],
            recovery: None,
            restoring: false,
            reply_to: None,
            editing: None,
            confirm_delete: None,
            copy: None,
            duress_remote: false,
            lock_requested: false,
            pending_link: None,
            locked: false,
            last_activity: 0.0,
            unlock_pass: String::new(),
            unlock_error: String::new(),
            unlocking: false,
            new_recovery_key: None,
            devices: None,
            devices_requested: false,
            remove_device: None,
            identity_pass: None,
            now: 0.0,
            packs: HashMap::new(),
            packs_requested: HashSet::new(),
            user_packs: None,
            user_packs_requested: false,
            emote_imgs: HashMap::new(),
            picker: None,
            emoji_ok: None,
            frame: 0,
            new_emote: (String::new(), 0),
            unread: HashMap::new(),
            markers: backend::ReadMarkers::default(),
            focused: true,
            raise_window: false,
            name_edit: None,
            threepids: None,
            threepids_requested: false,
            tp_email: String::new(),
            tp_country: String::new(),
            tp_phone: String::new(),
            tp_code: String::new(),
            tp_password: String::new(),
            tp_step: None,
            invites: Vec::new(),
            members: HashMap::new(),
            members_requested: HashSet::new(),
            mention: None,
            mention_dismissed: None,
            mentions: Vec::new(),
            drafts: HashMap::new(),
            ignored: Vec::new(),
            confirm_ignore: None,
            user_results: None,
            room_admin: None,
            public_rooms: None,
            search: None,
            jump_to: None,
            flash: None,
            paste_seq: 0,
            pinned: HashMap::new(),
            show_pinned: false,
        }
    }

    fn cmd(&self, c: Cmd) {
        // 見せかけの画面では、ログアウト以外は何もしない
        if self.decoy && !matches!(c, Cmd::Logout) {
            return;
        }
        let _ = self.cmd_tx.send(c);
    }

    /// 入力欄に残ったパスワード類をメモリから消す
    fn clear_secrets(&mut self) {
        self.pass.zeroize();
        self.passphrase.zeroize();
        self.passphrase2.zeroize();
        for p in self.lock_pass.iter_mut().chain(self.duress_pass.iter_mut()) {
            p.zeroize();
        }
        self.recovery_key.zeroize();
        self.import_pass.zeroize();
        for p in &mut self.export_pass {
            p.zeroize();
        }
        self.unlock_pass.zeroize();
        if let Some((_, _, pw, _)) = self.remove_device.as_mut() {
            pw.zeroize();
        }
    }

    /// ロックできるのは起動パスフレーズを設定しているときだけ
    fn can_lock(&self) -> bool {
        self.security.0 && !self.decoy && self.screen == Screen::Main
    }

    /// 画面をロックし、メモリ上の会話の表示データを消す
    fn lock(&mut self, ctx: &egui::Context) {
        self.locked = true;
        self.unlock_error.clear();
        self.views.clear();
        self.previews.clear();
        self.emote_imgs.clear();
        self.picker = None;
        self.input.zeroize();
        for (_, (d, _)) in self.drafts.iter_mut() {
            d.zeroize();
        }
        self.drafts.clear();
        self.mentions.clear();
        self.mention = None;
        self.pinned.clear();
        self.confirm_ignore = None;
        self.user_results = None;
        self.room_admin = None;
        self.public_rooms = None;
        if let Some(s) = &mut self.search {
            s.query.zeroize();
        }
        self.search = None;
        self.jump_to = None;
        self.flash = None;
        self.reply_to = None;
        self.editing = None;
        self.confirm_delete = None;
        self.pending_link = None;
        self.show_settings = false;
        self.show_alerts = false;
        self.show_help = false;
        self.palette = None;
        self.dialog = None;
        self.toasts.clear();
        self.new_recovery_key = None;
        self.remove_device = None;
        self.identity_pass = None;
        self.devices = None;
        self.devices_requested = false;
        self.clear_secrets();
        // 入力欄の取り消し履歴やスクロール位置、画像のキャッシュも捨てる
        ctx.memory_mut(|m| m.data = Default::default());
        ctx.forget_all_images();
    }

    fn lock_ui(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.28).max(20.0));
                let own_name = self.own_name.clone().unwrap_or_else(|| widgets::short_name(&self.me).to_owned());
                widgets::avatar(ui, &self.me, &own_name, self.own_avatar.as_ref(), 64.0);
                ui.add_space(8.0);
                ui.heading(t("🔒 Locked"));
                ui.weak(&self.me);
                ui.add_space(12.0);
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.unlock_pass)
                        .password(true)
                        .hint_text("Passphrase")
                        .desired_width(260.0),
                );
                if !self.unlocking {
                    r.request_focus();
                }
                let enter = r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.add_space(6.0);
                let label = if self.unlocking { t("Checking…") } else { t("Unlock") };
                let clicked = ui
                    .add_enabled(!self.unlocking, egui::Button::new(label).min_size(egui::vec2(120.0, 30.0)))
                    .clicked();
                if (clicked || enter) && !self.unlocking && !self.unlock_pass.is_empty() {
                    self.unlocking = true;
                    self.unlock_error.clear();
                    self.cmd(Cmd::CheckLock { passphrase: Zeroizing::new(self.unlock_pass.clone()) });
                    self.unlock_pass.zeroize();
                }
                if !self.unlock_error.is_empty() {
                    ui.add_space(6.0);
                    ui.colored_label(egui::Color32::from_rgb(220, 70, 60), &self.unlock_error);
                }
            });
        });
    }

    /// 一定時間操作が無ければロックする
    fn auto_lock(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let active = ctx.input(|i| !i.events.is_empty() || i.pointer.delta() != egui::Vec2::ZERO);
        if active || self.last_activity == 0.0 {
            self.last_activity = now;
        }
        if std::mem::take(&mut self.lock_requested) && !self.locked {
            self.lock(ctx);
            return;
        }
        let mins = self.settings.auto_lock_mins;
        if self.locked || mins == 0 || !self.can_lock() {
            return;
        }
        let limit = f64::from(mins) * 60.0;
        let idle = now - self.last_activity;
        if idle >= limit {
            self.lock(ctx);
        } else {
            // 再描画はバックエンドが 10 秒ごとに起こす（ここで長い request_repaint_after を呼ぶと、直後の再描画が止まる）
        }
    }

    /// この端末が未検証なら、検証するよう案内する（Invisible Cryptography / MSC4153）
    fn verify_prompt(&mut self, ctx: &egui::Context) {
        if self.own_verified != Some(false) || self.decoy || self.verify_prompt_dismissed || self.verify.is_some() {
            return;
        }
        let mut act = None;
        egui::Modal::new(egui::Id::unique("verify_prompt")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading(t("Verify this device"));
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    t("Confirm it's really you. Until this device is verified, other people's apps hide \
                     the messages you send from it, and you can't read your encrypted history."),
                )
                .wrap(),
            );
            ui.add_space(10.0);
            let w = egui::vec2(ui.available_width(), 34.0);
            if ui.add(egui::Button::new(t("Verify with another device")).min_size(w)).clicked() {
                act = Some(0);
            }
            if ui.add(egui::Button::new(t("Use my recovery key")).min_size(w)).clicked() {
                act = Some(1);
            }
            ui.add_space(4.0);
            if ui.link(t("Not now")).clicked() {
                act = Some(2);
            }
        });
        match act {
            Some(0) => {
                self.verify_prompt_dismissed = true;
                self.run(Action::Verify);
            }
            Some(1) => {
                self.verify_prompt_dismissed = true;
                self.show_settings = true;
                self.settings_tab = SettingsTab::Security;
            }
            Some(_) => self.verify_prompt_dismissed = true,
            None => {}
        }
    }

    /// メッセージ中のリンクを開く前に、本当の行き先（ホスト名）を見せて確認する
    fn link_modal(&mut self, ctx: &egui::Context) {
        if let Some(u) = ctx.data_mut(|d| d.remove_temp::<String>(egui::Id::unique(PENDING_LINK))) {
            self.pending_link = Some(u);
        }
        let Some(raw) = self.pending_link.clone() else { return };
        let Some(dest) = LinkDest::new(&raw) else {
            self.pending_link = None;
            self.status = t("Error: this link can't be opened").into();
            return;
        };
        let mut close = false;
        let warn = egui::Color32::from_rgb(230, 150, 40);
        let resp = egui::Modal::new(egui::Id::unique("link_modal")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading(t("Open this link?"));
            ui.add_space(6.0);
            ui.weak(t("This link goes to:"));
            ui.label(egui::RichText::new(&dest.host).monospace().size(18.0).strong());
            if let Some(shown) = &dest.shown_host {
                ui.weak(tf("(shown in the message as {})", &[shown]));
            }
            ui.add_space(6.0);
            egui::Frame::new()
                .fill(ui.visuals().extreme_bg_color)
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(egui::RichText::new(&dest.url).monospace().small()).wrap());
                });
            if dest.idn {
                ui.add_space(4.0);
                ui.colored_label(
                    warn,
                    t("⚠ This address uses international characters, which can imitate other sites. Check it carefully."),
                );
            }
            if dest.http {
                ui.add_space(4.0);
                ui.colored_label(warn, t("⚠ This link is not encrypted (http)."));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button(t("Open")).clicked() {
                    if let Err(e) = secure::open_link(&dest.url) {
                        self.status = tf("Error: {}", &[&e]);
                    }
                    close = true;
                }
                if ui.button(t("Copy link")).clicked() {
                    ui.ctx().copy_text(dest.url.clone());
                    close = true;
                }
                if ui.button(t("Cancel")).clicked() {
                    close = true;
                }
            });
        });
        if close || resp.should_close() {
            self.pending_link = None;
        }
    }

    fn recovery_key_modal(&mut self, ctx: &egui::Context) {
        let Some(key) = self.new_recovery_key.clone() else { return };
        let mut done = false;
        egui::Modal::new(egui::Id::unique("recovery_key")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading(t("Save your recovery key"));
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    t("Key backup is on. Write this key down or store it in a password manager. \
                     You need it to read your old messages on a new device. It is shown only once."),
                )
                .wrap(),
            );
            ui.add_space(10.0);
            egui::Frame::new()
                .fill(ui.visuals().extreme_bg_color)
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(egui::RichText::new(key.as_str()).monospace().size(16.0)).wrap(),
                    );
                });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .button(t("⎘ Copy"))
                    .on_hover_text(tf("Not kept in clipboard history. Cleared after {} seconds", &[&secure::SECRET_CLIP_SECS]))
                    .clicked()
                {
                    match secure::copy_secret(&key) {
                        Ok(()) => {
                            self.status = tf("Recovery key copied. The clipboard will be cleared in {} seconds", &[&secure::SECRET_CLIP_SECS]);
                        }
                        // システムのクリップボードが使えないとき（アプリ内だけでも貼れるように）
                        Err(e) => {
                            eprintln!("{e}");
                            ui.ctx().copy_text(key.to_string());
                        }
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(t("I've saved it")).clicked() {
                        done = true;
                    }
                });
            });
        });
        if done {
            self.new_recovery_key = None;
        }
    }

    /// 暗号化に必要な署名鍵を作るため、アカウントのパスワードをきく
    fn identity_modal(&mut self, ctx: &egui::Context) {
        let Some(pw) = self.identity_pass.as_mut() else { return };
        let mut close = false;
        let mut go = false;
        let r = egui::Modal::new(egui::Id::unique("identity")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading(t("Set up encryption"));
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(t("Encrypted messages can't be sent until this is set up. Your server needs your account password."))
                    .wrap(),
            );
            ui.add_space(8.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut **pw)
                    .password(true)
                    .hint_text(t("Account password"))
                    .desired_width(f32::INFINITY),
            );
            go = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                go |= ui.button(t("Set up")).clicked();
                close = ui.button(t("Cancel")).clicked();
            });
        });
        close |= r.should_close();
        if go && !pw.is_empty() {
            let password = self.identity_pass.take().unwrap();
            self.cmd(Cmd::SetupIdentity { password });
        } else if close {
            self.identity_pass = None;
        }
    }

    fn remove_device_modal(&mut self, ctx: &egui::Context) {
        let Some((id, name, _, needs_pw)) = self.remove_device.clone() else { return };
        let mut close = false;
        let mut go = false;
        let r = egui::Modal::new(egui::Id::unique("remove_device")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading(t("Remove this device?"));
            ui.add_space(4.0);
            ui.label(format!("{name}  ({id})"));
            ui.add(
                egui::Label::new(
                    egui::RichText::new(t("It will be signed out and can no longer read new messages.")).weak(),
                )
                .wrap(),
            );
            ui.add_space(8.0);
            if needs_pw {
                ui.colored_label(egui::Color32::from_rgb(210, 150, 30), t("Your server needs your account password."));
            }
            let pw = &mut self.remove_device.as_mut().unwrap().2;
            let resp = ui.add(
                egui::TextEdit::singleline(pw)
                    .password(true)
                    .hint_text("Account password (if your server asks)")
                    .desired_width(f32::INFINITY),
            );
            if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let del = egui::Button::new(egui::RichText::new(t("Remove")).color(egui::Color32::WHITE))
                    .fill(egui::Color32::from_rgb(190, 50, 50));
                if ui.add(del).clicked() {
                    go = true;
                }
                if ui.button(t("Cancel")).clicked() {
                    close = true;
                }
            });
        });
        if r.should_close() {
            close = true;
        }
        if go {
            let (id, _, mut pw, _) = self.remove_device.take().unwrap();
            let password = (!pw.is_empty()).then(|| Zeroizing::new(pw.clone()));
            pw.zeroize();
            self.cmd(Cmd::DeleteDevice { device: id, password });
        } else if close {
            if let Some((_, _, pw, _)) = self.remove_device.as_mut() {
                pw.zeroize();
            }
            self.remove_device = None;
        }
    }

    fn handle(&mut self, ev: Ev) {
        if let Ev::Message { room, msg } = &ev {
            self.track_unread(room, msg);
        }
        match ev {
            Ev::ReadMarkers(m) => self.markers = m,
            Ev::OpenRoom(room) => {
                self.raise_window = true;
                if self.rooms.iter().any(|r| r.id == room) {
                    if !self.visible_rooms().iter().any(|r| r.id == room) {
                        self.space = None;
                    }
                    self.select(room);
                }
            }
            Ev::ThreePids { list, manage_url } => self.threepids = Some((list, manage_url)),
            Ev::ThreePidStep(step) => {
                match &step {
                    backend::ThreePidStep::Done => {
                        self.tp_email.clear();
                        self.tp_phone.clear();
                        self.tp_code.clear();
                        self.tp_password.zeroize();
                        self.toast(t("Added to your account").into());
                    }
                    backend::ThreePidStep::NeedsPassword => self.tp_password.zeroize(),
                    _ => {}
                }
                self.tp_step = match step {
                    backend::ThreePidStep::Done => None,
                    s => Some(s),
                };
            }
            Ev::OAuthWaiting { url } => {
                self.oauth_wait = Some(url);
                self.status.clear();
            }
            Ev::OAuthFailed(e) => {
                self.oauth_wait = None;
                self.status = tf("Error: {}", &[&e]);
            }
            Ev::OAuthUnsupported => {
                self.oauth_wait = None;
                self.password_login = true;
                self.status = t("This server doesn't support signing in through the browser. Sign in with your \
                               password below. To create an account, use your server's website.")
                    .into();
            }
            Ev::SyncMode(m) => self.sync_mode = Some(m),
            Ev::Accounts(a) => self.accounts = a,
            Ev::NeedLogin { keyring } => {
                self.reset_account_view();
                self.accounts.clear();
                self.adding_account = false;
                self.screen = Screen::Login;
                self.status.clear();
                self.sync_mode = None;
                self.verify_prompt_dismissed = false;
                self.password_login = false;
                self.oauth_wait = None;
                self.keyring = keyring;
                self.own_verified = None;
                self.decoy = false;
                self.alerts.clear();
                self.tls = None;
                self.show_alerts = false;
                self.show_settings = false;
                self.palette = None;
                self.profiles.clear();
                self.profile_requested.clear();
                self.room_avatars.clear();
                self.own_name = None;
                self.own_avatar = None;
                self.rooms.clear();
                self.views.clear();
                self.selected = None;
                self.verify = None;
                self.previews.clear();
            }
            Ev::NeedUnlock { user_id } => {
                self.screen = Screen::Unlock;
                self.me = user_id;
            }
            Ev::LoggedIn { user_id } => {
                if self.me != user_id {
                    // 別のアカウントに切り替わった
                    self.reset_account_view();
                }
                self.adding_account = false;
                self.password_login = false;
                self.status.clear();
                self.oauth_wait = None;
                self.screen = Screen::Main;
                self.me = user_id;
                self.clear_secrets();
            }
            Ev::OwnDevice { verified } => self.own_verified = Some(verified),
            Ev::Settings(s) => self.settings = s,
            Ev::Security { lock, duress, keyring, duress_remote } => {
                self.security = (lock, duress, keyring);
                self.duress_remote = duress_remote;
            }
            Ev::Tls(t) => self.tls = Some(t),
            Ev::Profile { user, name, avatar } => {
                self.profiles.insert(user, Profile { name, avatar });
            }
            Ev::RoomAvatar { room, avatar } => {
                self.room_avatars.insert(room, avatar);
            }
            Ev::ScreenLocked => {
                if self.settings.lock_with_screen && self.can_lock() {
                    self.lock_requested = true;
                }
            }
            Ev::LockChecked(ok) => {
                self.unlocking = false;
                if ok {
                    self.locked = false;
                    self.unlock_error.clear();
                    self.last_activity = self.now;
                    // 会話は消してあるので読み込み直す
                    if let Some(room) = self.selected.clone() {
                        self.select(room);
                    }
                } else {
                    self.unlock_error = t("Wrong passphrase").into();
                }
            }
            Ev::RecoveryKey(k) => self.new_recovery_key = Some(k),
            Ev::Devices(d) => self.devices = Some(d),
            Ev::IdentityNeedsPassword => self.identity_pass = Some(Zeroizing::new(String::new())),
            Ev::DeviceNeedsPassword(id) => {
                let name = self
                    .devices
                    .as_ref()
                    .and_then(|d| d.iter().find(|x| x.id == id))
                    .and_then(|d| d.name.clone())
                    .unwrap_or_else(|| t("Unnamed device").into());
                self.remove_device = Some((id, name, String::new(), true));
            }
            Ev::Recovery { enabled, state, backup_on_server } => {
                self.recovery = Some((enabled, state, backup_on_server));
                self.restoring = false;
            }
            Ev::KeysRestored => {
                // 鍵が増えたので、読み込み済みのメッセージを捨てて読み直す
                self.views.clear();
                self.previews.clear();
                if let Some(room) = self.selected.clone() {
                    self.select(room);
                }
            }
            Ev::OwnProfile { name, avatar } => {
                self.own_name = name;
                self.own_avatar = avatar;
            }
            Ev::Alert(a) => {
                if a.severe {
                    self.show_alerts = true;
                }
                self.alerts.push(a);
            }
            Ev::Decoy { user_id } => {
                // 本物のログイン後と見分けがつかないようにする
                self.decoy = true;
                self.locked = false;
                self.unlocking = false;
                self.own_name = Some(widgets::short_name(&user_id).to_owned());
                self.screen = Screen::Main;
                self.me = user_id;
                self.rooms.clear();
                self.views.clear();
                self.selected = None;
                self.own_verified = Some(true);
                self.tls = Some(Ok("X25519MLKEM768".into()));
                self.status = t("Synced").into();
                self.clear_secrets();
            }
            Ev::Status(s) => {
                if self.screen == Screen::Main && !self.locked {
                    self.toast(s.clone());
                }
                self.status = s;
            }
            Ev::Rooms(r) => self.rooms = r,
            Ev::Invites(i) => self.invites = i,
            Ev::Members { room, list } => {
                self.members.insert(room, list);
            }
            Ev::Ignored(list) => self.ignored = list,
            Ev::UserResults { term, list } => self.user_results = Some((term, list)),
            Ev::RoomAdmin(a) => {
                if let Some(ui) = &mut self.room_admin {
                    if ui.room == a.room {
                        if ui.data.is_none() {
                            ui.name = a.name.clone();
                            ui.topic = a.topic.clone();
                        }
                        ui.data = Some(a);
                    }
                }
            }
            Ev::PublicRooms { term, result } => self.public_rooms = Some((term, result)),
            Ev::Message { .. } | Ev::History { .. } | Ev::Preview { .. } | Ev::Emote { .. } | Ev::Pinned { .. }
                if self.locked => {}
            Ev::Pinned { room, msgs } => {
                if let Some(p) = self.pinned.get_mut(&room) {
                    p.1 = Some(msgs);
                }
            }
            Ev::Packs { room, packs } => match room {
                Some(r) => {
                    self.user_packs = Some(packs.iter().filter(|p| p.source == PackSource::User || p.global).cloned().collect());
                    self.packs.insert(r, packs);
                }
                None => {
                    // 自分のパックが変わった：ルームごとの分は読み直す
                    self.user_packs = Some(packs);
                    self.packs.clear();
                    self.packs_requested.clear();
                    if let Some(r) = self.selected.clone() {
                        self.request_packs(&r);
                    }
                }
            },
            Ev::Emote { url, bytes } => {
                self.emote_imgs.insert(url, bytes.map(Preview::Ready).unwrap_or(Preview::None));
            }
            Ev::Message { room, msg } => {
                // 開いていないルームのメッセージは持たない（開いたときに履歴として読む）
                if let Some(v) = self.views.get_mut(&room) {
                    v.ingest(vec![msg], false);
                }
            }
            Ev::History { room, msgs, end, cached } => {
                let v = self.views.entry(room).or_default();
                v.ingest(msgs, true);
                // キャッシュ・サーバー・同期の到着順が前後しても時刻順に並べる
                v.msgs.sort_by_key(|m| m.ts);
                if !cached {
                    v.at_start = end.is_none();
                    v.prev = end;
                }
            }
            Ev::Verify(s) => self.verify = Some(s),
            Ev::Preview { event_id, bytes } => {
                self.previews
                    .insert(event_id, bytes.map(Preview::Ready).unwrap_or(Preview::None));
            }
        }
    }

    fn msg_act(&mut self, a: MsgAct) {
        let Some(room) = self.selected.clone() else { return };
        let find = |me: &Self, id: &OwnedEventId| -> Option<Msg> {
            me.views.get(&room)?.msgs.iter().find(|m| &m.event_id == id).cloned()
        };
        match a {
            MsgAct::Reply(id) => {
                let Some(m) = find(self, &id) else { return };
                let name = self
                    .profiles
                    .get(&m.sender_id)
                    .and_then(|p| p.name.clone())
                    .unwrap_or_else(|| widgets::short_name(m.sender_id.as_str()).to_owned());
                if self.editing.take().is_some() {
                    self.input.clear();
                }
                self.reply_to = Some((id, name, snippet(&m)));
                self.focus_input = true;
            }
            MsgAct::Edit(id) => {
                let Some(m) = find(self, &id) else { return };
                // 書きかけの文は下書きとして残す
                if self.editing.is_none() && !self.input.trim().is_empty() {
                    self.drafts.insert(room.clone(), (std::mem::take(&mut self.input), std::mem::take(&mut self.mentions)));
                }
                self.reply_to = None;
                self.editing = Some(id);
                self.input = m.body.clone();
                self.mentions.clear();
                self.focus_input = true;
            }
            MsgAct::Forward(id) => {
                let Some(m) = find(self, &id) else { return };
                let text = (m.edited.is_some() && m.media.is_none()).then(|| m.body.clone());
                self.dialog = Some(Dialog::Forward { from: room, event_id: id, text, query: String::new(), pick: None });
            }
            MsgAct::Pin(id, pin) => self.cmd(Cmd::SetPinned { room, event_id: id, pin }),
            MsgAct::Ignore(user) => self.confirm_ignore = Some(user),
            MsgAct::Dm(user) => self.cmd(Cmd::StartDm { user }),
            MsgAct::Vote(poll, answer) => {
                let Some(m) = find(self, &poll) else { return };
                let Some(p) = &m.poll else { return };
                if p.ended.is_some() {
                    return;
                }
                let mut mine = p.votes.iter().find(|(u, _)| u.as_str() == self.me).map(|(_, v)| v.1.clone()).unwrap_or_default();
                if p.max <= 1 {
                    if mine == [answer.clone()] {
                        return;
                    }
                    mine = vec![answer];
                } else if let Some(i) = mine.iter().position(|a| *a == answer) {
                    mine.remove(i);
                } else if mine.len() >= p.max {
                    self.toast(tf("You can choose up to {} options", &[&p.max]));
                    return;
                } else {
                    mine.push(answer);
                }
                let stable = p.stable;
                self.cmd(Cmd::Vote { room, poll, answers: mine, stable });
            }
            MsgAct::EndPoll(id) => {
                let stable = find(self, &id).is_some_and(|m| m.poll.as_ref().is_some_and(|p| p.stable));
                self.cmd(Cmd::EndPoll { room, poll: id, stable });
            }
            MsgAct::Delete(id) => self.confirm_delete = Some((room, id)),
            MsgAct::Pick(id, pos) => {
                self.request_packs(&room);
                self.picker = Some(Picker { target: PickFor::Message(id), pos, query: String::new(), opened: self.frame });
            }
            MsgAct::React(id, key, shortcode) => {
                // 自分がもう付けているなら取り消す（押すたびに付け外し）
                let mine = self.views.get(&room).and_then(|v| v.msgs.iter().find(|m| m.event_id == id)).and_then(|m| {
                    m.reactions
                        .iter()
                        .find(|r| r.key == key)
                        .and_then(|r| r.by.iter().find(|(u, _)| u.as_str() == self.me).map(|(_, e)| e.clone()))
                });
                match mine {
                    Some(e) => self.cmd(Cmd::Delete { room, event_id: e }),
                    None => self.cmd(Cmd::React { room, event_id: id, key, shortcode }),
                }
            }
            MsgAct::Copy(text) => {
                self.copy = Some(text);
                self.toast("Copied".into());
            }
        }
    }

    fn delete_modal(&mut self, ctx: &egui::Context) {
        let Some((room, id)) = self.confirm_delete.clone() else { return };
        let mut close = false;
        let mut go = false;
        let r = egui::Modal::new(egui::Id::unique("confirm_delete")).show(ctx, |ui| {
            ui.set_width(320.0);
            ui.heading(t("Delete message?"));
            ui.add_space(4.0);
            ui.label(t("It will be removed for everyone in the room. This can't be undone."));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let del = egui::Button::new(egui::RichText::new(t("Delete")).color(egui::Color32::WHITE))
                    .fill(egui::Color32::from_rgb(190, 50, 50));
                if ui.add(del).clicked() {
                    go = true;
                }
                if ui.button(t("Cancel")).clicked() {
                    close = true;
                }
            });
        });
        if r.should_close() {
            close = true;
        }
        if go {
            if self.editing.as_ref() == Some(&id) {
                self.editing = None;
                self.input.clear();
            }
            self.cmd(Cmd::Delete { room, event_id: id });
        }
        if go || close {
            self.confirm_delete = None;
        }
    }

    /// ユーザーを無視する前の確認
    fn ignore_modal(&mut self, ctx: &egui::Context) {
        let Some(user) = self.confirm_ignore.clone() else { return };
        let mut close = false;
        let mut go = false;
        let r = egui::Modal::new(egui::Id::unique("confirm_ignore")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading(tf("Ignore {}?", &[&user]));
            ui.add_space(4.0);
            ui.add(egui::Label::new(t(
                "You won't see their messages or invites in any room. They are not told about it. \
                 You can stop ignoring them in Settings → Privacy.",
            )).wrap());
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let b = egui::Button::new(egui::RichText::new(t("Ignore")).color(egui::Color32::WHITE))
                    .fill(egui::Color32::from_rgb(190, 50, 50));
                if ui.add(b).clicked() {
                    go = true;
                }
                if ui.button(t("Cancel")).clicked() {
                    close = true;
                }
            });
        });
        if r.should_close() {
            close = true;
        }
        if go {
            self.cmd(Cmd::IgnoreUser { user });
        }
        if go || close {
            self.confirm_ignore = None;
        }
    }

    /// 表示中のアカウントに紐づく画面の状態を捨てる
    fn reset_account_view(&mut self) {
        self.unread.clear();
        self.markers = backend::ReadMarkers::default();
        self.name_edit = None;
        self.threepids = None;
        self.threepids_requested = false;
        self.tp_step = None;
        self.tp_code.clear();
        self.tp_password.zeroize();
        self.sync_mode = None;
        self.verify_prompt_dismissed = false;
        self.own_verified = None;
        // 開いたままだと、切り替え先のサーバーへ別のアカウントのパスワードを送ってしまう
        self.identity_pass = None;
        self.tls = None;
        self.profiles.clear();
        self.profile_requested.clear();
        self.room_avatars.clear();
        self.own_name = None;
        self.own_avatar = None;
        self.rooms.clear();
        self.views.clear();
        self.recent_rooms.clear();
        self.selected = None;
        self.space = None;
        self.previews.clear();
        self.verify = None;
        self.reply_to = None;
        self.editing = None;
        self.input.clear();
        self.drafts.clear();
        self.mentions.clear();
        self.mention = None;
        self.mention_dismissed = None;
        self.invites.clear();
        self.members.clear();
        self.members_requested.clear();
        self.ignored.clear();
        self.confirm_ignore = None;
        self.pinned.clear();
        self.show_pinned = false;
        self.devices = None;
        self.devices_requested = false;
        self.recovery = None;
        self.palette = None;
        self.dialog = None;
        self.packs.clear();
        self.packs_requested.clear();
        self.user_packs = None;
        self.user_packs_requested = false;
        self.emote_imgs.clear();
        self.picker = None;
    }

    fn toast(&mut self, text: String) {
        let error = i18n::is_error(&text);
        let head = |t: &str| t.split('…').next().unwrap_or(t).to_owned();
        if self.toasts.last().is_some_and(|t| t.text == text || (!t.error && !error && head(&t.text) == head(&text))) {
            self.toasts.pop();
        }
        let secs = if error { 12.0 } else { 4.0 };
        self.toasts.push(Toast { text, error, until: self.now + secs });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        self.toasts.retain(|t| t.until > now);
        if self.toasts.is_empty() {
            return;
        }
        let mut dismiss = None;
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(egui::Align2::RIGHT_TOP, [-14.0, 56.0])
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_max_width(380.0);
                for (i, t) in self.toasts.iter().enumerate() {
                    let (bg, fg) = if t.error {
                        (egui::Color32::from_rgb(120, 30, 30), egui::Color32::from_rgb(255, 235, 235))
                    } else if ui.visuals().dark_mode {
                        (egui::Color32::from_rgb(45, 48, 56), egui::Color32::from_rgb(230, 232, 238))
                    } else {
                        (egui::Color32::from_rgb(250, 250, 252), egui::Color32::from_rgb(40, 40, 48))
                    };
                    let resp = egui::Frame::new()
                        .fill(bg)
                        .stroke(ui.visuals().window_stroke)
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .shadow(ui.visuals().popup_shadow)
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(egui::RichText::new(&t.text).color(fg)).wrap());
                        })
                        .response
                        .interact(egui::Sense::click())
                        .on_hover_text("Click to dismiss");
                    if resp.clicked() {
                        dismiss = Some(i);
                    }
                    ui.add_space(6.0);
                }
            });
        if let Some(i) = dismiss {
            self.toasts.remove(i);
        }
        if let Some(next) = self.toasts.iter().map(|t| t.until).reduce(f64::min) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((next - now).max(0.05)));
        }
    }

    /// 届いたメッセージを未読として数える（既読位置より新しく、今見ていないルームのもの）
    fn track_unread(&mut self, room: &OwnedRoomId, m: &Msg) {
        if let Some(target) = &m.redacts {
            for u in self.unread.values_mut() {
                u.remove(target);
            }
            self.unread.retain(|_, u| !u.is_empty());
            return;
        }
        if m.reaction.is_some() || m.edit_of.is_some() || m.deleted || self.decoy {
            return;
        }
        let marker = self.markers.rooms.get(room).copied().unwrap_or(self.markers.default);
        if m.ts <= marker {
            return;
        }
        if m.sender_id.as_str() == self.me {
            // 自分が（別の端末からでも）書いたなら、そこまでは読んでいる
            self.unread.remove(room);
            self.set_marker(room, m.ts);
            return;
        }
        if self.focused && !self.locked && self.selected.as_ref() == Some(room) {
            self.set_marker(room, m.ts);
            return;
        }
        self.unread.entry(room.clone()).or_default().insert(m.event_id.clone(), m.ts);
    }

    fn set_marker(&mut self, room: &OwnedRoomId, ts: u64) {
        let e = self.markers.rooms.entry(room.clone()).or_insert(0);
        if ts > *e {
            *e = ts;
            self.cmd(Cmd::MarkRead { room: room.clone(), ts });
        }
    }

    /// ルームの未読をすべて読んだことにする
    fn mark_room_read(&mut self, room: &OwnedRoomId) {
        if let Some(ts) = self.unread.remove(room).and_then(|u| u.into_values().max()) {
            self.set_marker(room, ts);
        }
    }

    fn unread_count(&self, room: &OwnedRoomId) -> usize {
        self.unread.get(room).map_or(0, |u| u.len())
    }

    fn select(&mut self, id: OwnedRoomId) {
        self.mark_room_read(&id);
        if self.selected.as_ref() != Some(&id) {
            self.reply_to = None;
            if self.editing.take().is_some() {
                self.input.clear();
                self.mentions.clear();
            }
            // 書きかけの文はルームごとの下書きにして、移り先の下書きを出す
            if let Some(old) = self.selected.clone() {
                let text = std::mem::take(&mut self.input);
                let mentions = std::mem::take(&mut self.mentions);
                if text.trim().is_empty() {
                    self.drafts.remove(&old);
                } else {
                    self.drafts.insert(old, (text, mentions));
                }
            }
            if let Some((text, mentions)) = self.drafts.remove(&id) {
                self.input = text;
                self.mentions = mentions;
            } else {
                self.input.clear();
                self.mentions.clear();
            }
            self.mention = None;
            self.mention_dismissed = None;
            self.show_pinned = false;
        }
        self.recent_rooms.retain(|r| r != &id);
        self.recent_rooms.push(id.clone());
        // メモリ節約：直近 5 ルーム以外のメッセージと画像は捨てる（開き直せば読み込み直す）
        const KEEP_ROOMS: usize = 5;
        while self.recent_rooms.len() > KEEP_ROOMS {
            let old = self.recent_rooms.remove(0);
            if let Some(v) = self.views.remove(&old) {
                for m in &v.msgs {
                    if self.previews.remove(&m.event_id).is_some() {
                        self.forget_uris.push(format!("bytes://preview/{}", m.event_id));
                    }
                }
            }
        }
        self.request_packs(&id);
        // 絵文字画像のキャッシュが大きくなったら捨てる（表示中のものはすぐ取り直す）
        const KEEP_EMOTES: usize = 400;
        if self.emote_imgs.len() > KEEP_EMOTES {
            for url in self.emote_imgs.drain().map(|(u, _)| u) {
                self.forget_uris.push(format!("bytes://emote/{url}"));
            }
        }
        let v = self.views.entry(id.clone()).or_default();
        if !v.history_requested {
            v.history_requested = true;
            self.cmd(Cmd::LoadHistory { room: id.clone(), from: None });
        }
        self.selected = Some(id);
    }

    /// ルームで使える絵文字パックを（まだなら）読む
    fn request_packs(&mut self, room: &OwnedRoomId) {
        if self.packs_requested.insert(room.clone()) {
            self.cmd(Cmd::LoadPacks { room: Some(room.clone()) });
        }
    }

    /// 今のルームで使えるカスタム絵文字（ショートコードで探す）
    fn find_emoticon(&self, sc: &str) -> Option<&Emote> {
        let room = self.selected.as_ref()?;
        self.packs.get(room)?.iter().flat_map(|p| &p.emotes).find(|e| e.emoticon && e.shortcode == sc)
    }

    /// 本文の :shortcode: をカスタム絵文字にした HTML（使っていなければ None）
    fn html_for(&self, body: &str) -> Option<String> {
        emoji::to_html(body, |sc| self.find_emoticon(sc))
    }

    /// カーソルの手前が「@名前の一部」なら、メンションの候補を出す
    fn update_mention(&mut self, cursor: Option<usize>) {
        let Some(room) = self.selected.clone() else { return };
        let Some(cur) = cursor else {
            self.mention = None;
            return;
        };
        let end = self.input.char_indices().nth(cur).map(|(b, _)| b).unwrap_or(self.input.len());
        let before = &self.input[..end];
        let Some(at) = before.rfind('@') else {
            self.mention = None;
            return;
        };
        let query = &before[at + 1..];
        let starts_word = before[..at].chars().next_back().is_none_or(char::is_whitespace);
        if !starts_word || query.chars().any(char::is_whitespace) || query.chars().count() > 32 {
            self.mention = None;
            return;
        }
        if self.mention_dismissed == Some(at) {
            return;
        }
        self.mention_dismissed = None;
        // メンバーは @ を打ったときに初めて読む（全ルーム分は取らない）
        if self.members_requested.insert(room.clone()) {
            self.cmd(Cmd::LoadMembers { room: room.clone() });
        }
        let q = query.to_lowercase();
        let mut items: Vec<Member> = self
            .members
            .get(&room)
            .map(|list| {
                list.iter()
                    .filter(|m| m.name.to_lowercase().contains(&q) || m.id.localpart().to_lowercase().contains(&q))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        // 名前の先頭で当たるものを前に
        items.sort_by_key(|m| (!m.name.to_lowercase().starts_with(&q), m.name.to_lowercase()));
        items.truncate(6);
        let sel = self.mention.as_ref().filter(|m| m.at == at).map(|m| m.sel.min(items.len().saturating_sub(1))).unwrap_or(0);
        self.mention = Some(MentionPopup { at, end, items, sel });
    }

    /// 選んだ候補で「@名前の一部」を置き換え、メンションとして覚える
    fn insert_mention(&mut self, ctx: &egui::Context, input_id: egui::Id, i: usize) {
        let Some(m) = self.mention.take() else { return };
        let Some(mem) = m.items.get(i) else { return };
        if m.end > self.input.len() || m.at >= m.end {
            return;
        }
        let name = mem.name.clone();
        self.input.replace_range(m.at..m.end, &format!("{name} "));
        if !self.mentions.iter().any(|(n, u)| *n == name && *u == mem.id) {
            self.mentions.push((name.clone(), mem.id.clone()));
        }
        // カーソルを名前の後ろへ
        let pos = self.input[..m.at].chars().count() + name.chars().count() + 1;
        if let Some(mut st) = egui::TextEdit::load_state(ctx, input_id) {
            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(pos))));
            st.store(ctx, input_id);
        }
        self.focus_input = true;
    }

    /// 編集をやめて、書きかけだった下書きを入力欄に戻す
    fn stop_editing(&mut self) {
        if self.editing.take().is_some() {
            self.input.clear();
            self.mentions.clear();
            self.restore_draft();
        }
    }

    fn restore_draft(&mut self) {
        if let Some(room) = &self.selected {
            if let Some((text, mentions)) = self.drafts.remove(room) {
                self.input = text;
                self.mentions = mentions;
            }
        }
    }

    /// 文字のメッセージを送る（編集中なら編集）。書式・絵文字・メンションは HTML にする
    fn send_text(&mut self, room: OwnedRoomId, body: String, markdown: bool) {
        // 本文に名前が残っているメンションだけ使う
        let mut mentions: Vec<(String, OwnedUserId)> =
            std::mem::take(&mut self.mentions).into_iter().filter(|(n, _)| body.contains(n.as_str())).collect();
        mentions.dedup();
        let pairs: Vec<(String, String)> = mentions.iter().map(|(n, u)| (n.clone(), u.to_string())).collect();
        let html = markdown::to_html(&body, markdown, &|s| self.html_for(s), &pairs);
        let mut ids: Vec<OwnedUserId> = mentions.into_iter().map(|m| m.1).collect();
        ids.sort();
        ids.dedup();
        if let Some(event_id) = self.editing.take() {
            self.cmd(Cmd::Edit { room: room.clone(), event_id, body, html, mentions: ids });
            self.restore_draft();
        } else {
            let reply_to = self.reply_to.take().map(|r| r.0);
            self.cmd(Cmd::Send { room, body, html, reply_to, mentions: ids });
        }
    }

    /// 入力欄の内容を送る。/ で始まればコマンドとして扱う
    fn submit_input(&mut self) {
        let text = std::mem::take(&mut self.input);
        let room = self.selected.clone();
        let plain = match text.strip_prefix('/') {
            None => Some(text.clone()),
            Some(rest) if rest.starts_with('/') => Some(rest.to_owned()),
            Some(_) => None,
        };
        if let Some(body) = plain {
            let Some(room) = room else {
                self.toast("Select a room first".into());
                return;
            };
            self.send_text(room, body, self.settings.markdown);
            return;
        }
        let rest = &text[1..];
        let (name, arg) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let arg = arg.trim();
        let need_room = |me: &mut Self| -> Option<OwnedRoomId> {
            if room.is_none() {
                me.status = t("Select a room first").into();
            }
            room.clone()
        };
        match name {
            "plain" if !arg.is_empty() => {
                if let Some(room) = need_room(self) {
                    self.send_text(room, arg.to_owned(), false);
                }
            }
            "poll" => {
                if let Some(room) = need_room(self) {
                    let parts: Vec<String> = arg.split('|').map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()).collect();
                    if parts.len() >= 3 && parts.len() <= 21 {
                        let question = parts[0].clone();
                        self.cmd(Cmd::SendPoll { room, question, answers: parts[1..].to_vec(), disclosed: true });
                    } else {
                        // 足りなければダイアログで続きを入れてもらう
                        let mut answers: Vec<String> = parts.iter().skip(1).cloned().collect();
                        while answers.len() < 2 {
                            answers.push(String::new());
                        }
                        let question = parts.first().cloned().unwrap_or_default();
                        self.dialog = Some(Dialog::NewPoll { question, answers, disclosed: true });
                    }
                }
            }
            "me" if !arg.is_empty() => {
                if let Some(room) = need_room(self) {
                    self.cmd(Cmd::Emote { room, body: arg.to_owned() });
                }
            }
            "join" if !arg.is_empty() => self.cmd(Cmd::Join { target: arg.to_owned() }),
            "invite" => {
                if let Some(room) = need_room(self) {
                    match OwnedUserId::try_from(arg) {
                        Ok(user) => self.cmd(Cmd::Invite { room, user }),
                        Err(_) => self.open_find_user(Some(room)),
                    }
                }
            }
            "dm" | "msg" => match OwnedUserId::try_from(arg) {
                Ok(user) => self.cmd(Cmd::StartDm { user }),
                Err(_) => self.open_find_user(None),
            },
            "leave" => {
                if let Some(room) = need_room(self) {
                    self.cmd(Cmd::Leave { room });
                    self.selected = None;
                }
            }
            "file" | "upload" => {
                if let Some(room) = need_room(self) {
                    self.cmd(Cmd::PickAndSend { room });
                }
            }
            "verify" => self.run(Action::Verify),
            "settings" => self.show_settings = true,
            "alerts" => self.show_alerts = true,
            "help" => self.show_help = true,
            "lowmeta" => {
                let on = match arg {
                    "on" => true,
                    "off" => false,
                    _ => !self.settings.low_metadata,
                };
                let mut s = self.settings.clone();
                s.low_metadata = on;
                self.cmd(Cmd::SetSettings(s));
            }
            _ => {
                self.status = tf("Unknown or incomplete command: /{}  (type /help)", &[&name]);
                self.input = text;
            }
        }
    }

    fn open_room_admin(&mut self, room: OwnedRoomId) {
        self.cmd(Cmd::LoadRoomAdmin { room: room.clone() });
        self.room_admin = Some(AdminUi {
            room,
            data: None,
            name: String::new(),
            topic: String::new(),
            filter: String::new(),
            confirm: None,
        });
    }

    /// 検索結果のメッセージを開く
    fn jump(&mut self, room: OwnedRoomId, id: OwnedEventId, now: f64) {
        if self.selected.as_ref() != Some(&room) {
            if !self.visible_rooms().iter().any(|r| r.id == room) {
                self.space = None;
            }
            self.select(room);
        }
        self.jump_to = Some(id.clone());
        self.flash = Some((id, now + 2.5));
    }

    /// ユーザー検索の窓を開く（room があればそのルームへの招待、無ければ 1 対 1 の会話）
    fn open_find_user(&mut self, room: Option<OwnedRoomId>) {
        self.user_results = None;
        self.dialog = Some(Dialog::FindUser {
            room,
            query: String::new(),
            pick: None,
            edited: 0.0,
            searched: String::new(),
            focus: true,
        });
    }

    /// 左の一覧に出すルーム（スペース自体は除き、選んだスペースで絞り込む）
    fn visible_rooms(&self) -> Vec<&RoomEntry> {
        let space = self.space.as_ref().and_then(|s| self.rooms.iter().find(|r| &r.id == s));
        self.rooms
            .iter()
            .filter(|r| !r.is_space)
            .filter(|r| space.is_none_or(|sp| sp.children.contains(&r.id)))
            .collect()
    }

    fn space_name(&self) -> Option<&str> {
        let s = self.space.as_ref()?;
        self.rooms.iter().find(|r| &r.id == s).map(|r| r.name.as_str())
    }

    fn actions(&self) -> Vec<(String, Action)> {
        let mut v: Vec<(String, Action)> = self
            .rooms
            .iter()
            .map(|r| {
                if r.is_space {
                    (format!("◆ {}", r.name), Action::Space(Some(r.id.clone())))
                } else {
                    (format!("# {}", r.name), Action::Room(r.id.clone()))
                }
            })
            .collect();
        v.push((t("◆ Home (all rooms)").to_owned(), Action::Space(None)));
        for a in self.accounts.iter().filter(|a| !a.active) {
            v.push((tf("👤 Switch to {}", &[&a.user_id]), Action::SwitchAccount(a.dir.clone())));
        }
        v.extend([
            (t("Send image / video / file…").to_owned(), Action::SendFile),
            (t("Join a room…").to_owned(), Action::Join),
            (t("Start a chat…").to_owned(), Action::StartChat),
            (t("Invite people to this room…").to_owned(), Action::Invite),
            (t("Room settings…").to_owned(), Action::RoomSettings),
            (t("Explore public rooms…").to_owned(), Action::Explore),
            (t("Search messages…").to_owned(), Action::Search),
            (t("Leave current room").to_owned(), Action::Leave),
            (t("Verify this device").to_owned(), Action::Verify),
            (t("Settings").to_owned(), Action::Settings),
            (tf("Security alerts ({})", &[&self.alerts.len()]), Action::Alerts),
            (t(if self.settings.low_metadata { "Turn low-metadata mode off" } else { "Turn low-metadata mode on" }).to_owned(), Action::ToggleLowMeta),
            (t("Help: commands and shortcuts").to_owned(), Action::Help),
            (t("Restore key backup…").to_owned(), Action::Restore),
            (t("Lock now").to_owned(), Action::Lock),
            (t("Add another account…").to_owned(), Action::AddAccount),
            (t("Manage my devices…").to_owned(), Action::Devices),
            (t("Create a space…").to_owned(), Action::NewSpace),
            (t("Create a room…").to_owned(), Action::NewRoom),
            (t("Create a poll…").to_owned(), Action::NewPoll),
            (t("Log out").to_owned(), Action::Logout),
        ]);
        v
    }

    fn run(&mut self, a: Action) {
        match a {
            Action::Room(id) => {
                self.select(id);
                self.focus_input = true;
            }
            Action::SendFile => {
                if let Some(room) = self.selected.clone() {
                    self.cmd(Cmd::PickAndSend { room });
                }
            }
            Action::Join => {
                self.input = "/join ".into();
                self.focus_input = true;
            }
            Action::Leave => {
                if let Some(room) = self.selected.take() {
                    self.cmd(Cmd::Leave { room });
                }
            }
            Action::Verify => {
                if !self.decoy {
                    self.verify = Some(VerifyUi::Waiting(t("Sending request…").into()));
                }
                self.cmd(Cmd::VerifySelf);
            }
            Action::Settings => self.show_settings = true,
            Action::Alerts => self.show_alerts = true,
            Action::ToggleLowMeta => {
                let mut s = self.settings.clone();
                s.low_metadata = !s.low_metadata;
                self.cmd(Cmd::SetSettings(s));
            }
            Action::Help => self.show_help = true,
            Action::Logout => self.cmd(Cmd::Logout),
            Action::Space(s) => self.space = s,
            Action::Lock => {
                if self.can_lock() {
                    self.lock_requested = true;
                } else {
                    self.toast("Set a startup passphrase in Settings → Security to use locking".into());
                }
            }
            Action::Devices => {
                self.show_settings = true;
                self.settings_tab = SettingsTab::Devices;
                self.devices_requested = false;
            }
            Action::SwitchAccount(dir) => self.cmd(Cmd::SwitchAccount { dir }),
            Action::AddAccount => {
                self.adding_account = true;
                self.password_login = false;
                self.oauth_wait = None;
                self.status.clear();
                self.screen = Screen::Login;
            }
            Action::Restore => {
                self.show_settings = true;
                self.settings_tab = SettingsTab::Security;
            }
            Action::NewSpace => {
                self.dialog = Some(Dialog::NewSpace {
                    name: String::new(),
                    topic: String::new(),
                    public: false,
                    picks: HashSet::new(),
                })
            }
            Action::NewRoom => {
                self.dialog = Some(Dialog::NewRoom {
                    name: String::new(),
                    topic: String::new(),
                    public: false,
                    encrypted: true,
                    in_space: self.space.is_some(),
                })
            }
            Action::StartChat => self.open_find_user(None),
            Action::RoomSettings => match self.selected.clone() {
                Some(room) => self.open_room_admin(room),
                None => self.toast(t("Select a room first").into()),
            },
            Action::Explore => {
                self.public_rooms = None;
                self.dialog = Some(Dialog::Explore {
                    query: String::new(),
                    server: String::new(),
                    edited: 0.0,
                    searched: "\u{0}".into(),
                    focus: true,
                });
            }
            Action::Search => {
                if self.search.is_none() {
                    self.search = Some(SearchUi { query: String::new(), all: false, focus: true });
                } else if let Some(s) = &mut self.search {
                    s.focus = true;
                }
            }
            Action::Invite => match self.selected.clone() {
                Some(room) => self.open_find_user(Some(room)),
                None => self.toast(t("Select a room first").into()),
            },
            Action::NewPoll => {
                if self.selected.is_some() {
                    self.dialog = Some(Dialog::NewPoll { question: String::new(), answers: vec![String::new(), String::new()], disclosed: true });
                } else {
                    self.toast(t("Select a room first").into());
                }
            }
        }
    }

    /// キーボードショートカット
    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::L)) {
            self.run(Action::Lock);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::K)) {
            self.palette = match self.palette {
                Some(_) => None,
                None => Some(Palette { query: String::new(), sel: 0, focus: true }),
            };
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma)) {
            self.show_settings = true;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            self.run(Action::Search);
        }
        if self.palette.is_none() {
            let step = ctx.input_mut(|i| {
                if i.consume_key(Modifiers::ALT, Key::ArrowUp) {
                    -1
                } else if i.consume_key(Modifiers::ALT, Key::ArrowDown) {
                    1
                } else {
                    0
                }
            });
            let ids: Vec<OwnedRoomId> = self.visible_rooms().iter().map(|r| r.id.clone()).collect();
            if step != 0 && !ids.is_empty() {
                let cur = self.selected.as_ref().and_then(|s| ids.iter().position(|r| r == s));
                let n = ids.len() as i32;
                let next = match cur {
                    Some(i) => (i as i32 + step).rem_euclid(n),
                    None => 0,
                } as usize;
                self.select(ids[next].clone());
            }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if self.picker.is_some() {
                self.picker = None;
            } else if self.palette.is_some() {
                self.palette = None;
            } else if self.mention.as_ref().is_some_and(|m| !m.items.is_empty()) {
                self.mention_dismissed = self.mention.take().map(|m| m.at);
            } else if self.reply_to.is_some() || self.editing.is_some() {
                self.reply_to = None;
                self.stop_editing();
            } else {
                self.show_help = false;
                self.show_settings = false;
                self.show_alerts = false;
                self.dialog = None;
            }
        }
    }

    fn palette_window(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        if self.palette.is_none() {
            return;
        }
        let actions = self.actions();
        let pal = self.palette.as_mut().unwrap();
        let hits: Vec<&(String, Action)> =
            actions.iter().filter(|(label, _)| fuzzy(label, &pal.query)).collect();
        let (up, down, enter) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter),
            )
        });
        if up {
            pal.sel = pal.sel.saturating_sub(1);
        }
        if down {
            pal.sel += 1;
        }
        pal.sel = pal.sel.min(hits.len().saturating_sub(1));

        let mut chosen = None;
        egui::Window::new(t("Command palette"))
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 60.0])
            .fixed_size([420.0, 0.0])
            .show(ctx, |ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut pal.query)
                        .hint_text("Type a room or action…  (↑↓ Enter, Esc)")
                        .desired_width(f32::INFINITY),
                );
                if pal.focus {
                    r.request_focus();
                    pal.focus = false;
                }
                if r.changed() {
                    pal.sel = 0;
                }
                ui.separator();
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for (i, (label, action)) in hits.iter().enumerate() {
                        let resp = ui.selectable_label(i == pal.sel, label.as_str());
                        if i == pal.sel {
                            resp.scroll_to_me(None);
                        }
                        if resp.clicked() {
                            chosen = Some(action.clone());
                        }
                    }
                    if hits.is_empty() {
                        ui.weak(t("No matches"));
                    }
                });
            });
        if enter {
            chosen = hits.get(pal.sel).map(|(_, a)| a.clone());
        }
        if let Some(a) = chosen {
            self.palette = None;
            self.run(a);
        }
    }

    /// ルームの設定：名前・トピック・アイコン・メンバーと権限
    fn room_admin_window(&mut self, ctx: &egui::Context) {
        let Some(adm) = &mut self.room_admin else { return };
        let mut open = true;
        let mut cmds: Vec<Cmd> = Vec::new();
        let mut invite = false;
        let mut dm: Option<OwnedUserId> = None;
        let title = self.rooms.iter().find(|r| r.id == adm.room).map_or_else(|| t("Room settings").to_owned(), |r| tf("Settings: {}", &[&r.name]));
        let me = self.me.clone();
        egui::Window::new(title)
            .id(egui::Id::unique("room-admin"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([460.0, 560.0])
            .show(ctx, |ui| {
                let Some(d) = &adm.data else {
                    ui.spinner();
                    return;
                };
                let room = adm.room.clone();
                egui::Grid::new("room-admin-grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                    ui.label(t("Name"));
                    ui.horizontal(|ui| {
                        ui.add_enabled(d.can_name, egui::TextEdit::singleline(&mut adm.name).desired_width(260.0));
                        let changed = adm.name.trim() != d.name && !adm.name.trim().is_empty();
                        if d.can_name && ui.add_enabled(changed, egui::Button::new(t("Save"))).clicked() {
                            cmds.push(Cmd::SetRoomName { room: room.clone(), name: adm.name.clone() });
                        }
                    });
                    ui.end_row();
                    ui.label(t("Topic"));
                    ui.horizontal(|ui| {
                        ui.add_enabled(d.can_topic, egui::TextEdit::multiline(&mut adm.topic).desired_rows(2).desired_width(260.0));
                        if d.can_topic && ui.add_enabled(adm.topic.trim() != d.topic, egui::Button::new(t("Save"))).clicked() {
                            cmds.push(Cmd::SetRoomTopic { room: room.clone(), topic: adm.topic.clone() });
                        }
                    });
                    ui.end_row();
                    ui.label(t("Picture"));
                    if ui.add_enabled(d.can_avatar, egui::Button::new(t("Change picture…"))).clicked() {
                        cmds.push(Cmd::PickRoomAvatar { room: room.clone() });
                    }
                    ui.end_row();
                    ui.label(t("Your role"));
                    let mine = role_name(d.my_power);
                    ui.label(if mine.is_empty() { t("Member").to_owned() } else { mine });
                    ui.end_row();
                });
                if !(d.can_name && d.can_topic && d.can_avatar) {
                    ui.weak(t("Some settings need a higher role in this room."));
                }
                ui.separator();
                ui.horizontal(|ui| {
                    let joined = d.members.iter().filter(|m| m.membership == backend::Membership::Join).count();
                    ui.strong(tf("Members ({})", &[&joined]));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if d.can_invite && ui.button(t("👤＋ Invite")).clicked() {
                            invite = true;
                        }
                        ui.add(egui::TextEdit::singleline(&mut adm.filter).hint_text(t("Filter…")).desired_width(140.0));
                    });
                });
                egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                    for m in d.members.iter().filter(|m| fuzzy(&m.name, &adm.filter) || fuzzy(m.id.as_str(), &adm.filter)) {
                        ui.horizontal(|ui| {
                            let tag = match m.membership {
                                backend::Membership::Join => String::new(),
                                backend::Membership::Invite => format!("  ({})", t("invited")),
                                backend::Membership::Ban => format!("  ({})", t("banned")),
                            };
                            ui.vertical(|ui| {
                                ui.set_width(ui.available_width() - 150.0);
                                ui.add(egui::Label::new(format!("{}{}", m.name, tag)).truncate());
                                ui.add(egui::Label::new(egui::RichText::new(m.id.as_str()).small().weak()).truncate());
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let mine = m.id.as_str() == me;
                                ui.menu_button("⋯", |ui| {
                                    if m.can_power {
                                        ui.label(egui::RichText::new(t("Role")).small().weak());
                                        for (lvl, name) in [(0, t("Member")), (50, t("Moderator")), (100, t("Admin"))] {
                                            // 自分より上の権限は渡せない
                                            if d.my_power.is_some_and(|p| lvl > p) {
                                                continue;
                                            }
                                            let cur = m.power == Some(lvl);
                                            if ui.add(egui::Button::selectable(cur, name)).clicked() && !cur {
                                                adm.confirm = Some(AdminConfirm { user: m.id.clone(), name: m.name.clone(), kind: AdminKind::Power(lvl), reason: String::new() });
                                                ui.close();
                                            }
                                        }
                                        ui.separator();
                                    }
                                    if !mine && ui.button(tf("💬  Message {}", &[&m.name])).clicked() {
                                        dm = Some(m.id.clone());
                                        ui.close();
                                    }
                                    if m.can_kick && ui.button(if m.membership == backend::Membership::Invite { t("Cancel invite") } else { t("Remove from room…") }).clicked() {
                                        adm.confirm = Some(AdminConfirm { user: m.id.clone(), name: m.name.clone(), kind: AdminKind::Kick, reason: String::new() });
                                        ui.close();
                                    }
                                    if m.can_ban {
                                        let (label, kind) = if m.membership == backend::Membership::Ban {
                                            (t("Unban…"), AdminKind::Unban)
                                        } else {
                                            (t("Ban…"), AdminKind::Ban)
                                        };
                                        if ui.button(egui::RichText::new(label).color(egui::Color32::from_rgb(220, 80, 70))).clicked() {
                                            adm.confirm = Some(AdminConfirm { user: m.id.clone(), name: m.name.clone(), kind, reason: String::new() });
                                            ui.close();
                                        }
                                    }
                                });
                                let role = role_name(m.power);
                                if !role.is_empty() {
                                    ui.label(egui::RichText::new(role).small().color(ui.visuals().selection.bg_fill));
                                }
                            });
                        });
                        ui.add_space(2.0);
                    }
                });
            });
        // 操作の確認
        let mut close_confirm = false;
        if let (Some(c), Some(d)) = (&mut adm.confirm, &adm.data) {
            let room = adm.room.clone();
            let modal = egui::Modal::new(egui::Id::unique("admin-confirm")).show(ctx, |ui| {
                ui.set_max_width(380.0);
                let (q, danger) = match c.kind {
                    AdminKind::Kick => (tf("Remove {} from this room? They can come back if the room lets anyone join.", &[&c.name]), true),
                    AdminKind::Ban => (tf("Ban {}? They will be removed and can't join again until unbanned.", &[&c.name]), true),
                    AdminKind::Unban => (tf("Unban {}? They will be able to join again.", &[&c.name]), false),
                    AdminKind::Power(l) => (tf("Change the role of {} to {}?", &[&c.name, &{ let r = role_name(Some(l)); if r.is_empty() { t("Member").to_owned() } else { r } }]), false),
                };
                ui.label(q);
                if let AdminKind::Power(l) = c.kind {
                    let mine = c.user.as_str() == me;
                    if mine && d.my_power.is_some_and(|p| l < p) {
                        ui.colored_label(egui::Color32::from_rgb(220, 160, 40), t("⚠ You are lowering your own role. You may not be able to get it back."));
                    } else if !mine && d.my_power.is_some_and(|p| l >= p) {
                        ui.colored_label(egui::Color32::from_rgb(220, 160, 40), t("⚠ They will have the same power as you, and you won't be able to undo this."));
                    }
                }
                if matches!(c.kind, AdminKind::Kick | AdminKind::Ban) {
                    ui.add(egui::TextEdit::singleline(&mut c.reason).hint_text(t("Reason (optional, visible to the room)")).desired_width(360.0));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let label = egui::RichText::new(t("Confirm"));
                    let label = if danger { label.color(egui::Color32::from_rgb(220, 80, 70)) } else { label };
                    if ui.button(label).clicked() {
                        let reason = Some(c.reason.trim().to_owned()).filter(|r| !r.is_empty());
                        cmds.push(match c.kind {
                            AdminKind::Kick => Cmd::Kick { room: room.clone(), user: c.user.clone(), reason },
                            AdminKind::Ban => Cmd::Ban { room: room.clone(), user: c.user.clone(), reason },
                            AdminKind::Unban => Cmd::Unban { room: room.clone(), user: c.user.clone() },
                            AdminKind::Power(level) => Cmd::SetPower { room: room.clone(), user: c.user.clone(), level },
                        });
                        close_confirm = true;
                    }
                    if ui.button(t("Cancel")).clicked() {
                        close_confirm = true;
                    }
                });
            });
            if modal.should_close() {
                close_confirm = true;
            }
        }
        if close_confirm {
            adm.confirm = None;
        }
        let room = adm.room.clone();
        if !open {
            self.room_admin = None;
        }
        for c in cmds {
            self.cmd(c);
        }
        if invite {
            self.open_find_user(Some(room));
        }
        if let Some(user) = dm {
            self.cmd(Cmd::StartDm { user });
        }
    }

    /// 読み込み済みのメッセージから探す（暗号化されたルームはサーバーで検索できないため）
    fn search_window(&mut self, ctx: &egui::Context) {
        let Some(s) = &mut self.search else { return };
        let mut open = true;
        let mut go: Option<(OwnedRoomId, OwnedEventId)> = None;
        let mut load_more: Option<(OwnedRoomId, Option<String>)> = None;
        let selected = self.selected.clone();
        let views = &self.views;
        let rooms = &self.rooms;
        let profiles = &self.profiles;
        let ignored = &self.ignored;
        egui::Window::new(t("Search messages"))
            .id(egui::Id::unique("search-messages"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([420.0, 480.0])
            .default_pos(ctx.content_rect().right_top() + egui::vec2(-440.0, 70.0))
            .show(ctx, |ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut s.query).hint_text(t("Search…")).desired_width(f32::INFINITY));
                if std::mem::take(&mut s.focus) {
                    r.request_focus();
                }
                ui.horizontal(|ui| {
                    ui.radio_value(&mut s.all, false, t("This room"));
                    ui.radio_value(&mut s.all, true, t("All open rooms"));
                });
                ui.weak(t("Searches messages already loaded on this device. Load older messages to search further back."));
                if !s.all {
                    if let Some(room) = &selected {
                        if let Some(v) = views.get(room) {
                            if !v.at_start && v.prev.is_some() && ui.button(t("Load older messages")).clicked() {
                                load_more = Some((room.clone(), v.prev.clone()));
                            }
                        }
                    }
                }
                ui.separator();
                let q = s.query.trim().to_lowercase();
                if q.is_empty() {
                    return;
                }
                let mut hits: Vec<(&OwnedRoomId, &Msg)> = Vec::new();
                for (room, v) in views.iter() {
                    if !s.all && Some(room) != selected.as_ref() {
                        continue;
                    }
                    for m in &v.msgs {
                        if m.deleted || m.body == backend::UTD || m.body == backend::UTD_UNTRUSTED || ignored.contains(&m.sender_id) {
                            continue;
                        }
                        if m.body.to_lowercase().contains(&q) {
                            hits.push((room, m));
                        }
                    }
                }
                hits.sort_by(|a, b| b.1.ts.cmp(&a.1.ts));
                let total = hits.len();
                hits.truncate(200);
                ui.weak(tf("{} result(s)", &[&total]));
                egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                    for (room, m) in hits {
                        let room_name = rooms.iter().find(|r| &r.id == room).map_or(room.as_str(), |r| r.name.as_str());
                        let who = profiles
                            .get(&m.sender_id)
                            .and_then(|p| p.name.as_deref())
                            .unwrap_or_else(|| widgets::short_name(m.sender_id.as_str()));
                        let when = widgets::local_time(m.ts).format("%Y-%m-%d %H:%M");
                        let head = if s.all { format!("{room_name} · {who} · {when}") } else { format!("{who} · {when}") };
                        // 当たった所の前後だけを出し、当たった語を強調する
                        let body = m.body.replace('\n', " ");
                        let lower = body.to_lowercase();
                        let mut job = egui::text::LayoutJob::default();
                        let normal = egui::TextFormat { color: ui.visuals().text_color(), ..Default::default() };
                        let strong = egui::TextFormat { color: ui.visuals().strong_text_color(), background: ui.visuals().selection.bg_fill.gamma_multiply(0.5), ..Default::default() };
                        match lower.find(&q).filter(|i| body.is_char_boundary(*i) && body.is_char_boundary(*i + q.len())) {
                            Some(i) => {
                                let start = body[..i].char_indices().rev().nth(40).map_or(0, |(k, _)| k);
                                if start > 0 {
                                    job.append("…", 0.0, normal.clone());
                                }
                                job.append(&body[start..i], 0.0, normal.clone());
                                job.append(&body[i..i + q.len()], 0.0, strong);
                                let rest: String = body[i + q.len()..].chars().take(120).collect();
                                job.append(&rest, 0.0, normal);
                            }
                            None => job.append(&body.chars().take(160).collect::<String>(), 0.0, normal),
                        }
                        let resp = egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(6, 4))
                            .corner_radius(egui::CornerRadius::same(6))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.add(egui::Label::new(egui::RichText::new(head).small().weak()).truncate());
                                ui.add(egui::Label::new(job).wrap());
                            })
                            .response
                            .interact(egui::Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(resp.rect, 6.0, ui.visuals().widgets.hovered.weak_bg_fill.gamma_multiply(0.4));
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if resp.clicked() {
                            go = Some((room.clone(), m.event_id.clone()));
                        }
                    }
                });
            });
        if !open {
            if let Some(s) = &mut self.search {
                s.query.zeroize();
            }
            self.search = None;
        }
        if let Some((room, from)) = load_more {
            self.cmd(Cmd::LoadHistory { room, from });
        }
        if let Some((room, id)) = go {
            let now = ctx.input(|i| i.time);
            self.jump(room, id, now);
        }
    }

    fn help_window(&mut self, ctx: &egui::Context) {
        egui::Window::new(t("Commands and shortcuts"))
            .open(&mut self.show_help)
            .collapsible(false)
            .show(ctx, |ui| {
                egui::Grid::new("help").num_columns(2).striped(true).show(ui, |ui| {
                    for (k, v) in HELP {
                        ui.monospace(*k);
                        ui.label(t(v));
                        ui.end_row();
                    }
                });
            });
    }

    fn alerts_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_alerts;
        let mut remove = None;
        let mut cmd = None;
        let mut clear = false;
        egui::Window::new(t("Security alerts")).open(&mut open).collapsible(false).show(ctx, |ui| {
            if self.alerts.is_empty() {
                ui.label(t("No alerts. You will be notified here when a contact (or your own account) gets a new device or a changed identity."));
                return;
            }
            egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                for (i, a) in self.alerts.iter().enumerate().rev() {
                    ui.group(|ui| {
                        let color = if a.severe {
                            egui::Color32::from_rgb(230, 80, 70)
                        } else {
                            egui::Color32::from_rgb(220, 160, 40)
                        };
                        ui.colored_label(color, &a.text);
                        ui.horizontal(|ui| {
                            match (a.kind, &a.device) {
                                (AlertKind::NewDevice, Some(dev)) => {
                                    if ui
                                        .button(t("Block device"))
                                        .on_hover_text("This device will no longer receive room keys from you")
                                        .clicked()
                                    {
                                        cmd = Some(Cmd::BlockDevice { user: a.user.clone(), device: dev.clone() });
                                        remove = Some(i);
                                    }
                                }
                                (AlertKind::IdentityChanged, _) if !a.own => {
                                    if ui.button(t("Accept new identity")).clicked() {
                                        cmd = Some(Cmd::AckIdentity { user: a.user.clone() });
                                        remove = Some(i);
                                    }
                                }
                                _ => {}
                            }
                            if ui.button(t("Dismiss")).clicked() {
                                remove = Some(i);
                            }
                        });
                    });
                }
            });
            if ui.button(t("Clear all")).clicked() {
                clear = true;
            }
        });
        self.show_alerts = open;
        if let Some(i) = remove {
            self.alerts.remove(i);
        }
        if clear {
            self.alerts.clear();
        }
        if let Some(c) = cmd {
            self.cmd(c);
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_settings;
        let mut new_settings = self.settings.clone();
        let mut cmd = None;
        let mut lock_now = false;
        let mut remove: Option<(OwnedDeviceId, String)> = None;
        let (lock, duress, keyring) = self.security;
        let green = egui::Color32::from_rgb(70, 170, 90);
        let amber = egui::Color32::from_rgb(210, 150, 30);
        let red = egui::Color32::from_rgb(220, 70, 60);
        egui::Window::new(t("Settings"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fixed_size([620.0, 440.0])
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    // 左：タブ
                    ui.vertical(|ui| {
                        ui.set_width(130.0);
                        ui.spacing_mut().item_spacing.y = 4.0;
                        let mut tabs = Vec::new();
                        if !self.decoy {
                            tabs.push((SettingsTab::Account, t("👤  Account")));
                        }
                        tabs.push((SettingsTab::Appearance, t("🎨  Appearance")));
                        tabs.push((SettingsTab::Notifications, t("🔔  Notifications")));
                        tabs.push((SettingsTab::Privacy, t("👁  Privacy")));
                        if !self.decoy {
                            tabs.push((SettingsTab::Security, t("🔐  Security")));
                            tabs.push((SettingsTab::Devices, t("💻  Devices")));
                        }
                        tabs.push((SettingsTab::Network, t("🌐  Network")));
                        if !self.decoy {
                            tabs.push((SettingsTab::Emoji, t("😀  Emoji")));
                        }
                        for (tab, label) in tabs {
                            let sel = self.settings_tab == tab;
                            if ui
                                .add_sized([130.0, 30.0], egui::Button::selectable(sel, label))
                                .clicked()
                            {
                                self.settings_tab = tab;
                            }
                        }
                    });
                    ui.separator();
                    // 右：内容
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                        // 親が横並びなので、中身は縦に並べ直す
                        ui.vertical(|ui| {
                        ui.set_width(450.0);
                        match self.settings_tab {
                            SettingsTab::Account => {
                                if let Some(c) = self.account_tab(ui) {
                                    cmd = Some(c);
                                }
                            }
                            SettingsTab::Notifications => {
                                widgets::card(ui, t("Desktop notifications"), |ui| {
                                    widgets::setting_row(
                                        ui,
                                        t("Notify me about new messages"),
                                        t("While the app is running, show a notification for messages in rooms you aren't looking at. Rooms muted in another client stay silent."),
                                        |ui| {
                                            widgets::toggle(ui, &mut new_settings.notifications);
                                        },
                                    );
                                    ui.separator();
                                    widgets::setting_row(
                                        ui,
                                        t("Show message content"),
                                        t("Show the room, the sender and the text. When off, or while the app is locked, notifications only say “New message”."),
                                        |ui| {
                                            ui.add_enabled_ui(new_settings.notifications, |ui| {
                                                widgets::toggle(ui, &mut new_settings.notify_preview);
                                            });
                                        },
                                    );
                                });
                                widgets::card(ui, t("Unread messages"), |ui| {
                                    ui.add(egui::Label::new(t(
                                        "The number next to a room counts messages you haven't opened yet. What you have read is \
                                         remembered only on this device, so it is never sent to the server.",
                                    )).wrap());
                                });
                            }
                            SettingsTab::Appearance => {
                                widgets::card(ui, t("Language"), |ui| {
                                    ui.weak(t("Language of the app's menus and messages."));
                                    ui.horizontal(|ui| {
                                        language_picker(ui, &mut new_settings.language);
                                    });
                                });
                                widgets::card(ui, t("Theme"), |ui| {
                                    ui.horizontal(|ui| {
                                        for (t, label) in [(Theme::System, t("System")), (Theme::Dark, t("Dark")), (Theme::Light, t("Light"))] {
                                            if ui
                                                .add_sized([90.0, 28.0], egui::Button::selectable(new_settings.theme == t, label))
                                                .clicked()
                                            {
                                                new_settings.theme = t;
                                            }
                                        }
                                    });
                                });
                                widgets::card(ui, t("Color theme"), |ui| {
                                    ui.weak(t("Colors and icon to match one of the dogs."));
                                    ui.horizontal_wrapped(|ui| {
                                        for a in Accent::ALL {
                                            let sel = new_settings.accent == a;
                                            let (uri, bytes) = accent_icon(a);
                                            let img = egui::Image::from_bytes(uri, bytes).fit_to_exact_size(egui::vec2(40.0, 40.0));
                                            let resp = ui.add(
                                                egui::Button::selectable(sel, (img, accent_name(a)))
                                                    .min_size(egui::vec2(96.0, 52.0)),
                                            );
                                            if resp.clicked() {
                                                new_settings.accent = a;
                                            }
                                        }
                                    });
                                });
                                widgets::card(ui, t("Transparency"), |ui| {
                                    widgets::setting_row(
                                        ui,
                                        t("Background opacity"),
                                        t("Like a terminal emulator: only the background becomes see-through; text stays sharp."),
                                        |ui| {
                                            ui.add(
                                                egui::Slider::new(&mut new_settings.opacity, 0.3..=1.0)
                                                    .show_value(false),
                                            );
                                        },
                                    );
                                    ui.weak(tf(
                                        "Current: {}%  ·  needs a desktop that supports transparent windows",
                                        &[&format!("{:.0}", new_settings.opacity * 100.0)],
                                    ));
                                });
                                widgets::card(ui, t("Messages"), |ui| {
                                    widgets::setting_row(
                                        ui,
                                        t("Format messages with Markdown"),
                                        t("**bold**, *italic*, `code`, > quotes and lists. /plain sends one message exactly as typed."),
                                        |ui| {
                                            widgets::toggle(ui, &mut new_settings.markdown);
                                        },
                                    );
                                });
                            }
                            SettingsTab::Privacy => {
                                widgets::card(ui, t("Low-metadata mode"), |ui| {
                                    widgets::setting_row(
                                        ui,
                                        t("Reduce what the server can learn"),
                                        t("Hides activity patterns and identifying details."),
                                        |ui| {
                                            widgets::toggle(ui, &mut new_settings.low_metadata);
                                        },
                                    );
                                    ui.separator();
                                    for line in [
                                        t("Presence is always “offline” (after restart)"),
                                        t("Generic device name and user agent"),
                                        t("Original file names are not sent (image.jpg, video.mp4 …)"),
                                        t("Messages are sent after a random 0.5–4 s delay"),
                                    ] {
                                        ui.label(format!("•  {line}"));
                                    }
                                });
                                widgets::card(ui, t("Always on"), |ui| {
                                    for line in [
                                        t("Read receipts and typing notifications are never sent"),
                                        t("Location and camera data (EXIF) are removed from images"),
                                        t("Opened media is deleted when you quit"),
                                        t("Unsent drafts are kept only in memory and cleared when the app locks"),
                                    ] {
                                        ui.label(format!("✔  {line}"));
                                    }
                                });
                                if !self.decoy {
                                    widgets::card(ui, t("Ignored users"), |ui| {
                                        ui.add(egui::Label::new(t(
                                            "You don't see messages or invites from these people. To ignore someone, \
                                             right-click one of their messages.",
                                        )).wrap());
                                        if self.ignored.is_empty() {
                                            ui.weak(t("You aren't ignoring anyone."));
                                        }
                                        for u in &self.ignored {
                                            ui.horizontal(|ui| {
                                                ui.label(u.as_str());
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    if ui.button(t("Stop ignoring")).clicked() {
                                                        cmd = Some(Cmd::UnignoreUser { user: u.clone() });
                                                    }
                                                });
                                            });
                                        }
                                    });
                                }
                            }
                            SettingsTab::Security => {
                                widgets::card(ui, t("Key backup"), |ui| {
                                    ui.add(egui::Label::new(
                                        t("Messages sent before this device logged in can only be read with keys from your \
                                         key backup. Enter the recovery key (or security phrase) you saved when you set up \
                                         backup in Element or another client."),
                                    ).wrap());
                                    match &self.recovery {
                                        Some((true, st, _)) => {
                                            ui.colored_label(green, tf("✔ {}", &[&st]));
                                        }
                                        Some((false, st, on_server)) => {
                                            ui.colored_label(amber, st.as_str());
                                            if !on_server {
                                                ui.weak(t("No key backup was found on the server."));
                                            }
                                        }
                                        None => {
                                            ui.weak(t("Checking…"));
                                        }
                                    }
                                    let no_backup = matches!(&self.recovery, Some((false, _, false)));
                                    if no_backup {
                                        ui.add(egui::Label::new(
                                            t("Turn on key backup so you don't lose access to your messages if this device \
                                             is lost. You'll get a recovery key to keep somewhere safe."),
                                        ).wrap());
                                        let label = if self.restoring { t("Setting up…") } else { t("Set up key backup") };
                                        if ui.add_enabled(!self.restoring, egui::Button::new(label)).clicked() {
                                            cmd = Some(Cmd::SetupBackup);
                                            self.restoring = true;
                                        }
                                    }
                                    if !no_backup && !self.recovery.as_ref().is_some_and(|r| r.0) {
                                    ui.horizontal(|ui| {
                                        let r = ui.add(
                                            egui::TextEdit::singleline(&mut self.recovery_key)
                                                .password(true)
                                                .hint_text("EsT1 xxxx xxxx …  or security phrase")
                                                .desired_width(300.0),
                                        );
                                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                        let label = if self.restoring { t("Restoring…") } else { t("Restore") };
                                        if (ui.add_enabled(!self.restoring, egui::Button::new(label)).clicked() || enter)
                                            && !self.recovery_key.trim().is_empty()
                                        {
                                            cmd = Some(Cmd::RestoreBackup { key: Zeroizing::new(self.recovery_key.clone()) });
                                            self.recovery_key.zeroize();
                                            self.restoring = true;
                                        }
                                    });
                                    }
                                    ui.collapsing(t("Import from a key file instead"), |ui| {
                                        ui.weak(t("Element: Settings → Security & Privacy → Export E2E room keys"));
                                        ui.horizontal(|ui| {
                                            ui.add(
                                                egui::TextEdit::singleline(&mut self.import_pass)
                                                    .password(true)
                                                    .hint_text("File passphrase")
                                                    .desired_width(220.0),
                                            );
                                            if ui.button(t("Choose file…")).clicked() && !self.import_pass.is_empty() {
                                                cmd = Some(Cmd::ImportKeysFile { passphrase: Zeroizing::new(self.import_pass.clone()) });
                                                self.import_pass.zeroize();
                                            }
                                        });
                                    });
                                });
                                widgets::card(ui, t("Export room keys"), |ui| {
                                    ui.add(egui::Label::new(t(
                                        "Save the keys for your encrypted messages to a file protected by a passphrase. \
                                         Import it in another app (or here later) to read your old messages without key backup.",
                                    )).wrap());
                                    egui::Grid::new("exportgrid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                                        ui.label(t("File passphrase"));
                                        ui.add(egui::TextEdit::singleline(&mut self.export_pass[0]).password(true).desired_width(220.0));
                                        ui.end_row();
                                        ui.label(t("Repeat"));
                                        ui.add(egui::TextEdit::singleline(&mut self.export_pass[1]).password(true).desired_width(220.0));
                                        ui.end_row();
                                    });
                                    let [a, b] = &self.export_pass;
                                    let problem = if a.is_empty() {
                                        None
                                    } else if a.chars().count() < 8 {
                                        Some(t("Use at least 8 characters"))
                                    } else if a != b {
                                        Some(t("The passphrases don't match"))
                                    } else {
                                        None
                                    };
                                    if let Some(p) = problem {
                                        ui.colored_label(amber, p);
                                    }
                                    let ok = !a.is_empty() && problem.is_none();
                                    if ui.add_enabled(ok, egui::Button::new(t("Export keys…"))).clicked() {
                                        cmd = Some(Cmd::ExportKeysFile { passphrase: Zeroizing::new(self.export_pass[0].clone()) });
                                        for p in &mut self.export_pass {
                                            p.zeroize();
                                        }
                                    }
                                    ui.weak(t("Anyone with the file and its passphrase can read your encrypted messages. Keep both safe."));
                                });
                                widgets::card(ui, t("Startup passphrase"), |ui| {
                                    if lock {
                                        ui.colored_label(green, t("🔐 A passphrase is required to start the app"));
                                    } else {
                                        ui.label(t("The key is stored in the system keyring, so the app starts without a passphrase."));
                                    }
                                    egui::Grid::new("lockgrid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                                        ui.label(t("New passphrase"));
                                        ui.add(egui::TextEdit::singleline(&mut self.lock_pass[0]).password(true).desired_width(220.0));
                                        ui.end_row();
                                        ui.label(t("Repeat"));
                                        ui.add(egui::TextEdit::singleline(&mut self.lock_pass[1]).password(true).desired_width(220.0));
                                        ui.end_row();
                                    });
                                    ui.horizontal(|ui| {
                                        if ui.button(if lock { t("Change passphrase") } else { t("Set passphrase") }).clicked() {
                                            if self.lock_pass[0] != self.lock_pass[1] {
                                                self.status = t("Error: passphrases do not match").into();
                                                cmd = None;
                                            } else {
                                                cmd = Some(Cmd::SetLock { passphrase: Some(Zeroizing::new(self.lock_pass[0].clone())) });
                                                self.lock_pass.iter_mut().for_each(|p| p.zeroize());
                                            }
                                        }
                                        if lock && keyring && ui.button(t("Remove (use system keyring)")).clicked() {
                                            cmd = Some(Cmd::SetLock { passphrase: None });
                                        }
                                    });
                                });
                                widgets::card(ui, t("Auto-lock"), |ui| {
                                    widgets::setting_row(
                                        ui,
                                        t("Lock after inactivity"),
                                        t("Hides everything and asks for your passphrase again. Messages shown on screen are cleared from memory."),
                                        |ui| {
                                            let label = |m: u32| if m == 0 { t("Off").to_owned() } else { tf("{} min", &[&m]) };
                                            ui.add_enabled_ui(lock, |ui| {
                                                egui::ComboBox::from_id_salt("autolock")
                                                    .selected_text(label(new_settings.auto_lock_mins))
                                                    .show_ui(ui, |ui| {
                                                        for m in [0, 1, 2, 5, 10, 15, 30, 60] {
                                                            ui.selectable_value(&mut new_settings.auto_lock_mins, m, label(m));
                                                        }
                                                    });
                                            });
                                        },
                                    );
                                    widgets::setting_row(
                                        ui,
                                        t("Lock with the screen"),
                                        t("Also lock ginZO when your computer's screen locks or it goes to sleep."),
                                        |ui| {
                                            ui.add_enabled(lock, egui::Checkbox::without_text(&mut new_settings.lock_with_screen));
                                        },
                                    );
                                    if lock {
                                        if ui.button(t("🔒 Lock now   (Ctrl+L)")).clicked() {
                                            lock_now = true;
                                        }
                                    } else {
                                        ui.colored_label(amber, t("Set a startup passphrase above to use locking."));
                                    }
                                });
                                widgets::card(ui, t("Duress passphrase"), |ui| {
                                    ui.add(egui::Label::new(
                                        t("If someone forces you to unlock the app, type this instead of your real passphrase. \
                                         All local data is silently destroyed and an empty account is shown. \
                                         Your account on the server is not affected."),
                                    ).wrap());
                                    if !lock {
                                        ui.colored_label(amber, t("Set a startup passphrase first."));
                                        return;
                                    }
                                    if duress {
                                        ui.colored_label(green, t("✔ Duress passphrase is set"));
                                        if !self.duress_remote {
                                            ui.colored_label(
                                                amber,
                                                t("Set it again to also sign this device out on the server when it is used."),
                                            );
                                        }
                                    }
                                    ui.weak(t("When used, this device is also signed out on the server."));
                                    egui::Grid::new("duressgrid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                                        ui.label(t("Duress passphrase"));
                                        ui.add(egui::TextEdit::singleline(&mut self.duress_pass[0]).password(true).desired_width(220.0));
                                        ui.end_row();
                                        ui.label(t("Repeat"));
                                        ui.add(egui::TextEdit::singleline(&mut self.duress_pass[1]).password(true).desired_width(220.0));
                                        ui.end_row();
                                    });
                                    ui.horizontal(|ui| {
                                        if ui.button(if duress { t("Change") } else { t("Set duress passphrase") }).clicked() {
                                            if self.duress_pass[0] != self.duress_pass[1] {
                                                self.status = t("Error: passphrases do not match").into();
                                            } else {
                                                cmd = Some(Cmd::SetDuress { passphrase: Some(Zeroizing::new(self.duress_pass[0].clone())) });
                                                self.duress_pass.iter_mut().for_each(|p| p.zeroize());
                                            }
                                        }
                                        if duress && ui.button(t("Remove")).clicked() {
                                            cmd = Some(Cmd::SetDuress { passphrase: None });
                                        }
                                    });
                                });
                            }
                            SettingsTab::Devices => {
                                if !self.devices_requested {
                                    self.devices_requested = true;
                                    cmd = Some(Cmd::ListDevices);
                                }
                                if let Some(d) = self.devices.as_ref().and_then(|v| v.iter().find(|d| d.current)) {
                                    widgets::card(ui, t("Encryption details of this device"), |ui| {
                                        ui.add(egui::Label::new(t(
                                            "To verify this device by hand, check that another device shows the same session key. These values are public; they are safe to share.",
                                        )).wrap());
                                        ui.horizontal(|ui| {
                                            ui.label(t("Session ID"));
                                            ui.label(egui::RichText::new(d.id.as_str()).monospace());
                                            if ui.small_button(t("⎘ Copy")).clicked() {
                                                ui.ctx().copy_text(d.id.to_string());
                                            }
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label(t("Session key"));
                                            if let Some(k) = &d.key {
                                                if ui.small_button(t("⎘ Copy")).clicked() {
                                                    ui.ctx().copy_text(k.clone());
                                                }
                                            }
                                        });
                                        match &d.key {
                                            Some(k) => {
                                                ui.add(egui::Label::new(egui::RichText::new(group4(k)).monospace().size(14.0)).wrap());
                                            }
                                            None => {
                                                ui.weak(t("Unknown"));
                                            }
                                        }
                                    });
                                }
                                widgets::card(ui, t("Your devices"), |ui| {
                                    ui.horizontal(|ui| {
                                        ui.add(egui::Label::new(
                                            t("Everything signed in to your account. Remove any you don't recognise."),
                                        ).wrap());
                                    });
                                    if ui.small_button(t("Refresh")).clicked() {
                                        cmd = Some(Cmd::ListDevices);
                                    }
                                    let Some(devs) = &self.devices else {
                                        ui.spinner();
                                        return;
                                    };
                                    for d in devs {
                                        ui.separator();
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.set_width(300.0);
                                                ui.horizontal(|ui| {
                                                    let name = d.name.as_deref().unwrap_or(t("Unnamed device"));
                                                    ui.label(egui::RichText::new(name).strong());
                                                    if d.current {
                                                        ui.label(egui::RichText::new(t("This device")).small().color(green));
                                                    }
                                                });
                                                let mut info = d.id.to_string();
                                                if let Some(ts) = d.last_seen {
                                                    info.push_str(&tf("  ·  last seen {}", &[&widgets::local_time(ts).format("%Y-%m-%d %H:%M")]));
                                                }
                                                if let Some(ip) = &d.ip {
                                                    info.push_str(&format!("  ·  {ip}"));
                                                }
                                                ui.add(egui::Label::new(egui::RichText::new(info).small().weak()).wrap());
                                                if let (Some(k), false) = (&d.key, d.current) {
                                                    ui.add(egui::Label::new(egui::RichText::new(format!("🔑 {}", group4(k))).small().monospace().weak()).wrap())
                                                        .on_hover_text(t("Session key"));
                                                }
                                                match d.verified {
                                                    Some(true) => {
                                                        ui.label(egui::RichText::new(t("✔ Verified")).small().color(green));
                                                    }
                                                    Some(false) => {
                                                        ui.label(egui::RichText::new(t("⚠ Not verified")).small().color(amber));
                                                    }
                                                    None => {}
                                                }
                                            });
                                            if !d.current {
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    if ui.button(t("Remove")).clicked() {
                                                        remove = Some((
                                                            d.id.clone(),
                                                            d.name.clone().unwrap_or_else(|| t("Unnamed device").into()),
                                                        ));
                                                    }
                                                });
                                            }
                                        });
                                    }
                                });
                            }
                            SettingsTab::Emoji => {
                                if self.user_packs.is_none() && !self.user_packs_requested {
                                    self.user_packs_requested = true;
                                    cmd = Some(Cmd::LoadPacks { room: None });
                                }
                                let mut fetch = Vec::new();
                                let imgs = &mut self.emote_imgs;
                                widgets::card(ui, t("Your emoji pack"), |ui| {
                                    ui.add(egui::Label::new(egui::RichText::new(t(
                                        "Custom emoji and stickers (MSC2545 image packs). Your pack is stored in your account and works in every room. Emoji images are uploaded unencrypted, like avatars.",
                                    )).small().weak()).wrap());
                                    ui.add_space(4.0);
                                    let (sc, usage) = &mut self.new_emote;
                                    ui.horizontal(|ui| {
                                        ui.add(egui::TextEdit::singleline(sc).hint_text(t("Shortcode")).desired_width(130.0));
                                        egui::ComboBox::from_id_salt("emote_usage")
                                            .selected_text(t(EMOTE_USAGES[*usage as usize].0))
                                            .show_ui(ui, |ui| {
                                                for (i, (label, _)) in EMOTE_USAGES.iter().enumerate() {
                                                    ui.selectable_value(usage, i as u8, t(label));
                                                }
                                            });
                                        let code = sc.trim().trim_matches(':').to_owned();
                                        if ui.add_enabled(emoji::valid_shortcode(&code), egui::Button::new(t("Add image…"))).clicked() {
                                            cmd = Some(Cmd::AddEmote { shortcode: code, usage: EMOTE_USAGES[*usage as usize].1 });
                                            sc.clear();
                                        }
                                    });
                                    let code = sc.trim().trim_matches(':');
                                    if !code.is_empty() && !emoji::valid_shortcode(code) {
                                        ui.colored_label(amber, t("Shortcodes may use letters, digits, - and _"));
                                    }
                                    ui.weak(t("Type :shortcode: in a message to send a custom emoji"));
                                    let Some(packs) = &self.user_packs else {
                                        ui.spinner();
                                        return;
                                    };
                                    let mine = packs.iter().find(|p| p.source == PackSource::User);
                                    let emotes = mine.map(|p| p.emotes.as_slice()).unwrap_or(&[]);
                                    if emotes.is_empty() {
                                        ui.weak(t("Your pack is empty."));
                                    }
                                    for e in emotes {
                                        ui.separator();
                                        ui.horizontal(|ui| {
                                            match emote_img(&e.url, 32.0, imgs, &mut fetch) {
                                                Some(img) => {
                                                    ui.add(img);
                                                }
                                                None => {
                                                    emote_placeholder(ui, 32.0);
                                                }
                                            }
                                            ui.monospace(format!(":{}:", e.shortcode));
                                            let usage = match (e.emoticon, e.sticker) {
                                                (true, true) => "Emoji and sticker",
                                                (true, false) => "Emoji only",
                                                _ => "Sticker only",
                                            };
                                            ui.weak(t(usage));
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                if ui.small_button(t("Remove")).clicked() {
                                                    cmd = Some(Cmd::RemoveEmote { shortcode: e.shortcode.clone() });
                                                }
                                            });
                                        });
                                    }
                                });
                                widgets::card(ui, t("Packs in this room"), |ui| {
                                    let room_packs: Vec<&Pack> = self
                                        .selected
                                        .as_ref()
                                        .and_then(|r| self.packs.get(r))
                                        .map(|v| v.iter().filter(|p| matches!(&p.source, PackSource::Room { room, .. } if Some(room) == self.selected.as_ref())).collect())
                                        .unwrap_or_default();
                                    if room_packs.is_empty() {
                                        ui.weak(t("No packs in the current room."));
                                    }
                                    for p in room_packs {
                                        let PackSource::Room { room, state_key } = &p.source else { continue };
                                        widgets::setting_row(ui, &p.name, &format!("{} · {}", p.emotes.len(), t("Emoji")), |ui| {
                                            let mut on = p.global;
                                            if widgets::toggle(ui, &mut on).changed() {
                                                cmd = Some(Cmd::SetPackGlobal { room: room.clone(), state_key: state_key.clone(), on });
                                            }
                                        });
                                        ui.weak(t("Enable in all rooms"));
                                    }
                                    let others: Vec<&Pack> = self
                                        .user_packs
                                        .iter()
                                        .flatten()
                                        .filter(|p| p.global && !matches!(&p.source, PackSource::Room { room, .. } if Some(room) == self.selected.as_ref()))
                                        .collect();
                                    for p in others {
                                        let PackSource::Room { room, state_key } = &p.source else { continue };
                                        ui.separator();
                                        widgets::setting_row(ui, &p.name, t("Enable in all rooms"), |ui| {
                                            let mut on = true;
                                            if widgets::toggle(ui, &mut on).changed() {
                                                cmd = Some(Cmd::SetPackGlobal { room: room.clone(), state_key: state_key.clone(), on });
                                            }
                                        });
                                    }
                                });
                                if ui.small_button(t("Reload")).clicked() {
                                    self.packs.clear();
                                    self.packs_requested.clear();
                                    self.user_packs = None;
                                    self.user_packs_requested = false;
                                }
                                for c in fetch {
                                    self.cmd_tx.send(c).ok();
                                }
                            }
                            SettingsTab::Network => {
                                widgets::card(ui, t("Connection"), |ui| {
                                    match &self.tls {
                                        Some(Ok(g)) if net::is_pq(g) => {
                                            ui.colored_label(green, t("🛡 Post-quantum protected"));
                                            ui.weak(tf("Key exchange: {} (X25519 + ML-KEM-768 hybrid)", &[&g]));
                                        }
                                        Some(Ok(g)) => {
                                            ui.colored_label(amber, t("⚠ Classical key exchange only"));
                                            ui.weak(tf("Key exchange: {}. The server does not support post-quantum TLS.", &[&g]));
                                        }
                                        Some(Err(e)) => {
                                            ui.colored_label(red, t("Could not check the connection"));
                                            ui.weak(e.as_str());
                                        }
                                        None => {
                                            ui.weak(t("Checking…"));
                                        }
                                    }
                                });
                                widgets::card(ui, t("Sync"), |ui| {
                                    match &self.sync_mode {
                                        Some(m) if m.starts_with("Simplified") => {
                                            ui.colored_label(green, format!("⚡ {m}"));
                                            ui.weak(t("Fast startup: the server sends only what the room list needs."));
                                        }
                                        Some(m) => {
                                            ui.label(m.as_str());
                                        }
                                        None => {
                                            ui.weak(t("Checking…"));
                                        }
                                    }
                                });
                                widgets::card(ui, t("Post-quantum TLS"), |ui| {
                                    widgets::setting_row(
                                        ui,
                                        t("Require post-quantum TLS"),
                                        t("Refuse servers that don't support X25519MLKEM768. Applies after restart."),
                                        |ui| {
                                            widgets::toggle(ui, &mut new_settings.strict_pq);
                                        },
                                    );
                                });
                            }
                        }
                        });
                    });
                });
            });
        self.show_settings = open;
        // パスフレーズ不一致などはここで通知
        if self.status == t("Error: passphrases do not match") {
            let msg = std::mem::take(&mut self.status);
            self.toast(msg);
        }
        if new_settings != self.settings {
            // すぐ画面に反映し、保存はスライダーを離してから
            self.settings = new_settings;
            self.settings_dirty = true;
        }
        if self.settings_dirty && !ctx.input(|i| i.pointer.any_down()) {
            self.settings_dirty = false;
            self.cmd(Cmd::SetSettings(self.settings.clone()));
        }
        if let Some(c) = cmd {
            self.cmd(c);
        }
        if let Some((id, name)) = remove {
            self.remove_device = Some((id, name, String::new(), false));
        }
        if lock_now {
            self.lock(ctx);
        }
    }

    /// 設定の「アカウント」タブ。送るコマンドを返す
    fn account_tab(&mut self, ui: &mut egui::Ui) -> Option<Cmd> {
        let mut cmd = None;
        widgets::card(ui, t("Profile"), |ui| {
            ui.horizontal(|ui| {
                let name = self.own_name.clone().unwrap_or_else(|| widgets::short_name(&self.me).to_owned());
                widgets::avatar(ui, &self.me, &name, self.own_avatar.as_ref(), 64.0);
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new(&name).strong().size(16.0));
                    ui.weak(&self.me);
                    ui.horizontal(|ui| {
                        if ui.button(t("Change picture…")).clicked() {
                            cmd = Some(Cmd::PickAvatar);
                        }
                        if self.own_avatar.is_some() && ui.button(t("Remove picture")).clicked() {
                            cmd = Some(Cmd::RemoveAvatar);
                        }
                    });
                });
            });
            ui.weak(t("Location and camera data are removed from the picture before it is uploaded. Everyone in your rooms can see it."));
            ui.separator();
            ui.label(t("Display name"));
            ui.horizontal(|ui| {
                let edit = self.name_edit.get_or_insert_with(|| self.own_name.clone().unwrap_or_default());
                let r = ui.add(egui::TextEdit::singleline(edit).desired_width(260.0).hint_text(widgets::short_name(&self.me)));
                let changed = Some(edit.trim()) != self.own_name.as_deref().map(str::trim);
                if ui.add_enabled(changed, egui::Button::new(t("Save"))).clicked()
                    || (changed && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                {
                    cmd = Some(Cmd::SetDisplayName { name: edit.clone() });
                }
            });
        });

        if !self.threepids_requested {
            self.threepids_requested = true;
            cmd = Some(Cmd::ListThreePids);
        }
        widgets::card(ui, t("Email addresses and phone numbers"), |ui| {
            ui.add(egui::Label::new(t(
                "Used to reset your password and, if you allow it, to let people find you. Other people can't see them.",
            )).wrap());
            let Some((list, manage)) = self.threepids.clone() else {
                ui.spinner();
                return;
            };
            for p in &list {
                ui.separator();
                ui.horizontal(|ui| {
                    let icon = if p.medium == "email" { "✉" } else { "📞" };
                    ui.label(format!("{icon}  {}", p.address));
                    if manage.is_none() {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button(t("Remove")).clicked() {
                                cmd = Some(Cmd::RemoveThreePid { medium: p.medium.clone(), address: p.address.clone() });
                            }
                        });
                    }
                });
            }
            if list.is_empty() {
                ui.weak(t("None added"));
            }
            ui.separator();
            if let Some(url) = manage {
                // OAuth（MAS）のサーバーではクライアントから変えられない
                ui.add(egui::Label::new(t("Your server manages these on its account page.")).wrap());
                if ui.button(t("Open account page")).clicked() {
                    if let Err(e) = secure::open_url(&url) {
                        self.status = tf("Error: {}", &[&e]);
                    }
                }
                return;
            }
            match &self.tp_step {
                Some(backend::ThreePidStep::EmailSent(addr)) => {
                    ui.add(egui::Label::new(tf("We sent an email to {}. Open the link in it, then press Continue.", &[addr])).wrap());
                    ui.horizontal(|ui| {
                        if ui.button(t("Continue")).clicked() {
                            cmd = Some(Cmd::FinishThreePid { password: None });
                        }
                        if ui.button(t("Cancel")).clicked() {
                            self.tp_step = None;
                            cmd = Some(Cmd::CancelThreePid);
                        }
                    });
                }
                Some(backend::ThreePidStep::CodeSent(num)) => {
                    ui.add(egui::Label::new(tf("We sent a code by SMS to {}. Enter it here.", &[num])).wrap());
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.tp_code).desired_width(120.0).hint_text("123456"));
                        if ui.add_enabled(!self.tp_code.trim().is_empty(), egui::Button::new(t("Confirm"))).clicked() {
                            cmd = Some(Cmd::SubmitPhoneCode { code: self.tp_code.clone() });
                        }
                        if ui.button(t("Cancel")).clicked() {
                            self.tp_step = None;
                            self.tp_code.clear();
                            cmd = Some(Cmd::CancelThreePid);
                        }
                    });
                }
                Some(backend::ThreePidStep::NeedsPassword) => {
                    ui.label(t("Enter your account password to finish."));
                    ui.horizontal(|ui| {
                        let r = ui.add(egui::TextEdit::singleline(&mut self.tp_password).password(true).desired_width(200.0));
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if (ui.add_enabled(!self.tp_password.is_empty(), egui::Button::new(t("Confirm"))).clicked() || enter)
                            && !self.tp_password.is_empty()
                        {
                            let pw = Zeroizing::new(std::mem::take(&mut self.tp_password));
                            cmd = Some(Cmd::FinishThreePid { password: Some(pw) });
                        }
                        if ui.button(t("Cancel")).clicked() {
                            self.tp_step = None;
                            self.tp_password.zeroize();
                            cmd = Some(Cmd::CancelThreePid);
                        }
                    });
                }
                Some(backend::ThreePidStep::Done) | None => {
                    ui.label(t("Add an email address"));
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.tp_email).desired_width(260.0).hint_text("name@example.com"));
                        if ui.add_enabled(self.tp_email.contains('@'), egui::Button::new(t("Add"))).clicked() {
                            cmd = Some(Cmd::AddEmail { email: self.tp_email.clone() });
                        }
                    });
                    ui.add_space(4.0);
                    ui.label(t("Add a phone number"));
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.tp_country).desired_width(40.0).char_limit(2).hint_text("JP"))
                            .on_hover_text(t("Country code (2 letters)"));
                        ui.add(egui::TextEdit::singleline(&mut self.tp_phone).desired_width(200.0).hint_text("09012345678"));
                        let ok = self.tp_country.trim().len() == 2 && self.tp_phone.chars().filter(char::is_ascii_digit).count() >= 4;
                        if ui.add_enabled(ok, egui::Button::new(t("Add"))).clicked() {
                            cmd = Some(Cmd::AddPhone { country: self.tp_country.clone(), number: self.tp_phone.clone() });
                        }
                    });
                    ui.weak(t("Many servers (including matrix.org) don't support phone numbers."));
                }
            }
        });
        cmd
    }

    fn dialog_window(&mut self, ctx: &egui::Context) {
        let Some(mut dialog_owned) = self.dialog.take() else { return };
        let dialog = &mut dialog_owned;
        let mut open = true;
        let mut done: Option<Cmd> = None;
        let (mut send_paste, mut cancel_paste) = (false, false);
        // ユーザー検索（窓は開いたまま）
        let mut search: Option<String> = None;
        // 公開ルームの検索 (語, サーバー)
        let mut explore: Option<(String, Option<String>)> = None;
        let mut open_room: Option<OwnedRoomId> = None;
        let public_rooms = self.public_rooms.as_ref();
        let joined: HashSet<OwnedRoomId> = self.rooms.iter().map(|r| r.id.clone()).collect();
        let low_meta = self.settings.low_metadata;
        let user_results = self.user_results.as_ref();
        let now = ctx.input(|i| i.time);
        let rooms: Vec<(OwnedRoomId, String)> = self
            .rooms
            .iter()
            .filter(|r| !r.is_space)
            .map(|r| (r.id.clone(), r.name.clone()))
            .collect();
        let space_children: Vec<OwnedRoomId> = match &*dialog {
            Dialog::AddToSpace { space, .. } => {
                self.rooms.iter().find(|r| &r.id == space).map(|r| r.children.clone()).unwrap_or_default()
            }
            _ => Vec::new(),
        };
        let current_space = self.space.clone();
        let current_space_name = self.space_name().map(str::to_owned);
        let selected = self.selected.clone();
        let encrypted: HashMap<OwnedRoomId, bool> = self.rooms.iter().map(|r| (r.id.clone(), r.encrypted)).collect();
        let pick_list = |ui: &mut egui::Ui, picks: &mut HashSet<OwnedRoomId>, skip: &[OwnedRoomId]| {
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                let mut any = false;
                for (id, name) in rooms.iter().filter(|(id, _)| !skip.contains(id)) {
                    any = true;
                    let mut on = picks.contains(id);
                    if ui.checkbox(&mut on, name).changed() {
                        if on {
                            picks.insert(id.clone());
                        } else {
                            picks.remove(id);
                        }
                    }
                }
                if !any {
                    ui.weak(t("No rooms to add"));
                }
            });
        };
        let title = match dialog {
            Dialog::NewSpace { .. } => t("Create a space"),
            Dialog::NewRoom { .. } => t("Create a room"),
            Dialog::AddToSpace { .. } => t("Add rooms to space"),
            Dialog::Forward { .. } => t("Forward message"),
            Dialog::NewPoll { .. } => t("Create a poll"),
            Dialog::FindUser { room: None, .. } => t("Start a chat"),
            Dialog::FindUser { room: Some(_), .. } => t("Invite people"),
            Dialog::Explore { .. } => t("Explore public rooms"),
            Dialog::PasteImage { .. } => t("Send image"),
        };
        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| match dialog {
                Dialog::NewSpace { name, topic, public, picks } => {
                    ui.label(t("A space groups rooms together, like a folder or a community."));
                    egui::Grid::new("ns").num_columns(2).show(ui, |ui| {
                        ui.label(t("Name"));
                        ui.text_edit_singleline(name);
                        ui.end_row();
                        ui.label(t("Topic"));
                        ui.text_edit_singleline(topic);
                        ui.end_row();
                        ui.label(t("Who can join"));
                        ui.horizontal(|ui| {
                            ui.radio_value(public, false, t("Invite only"));
                            ui.radio_value(public, true, t("Anyone with the link"));
                        });
                        ui.end_row();
                    });
                    ui.separator();
                    ui.label(t("Rooms to put in this space"));
                    pick_list(ui, picks, &[]);
                    ui.separator();
                    if ui.add_enabled(!name.trim().is_empty(), egui::Button::new(t("Create space"))).clicked() {
                        done = Some(Cmd::CreateSpace {
                            name: name.trim().to_owned(),
                            topic: topic.clone(),
                            public: *public,
                            rooms: picks.iter().cloned().collect(),
                        });
                    }
                }
                Dialog::NewRoom { name, topic, public, encrypted, in_space } => {
                    egui::Grid::new("nr").num_columns(2).show(ui, |ui| {
                        ui.label(t("Name"));
                        ui.text_edit_singleline(name);
                        ui.end_row();
                        ui.label(t("Topic"));
                        ui.text_edit_singleline(topic);
                        ui.end_row();
                        ui.label(t("Who can join"));
                        ui.horizontal(|ui| {
                            ui.radio_value(public, false, t("Invite only"));
                            ui.radio_value(public, true, t("Anyone with the link"));
                        });
                        ui.end_row();
                    });
                    ui.checkbox(encrypted, t("End-to-end encryption (cannot be turned off later)"));
                    if let Some(sp) = &current_space_name {
                        ui.checkbox(in_space, tf("Add to space \"{}\"", &[&sp]));
                    }
                    ui.separator();
                    if ui.add_enabled(!name.trim().is_empty(), egui::Button::new(t("Create room"))).clicked() {
                        done = Some(Cmd::CreateRoom {
                            name: name.trim().to_owned(),
                            topic: topic.clone(),
                            public: *public,
                            encrypted: *encrypted,
                            space: if *in_space { current_space.clone() } else { None },
                        });
                    }
                }
                Dialog::Forward { from, event_id, text, query, pick } => {
                    ui.add(egui::TextEdit::singleline(query).hint_text(t("Search rooms…")).desired_width(320.0));
                    egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                        ui.set_width(320.0);
                        for (id, name) in rooms.iter().filter(|(_, n)| fuzzy(n, query)) {
                            if ui.add(egui::Button::selectable(pick.as_ref() == Some(id), name)).clicked() {
                                *pick = Some(id.clone());
                            }
                        }
                    });
                    if let Some(to) = pick {
                        let from_enc = encrypted.get(from).copied().unwrap_or(false);
                        if from_enc && !encrypted.get(to).copied().unwrap_or(false) {
                            ui.colored_label(
                                egui::Color32::from_rgb(220, 160, 40),
                                t("⚠ That room is not encrypted: the server will be able to read the forwarded message."),
                            );
                        }
                    }
                    ui.separator();
                    if ui.add_enabled(pick.is_some(), egui::Button::new(t("Forward"))).clicked() {
                        if let Some(to) = pick.clone() {
                            done = Some(Cmd::Forward { from: from.clone(), event_id: event_id.clone(), to, text: text.clone() });
                        }
                    }
                }
                Dialog::NewPoll { question, answers, disclosed } => {
                    ui.label(t("Poll type"));
                    ui.horizontal(|ui| {
                        ui.radio_value(disclosed, true, t("Open poll"));
                        ui.radio_value(disclosed, false, t("Closed poll"));
                    });
                    ui.weak(if *disclosed {
                        t("Everyone can see the results while the poll is open")
                    } else {
                        t("Results are shown only after the poll ends")
                    });
                    ui.add_space(4.0);
                    ui.label(t("Question"));
                    ui.add(egui::TextEdit::singleline(question).desired_width(320.0));
                    ui.add_space(4.0);
                    ui.label(t("Options"));
                    let n = answers.len();
                    let mut remove = None;
                    for (i, a) in answers.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(a).hint_text(tf("Option {}", &[&(i + 1)])).desired_width(290.0));
                            if n > 2 && ui.small_button("✕").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove {
                        answers.remove(i);
                    }
                    if answers.len() < 20 && ui.button(t("➕ Add option")).clicked() {
                        answers.push(String::new());
                    }
                    ui.separator();
                    let filled: Vec<String> = answers.iter().map(|a| a.trim().to_owned()).filter(|a| !a.is_empty()).collect();
                    let ok = !question.trim().is_empty() && filled.len() >= 2;
                    if ui.add_enabled(ok, egui::Button::new(t("Create poll"))).clicked() {
                        if let Some(room) = selected.clone() {
                            done = Some(Cmd::SendPoll { room, question: question.trim().to_owned(), answers: filled, disclosed: *disclosed });
                        }
                    }
                }
                Dialog::FindUser { room, query, pick, edited, searched, focus } => {
                    if let Some(r) = room {
                        let name = rooms.iter().find(|(id, _)| id == r).map(|(_, n)| n.as_str()).unwrap_or(r.as_str());
                        ui.label(tf("Invite someone to {}", &[&name]));
                    } else {
                        ui.label(t("Start an end-to-end encrypted one-to-one chat."));
                    }
                    let resp = ui.add(
                        egui::TextEdit::singleline(query)
                            .hint_text(if low_meta { t("@name:server") } else { t("Name or @name:server") })
                            .desired_width(340.0),
                    );
                    if std::mem::take(focus) {
                        resp.request_focus();
                    }
                    if resp.changed() {
                        *edited = now;
                        *pick = None;
                    }
                    let q = query.trim();
                    // 打ち終わってから少し待って検索する（1 文字ごとにサーバーへ送らない）
                    if !low_meta && q.chars().count() >= 2 && q != searched {
                        if now - *edited >= 0.5 {
                            *searched = q.to_owned();
                            search = Some(q.to_owned());
                        } else {
                            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                        }
                    }
                    let mut list: Vec<Member> = Vec::new();
                    // 完全な ID が入力されたら、検索結果に無くてもそのまま選べる
                    if let Ok(id) = OwnedUserId::try_from(q) {
                        list.push(Member { name: id.to_string(), id });
                    }
                    let fresh = user_results.filter(|(term, _)| !low_meta && term == searched && !searched.is_empty());
                    if let Some((_, found)) = fresh {
                        for m in found {
                            if !list.iter().any(|x| x.id == m.id) {
                                list.push(m.clone());
                            }
                        }
                    }
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        ui.set_width(340.0);
                        for m in &list {
                            let sel = pick.as_ref().is_some_and(|p| p.id == m.id);
                            let label = if m.name == m.id.as_str() { m.name.clone() } else { format!("{}  ({})", m.name, m.id) };
                            if ui.add(egui::Button::selectable(sel, label).truncate()).clicked() {
                                *pick = Some(m.clone());
                            }
                        }
                        if list.is_empty() {
                            if low_meta {
                                ui.weak(t("Low-metadata mode: the user directory isn't searched. Enter the full ID."));
                            } else if q.chars().count() >= 2 && fresh.is_some() {
                                ui.weak(t("No users found. Servers usually only list people who share a room with you or are on the same server; try the full ID."));
                            } else if q.chars().count() >= 2 {
                                ui.weak(t("Searching…"));
                            } else {
                                ui.weak(t("Type a name, or a full ID like @name:matrix.org"));
                            }
                        }
                    });
                    ui.separator();
                    let label = if room.is_some() { t("Invite") } else { t("Start chat") };
                    let go = ui.add_enabled(pick.is_some(), egui::Button::new(label)).clicked()
                        || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && list.len() == 1);
                    if go {
                        if let Some(user) = pick.clone().map(|m| m.id).or_else(|| list.first().map(|m| m.id.clone())) {
                            done = Some(match room {
                                Some(room) => Cmd::Invite { room: room.clone(), user },
                                None => Cmd::StartDm { user },
                            });
                        }
                    }
                }
                Dialog::Explore { query, server, edited, searched, focus } => {
                    let resp = ui
                        .horizontal(|ui| {
                            let r = ui.add(egui::TextEdit::singleline(query).hint_text(t("Search public rooms…")).desired_width(300.0));
                            ui.add(egui::TextEdit::singleline(server).hint_text(t("Server (optional)")).desired_width(150.0))
                                .on_hover_text(t("Another server's directory, e.g. matrix.org. Leave empty for your own server."));
                            r
                        })
                        .inner;
                    if std::mem::take(focus) {
                        resp.request_focus();
                    }
                    if resp.changed() {
                        *edited = now;
                    }
                    let key = format!("{}\n{}", server.trim(), query.trim());
                    if key != *searched {
                        if now - *edited >= 0.5 {
                            *searched = key;
                            let sv = Some(server.trim().to_owned()).filter(|s| !s.is_empty());
                            explore = Some((query.trim().to_owned(), sv));
                        } else {
                            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                        }
                    }
                    ui.separator();
                    egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                        ui.set_width(470.0);
                        match public_rooms {
                            None => {
                                ui.spinner();
                            }
                            Some((_, Err(e))) => {
                                ui.colored_label(egui::Color32::from_rgb(220, 80, 70), tf("Error: {}", &[&e]));
                            }
                            Some((_, Ok(list))) if list.is_empty() => {
                                ui.weak(t("No public rooms found"));
                            }
                            Some((_, Ok(list))) => {
                                for r in list {
                                    egui::Frame::new()
                                        .fill(ui.visuals().faint_bg_color)
                                        .corner_radius(egui::CornerRadius::same(6))
                                        .inner_margin(egui::Margin::same(8))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.vertical(|ui| {
                                                    ui.set_width(ui.available_width() - 90.0);
                                                    ui.add(egui::Label::new(egui::RichText::new(&r.name).strong()).truncate());
                                                    let mut meta = tf("👥 {}", &[&r.members]);
                                                    if let Some(a) = &r.alias {
                                                        meta = format!("{a}  ·  {meta}");
                                                    }
                                                    ui.add(egui::Label::new(egui::RichText::new(meta).small().weak()).truncate());
                                                    if !r.topic.is_empty() {
                                                        let topic: String = r.topic.chars().take(200).collect();
                                                        ui.add(egui::Label::new(egui::RichText::new(topic).small()).wrap());
                                                    }
                                                });
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    if joined.contains(&r.id) {
                                                        if ui.button(t("Open")).clicked() {
                                                            open_room = Some(r.id.clone());
                                                        }
                                                    } else if r.joinable {
                                                        if ui.button(t("Join")).clicked() {
                                                            done = Some(Cmd::JoinPublic {
                                                                room: r.id.clone(),
                                                                alias: r.alias.clone(),
                                                                via: r.via.clone(),
                                                            });
                                                        }
                                                    } else {
                                                        ui.add_enabled(false, egui::Button::new(t("Join")))
                                                            .on_disabled_hover_text(t("This room needs an invite"));
                                                    }
                                                });
                                            });
                                        });
                                    ui.add_space(4.0);
                                }
                            }
                        }
                    });
                }
                Dialog::PasteImage { png, uri, size, .. } => {
                    let bytes: Arc<[u8]> = png.clone();
                    let [w, h] = *size;
                    let scale = (420.0 / w as f32).min(320.0 / h as f32).min(1.0);
                    ui.add(
                        egui::Image::from_bytes(uri.clone(), egui::load::Bytes::Shared(bytes))
                            .fit_to_exact_size(egui::vec2(w as f32 * scale, h as f32 * scale)),
                    );
                    ui.weak(tf("{} × {} px", &[&w, &h]));
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button(t("Send")).clicked() {
                            send_paste = true;
                        }
                        if ui.button(t("Cancel")).clicked() {
                            cancel_paste = true;
                        }
                    });
                }
                Dialog::AddToSpace { space, picks } => {
                    pick_list(ui, picks, &space_children);
                    ui.separator();
                    if ui.add_enabled(!picks.is_empty(), egui::Button::new(t("Add"))).clicked() {
                        done = Some(Cmd::AddToSpace { space: space.clone(), rooms: picks.iter().cloned().collect() });
                    }
                }
            });
        if let Some(term) = search {
            self.cmd(Cmd::SearchUsers { term });
        }
        if let Some((term, server)) = explore {
            self.public_rooms = None;
            self.cmd(Cmd::SearchPublicRooms { term, server });
        }
        if send_paste {
            if let Dialog::PasteImage { room, png, .. } = &dialog_owned {
                done = Some(Cmd::SendImageData { room: room.clone(), png: png.to_vec() });
            }
        }
        let keep = done.is_none() && open && !cancel_paste && open_room.is_none() && self.dialog.is_none();
        if let Some(c) = done {
            self.cmd(c);
        }
        if let Some(id) = open_room {
            self.run(Action::Room(id));
        }
        if keep {
            self.dialog = Some(dialog_owned);
        } else if let Dialog::PasteImage { uri, .. } = &dialog_owned {
            ctx.forget_image(uri);
        }
    }

    /// 最初の画面：新規登録かサインイン（ブラウザ）。古いサーバー向けにパスワードでのログインも残す
    fn login_ui(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.06).max(12.0));
                    ui.set_max_width(400.0);
                    app_logo(ui, 128.0);
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(APP_NAME).size(30.0).strong());
                    ui.weak(t("Secure, end-to-end encrypted chat on Matrix"));
                    ui.add_space(20.0);

                    if self.adding_account {
                        ui.label(egui::RichText::new(t("Add another account")).size(16.0));
                        if ui.link(t("← Back")).clicked() {
                            if self.oauth_wait.is_some() {
                                self.cmd(Cmd::CancelOAuth);
                            }
                            self.oauth_wait = None;
                            self.adding_account = false;
                            self.status.clear();
                            self.screen = Screen::Main;
                        }
                        ui.add_space(10.0);
                    }
                    if let Some(url) = self.oauth_wait.clone() {
                        self.oauth_wait_ui(ui, &url);
                        return;
                    }

                    widgets::card(ui, t("Homeserver"), |ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.hs).desired_width(f32::INFINITY));
                        ui.weak(t("matrix.org is the largest public server. You can use any server."));
                    });
                    if !self.keyring && !self.adding_account {
                        widgets::card(ui, t("Local passphrase"), |ui| {
                            ui.add(
                                egui::Label::new(
                                    t("No system keyring was found, so data on this computer is encrypted with \
                                     a passphrase you enter every time you start the app. It cannot be recovered."),
                                )
                                .wrap(),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.passphrase)
                                    .password(true)
                                    .hint_text("Passphrase (8+ characters)")
                                    .desired_width(f32::INFINITY),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.passphrase2)
                                    .password(true)
                                    .hint_text("Repeat passphrase")
                                    .desired_width(f32::INFINITY),
                            );
                        });
                    }

                    if self.password_login {
                        self.password_form(ui);
                    } else {
                        let big = egui::vec2(ui.available_width(), 40.0);
                        let create = egui::Button::new(egui::RichText::new(t("Create account")).size(16.0).color(egui::Color32::WHITE))
                            .fill(accent_button())
                            .min_size(big);
                        if ui.add(create).clicked() {
                            self.start_oauth(true);
                        }
                        ui.add_space(6.0);
                        if ui.add(egui::Button::new(egui::RichText::new(t("Sign in")).size(16.0)).min_size(big)).clicked() {
                            self.start_oauth(false);
                        }
                        ui.add_space(6.0);
                        ui.weak(t("You'll continue on your server's page in your web browser."));
                        ui.add_space(10.0);
                        if ui.link(t("Sign in with a password instead (older servers)")).clicked() {
                            self.password_login = true;
                            self.status.clear();
                        }
                    }
                    if self.keyring && !self.adding_account {
                        ui.add_space(10.0);
                        ui.weak(t("🔐 Data on this computer is encrypted with a key kept in your system keyring."));
                    }
                    if !self.status.is_empty() {
                        ui.add_space(8.0);
                        let err = i18n::is_error(&self.status) || self.status == t("This server doesn't support signing in through the browser. Sign in with your password below. To create an account, use your server's website.");
                        let color = if err { egui::Color32::from_rgb(220, 90, 70) } else { ui.visuals().text_color() };
                        ui.add(egui::Label::new(egui::RichText::new(&self.status).color(color)).wrap());
                    }
                    ui.add_space(18.0);
                    ui.horizontal(|ui| {
                        // 中央に寄せる
                        ui.add_space(((ui.available_width() - 210.0) * 0.5).max(0.0));
                        ui.label("🌐");
                        let mut lang = self.settings.language;
                        if language_picker(ui, &mut lang) {
                            let mut s = self.settings.clone();
                            s.language = lang;
                            self.settings.language = lang;
                            self.cmd(Cmd::SetSettings(s));
                        }
                    });
                });
            });
        });
    }

    /// 入力されたローカルのパスフレーズ（キーリングを使うときは None）。不一致ならエラー表示して Err
    fn local_passphrase(&mut self) -> Result<Option<Zeroizing<String>>, ()> {
        // アカウント追加時は、今の保管庫（パスフレーズ）をそのまま使う
        if self.keyring || self.adding_account {
            return Ok(None);
        }
        if self.passphrase.chars().count() < 8 {
            self.status = t("Error: the local passphrase must be at least 8 characters").into();
            return Err(());
        }
        if self.passphrase != self.passphrase2 {
            self.status = t("Error: passphrases do not match").into();
            return Err(());
        }
        Ok(Some(Zeroizing::new(self.passphrase.clone())))
    }

    fn start_oauth(&mut self, create: bool) {
        let Ok(passphrase) = self.local_passphrase() else { return };
        self.status = t("Contacting the server…").into();
        self.cmd(Cmd::OAuthLogin { hs: self.hs.trim().to_owned(), create, passphrase });
    }

    fn oauth_wait_ui(&mut self, ui: &mut egui::Ui, url: &str) {
        widgets::card(ui, t("Continue in your browser"), |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t("Waiting for you to finish on your server's page…"));
            });
            ui.add(
                egui::Label::new(
                    egui::RichText::new(t("When you're done, the browser sends you back here automatically.")).weak(),
                )
                .wrap(),
            );
            ui.horizontal(|ui| {
                if ui.button(t("Open the page again")).clicked() {
                    let _ = secure::open_url(url);
                }
                if ui.button(t("Copy link")).clicked() {
                    ui.ctx().copy_text(url.to_owned());
                }
            });
        });
        if ui.button(t("Cancel")).clicked() {
            self.cmd(Cmd::CancelOAuth);
            self.oauth_wait = None;
        }
    }

    fn password_form(&mut self, ui: &mut egui::Ui) {
        let mut submit = false;
        widgets::card(ui, t("Sign in with password"), |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.user)
                    .hint_text("Username or @user:server")
                    .desired_width(f32::INFINITY),
            );
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.pass)
                    .password(true)
                    .hint_text("Password")
                    .desired_width(f32::INFINITY),
            );
            submit |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.add(egui::Button::new(t("Sign in")).min_size(egui::vec2(ui.available_width(), 34.0))).clicked() {
                submit = true;
            }
        });
        if submit {
            let Ok(passphrase) = self.local_passphrase() else { return };
            self.status = t("Signing in…").into();
            self.cmd(Cmd::Login {
                hs: self.hs.trim().to_owned(),
                user: self.user.trim().to_owned(),
                pass: Zeroizing::new(self.pass.clone()),
                passphrase,
            });
        }
        if ui.link(t("← Back to browser sign-in")).clicked() {
            self.password_login = false;
            self.status.clear();
        }
    }

    fn unlock_ui(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            app_logo(ui, 72.0);
            ui.heading(t("Unlock"));
            ui.label(tf("Enter the local passphrase for {}", &[&self.me]));
            let r = ui.add(egui::TextEdit::singleline(&mut self.passphrase).password(true));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button(t("Unlock")).clicked() || enter) && !self.passphrase.is_empty() {
                self.status = t("Unlocking…").into();
                self.cmd(Cmd::Unlock { passphrase: Zeroizing::new(self.passphrase.clone()) });
                self.passphrase.zeroize();
            }
            ui.add_space(16.0);
            ui.collapsing(t("Forgot the passphrase?"), |ui| {
                ui.label(
                    t("The local data cannot be decrypted without it. You can delete it and log in \
                     again as a new device (you will need to verify again)."),
                );
                if ui.button(t("Delete local data and log in again")).clicked() {
                    self.cmd(Cmd::Reset);
                }
            });
            ui.label(&self.status);
        });
    }

    fn main_ui(&mut self, ui: &mut egui::Ui) {
        let opacity = self.settings.opacity;
        egui::Panel::top("top").frame(bar_frame(ui, opacity)).show(ui, |ui| {
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.set_min_height(34.0);
                ui.spacing_mut().item_spacing.x = 8.0;
                let own_name = self.own_name.clone().unwrap_or_else(|| widgets::short_name(&self.me).to_owned());
                widgets::avatar(ui, &self.me, &own_name, self.own_avatar.as_ref(), 32.0).on_hover_text(&self.me);
                let mut act = None;
                ui.menu_button(egui::RichText::new(format!("{own_name} ▾")).strong().size(15.0), |ui| {
                    ui.set_min_width(260.0);
                    ui.weak(t("Accounts"));
                    for a in &self.accounts {
                        let label = if a.active { format!("✔  {}", a.user_id) } else { format!("     {}", a.user_id) };
                        if ui.add(egui::Button::selectable(a.active, label)).clicked() && !a.active {
                            act = Some(Action::SwitchAccount(a.dir.clone()));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button(t("➕  Add another account…")).clicked() {
                        act = Some(Action::AddAccount);
                        ui.close();
                    }
                    if ui.button(tf("Log out of {}", &[&self.me])).clicked() {
                        act = Some(Action::Logout);
                        ui.close();
                    }
                })
                .response
                .on_hover_text(&self.me);
                if let Some(a) = act {
                    self.run(a);
                }
                ui.separator();
                match self.own_verified {
                    Some(true) => {
                        ui.colored_label(egui::Color32::from_rgb(80, 180, 80), t("✔ Verified device"));
                    }
                    Some(false) => {
                        ui.colored_label(egui::Color32::from_rgb(220, 160, 40), t("⚠ Unverified device"))
                            .on_hover_text("Other people's devices may not share room keys with this one until you verify it");
                    }
                    None => {}
                }
                match &self.tls {
                    Some(Ok(g)) if net::is_pq(g) => {
                        ui.colored_label(egui::Color32::from_rgb(80, 180, 80), "🛡 PQ TLS")
                            .on_hover_text(tf("Post-quantum hybrid key exchange: {}", &[&g]));
                    }
                    Some(Ok(g)) => {
                        ui.colored_label(egui::Color32::from_rgb(220, 160, 40), t("⚠ Classical TLS"))
                            .on_hover_text(tf("Key exchange: {}. The server does not offer post-quantum TLS.", &[&g]));
                    }
                    Some(Err(e)) => {
                        ui.colored_label(egui::Color32::from_rgb(230, 80, 70), "⚠ TLS?").on_hover_text(e);
                    }
                    None => {}
                }
                if self.settings.low_metadata {
                    ui.weak(t("👁 Low-metadata")).on_hover_text("Low-metadata mode is on");
                }
                if self.own_verified != Some(true) && ui.button(t("Verify this device")).clicked() {
                    self.run(Action::Verify);
                }
                let n = self.alerts.len();
                let bell = if n == 0 { t("🔔 Alerts").to_owned() } else { tf("🔔 Alerts ({})", &[&n]) };
                let icon = |t: &str| egui::RichText::new(t);
                let severe = self.alerts.iter().any(|a| a.severe);
                let text = if severe {
                    icon(&bell).color(egui::Color32::from_rgb(230, 80, 70)).strong()
                } else {
                    icon(&bell)
                };
                if ui.button(text).on_hover_text("Security alerts").clicked() {
                    self.show_alerts = !self.show_alerts;
                }
                if ui.button(icon(t("⚙ Settings"))).on_hover_text("Settings (Ctrl+,)").clicked() {
                    self.show_settings = !self.show_settings;
                }
                if ui.button(icon("⌘ Ctrl+K")).on_hover_text("Command palette (Ctrl+K)").clicked() {
                    self.palette = Some(Palette { query: String::new(), sel: 0, focus: true });
                }
                if ui.button(t("Log out")).clicked() {
                    self.cmd(Cmd::Logout);
                }
            });
            ui.add_space(5.0);
        });

        let mut clicked = None;
        let mut invite_cmd = None;
        let mut want_avatars = Vec::new();
        let mut action = None;
        let mut new_dialog = None;
        let mut admin_room: Option<OwnedRoomId> = None;

        // 左端：スペースの列
        egui::Panel::left("spaces").resizable(false).exact_size(58.0).frame(bar_frame(ui, opacity)).show(ui, |ui| {
            ui.add_space(6.0);
            if widgets::space_button(ui, self.space.is_none(), "home", "⌂", None)
                .on_hover_text("All rooms")
                .clicked()
            {
                action = Some(Action::Space(None));
            }
            ui.separator();
            egui::ScrollArea::vertical().auto_shrink(false).max_height(ui.available_height() - 56.0).show(ui, |ui| {
                for r in self.rooms.iter().filter(|r| r.is_space) {
                    let img = match self.room_avatars.get(&r.id) {
                        Some(a) => a.as_ref(),
                        None => {
                            want_avatars.push(r.id.clone());
                            None
                        }
                    };
                    let sel = self.space.as_ref() == Some(&r.id);
                    let resp = widgets::space_button(ui, sel, r.id.as_str(), &r.name, img);
                    if resp.clicked() {
                        action = Some(Action::Space(Some(r.id.clone())));
                    }
                    resp.context_menu(|ui| {
                        if ui.button(t("Add rooms…")).clicked() {
                            new_dialog = Some(Dialog::AddToSpace { space: r.id.clone(), picks: HashSet::new() });
                            ui.close();
                        }
                        if ui.button(t("Leave space")).clicked() {
                            self.cmd(Cmd::Leave { room: r.id.clone() });
                            ui.close();
                        }
                    });
                }
            });
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                if ui
                    .add(egui::Button::new(egui::RichText::new("+").size(22.0)).min_size(egui::vec2(40.0, 40.0)).corner_radius(20.0))
                    .on_hover_text("Create a space")
                    .clicked()
                {
                    action = Some(Action::NewSpace);
                }
            });
        });

        let visible: Vec<&RoomEntry> = self.visible_rooms();
        let heading = self.space_name().unwrap_or(t("Rooms")).to_owned();
        egui::Panel::left("rooms").resizable(true).default_size(240.0).min_size(160.0).show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.heading(&heading);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.menu_button("＋", |ui| {
                        if ui.button(t("Start a chat…")).clicked() {
                            action = Some(Action::StartChat);
                            ui.close();
                        }
                        if ui.button(t("Explore public rooms…")).clicked() {
                            action = Some(Action::Explore);
                            ui.close();
                        }
                        if ui.button(t("Create a room…")).clicked() {
                            action = Some(Action::NewRoom);
                            ui.close();
                        }
                        if let Some(sp) = &self.space {
                            if ui.button(t("Add existing rooms to this space…")).clicked() {
                                new_dialog = Some(Dialog::AddToSpace { space: sp.clone(), picks: HashSet::new() });
                                ui.close();
                            }
                        }
                        if ui.button(t("Create a space…")).clicked() {
                            action = Some(Action::NewSpace);
                            ui.close();
                        }
                    });
                });
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                if !self.invites.is_empty() {
                    ui.label(egui::RichText::new(tf("Invites ({})", &[&self.invites.len()])).strong());
                    for inv in &self.invites {
                        egui::Frame::new()
                            .fill(ui.visuals().faint_bg_color)
                            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                            .corner_radius(egui::CornerRadius::same(6))
                            .inner_margin(egui::Margin::same(8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let icon = if inv.is_space { "◆" } else if inv.direct { "👤" } else { "#" };
                                ui.add(egui::Label::new(egui::RichText::new(format!("{icon} {}", inv.name)).strong()).truncate());
                                if let Some(u) = &inv.inviter {
                                    let who = match &inv.inviter_name {
                                        Some(n) if n != u.as_str() => format!("{n} ({u})"),
                                        _ => u.to_string(),
                                    };
                                    ui.add(egui::Label::new(egui::RichText::new(tf("Invited by {}", &[&who])).small().weak()).truncate())
                                        .on_hover_text(&who);
                                }
                                ui.horizontal(|ui| {
                                    if ui.button(t("Join")).clicked() {
                                        invite_cmd = Some(Cmd::AcceptInvite { room: inv.id.clone() });
                                    }
                                    if ui.button(t("Decline")).clicked() {
                                        invite_cmd = Some(Cmd::DeclineInvite { room: inv.id.clone(), ignore: None });
                                    }
                                    if let Some(u) = &inv.inviter {
                                        ui.menu_button("⋯", |ui| {
                                            if ui.button(tf("Decline and ignore {}", &[&u])).clicked() {
                                                invite_cmd = Some(Cmd::DeclineInvite { room: inv.id.clone(), ignore: Some(u.clone()) });
                                                ui.close();
                                            }
                                        });
                                    }
                                });
                            });
                        ui.add_space(4.0);
                    }
                    ui.separator();
                }
                for r in &visible {
                    let sel = self.selected.as_ref() == Some(&r.id);
                    let img = match self.room_avatars.get(&r.id) {
                        Some(a) => a.as_ref(),
                        None => {
                            want_avatars.push(r.id.clone());
                            None
                        }
                    };
                    let badge = if r.encrypted { "🔒" } else { "🔓" };
                    let unread = self.unread_count(&r.id);
                    let resp = widgets::list_row(ui, sel, r.id.as_str(), &r.name, img, badge, unread);
                    if resp.clicked() {
                        clicked = Some(r.id.clone());
                    }
                    resp.context_menu(|ui| {
                        if let Some(sp) = &self.space {
                            if ui.button(t("Remove from this space")).clicked() {
                                self.cmd(Cmd::RemoveFromSpace { space: sp.clone(), room: r.id.clone() });
                                ui.close();
                            }
                        }
                        if ui.button(t("Room settings…")).clicked() {
                            admin_room = Some(r.id.clone());
                            ui.close();
                        }
                        if ui.button(t("Invite people…")).clicked() {
                            new_dialog = Some(Dialog::FindUser {
                                room: Some(r.id.clone()),
                                query: String::new(),
                                pick: None,
                                edited: 0.0,
                                searched: String::new(),
                                focus: true,
                            });
                            ui.close();
                        }
                        if ui.button(t("Leave room")).clicked() {
                            self.cmd(Cmd::Leave { room: r.id.clone() });
                            ui.close();
                        }
                    });
                }
                if visible.is_empty() {
                    ui.weak(if self.space.is_some() { t("This space has no rooms yet. Use ＋ to add some.") } else { t("No rooms") });
                }
            });
        });
        if let Some(a) = action {
            self.run(a);
        }
        if let Some(c) = invite_cmd {
            self.cmd(c);
        }
        if let Some(room) = admin_room {
            self.open_room_admin(room);
        }
        if new_dialog.is_some() {
            self.dialog = new_dialog;
        }
        for room in want_avatars {
            self.room_avatars.insert(room.clone(), None);
            self.cmd(Cmd::FetchRoomAvatar { room });
        }
        if let Some(id) = clicked {
            self.select(id);
        }

        // ウィンドウにドロップされたファイルを選択中のルームへ送る
        let dropped: Vec<_> =
            ui.input(|i| i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect());
        if !dropped.is_empty() {
            match self.selected.clone() {
                Some(room) => self.cmd(Cmd::SendFiles { room, paths: dropped }),
                None => self.status = t("Select a room before dropping files").into(),
            }
        }

        let mut cancel_compose = false;
        let mut edit_last = false;
        egui::Panel::bottom("input").frame(bar_frame(ui, opacity)).show(ui, |ui| {
            ui.add_space(8.0);
            let bar = if let Some((_, name, snip)) = &self.reply_to {
                Some((tf("↩ Replying to {}", &[&name]), snip.clone()))
            } else if self.editing.is_some() {
                Some((t("✏ Editing message").to_owned(), t("Enter to save · Esc to cancel").to_owned()))
            } else {
                None
            };
            if let Some((title, sub)) = bar {
                let accent = ui.visuals().selection.bg_fill;
                let r = egui::Frame::new()
                    .fill(ui.visuals().faint_bg_color)
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin { left: 12, right: 8, top: 5, bottom: 5 })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(title).strong());
                            ui.add(egui::Label::new(egui::RichText::new(sub).weak()).truncate());
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("✕").on_hover_text("Cancel (Esc)").clicked() {
                                    cancel_compose = true;
                                }
                            });
                        });
                    })
                    .response;
                ui.painter().vline(
                    r.rect.left() + 1.5,
                    r.rect.y_range(),
                    egui::Stroke::new(3.0, accent),
                );
                ui.add_space(6.0);
            }
            ui.horizontal(|ui| {
                let can_send = self.selected.is_some();
                let big = egui::vec2(40.0, 40.0);
                if ui
                    .add_enabled(can_send, egui::Button::new(egui::RichText::new("📎").size(18.0)).min_size(big))
                    .on_hover_text("Send image / video / file (or drop files onto the window)")
                    .clicked()
                {
                    if let Some(room) = self.selected.clone() {
                        self.cmd(Cmd::PickAndSend { room });
                    }
                }
                let emo = ui
                    .add_enabled(can_send, egui::Button::new(egui::RichText::new("😀").size(18.0)).min_size(big))
                    .on_hover_text(t("Insert emoji or sticker"));
                if emo.clicked() {
                    if self.picker.as_ref().is_some_and(|p| p.target == PickFor::Composer) {
                        self.picker = None;
                    } else if let Some(room) = self.selected.clone() {
                        self.request_packs(&room);
                        self.picker = Some(Picker {
                            target: PickFor::Composer,
                            pos: emo.rect.left_top(),
                            query: String::new(),
                            opened: self.frame,
                        });
                    }
                }
                if ui
                    .add_enabled(can_send, egui::Button::new(egui::RichText::new("📊").size(18.0)).min_size(big))
                    .on_hover_text(t("Create a poll"))
                    .clicked()
                {
                    self.run(Action::NewPoll);
                }
                let width = ui.available_width() - 80.0;
                let mut send = false;
                // メンション候補が出ているあいだは ↑↓ Tab Enter を候補の操作に使う（入力欄より先に取る）
                let mut pick_mention = None;
                if let Some(m) = self.mention.as_mut().filter(|m| !m.items.is_empty()) {
                    use egui::{Key, Modifiers};
                    let n = m.items.len();
                    ui.input_mut(|i| {
                        if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                            m.sel = (m.sel + 1) % n;
                        }
                        if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                            m.sel = (m.sel + n - 1) % n;
                        }
                        if i.consume_key(Modifiers::NONE, Key::Tab) || i.consume_key(Modifiers::NONE, Key::Enter) {
                            pick_mention = Some(m.sel);
                        }
                    });
                }
                let input_id = egui::Id::unique("composer");
                let out = egui::ScrollArea::vertical()
                    .id_salt("input_scroll")
                    .max_height(180.0)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        egui::TextEdit::multiline(&mut self.input)
                            .id(input_id)
                            .hint_text(t("Message…   Enter to send · Shift+Enter for a new line · /help"))
                            .font(egui::FontId::proportional(15.5))
                            .desired_rows(2)
                            .desired_width(width)
                            .margin(egui::Margin::symmetric(10, 8))
                            // 改行は Shift+Enter。Enter だけなら送信
                            .return_key(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Enter))
                            .show(ui)
                    })
                    .inner;
                let resp = out.response.response.clone();
                let cursor = out.cursor_range.map(|r| r.primary.index.0);
                if let Some(i) = pick_mention {
                    self.insert_mention(ui.ctx(), input_id, i);
                } else if resp.has_focus() {
                    self.update_mention(cursor);
                }
                if let Some(m) = self.mention.as_ref().filter(|m| !m.items.is_empty()) {
                    let mut chosen = None;
                    let above = resp.rect.left_top();
                    let area = egui::Area::new(egui::Id::unique("mention_popup"))
                        .order(egui::Order::Foreground)
                        .pivot(egui::Align2::LEFT_BOTTOM)
                        .fixed_pos(above - egui::vec2(0.0, 4.0))
                        .show(ui.ctx(), |ui| {
                            egui::Frame::popup(ui.style()).show(ui, |ui| {
                                ui.set_min_width(260.0);
                                for (i, mem) in m.items.iter().enumerate() {
                                    let label = format!("{}   {}", mem.name, mem.id);
                                    if ui.add(egui::Button::selectable(i == m.sel, label)).clicked() {
                                        chosen = Some(i);
                                    }
                                }
                                ui.weak(t("Tab or Enter to choose · Esc to close"));
                            });
                        })
                        .response
                        .rect;
                    // 入力欄の外、候補の外を押したら閉じる
                    let pressed_outside = ui.input(|i| {
                        i.pointer.any_pressed()
                            && i.pointer.interact_pos().is_some_and(|p| !area.contains(p) && !resp.rect.contains(p))
                    });
                    if let Some(i) = chosen {
                        self.insert_mention(ui.ctx(), input_id, i);
                    } else if pressed_outside {
                        self.mention = None;
                    }
                }
                if self.focus_input {
                    resp.request_focus();
                    self.focus_input = false;
                }
                if resp.has_focus()
                    && pick_mention.is_none()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift && !i.modifiers.ctrl)
                {
                    send = true;
                }
                // 空の入力欄で ↑ を押すと、自分の最後のメッセージを編集
                if resp.has_focus()
                    && self.input.is_empty()
                    && self.editing.is_none()
                    && ui.input(|i| i.key_pressed(egui::Key::ArrowUp))
                {
                    edit_last = true;
                }
                if ui
                    .add_enabled(can_send || self.input.starts_with('/'), egui::Button::new(t("Send")).min_size(egui::vec2(64.0, 40.0)))
                    .clicked()
                {
                    send = true;
                }
                if send && !self.input.trim().is_empty() {
                    // Enter で入った末尾の改行は取り除く
                    while self.input.ends_with('\n') {
                        self.input.pop();
                    }
                    self.submit_input();
                    resp.request_focus();
                }
            });
            ui.add_space(8.0);
        });
        if cancel_compose {
            self.reply_to = None;
            self.stop_editing();
        }
        if edit_last {
            let me = self.me.clone();
            let last = self
                .selected
                .as_ref()
                .and_then(|r| self.views.get(r))
                .and_then(|v| {
                    v.msgs.iter().rev().find(|m| m.sender_id.as_str() == me && !m.deleted && m.media.is_none())
                })
                .map(|m| m.event_id.clone());
            if let Some(id) = last {
                self.msg_act(MsgAct::Edit(id));
            }
        }

        let mut load_more = None;
        let mut cmds = Vec::new();
        let mut acts: Vec<MsgAct> = Vec::new();
        let mut open_restore = false;
        let mut invite_here = false;
        let mut header_action: Option<Action> = None;
        let now = ui.ctx().input(|i| i.time);
        let jump = self.jump_to.clone();
        let flash_id = self.flash.as_ref().filter(|(_, until)| *until > now).map(|(id, _)| id.clone());
        let mut jumped = false;
        egui::CentralPanel::default().show(ui, |ui| {
            let Some(room) = &self.selected else {
                if self.decoy || self.rooms.is_empty() {
                    ui.label(t("No rooms yet. Use /join #room:server to join one."));
                } else {
                    ui.label(t("Select a room  (Ctrl+K to search, Alt+↑↓ to switch)"));
                }
                return;
            };
            let encrypted = self.rooms.iter().find(|r| &r.id == room).is_some_and(|r| r.encrypted);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if let Some(r) = self.rooms.iter().find(|r| &r.id == room) {
                    let img = self.room_avatars.get(room).and_then(|a| a.as_ref());
                    widgets::avatar(ui, r.id.as_str(), &r.name, img, 30.0);
                    ui.heading(&r.name);
                }
                if encrypted {
                    ui.colored_label(egui::Color32::from_rgb(80, 180, 80), t("🔒 End-to-end encrypted"));
                } else {
                    ui.colored_label(
                        egui::Color32::from_rgb(220, 160, 40),
                        t("🔓 Not encrypted — the server can read this room"),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("⚙").on_hover_text(t("Room settings")).clicked() {
                        header_action = Some(Action::RoomSettings);
                    }
                    if ui.button("🔍").on_hover_text(t("Search messages (Ctrl+F)")).clicked() {
                        header_action = Some(Action::Search);
                    }
                    if ui.button(t("👤＋ Invite")).on_hover_text(t("Invite people to this room")).clicked() {
                        invite_here = true;
                    }
                });
            });
            let pinned_ids = self.rooms.iter().find(|r| &r.id == room).map(|r| r.pinned.clone()).unwrap_or_default();
            if !pinned_ids.is_empty() {
                let entry = self.pinned.entry(room.clone()).or_insert_with(|| (Vec::new(), None));
                if self.show_pinned && entry.0 != pinned_ids {
                    entry.0 = pinned_ids.clone();
                    entry.1 = None;
                    cmds.push(Cmd::LoadPinned { room: room.clone() });
                }
                let arrow = if self.show_pinned { "▴" } else { "▾" };
                let label = format!("{}  {arrow}", tf("📌 {} pinned message(s)", &[&pinned_ids.len()]));
                if ui.add(egui::Button::new(label).frame(false)).clicked() {
                    self.show_pinned = !self.show_pinned;
                }
                if self.show_pinned {
                    egui::Frame::new()
                        .fill(ui.visuals().faint_bg_color)
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            match &entry.1 {
                                None => {
                                    ui.spinner();
                                }
                                Some(msgs) => {
                                    egui::ScrollArea::vertical().id_salt("pinned").max_height(160.0).show(ui, |ui| {
                                        for m in msgs {
                                            ui.horizontal(|ui| {
                                                if !m.deleted {
                                                    let dark = ui.visuals().dark_mode;
                                                    let name = self
                                                        .profiles
                                                        .get(&m.sender_id)
                                                        .and_then(|p| p.name.clone())
                                                        .unwrap_or_else(|| widgets::short_name(m.sender_id.as_str()).to_owned());
                                                    ui.label(egui::RichText::new(name).strong().color(widgets::user_color(m.sender_id.as_str(), dark)));
                                                }
                                                let text = if m.deleted { t("Message not available").to_owned() } else { snippet(m) };
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    if ui.small_button(t("Unpin")).clicked() {
                                                        acts.push(MsgAct::Pin(m.event_id.clone(), false));
                                                    }
                                                    if m.ts > 0 {
                                                        ui.weak(widgets::clock(m.ts));
                                                    }
                                                    // 残りの幅に左から詰めて、はみ出す分は省く
                                                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                                        ui.add(egui::Label::new(text).truncate());
                                                    });
                                                });
                                            });
                                        }
                                    });
                                }
                            }
                        });
                }
            }
            ui.separator();
            let Some(v) = self.views.get(room) else { return };
            let utd = v.msgs.iter().filter(|m| m.body == backend::UTD).count();
            if utd > 0 && !self.recovery.as_ref().is_some_and(|r| r.0) {
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(220, 160, 40).gamma_multiply(0.18))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(tf("🔑 {} message(s) here can't be decrypted on this device. Restore your key backup to read them.", &[&utd]));
                            if ui.button(t("Restore…")).clicked() {
                                open_restore = true;
                            }
                        });
                    });
                ui.add_space(4.0);
            }
            let previews = &mut self.previews;
            let emote_imgs = &mut self.emote_imgs;
            let profiles = &self.profiles;
            let requested = &mut self.profile_requested;
            let me = self.me.as_str();
            let ignored = &self.ignored;
            egui::ScrollArea::vertical()
                .stick_to_bottom(true)
                .auto_shrink(false)
                .show(ui, |ui| {
                    if !v.at_start && v.prev.is_some() && ui.button(t("Load more")).clicked() {
                        load_more = Some((room.clone(), v.prev.clone()));
                    }
                    ui.add_space(4.0);
                    let index: HashMap<&OwnedEventId, &Msg> = v.msgs.iter().map(|m| (&m.event_id, m)).collect();
                    let mut prev: Option<&Msg> = None;
                    // 無視している人のメッセージは出さない
                    for m in v.msgs.iter().filter(|m| !ignored.contains(&m.sender_id)) {
                        let new_day = prev.is_none_or(|p| !widgets::same_day(p.ts, m.ts));
                        if new_day {
                            widgets::date_divider(ui, m.ts);
                        }
                        // 同じ人が 5 分以内に続けて送ったものはまとめて表示する
                        let grouped = !new_day
                            && prev.is_some_and(|p| {
                                p.sender_id == m.sender_id && m.ts.saturating_sub(p.ts) < 5 * 60 * 1000
                            });
                        let prof = profiles.get(&m.sender_id);
                        if prof.is_none() && requested.insert(m.sender_id.clone()) {
                            cmds.push(Cmd::FetchProfile { room: room.clone(), user: m.sender_id.clone() });
                        }
                        let name = prof
                            .and_then(|p| p.name.as_deref())
                            .unwrap_or_else(|| widgets::short_name(m.sender_id.as_str()));
                        let who = Who {
                            own: m.sender_id.as_str() == me,
                            grouped,
                            name,
                            avatar: prof.and_then(|p| p.avatar.as_ref()),
                            quote: m.reply_to.as_ref().map(|r| match index.get(r) {
                                Some(t) => {
                                    let n = profiles
                                        .get(&t.sender_id)
                                        .and_then(|p| p.name.clone())
                                        .unwrap_or_else(|| widgets::short_name(t.sender_id.as_str()).to_owned());
                                    (t.sender_id.to_string(), n, snippet(t))
                                }
                                None => (String::new(), t("Reply").into(), t("Original message not loaded").into()),
                            }),
                            editing: self.editing.as_ref() == Some(&m.event_id) || flash_id.as_ref() == Some(&m.event_id),
                        };
                        let mut cx = MsgCx {
                            room_encrypted: encrypted,
                            me,
                            previews,
                            emote_imgs,
                            cmds: &mut cmds,
                            acts: &mut acts,
                            pinned: &pinned_ids,
                        };
                        let r = ui.scope(|ui| message_ui(ui, m, &who, &mut cx)).response;
                        if jump.as_ref() == Some(&m.event_id) {
                            r.scroll_to_me(Some(egui::Align::Center));
                            jumped = true;
                        }
                        prev = Some(m);
                    }
                    ui.add_space(8.0);
                });
        });
        for c in cmds {
            self.cmd(c);
        }
        for a in acts {
            self.msg_act(a);
        }
        self.delete_modal(ui.ctx());
        self.ignore_modal(ui.ctx());
        if let Some(t) = self.copy.take() {
            ui.ctx().copy_text(t);
        }
        if invite_here {
            self.run(Action::Invite);
        }
        if let Some(a) = header_action {
            self.run(a);
        }
        if jumped {
            self.jump_to = None;
        }
        if flash_id.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        } else {
            self.flash = None;
        }
        if open_restore {
            self.show_settings = true;
            self.settings_tab = SettingsTab::Security;
        }
        if let Some((room, from)) = load_more {
            self.cmd(Cmd::LoadHistory { room, from });
        }

        // Ctrl+V で貼り付けた画像（スクリーンショットなど）は、確認してから送る
        let pasted = ui.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::PasteImage(img) => Some(img.clone()),
                _ => None,
            })
        });
        if let (Some(img), Some(room)) = (pasted, self.selected.clone()) {
            if self.dialog.is_none() {
                match encode_png(&img) {
                    Some(png) => {
                        self.paste_seq += 1;
                        self.dialog = Some(Dialog::PasteImage {
                            room,
                            png: Arc::from(png),
                            uri: format!("bytes://paste-{}.png", self.paste_seq),
                            size: img.resolution(),
                        });
                    }
                    None => self.toast(t("Could not read the image on the clipboard").into()),
                }
            }
        }

        // ファイルをドラッグ中は案内を出す
        if ui.input(|i| !i.raw.hovered_files.is_empty()) && self.selected.is_some() {
            egui::Area::new(egui::Id::unique("drop_hint"))
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.heading(t("Drop to send"));
                    });
                });
        }

        let ctx = ui.ctx().clone();
        self.picker_window(&ctx);
        self.toasts_ui(&ctx);
        self.dialog_window(&ctx);
        self.room_admin_window(&ctx);
        self.search_window(&ctx);
        self.verify_window(&ctx);
        self.settings_window(&ctx);
        self.alerts_window(&ctx);
        self.help_window(&ctx);
        self.palette_window(&ctx);
    }

    /// 絵文字・カスタム絵文字・ステッカーを選ぶ小窓
    fn picker_window(&mut self, ctx: &egui::Context) {
        enum Choice {
            Unicode(String),
            Emote(Emote),
            Sticker(Emote),
            Reply,
        }
        let Some(room) = self.selected.clone() else {
            self.picker = None;
            return;
        };
        if self.picker.is_none() {
            return;
        }
        // フォントに無い絵文字（豆腐になるもの）は出さない
        let (quick, all) = self
            .emoji_ok
            .get_or_insert_with(|| {
                let font = egui::FontId::proportional(20.0);
                ctx.fonts_mut(|f| {
                    let mut ok = |list: &[&'static str]| -> Vec<&'static str> {
                        list.iter().copied().filter(|k| f.has_glyphs(&font, &emoji::display(k))).collect()
                    };
                    (ok(emoji::QUICK), ok(emoji::EMOJI))
                })
            })
            .clone();
        let Some(p) = self.picker.as_mut() else { return };
        let target = p.target.clone();
        let composer = target == PickFor::Composer;
        let packs: &[Pack] = self.packs.get(&room).map(Vec::as_slice).unwrap_or(&[]);
        let (w, h) = (340.0, 380.0);
        let screen = ctx.content_rect();
        let x = p.pos.x.min(screen.right() - w - 12.0).max(screen.left() + 8.0);
        let y = if p.pos.y + h > screen.bottom() - 8.0 { (p.pos.y - h - 8.0).max(screen.top() + 8.0) } else { p.pos.y + 6.0 };
        let mut chosen = None;
        let mut fetch = Vec::new();
        let first = p.opened + 1 >= self.frame;
        let imgs = &mut self.emote_imgs;
        let area = egui::Area::new(egui::Id::unique("emoji_picker"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(x, y))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(w);
                    if !composer {
                        ui.horizontal(|ui| {
                            for k in &quick {
                                if ui.add(egui::Button::new(egui::RichText::new(emoji::display(k)).size(20.0)).frame(false)).clicked() {
                                    chosen = Some(Choice::Unicode((*k).to_owned()));
                                }
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button(t("↩  Reply")).clicked() {
                                    chosen = Some(Choice::Reply);
                                }
                            });
                        });
                        ui.separator();
                    }
                    let r = ui.add(egui::TextEdit::singleline(&mut p.query).hint_text(t("Search emoji…")).desired_width(f32::INFINITY));
                    if first && composer {
                        r.request_focus();
                    }
                    let q = p.query.trim().trim_matches(':').to_lowercase();
                    egui::ScrollArea::vertical().max_height(h - 90.0).auto_shrink([false, true]).show(ui, |ui| {
                        let mut any_pack = false;
                        for pack in packs {
                            let hit = |e: &&Emote| q.is_empty() || e.shortcode.to_lowercase().contains(&q);
                            let emots: Vec<&Emote> = pack.emotes.iter().filter(|e| e.emoticon).filter(hit).collect();
                            let stickers: Vec<&Emote> = if composer {
                                pack.emotes.iter().filter(|e| e.sticker).filter(hit).collect()
                            } else {
                                Vec::new()
                            };
                            any_pack |= !pack.emotes.is_empty();
                            for (list, sticker, size) in [(emots, false, 32.0), (stickers, true, 64.0)] {
                                if list.is_empty() {
                                    continue;
                                }
                                let title = if sticker { format!("{} · {}", pack.name, t("Stickers")) } else { pack.name.clone() };
                                ui.label(egui::RichText::new(title).small().weak());
                                ui.horizontal_wrapped(|ui| {
                                    for e in list {
                                        let resp = match emote_img(&e.url, size, imgs, &mut fetch) {
                                            Some(img) => ui.add(egui::Button::image(img).frame(false)),
                                            None => emote_placeholder(ui, size),
                                        };
                                        if resp.on_hover_text(format!(":{}:", e.shortcode)).clicked() {
                                            chosen = Some(if sticker { Choice::Sticker(e.clone()) } else { Choice::Emote(e.clone()) });
                                        }
                                    }
                                });
                                ui.add_space(4.0);
                            }
                        }
                        if q.is_empty() {
                            ui.label(egui::RichText::new(t("Emoji")).small().weak());
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                                for k in &all {
                                    let b = egui::Button::new(egui::RichText::new(emoji::display(k)).size(20.0))
                                        .frame(false)
                                        .min_size(egui::vec2(30.0, 30.0));
                                    if ui.add(b).clicked() {
                                        chosen = Some(Choice::Unicode((*k).to_owned()));
                                    }
                                }
                            });
                        }
                        if !any_pack {
                            ui.add_space(6.0);
                            ui.add(egui::Label::new(egui::RichText::new(t("No emoji packs yet. Add your own in Settings → Emoji.")).small().weak()).wrap());
                        }
                    });
                });
            });
        for c in fetch {
            self.cmd(c);
        }
        // 小窓の外を押したら閉じる
        let outside = ctx.input(|i| {
            // 押した時点でなく離した時点で見る（😀 ボタンでの開け閉めとぶつからないように）
            i.pointer.any_click() && i.pointer.interact_pos().is_some_and(|pos| !area.response.rect.contains(pos))
        });
        let mut close = outside && !first;
        match chosen {
            None => {}
            Some(Choice::Reply) => {
                close = true;
                if let PickFor::Message(id) = &target {
                    self.msg_act(MsgAct::Reply(id.clone()));
                }
            }
            Some(Choice::Unicode(k)) => match &target {
                PickFor::Message(id) => {
                    close = true;
                    self.msg_act(MsgAct::React(id.clone(), k, None));
                }
                PickFor::Composer => {
                    self.input.push_str(&k);
                    self.focus_input = true;
                }
            },
            Some(Choice::Emote(e)) => match &target {
                PickFor::Message(id) => {
                    close = true;
                    self.msg_act(MsgAct::React(id.clone(), e.url.clone(), Some(e.shortcode.clone())));
                }
                PickFor::Composer => {
                    if !self.input.is_empty() && !self.input.ends_with(char::is_whitespace) {
                        self.input.push(' ');
                    }
                    self.input.push_str(&format!(":{}: ", e.shortcode));
                    self.focus_input = true;
                }
            },
            Some(Choice::Sticker(e)) => {
                close = true;
                self.cmd(Cmd::SendSticker { room, emote: e });
            }
        }
        if close {
            self.picker = None;
        }
    }

    fn verify_window(&mut self, ctx: &egui::Context) {
        let Some(state) = &self.verify else { return };
        let mut close = false;
        let mut cmd = None;
        egui::Window::new(t("Device verification"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| match state {
                VerifyUi::Incoming(user) => {
                    ui.label(tf("Verification request from {}", &[&user]));
                    ui.horizontal(|ui| {
                        if ui.button(t("Accept")).clicked() {
                            cmd = Some(Cmd::AcceptRequest);
                        }
                        if ui.button(t("Decline")).clicked() {
                            cmd = Some(Cmd::CancelVerification);
                        }
                    });
                }
                VerifyUi::Waiting(msg) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(msg);
                    });
                    if ui.button(t("Cancel")).clicked() {
                        cmd = Some(Cmd::CancelVerification);
                    }
                }
                VerifyUi::Emojis(list) => {
                    ui.label(t("Confirm that the same emoji appear in the same order on the other device"));
                    ui.horizontal(|ui| {
                        for (sym, desc) in list {
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new(sym).size(32.0));
                                ui.small(desc);
                            });
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.button(t("They match")).clicked() {
                            cmd = Some(Cmd::SasConfirm);
                        }
                        if ui.button(t("They don't match")).clicked() {
                            cmd = Some(Cmd::SasMismatch);
                        }
                    });
                }
                VerifyUi::Qr { modules, width } => {
                    ui.vertical_centered(|ui| {
                        ui.label(t("Scan this code with your other device (for example, Element on your phone)."));
                        ui.add_space(6.0);
                        // 周りに 4 マスの白い余白を付けて描く
                        let quiet = 4;
                        let n = width + 2 * quiet;
                        let px = (240.0 / n as f32).floor().max(2.0);
                        let size = px * n as f32;
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
                        let p = ui.painter();
                        p.rect_filled(rect, 4.0, egui::Color32::WHITE);
                        for y in 0..*width {
                            for x in 0..*width {
                                if modules.get(y * width + x).copied().unwrap_or(false) {
                                    let min = rect.min + egui::vec2((x + quiet) as f32 * px, (y + quiet) as f32 * px);
                                    p.rect_filled(egui::Rect::from_min_size(min, egui::vec2(px, px)), 0.0, egui::Color32::BLACK);
                                }
                            }
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.button(t("Compare emoji instead")).clicked() {
                                cmd = Some(Cmd::VerifyWithEmoji);
                            }
                            if ui.button(t("Cancel")).clicked() {
                                cmd = Some(Cmd::CancelVerification);
                            }
                        });
                    });
                }
                VerifyUi::QrScanned => {
                    ui.label(t("Your other device scanned the code."));
                    ui.label(t("Confirm only if the other device says the code was read successfully."));
                    ui.horizontal(|ui| {
                        if ui.button(t("Yes, it was read")).clicked() {
                            cmd = Some(Cmd::QrConfirm);
                        }
                        if ui.button(t("No")).clicked() {
                            cmd = Some(Cmd::CancelVerification);
                        }
                    });
                }
                VerifyUi::Done => {
                    ui.label(t("✔ Verification complete"));
                    if ui.button(t("Close")).clicked() {
                        close = true;
                    }
                }
                VerifyUi::Cancelled(reason) => {
                    ui.label(tf("Verification cancelled: {}", &[&reason]));
                    if ui.button(t("Close")).clicked() {
                        close = true;
                    }
                }
            });
        if let Some(c) = cmd {
            self.cmd(c);
        }
        if close {
            self.verify = None;
        }
    }
}

/// 1 メッセージ分の表示。メディアはプレビューと開く／保存ボタン付き
/// 送信元の信頼状態を小さな印で出す
fn trust_badge(ui: &mut egui::Ui, t: &Trust, room_encrypted: bool) {
    let green = egui::Color32::from_rgb(80, 180, 80);
    let red = egui::Color32::from_rgb(230, 80, 70);
    match t {
        Trust::Verified => {
            ui.colored_label(green, "🛡").on_hover_text("Encrypted, from a verified sender");
        }
        Trust::Unverified => {
            ui.weak("🛡").on_hover_text("Encrypted. You have not verified this sender's identity");
        }
        Trust::Restored => {
            ui.weak("🛡").on_hover_text(i18n::t("Encrypted. The key came from a backup or a file, so the sender can't be confirmed"));
        }
        Trust::Locked => {}
        Trust::Insecure(why) => {
            ui.colored_label(red, "⚠").on_hover_text(i18n::t(why));
        }
        Trust::Plain if room_encrypted => {
            ui.colored_label(red, "🔓").on_hover_text("This message was not encrypted");
        }
        Trust::Plain => {}
    }
}

/// 吹き出しの描き分けに使う送信者情報
struct Who<'a> {
    own: bool,
    /// 直前と同じ送信者（アイコンと名前を省く）
    grouped: bool,
    name: &'a str,
    avatar: Option<&'a Arc<[u8]>>,
    /// 返信先 (送信者 ID, 名前, 引用)
    quote: Option<(String, String, String)>,
    /// 今編集中のメッセージ
    editing: bool,
}

const AVATAR: f32 = 34.0;

/// メッセージを描くときに使う状態とその結果
struct MsgCx<'a> {
    room_encrypted: bool,
    me: &'a str,
    previews: &'a mut HashMap<OwnedEventId, Preview>,
    emote_imgs: &'a mut HashMap<String, Preview>,
    cmds: &'a mut Vec<Cmd>,
    acts: &'a mut Vec<MsgAct>,
    /// ルームでピン留めされているメッセージ
    pinned: &'a [OwnedEventId],
}

/// カスタム絵文字の画像。まだ無ければ取りに行き、None を返す
fn emote_img(
    url: &str,
    size: f32,
    imgs: &mut HashMap<String, Preview>,
    cmds: &mut Vec<Cmd>,
) -> Option<egui::Image<'static>> {
    match imgs.get(url) {
        Some(Preview::Ready(b)) => Some(
            egui::Image::from_bytes(format!("bytes://emote/{url}"), egui::load::Bytes::Shared(b.clone()))
                .fit_to_exact_size(egui::vec2(size, size)),
        ),
        Some(_) => None,
        None => {
            imgs.insert(url.to_owned(), Preview::Loading);
            cmds.push(Cmd::FetchEmote { url: url.to_owned() });
            None
        }
    }
}

/// 画像がまだ無いときの四角
fn emote_placeholder(ui: &mut egui::Ui, size: f32) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
    ui.painter().rect_filled(r.shrink(2.0), 4.0, ui.visuals().widgets.inactive.bg_fill);
    resp
}

/// 本文（カスタム絵文字は画像にする。絵文字だけの本文は大きく出す）
/// 鍵を 4 文字ずつ区切って読みやすくする（Element と同じ表示）
fn group4(k: &str) -> String {
    k.chars().collect::<Vec<_>>().chunks(4).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
}

/// 本文中の http(s) リンクの位置（バイト範囲）
fn find_links(s: &str) -> Vec<std::ops::Range<usize>> {
    // 日本語の文に続けて書かれた URL のため、全角の文字・記号でも区切る
    let stop = |c: char| {
        c.is_whitespace()
            || c.is_control()
            || matches!(c, '<' | '>' | '"' | '`' | '\\')
            || matches!(c as u32, 0x3000..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF)
    };
    let lower = s.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let Some(p) = [lower[i..].find("https://"), lower[i..].find("http://")].into_iter().flatten().min() else {
            break;
        };
        let start = i + p;
        // 単語の途中（xhttp://）は除く
        if s[..start].chars().next_back().is_some_and(|c| c.is_alphanumeric()) {
            i = start + 4;
            continue;
        }
        let mut end = s[start..].find(stop).map_or(s.len(), |e| start + e);
        // 文末の句読点や閉じかっこ（対応する開きかっこが URL 内に無いもの）は含めない
        loop {
            let Some(c) = s[start..end].chars().next_back() else { break };
            let unbalanced = |open: char, close: char| c == close && s[start..end].matches(open).count() < s[start..end].matches(close).count();
            if matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '_') || unbalanced('(', ')') || unbalanced('[', ']') {
                end -= c.len_utf8();
            } else {
                break;
            }
        }
        let scheme_len = if lower[start..].starts_with("https://") { 8 } else { 7 };
        if end > start + scheme_len {
            out.push(start..end);
        }
        i = end.max(start + scheme_len);
    }
    out
}

/// リンクを押せる文章。リンクが無ければ普通のラベル
/// クリックされたリンクを App に渡すための egui の一時データのキー
const PENDING_LINK: &str = "pending_link";

/// リンクの本当の行き先
struct LinkDest {
    /// 正規化した URL（国際化ドメインは punycode）
    url: String,
    /// 接続先のホスト（punycode）
    host: String,
    /// メッセージ上の見た目のホストが実際と違うとき、その見た目
    shown_host: Option<String>,
    /// 国際化ドメイン（似た文字で別のサイトに見せかけられる）
    idn: bool,
    http: bool,
}

impl LinkDest {
    fn new(raw: &str) -> Option<Self> {
        let u = sandbox::check_url(raw).ok()?;
        let host = u.host_str()?.to_owned();
        // 見た目のホスト：scheme:// の後ろから、/ ? # までの部分。user@ や :port は除く
        let after = raw.split_once("://").map_or(raw, |(_, r)| r);
        let authority = after.split(['/', '?', '#']).next().unwrap_or("");
        let shown = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let shown = shown.strip_prefix('[').map_or_else(
            || shown.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map_or(shown, |(h, _)| h),
            |v6| v6.split(']').next().unwrap_or(v6),
        );
        let shown = shown.trim_end_matches('.').to_lowercase();
        let host_cmp = host.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.');
        let differs = shown != host_cmp || authority.contains('@');
        Some(Self {
            url: u.to_string(),
            idn: host.split('.').any(|l| l.starts_with("xn--")),
            http: u.scheme() == "http",
            shown_host: differs.then(|| if authority.contains('@') { authority.to_owned() } else { shown }),
            host,
        })
    }
}

fn link_text(ui: &mut egui::Ui, text: &str) {
    let links = find_links(text);
    if links.is_empty() {
        ui.add(egui::Label::new(text).wrap().halign(egui::Align::Min).selectable(false));
        return;
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    // 青い自分の吹き出しの上では、文字色のまま下線だけ付ける
    let link_color = match ui.visuals().override_text_color {
        Some(c) => c,
        None => ui.visuals().hyperlink_color,
    };
    let plain = egui::TextFormat::simple(font.clone(), egui::Color32::PLACEHOLDER);
    let link = egui::TextFormat {
        font_id: font,
        color: link_color,
        underline: egui::Stroke::new(1.0, link_color),
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::default();
    let mut last = 0;
    for r in &links {
        job.append(&text[last..r.start], 0.0, plain.clone());
        job.append(&text[r.clone()], 0.0, link.clone());
        last = r.end;
    }
    job.append(&text[last..], 0.0, plain);
    let (pos, galley, resp) = egui::Label::new(job)
        .wrap()
        .halign(egui::Align::Min)
        .selectable(false)
        .sense(egui::Sense::click())
        .layout_in_ui(ui);
    ui.painter().galley(pos, galley.clone(), ui.visuals().text_color());
    // ポインタの下の文字を探し、それがリンクの中か調べる
    let Some(p) = resp.hover_pos() else { return };
    let rel = p - pos;
    let mut ci = 0usize;
    let mut hit = None;
    for row in &galley.rows {
        let r = row.rect();
        if r.y_range().contains(rel.y) {
            for (gi, g) in row.glyphs.iter().enumerate() {
                let x0 = row.pos.x + g.pos.x;
                if (x0..x0 + g.advance_width).contains(&rel.x) {
                    hit = Some(ci + gi);
                    break;
                }
            }
            break;
        }
        ci += row.glyphs.len() + usize::from(row.ends_with_newline);
    }
    let Some(byte) = hit.and_then(|c| text.char_indices().nth(c)).map(|(b, _)| b) else { return };
    let Some(r) = links.iter().find(|r| r.contains(&byte)) else { return };
    let url = &text[r.clone()];
    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    let resp = resp.on_hover_text_at_pointer(url);
    if resp.clicked() {
        // すぐには開かず、行き先を確認するダイアログを出す（App::link_modal）
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(PENDING_LINK), url.to_owned()));
    }
}

fn rich_body(ui: &mut egui::Ui, body: &str, emotes: &[(String, String)], cx: &mut MsgCx) {
    if emotes.is_empty() {
        link_text(ui, body);
        return;
    }
    let segs = emoji::split_body(body, emotes);
    let only = segs.iter().all(|s| match s {
        emoji::Seg::Emote { .. } => true,
        emoji::Seg::Text(t) => t.trim().is_empty(),
    });
    let size = if only { 48.0 } else { 22.0 };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        for seg in segs {
            match seg {
                emoji::Seg::Text(t) => link_text(ui, t),
                emoji::Seg::Emote { alt, url } => match emote_img(url, size, cx.emote_imgs, cx.cmds) {
                    Some(img) => {
                        ui.add(img).on_hover_text(alt);
                    }
                    None => {
                        emote_placeholder(ui, size).on_hover_text(alt);
                    }
                },
            }
        }
    });
}

/// コードの背景（どの吹き出しの色の上でも見えるよう、半透明の黒）
fn code_bg(ui: &egui::Ui) -> egui::Color32 {
    egui::Color32::from_black_alpha(if ui.visuals().dark_mode { 80 } else { 28 })
}

/// 書式の 1 区切りの見た目
fn text_format(ui: &egui::Ui, s: &richtext::Style, size: f32, heading: bool) -> egui::TextFormat {
    let bold = s.bold || heading || s.mention.is_some();
    let has_bold = BOLD_FONT.load(std::sync::atomic::Ordering::Relaxed);
    let family = if s.code {
        FontFamily::Monospace
    } else if bold && has_bold {
        FontFamily::Name("bold".into())
    } else {
        FontFamily::Proportional
    };
    let text_color = ui.visuals().override_text_color.unwrap_or(ui.visuals().text_color());
    let mut f = egui::TextFormat::simple(egui::FontId::new(if s.code { size * 0.92 } else { size }, family), egui::Color32::PLACEHOLDER);
    // 太字のフォントが無ければ、強調の色で代わりにする（自分の吹き出しでは色を変えない）
    if bold && !has_bold && ui.visuals().override_text_color.is_none() {
        f.color = ui.visuals().strong_text_color();
    }
    f.italics = s.italic;
    if s.strike {
        f.strikethrough = egui::Stroke::new(1.0, text_color);
    }
    if s.code {
        f.background = code_bg(ui);
    }
    if s.mention.is_some() {
        f.background = match ui.visuals().override_text_color {
            Some(_) => egui::Color32::from_white_alpha(45),
            None => ui.visuals().selection.bg_fill.gamma_multiply(0.45),
        };
    }
    f
}

/// 書式付きの文字を 1 つの塊として描く。リンクはクリックで行き先の確認へ
fn styled_text(ui: &mut egui::Ui, items: &[&richtext::Inline], scale: f32, heading: bool) {
    use richtext::Inline;
    let size = egui::TextStyle::Body.resolve(ui.style()).size * scale;
    let link_color = ui.visuals().override_text_color.unwrap_or(ui.visuals().hyperlink_color);
    let mut job = egui::text::LayoutJob::default();
    let mut text = String::new();
    let mut links: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    let push = |job: &mut egui::text::LayoutJob, text: &mut String, s: &str, f: egui::TextFormat| {
        job.append(s, 0.0, f);
        text.push_str(s);
    };
    for it in items {
        match it {
            Inline::Break => {
                let f = text_format(ui, &Default::default(), size, heading);
                push(&mut job, &mut text, "\n", f);
            }
            Inline::Text(t, s) => {
                let f = text_format(ui, s, size, heading);
                let mut lf = f.clone();
                lf.color = link_color;
                lf.underline = egui::Stroke::new(1.0, link_color);
                if let Some(url) = &s.link {
                    let start = text.len();
                    push(&mut job, &mut text, t, lf);
                    links.push((start..text.len(), url.clone()));
                } else if !s.code && s.mention.is_none() {
                    // 書式の中の素の URL もリンクにする
                    let mut last = 0;
                    for r in find_links(t) {
                        push(&mut job, &mut text, &t[last..r.start], f.clone());
                        let start = text.len();
                        push(&mut job, &mut text, &t[r.clone()], lf.clone());
                        links.push((start..text.len(), t[r.clone()].to_owned()));
                        last = r.end;
                    }
                    push(&mut job, &mut text, &t[last..], f);
                } else {
                    push(&mut job, &mut text, t, f);
                }
            }
            Inline::Emote { alt, .. } => {
                let f = text_format(ui, &Default::default(), size, heading);
                push(&mut job, &mut text, alt, f);
            }
        }
    }
    let (pos, galley, resp) = egui::Label::new(job)
        .wrap()
        .halign(egui::Align::Min)
        .selectable(false)
        .sense(egui::Sense::click())
        .layout_in_ui(ui);
    ui.painter().galley(pos, galley.clone(), ui.visuals().override_text_color.unwrap_or(ui.visuals().text_color()));
    if links.is_empty() {
        return;
    }
    let Some(p) = resp.hover_pos() else { return };
    let rel = p - pos;
    let mut ci = 0usize;
    let mut hit = None;
    for row in &galley.rows {
        if row.rect().y_range().contains(rel.y) {
            for (gi, g) in row.glyphs.iter().enumerate() {
                let x0 = row.pos.x + g.pos.x;
                if (x0..x0 + g.advance_width).contains(&rel.x) {
                    hit = Some(ci + gi);
                    break;
                }
            }
            break;
        }
        ci += row.glyphs.len() + usize::from(row.ends_with_newline);
    }
    let Some(byte) = hit.and_then(|c| text.char_indices().nth(c)).map(|(b, _)| b) else { return };
    let Some((_, url)) = links.iter().find(|(r, _)| r.contains(&byte)) else { return };
    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    let resp = resp.on_hover_text_at_pointer(url);
    if resp.clicked() {
        // すぐには開かず、行き先を確認するダイアログを出す（App::link_modal）
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(PENDING_LINK), url.clone()));
    }
}

/// 段落・見出しの中身（カスタム絵文字があれば画像と文字を並べる）
fn rich_inline(ui: &mut egui::Ui, inl: &[richtext::Inline], scale: f32, heading: bool, cx: &mut MsgCx) {
    use richtext::Inline;
    if !inl.iter().any(|i| matches!(i, Inline::Emote { .. })) {
        styled_text(ui, &inl.iter().collect::<Vec<_>>(), scale, heading);
        return;
    }
    let only = inl.iter().all(|i| match i {
        Inline::Emote { .. } => true,
        Inline::Text(t, _) => t.trim().is_empty(),
        Inline::Break => true,
    });
    let size = if only { 48.0 } else { 22.0 * scale };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        let mut run: Vec<&Inline> = Vec::new();
        for i in inl {
            match i {
                Inline::Emote { alt, url } => {
                    if !run.is_empty() {
                        styled_text(ui, &std::mem::take(&mut run), scale, heading);
                    }
                    match emote_img(url, size, cx.emote_imgs, cx.cmds) {
                        Some(img) => {
                            ui.add(img).on_hover_text(alt);
                        }
                        None => {
                            emote_placeholder(ui, size).on_hover_text(alt);
                        }
                    }
                }
                Inline::Break => {
                    if !run.is_empty() {
                        styled_text(ui, &std::mem::take(&mut run), scale, heading);
                    }
                    ui.end_row();
                }
                other => run.push(other),
            }
        }
        if !run.is_empty() {
            styled_text(ui, &run, scale, heading);
        }
    });
}

/// 書式付きの本文（見出し・引用・リスト・コードブロック）
fn rich_blocks(ui: &mut egui::Ui, blocks: &[richtext::Block], cx: &mut MsgCx) {
    use richtext::Block;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        for b in blocks {
            match b {
                Block::Para(inl) => rich_inline(ui, inl, 1.0, false, cx),
                Block::Heading(level, inl) => {
                    let scale = [1.45, 1.3, 1.18, 1.08, 1.0, 1.0][usize::from(*level).clamp(1, 6) - 1];
                    rich_inline(ui, inl, scale, true, cx);
                }
                Block::Code(code) => {
                    egui::Frame::new()
                        .fill(code_bg(ui))
                        .corner_radius(egui::CornerRadius::same(4))
                        .inner_margin(egui::Margin::symmetric(8, 6))
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(egui::RichText::new(code).monospace()).wrap().selectable(false));
                        });
                }
                Block::Quote(inner) => {
                    let r = egui::Frame::new()
                        .inner_margin(egui::Margin { left: 10, right: 0, top: 0, bottom: 0 })
                        .show(ui, |ui| rich_blocks(ui, inner, cx))
                        .response;
                    let c = ui.visuals().weak_text_color();
                    ui.painter().vline(r.rect.left() + 2.0, r.rect.y_range(), egui::Stroke::new(3.0, c));
                }
                Block::List { ordered, start, items } => {
                    for (k, item) in items.iter().enumerate() {
                        ui.horizontal_top(|ui| {
                            let mark = if *ordered { format!("{}.", start + k as u64) } else { "•".to_owned() };
                            ui.label(mark);
                            ui.vertical(|ui| rich_blocks(ui, item, cx));
                        });
                    }
                }
                Block::Rule => {
                    ui.separator();
                }
            }
        }
    });
}

/// 吹き出しの下のリアクション。押すと自分のリアクションを付け外しする
fn reactions_row(ui: &mut egui::Ui, m: &Msg, cx: &mut MsgCx) {
    for r in &m.reactions {
        let mine = r.by.iter().any(|(u, _)| u.as_str() == cx.me);
        let accent = ui.visuals().selection.bg_fill;
        let fill = if mine { accent.gamma_multiply(0.35) } else { ui.visuals().faint_bg_color };
        let stroke = if mine { egui::Stroke::new(1.0, accent) } else { ui.visuals().widgets.noninteractive.bg_stroke };
        let resp = egui::Frame::new()
            .fill(fill)
            .stroke(stroke)
            .corner_radius(egui::CornerRadius::same(10))
            .inner_margin(egui::Margin::symmetric(7, 2))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if r.key.starts_with("mxc://") {
                        match emote_img(&r.key, 18.0, cx.emote_imgs, cx.cmds) {
                            Some(img) => {
                                ui.add(img);
                            }
                            None => {
                                emote_placeholder(ui, 18.0);
                            }
                        }
                    } else {
                        let k: String = emoji::display(&r.key).chars().take(16).collect();
                        ui.label(egui::RichText::new(k).size(15.0));
                    }
                    ui.label(egui::RichText::new(r.by.len().to_string()).small().strong());
                });
            })
            .response
            .interact(egui::Sense::click());
        let names: Vec<String> = r
            .by
            .iter()
            .take(12)
            .map(|(u, _)| if u.as_str() == cx.me { t("You").to_owned() } else { widgets::short_name(u.as_str()).to_owned() })
            .collect();
        let mut tip = tf("Reacted by {}", &[&names.join(", ")]);
        if r.by.len() > names.len() {
            tip.push_str(&format!(" +{}", r.by.len() - names.len()));
        }
        if let Some(sc) = &r.shortcode {
            tip = format!(":{sc}:\n{tip}");
        }
        let resp = resp.on_hover_text(tip);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            cx.acts.push(MsgAct::React(m.event_id.clone(), r.key.clone(), r.shortcode.clone()));
        }
    }
}

fn message_ui(ui: &mut egui::Ui, m: &Msg, who: &Who, cx: &mut MsgCx) {
    let max_w = (ui.available_width() * 0.66).clamp(180.0, 640.0);
    let mut resp = None;
    ui.add_space(if who.grouped { 2.0 } else { 8.0 });
    if who.own {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            ui.add_space(6.0);
            resp = Some(widgets::bubble(ui, true, who.editing, max_w, |ui| bubble_content(ui, m, who, cx)));
        });
        if !m.reactions.is_empty() {
            ui.add_space(2.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.set_max_width(max_w);
                    reactions_row(ui, m, cx);
                });
            });
        }
    } else {
        ui.horizontal_top(|ui| {
            ui.add_space(4.0);
            if who.grouped {
                ui.add_space(AVATAR);
            } else {
                widgets::avatar(ui, m.sender_id.as_str(), who.name, who.avatar, AVATAR)
                    .on_hover_text(m.sender_id.as_str());
            }
            ui.add_space(4.0);
            ui.vertical(|ui| {
                if !who.grouped {
                    let dark = ui.visuals().dark_mode;
                    ui.label(
                        egui::RichText::new(who.name)
                            .strong()
                            .color(widgets::user_color(m.sender_id.as_str(), dark)),
                    )
                    .on_hover_text(m.sender_id.as_str());
                }
                resp = Some(widgets::bubble(ui, false, who.editing, max_w, |ui| bubble_content(ui, m, who, cx)));
                if !m.reactions.is_empty() {
                    ui.add_space(2.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.set_max_width(max_w);
                        reactions_row(ui, m, cx);
                    });
                }
            });
        });
    }
    let Some(resp) = resp else { return };
    if m.deleted {
        return;
    }
    let pinned = cx.pinned.contains(&m.event_id);
    let acts = &mut *cx.acts;
    // 吹き出しを押すとリアクション（と返信）の小窓、右クリックでその他の操作
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        let pos = ui.ctx().pointer_interact_pos().unwrap_or(resp.rect.left_bottom());
        acts.push(MsgAct::Pick(m.event_id.clone(), pos));
    }
    resp.context_menu(|ui| {
        if ui.button(t("↩  Reply")).clicked() {
            acts.push(MsgAct::Reply(m.event_id.clone()));
        }
        if ui.button(t("😀  React")).clicked() {
            let pos = ui.ctx().pointer_interact_pos().unwrap_or(resp.rect.left_bottom());
            acts.push(MsgAct::Pick(m.event_id.clone(), pos));
        }
        if !m.body.is_empty() && m.poll.is_none() && ui.button(t("⎘  Copy text")).clicked() {
            acts.push(MsgAct::Copy(m.body.clone()));
        }
        let unreadable = m.body == backend::UTD || m.body == backend::UTD_UNTRUSTED;
        if !unreadable && m.poll.is_none() && ui.button(t("↪  Forward…")).clicked() {
            acts.push(MsgAct::Forward(m.event_id.clone()));
        }
        if ui.button(if pinned { t("📌  Unpin") } else { t("📌  Pin") }).clicked() {
            acts.push(MsgAct::Pin(m.event_id.clone(), !pinned));
        }
        if !who.own {
            ui.separator();
            if ui.button(tf("💬  Message {}", &[&who.name])).clicked() {
                acts.push(MsgAct::Dm(m.sender_id.clone()));
            }
            if ui.button(tf("🚫  Ignore {}…", &[&who.name])).clicked() {
                acts.push(MsgAct::Ignore(m.sender_id.clone()));
            }
        }
        if who.own {
            ui.separator();
            if m.poll.as_ref().is_some_and(|p| p.ended.is_none()) && ui.button(t("🏁  End poll")).clicked() {
                acts.push(MsgAct::EndPoll(m.event_id.clone()));
            }
            if m.media.is_none() && m.poll.is_none() && m.body != backend::UTD && ui.button(t("✏  Edit")).clicked() {
                acts.push(MsgAct::Edit(m.event_id.clone()));
            }
            if ui.button(egui::RichText::new(t("🗑  Delete")).color(egui::Color32::from_rgb(220, 80, 70))).clicked() {
                acts.push(MsgAct::Delete(m.event_id.clone()));
            }
        }
    });
}

/// 吹き出しの中身：本文・メディア・時刻と信頼状態
fn bubble_content(ui: &mut egui::Ui, m: &Msg, who: &Who, cx: &mut MsgCx) {
    let room_encrypted = cx.room_encrypted;
    let edited = m.edited.is_some();
    let footer = |ui: &mut egui::Ui| {
        ui.horizontal(|ui| {
            let edited_label = |ui: &mut egui::Ui| {
                if edited {
                    ui.label(egui::RichText::new(t("(edited)")).small().weak());
                }
            };
            if who.own {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(widgets::clock(m.ts)).small().weak());
                    edited_label(ui);
                    if !m.deleted {
                        trust_badge(ui, &m.trust, room_encrypted);
                    }
                });
            } else {
                ui.label(egui::RichText::new(widgets::clock(m.ts)).small().weak());
                edited_label(ui);
                if !m.deleted {
                    trust_badge(ui, &m.trust, room_encrypted);
                }
            }
        });
    };

    if m.deleted {
        ui.label(egui::RichText::new(t("🗑 Message deleted")).italics().weak());
        footer(ui);
        return;
    }

    if let Some((sender, name, snip)) = &who.quote {
        let dark = ui.visuals().dark_mode;
        let color = if sender.is_empty() { ui.visuals().weak_text_color() } else { widgets::user_color(sender, dark) };
        let r = egui::Frame::new()
            .fill(ui.visuals().extreme_bg_color.gamma_multiply(0.35))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin { left: 10, right: 8, top: 3, bottom: 3 })
            .show(ui, |ui| {
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.label(egui::RichText::new(name).small().strong().color(color));
                    ui.add(egui::Label::new(egui::RichText::new(snip).small().weak()).truncate().selectable(false));
                });
            })
            .response;
        ui.painter().vline(r.rect.left() + 1.5, r.rect.y_range(), egui::Stroke::new(3.0, color));
        ui.add_space(2.0);
    }

    if let Some(p) = &m.poll {
        poll_ui(ui, m, p, cx);
        footer(ui);
        return;
    }

    let Some(media) = &m.media else {
        // 復号できない・隠したメッセージの定型文は今の言語で出す
        let body = if m.body == backend::UTD || m.body == backend::UTD_UNTRUSTED { t(&m.body) } else { &m.body };
        match &m.rich {
            Some(blocks) => rich_blocks(ui, blocks, cx),
            None => rich_body(ui, body, &m.emotes, cx),
        }
        footer(ui);
        return;
    };
    let (previews, cmds) = (&mut *cx.previews, &mut *cx.cmds);

    // ステッカーは画像だけ（開く・保存のボタンは出さない）
    if m.sticker {
        match previews.get(&m.event_id) {
            None => {
                previews.insert(m.event_id.clone(), Preview::Loading);
                cmds.push(Cmd::FetchPreview { event_id: m.event_id.clone(), media: media.clone() });
                ui.spinner();
            }
            Some(Preview::Ready(bytes)) => {
                let img = egui::Image::from_bytes(
                    format!("bytes://preview/{}", m.event_id),
                    egui::load::Bytes::Shared(bytes.clone()),
                )
                .fit_to_exact_size(egui::vec2(160.0, 160.0));
                ui.add(img).on_hover_text(&media.filename);
            }
            Some(Preview::Loading) => {
                ui.spinner();
            }
            Some(Preview::None) => {
                ui.weak(format!("{} {}", t("Sticker"), media.filename));
            }
        }
        footer(ui);
        return;
    }

    // プレビュー（画像本体、または動画などに付いたサムネイル）
    if media.kind == MediaKind::Image || media.thumb.is_some() {
        match previews.get(&m.event_id) {
            None => {
                previews.insert(m.event_id.clone(), Preview::Loading);
                cmds.push(Cmd::FetchPreview { event_id: m.event_id.clone(), media: media.clone() });
                ui.spinner();
            }
            Some(Preview::Loading) => {
                ui.spinner();
            }
            Some(Preview::Ready(bytes)) => {
                let img = egui::Image::from_bytes(
                    format!("bytes://preview/{}", m.event_id),
                    egui::load::Bytes::Shared(bytes.clone()),
                )
                .fit_to_original_size(1.0)
                .max_width(ui.available_width().min(380.0))
                .max_height(300.0)
                .corner_radius(8.0)
                .sense(egui::Sense::click());
                let resp = ui.add(img).on_hover_text("Click to open");
                if resp.clicked() {
                    cmds.push(Cmd::OpenMedia { media: media.clone() });
                }
            }
            Some(Preview::None) => {
                if media.kind == MediaKind::Image {
                    ui.weak(t("(preview unavailable)"));
                }
            }
        }
    }

    let icon = match media.kind {
        MediaKind::Image => "🖼",
        MediaKind::Video => "🎞",
        MediaKind::Audio => "🔊",
        MediaKind::File => "📄",
    };
    let mut label = format!("{icon} {}", media.filename);
    if let Some(sz) = media.size {
        label.push_str(&format!("  ·  {}", backend::human_size(sz)));
    }
    ui.add(egui::Label::new(egui::RichText::new(label).small()).wrap());
    ui.horizontal(|ui| {
        // 画像・動画・音声だけ外部アプリで開ける（中身の種別はバックエンドでも再確認する）
        let open = match media.kind {
            MediaKind::Video | MediaKind::Audio => Some(t("▶ Play")),
            MediaKind::Image => Some(t("Open")),
            MediaKind::File => None,
        };
        if let Some(open) = open {
            if ui.small_button(open).clicked() {
                cmds.push(Cmd::OpenMedia { media: media.clone() });
            }
        }
        if ui.small_button(t("Save…")).clicked() {
            cmds.push(Cmd::SaveMedia { media: media.clone() });
        }
    });
    if !m.body.is_empty() {
        ui.add(egui::Label::new(&m.body).wrap().halign(egui::Align::Min).selectable(false));
    }
    footer(ui);
}

/// 投票：質問と選択肢。押すと投票し、結果は締め切り前から見せる設定のときだけ数を出す
fn poll_ui(ui: &mut egui::Ui, m: &Msg, p: &backend::Poll, cx: &mut MsgCx) {
    ui.label(egui::RichText::new(format!("📊 {}", p.question)).strong());
    if p.max > 1 && p.ended.is_none() {
        ui.label(egui::RichText::new(tf("Choose up to {}", &[&p.max])).small().weak());
    }
    ui.add_space(2.0);
    let counts = p.counts();
    let voters = p.votes.values().filter(|v| !v.1.is_empty()).count();
    let mine: Vec<String> = p.votes.iter().find(|(u, _)| u.as_str() == cx.me).map(|(_, v)| v.1.clone()).unwrap_or_default();
    let show = p.disclosed || p.ended.is_some();
    let top = counts.iter().copied().max().unwrap_or(0);
    let width = ui.available_width().clamp(220.0, 420.0);
    for ((id, text), n) in p.answers.iter().zip(&counts) {
        let chosen = mine.contains(id);
        let mark = match (p.max > 1, chosen) {
            (true, true) => "☑",
            (true, false) => "☐",
            (false, true) => "◉",
            (false, false) => "○",
        };
        let won = p.ended.is_some() && top > 0 && *n == top;
        let mut label = egui::RichText::new(format!("{mark}  {text}"));
        if won {
            label = label.strong();
        }
        ui.horizontal(|ui| {
            ui.set_width(width);
            let b = ui.add_enabled(p.ended.is_none(), egui::Button::selectable(chosen, label).truncate());
            if b.clicked() {
                cx.acts.push(MsgAct::Vote(m.event_id.clone(), id.clone()));
            }
            if show {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(format!("{}{n}", if won { "🏆 " } else { "" })).small());
                });
            }
        });
        if show {
            let frac = if voters > 0 { *n as f32 / voters as f32 } else { 0.0 };
            ui.add(egui::ProgressBar::new(frac).desired_width(width).desired_height(4.0));
        }
    }
    let status = if p.ended.is_some() {
        tf("Poll ended · {} vote(s)", &[&voters])
    } else if show {
        tf("{} vote(s)", &[&voters])
    } else {
        tf("{} vote(s) · results will be shown when the poll ends", &[&voters])
    };
    ui.label(egui::RichText::new(status).small().weak());
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // 背景はパネル側で（不透明度付きで）塗る
        [0.0, 0.0, 0.0, 0.0]
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.clear_secrets();
        backend::cleanup_media();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.now = ui.ctx().input(|i| i.time);
        self.frame = ui.ctx().cumulative_frame_nr();
        for uri in self.forget_uris.drain(..) {
            ui.ctx().forget_image(&uri);
        }
        self.focused = ui.ctx().input(|i| i.viewport().focused.unwrap_or(true));
        while let Ok(ev) = self.ev_rx.try_recv() {
            self.handle(ev);
        }
        // 開いているルームを見ているあいだに届いた分は既読にする
        if self.focused && !self.locked && self.screen == Screen::Main {
            if let Some(r) = self.selected.clone() {
                if self.unread.contains_key(&r) {
                    self.mark_room_read(&r);
                }
            }
        }
        backend::set_attention(backend::Attention {
            focused: self.focused,
            room: self.selected.clone(),
            locked: self.locked || self.screen != Screen::Main,
            enabled: self.settings.notifications && !self.decoy,
            preview: self.settings.notify_preview,
        });
        if std::mem::take(&mut self.raise_window) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        i18n::set_language(self.settings.language);
        let look = (self.settings.theme, (self.settings.opacity * 100.0) as u32, self.settings.accent);
        if self.applied_look != Some(look) {
            apply_look(ui.ctx(), &self.settings);
            // ウィンドウのアイコンも犬の色に合わせる
            if self.applied_look.is_none_or(|l| l.2 != look.2) {
                if let Ok(icon) = eframe::icon_data::from_png_bytes(accent_icon(look.2).1) {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Icon(Some(Arc::new(icon))));
                }
            }
            self.applied_look = Some(look);
        }
        match self.screen {
            Screen::Starting => {
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.spinner();
                    ui.label(t("Restoring session…"));
                });
            }
            Screen::Login => self.login_ui(ui),
            Screen::Unlock => self.unlock_ui(ui),
            Screen::Main => {
                let ctx = ui.ctx().clone();
                self.auto_lock(&ctx);
                if self.locked {
                    self.lock_ui(ui);
                } else {
                    self.shortcuts(&ctx);
                    self.main_ui(ui);
                    self.recovery_key_modal(&ctx);
                    self.link_modal(&ctx);
                    self.verify_prompt(&ctx);
                    self.remove_device_modal(&ctx);
                    self.identity_modal(&ctx);
                }
            }
        }
    }
}

#[cfg(test)]
mod poll_tests {
    use super::*;
    use backend::Poll;

    fn user(n: &str) -> OwnedUserId {
        format!("@{n}:example.org").try_into().unwrap()
    }

    fn ev(n: &str) -> OwnedEventId {
        format!("${n}").try_into().unwrap()
    }

    fn poll_msg(max: usize) -> Msg {
        let mut m = Msg::new(ev("poll"), user("alice"), 100, "Q".into(), Trust::Plain);
        m.poll = Some(Box::new(Poll {
            question: "Q".into(),
            answers: vec![("a".into(), "A".into()), ("b".into(), "B".into())],
            max,
            disclosed: true,
            votes: HashMap::new(),
            ended: None,
            stable: false,
        }));
        m
    }

    fn vote(id: &str, who: &str, ts: u64, picks: &[&str]) -> Msg {
        let mut m = Msg::new(ev(id), user(who), ts, String::new(), Trust::Plain);
        m.vote = Some((ev("poll"), picks.iter().map(|p| p.to_string()).collect()));
        m
    }

    fn end(id: &str, who: &str, ts: u64) -> Msg {
        let mut m = Msg::new(ev(id), user(who), ts, String::new(), Trust::Plain);
        m.ends_poll = Some(ev("poll"));
        m
    }

    fn counts(v: &RoomView) -> Vec<usize> {
        v.msgs[0].poll.as_ref().unwrap().counts()
    }

    #[test]
    fn latest_vote_per_user_counts() {
        let mut v = RoomView::default();
        v.ingest(vec![poll_msg(1)], false);
        v.ingest(vec![vote("v1", "bob", 200, &["a"]), vote("v2", "bob", 300, &["b"]), vote("v3", "carol", 250, &["b"])], false);
        assert_eq!(counts(&v), vec![0, 2]);
        // 古い回答があとから届いても、新しい方が残る
        v.ingest(vec![vote("v0", "bob", 150, &["a"])], false);
        assert_eq!(counts(&v), vec![0, 2]);
    }

    #[test]
    fn invalid_and_extra_choices_are_dropped() {
        let mut v = RoomView::default();
        v.ingest(vec![poll_msg(1)], false);
        v.ingest(vec![vote("v1", "bob", 200, &["zzz", "b", "a"])], false);
        assert_eq!(counts(&v), vec![0, 1]);
    }

    #[test]
    fn votes_before_the_poll_are_kept() {
        let mut v = RoomView::default();
        v.ingest(vec![vote("v1", "bob", 200, &["a"])], false);
        v.ingest(vec![poll_msg(1)], true);
        assert_eq!(counts(&v), vec![1, 0]);
    }

    #[test]
    fn only_the_creator_ends_and_late_votes_are_ignored() {
        let mut v = RoomView::default();
        v.ingest(vec![poll_msg(1)], false);
        v.ingest(vec![end("e0", "mallory", 150)], false);
        assert!(v.msgs[0].poll.as_ref().unwrap().ended.is_none());
        v.ingest(vec![vote("v1", "bob", 200, &["a"]), end("e1", "alice", 300), vote("v2", "carol", 400, &["b"])], false);
        let p = v.msgs[0].poll.as_ref().unwrap();
        assert_eq!(p.ended, Some(300));
        assert_eq!(p.counts(), vec![1, 0]);
    }

    #[test]
    fn decrypted_versions_replace_locked_ones() {
        let msg = |id: &str, ts, body: &str, trust| Msg::new(ev(id), user("alice"), ts, body.into(), trust);
        let mut v = RoomView::default();
        v.ingest(vec![msg("a", 1, "x", Trust::Locked), msg("b", 2, "x", Trust::Locked), msg("c", 3, "plain", Trust::Verified)], true);
        let mut r = msg("r", 4, "", Trust::Verified);
        r.reaction = Some((ev("a"), "👍".into(), None));
        v.ingest(vec![r], false);
        // b は本文ではなく編集だったと、復号して初めて分かる
        let mut edit = msg("b", 2, "new", Trust::Verified);
        edit.edit_of = Some(ev("a"));
        v.ingest(vec![msg("a", 1, "old", Trust::Verified), edit], true);
        let got: Vec<_> = v.msgs.iter().map(|m| (m.event_id.clone(), m.body.as_str(), m.reactions.len())).collect();
        assert_eq!(got, [(ev("a"), "new", 1), (ev("c"), "plain", 0)]);
        // 復号できた版が、あとから来た復号できない版に戻されることはない
        v.ingest(vec![msg("a", 1, "x", Trust::Locked)], true);
        assert_eq!(v.msgs[0].body, "new");
    }
}

#[cfg(test)]
mod link_tests {
    use super::{LinkDest, find_links};

    #[test]
    fn link_destination() {
        let d = LinkDest::new("https://example.org/a?b").unwrap();
        assert_eq!(d.host, "example.org");
        assert!(d.shown_host.is_none() && !d.idn && !d.http);

        // 国際化ドメインは punycode で見せる
        let d = LinkDest::new("https://аррӏе.com/").unwrap();
        assert!(d.idn && d.host.starts_with("xn--"));
        assert_eq!(d.shown_host.as_deref(), Some("аррӏе.com"));

        // user@ で別のサイトに見せかけるリンク
        let d = LinkDest::new("https://paypal.com@evil.example/login").unwrap();
        assert_eq!(d.host, "evil.example");
        assert!(d.shown_host.is_some());

        // ポート・大文字・IPv6 は「違う」扱いにしない
        assert!(LinkDest::new("http://Example.ORG:8080/").unwrap().shown_host.is_none());
        assert!(LinkDest::new("http://example.org:8080/").unwrap().http);
        assert!(LinkDest::new("https://[::1]:8448/").unwrap().shown_host.is_none());

        assert!(LinkDest::new("file:///etc/passwd").is_none());
        assert!(LinkDest::new("javascript:alert(1)").is_none());
    }

    fn urls(s: &str) -> Vec<&str> {
        find_links(s).into_iter().map(|r| &s[r]).collect()
    }

    #[test]
    fn finds_links() {
        assert_eq!(urls("see https://example.com/a?b=1."), ["https://example.com/a?b=1"]);
        assert_eq!(urls("(http://example.com/x)"), ["http://example.com/x"]);
        assert_eq!(urls("https://en.wikipedia.org/wiki/Foo_(bar)"), ["https://en.wikipedia.org/wiki/Foo_(bar)"]);
        assert_eq!(urls("ここ https://example.comです。"), ["https://example.com"]);
        assert_eq!(urls("HTTPS://EXAMPLE.COM and http://a.b"), ["HTTPS://EXAMPLE.COM", "http://a.b"]);
        assert!(urls("xhttps://evil.com https:// file:///etc/passwd").is_empty());
    }
}
