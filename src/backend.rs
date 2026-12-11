//! tokio 側で動く Matrix 処理。UI とはチャンネルでやり取りする。

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use eframe::egui;
use futures_util::StreamExt;
use matrix_sdk::{
    Client, Room,
    attachment::{AttachmentConfig, AttachmentInfo, BaseFileInfo, BaseImageInfo, BaseVideoInfo},
    authentication::matrix::MatrixSession,
    config::SyncSettings,
    deserialized_responses::{
        EncryptionInfo, RawSyncOrStrippedState, TimelineEvent, VerificationLevel, VerificationState,
    },
    media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings},
    encryption::verification::{
        QrVerification, QrVerificationState, SasState, SasVerification, Verification, VerificationRequest,
        VerificationRequestState,
    },
    room::MessagesOptions,
    ruma::{
        OwnedDeviceId, OwnedEventId, OwnedRoomId, OwnedRoomOrAliasId, OwnedUserId, UInt,
        api::client::room::create_room,
        events::{
            InitialStateEvent,
            room::encryption::RoomEncryptionEventContent,
            space::{child::SpaceChildEventContent, parent::SpaceParentEventContent},
        },
        presence::PresenceState,
        room::RoomType,
        serde::Raw,
        events::{
            AnySyncMessageLikeEvent, AnySyncTimelineEvent, SyncMessageLikeEvent,
            room::MediaSource,
            key::verification::request::ToDeviceKeyVerificationRequestEvent,
            room::message::{MessageType, OriginalSyncRoomMessageEvent, RoomMessageEventContent},
        },
    },
};
use matrix_sdk_crypto::CollectStrategy;
use tokio::sync::{Mutex, mpsc};
use zeroize::Zeroizing;

use crate::i18n::{self, t};
use crate::emoji::{self, Emote, Pack, PackSource};
use crate::net::{self, Settings};
use crate::secure::{self, Account, KeySource, Opened, Stripped};
use crate::vault::{AccountSecret, LogoutInfo, NewerVault, Revoke, StoredSession, Unlocked, Vault};

/// 低メタデータモードで使う、クライアントを特定しにくい名前
const GENERIC_NAME: &str = "Matrix client";
const APP_NAME: &str = "ginZO";
/// OAuth のクライアント登録で送るアプリのページ（サインイン画面に表示される）。
/// GINZO_CLIENT_URI で上書きできる
const CLIENT_URI: &str = "https://github.com/gloomydog/ginZO";

/// 復号できなかったメッセージの本文（UI はこれで判定する）
pub const UTD: &str = "🔒 Unable to decrypt message";
/// 送信元の端末が持ち主に検証されていないため、表示しないメッセージ（MSC4153）
pub const UTD_UNTRUSTED: &str = "🛡 Hidden: sent from a device its owner hasn't verified";

/// UI -> バックエンド
pub enum Cmd {
    /// OAuth 2.0（ブラウザ）でサインイン。create なら新規登録
    OAuthLogin { hs: String, create: bool, passphrase: Option<Zeroizing<String>> },
    CancelOAuth,
    /// 表示するアカウントを切り替える
    SwitchAccount { dir: String },
    /// 内部用：ブラウザでのサインインが終わった
    OAuthDone(Box<OAuthDone>),
    /// `passphrase` はキーリングが使えないときだけ指定する
    Login {
        hs: String,
        user: String,
        pass: Zeroizing<String>,
        passphrase: Option<Zeroizing<String>>,
    },
    /// パスフレーズでローカルデータを開く
    Unlock { passphrase: Zeroizing<String> },
    /// パスフレーズを忘れたとき：ローカルデータを消してログイン画面へ
    Reset,
    Logout,
    /// html は書式・カスタム絵文字（MSC2545）・メンションを含むときの本文。mentions は m.mentions に入れる相手
    Send {
        room: OwnedRoomId,
        body: String,
        html: Option<String>,
        reply_to: Option<OwnedEventId>,
        mentions: Vec<OwnedUserId>,
    },
    Edit { room: OwnedRoomId, event_id: OwnedEventId, body: String, html: Option<String>, mentions: Vec<OwnedUserId> },
    /// 招待を受ける
    AcceptInvite { room: OwnedRoomId },
    /// 招待を断る。ignore があれば招待した人を無視リストにも入れる
    DeclineInvite { room: OwnedRoomId, ignore: Option<OwnedUserId> },
    /// メンション補完のため、ルームのメンバーを読む
    LoadMembers { room: OwnedRoomId },
    /// 貼り付けた画像（PNG）を送る
    SendImageData { room: OwnedRoomId, png: Vec<u8> },
    /// ルームの設定とメンバー（権限つき）を読む
    LoadRoomAdmin { room: OwnedRoomId },
    SetRoomName { room: OwnedRoomId, name: String },
    SetRoomTopic { room: OwnedRoomId, topic: String },
    /// 画像を選んでルームのアイコンにする
    PickRoomAvatar { room: OwnedRoomId },
    Kick { room: OwnedRoomId, user: OwnedUserId, reason: Option<String> },
    Ban { room: OwnedRoomId, user: OwnedUserId, reason: Option<String> },
    Unban { room: OwnedRoomId, user: OwnedUserId },
    /// 権限レベルを変える（0 一般 / 50 モデレーター / 100 管理者）
    SetPower { room: OwnedRoomId, user: OwnedUserId, level: i64 },
    /// サーバーの公開ルーム一覧を検索する（server が None なら自分のサーバー）
    SearchPublicRooms { term: String, server: Option<String> },
    /// 公開ルーム一覧から参加する（via は一覧を取ったサーバー）
    JoinPublic { room: OwnedRoomId, alias: Option<String>, via: Option<String> },
    /// サーバーのユーザー一覧（user directory）を検索する
    SearchUsers { term: String },
    /// ルームに招待する
    Invite { room: OwnedRoomId, user: OwnedUserId },
    /// 1 対 1 の会話を開く（無ければ暗号化したルームを作って招待する）
    StartDm { user: OwnedUserId },
    /// ユーザーを無視する（その人のメッセージと招待がサーバーから届かなくなる）
    IgnoreUser { user: OwnedUserId },
    UnignoreUser { user: OwnedUserId },
    /// メッセージを別のルームへ転送する。text は編集後の本文（編集されていれば）
    Forward { from: OwnedRoomId, event_id: OwnedEventId, to: OwnedRoomId, text: Option<String> },
    /// ピン留めされたメッセージを読む
    LoadPinned { room: OwnedRoomId },
    /// ピン留めする／外す
    SetPinned { room: OwnedRoomId, event_id: OwnedEventId, pin: bool },
    /// 投票を作る
    /// disclosed が false なら、結果は締め切りまで見せない
    SendPoll { room: OwnedRoomId, question: String, answers: Vec<String>, disclosed: bool },
    /// 投票する（answers は選んだ選択肢の ID。空なら取り消し）
    Vote { room: OwnedRoomId, poll: OwnedEventId, answers: Vec<String>, stable: bool },
    /// 自分の投票を締め切る
    EndPoll { room: OwnedRoomId, poll: OwnedEventId, stable: bool },
    /// メッセージにリアクション。key は絵文字か mxc://（カスタム絵文字）
    React { room: OwnedRoomId, event_id: OwnedEventId, key: String, shortcode: Option<String> },
    SendSticker { room: OwnedRoomId, emote: Emote },
    /// 絵文字パックを読む（自分のパック・全ルーム用のパック・room のパック）
    LoadPacks { room: Option<OwnedRoomId> },
    /// 画像を選んで自分のパックに加える
    AddEmote { shortcode: String, usage: Option<&'static [&'static str]> },
    RemoveEmote { shortcode: String },
    /// ルームのパックを全ルームで使う／使わない
    SetPackGlobal { room: OwnedRoomId, state_key: String, on: bool },
    /// カスタム絵文字の画像を取る
    FetchEmote { url: String },
    Delete { room: OwnedRoomId, event_id: OwnedEventId },
    /// 送信者の表示名とアイコンを取得
    FetchProfile { room: OwnedRoomId, user: OwnedUserId },
    FetchRoomAvatar { room: OwnedRoomId },
    /// スペースを作り、選んだルームを入れる
    CreateSpace { name: String, topic: String, public: bool, rooms: Vec<OwnedRoomId> },
    /// ルームを作る（space を指定すればそのスペースに入れる）
    CreateRoom { name: String, topic: String, public: bool, encrypted: bool, space: Option<OwnedRoomId> },
    AddToSpace { space: OwnedRoomId, rooms: Vec<OwnedRoomId> },
    RemoveFromSpace { space: OwnedRoomId, room: OwnedRoomId },
    /// 回復キー（またはセキュリティフレーズ）で鍵のバックアップを復元
    RestoreBackup { key: Zeroizing<String> },
    /// Element などで書き出した鍵ファイルを読み込む
    ImportKeysFile { passphrase: Zeroizing<String> },
    /// 部屋の鍵をパスフレーズで暗号化したファイルに書き出す
    ExportKeysFile { passphrase: Zeroizing<String> },
    /// 自動ロック／手動ロックからの解除（パスフレーズの確認）
    CheckLock { passphrase: Zeroizing<String> },
    /// 回復キーを作り、鍵のバックアップを始める
    SetupBackup,
    /// アカウントの署名鍵を作る（サーバーがパスワードを求めたとき）
    SetupIdentity { password: Zeroizing<String> },
    ListDevices,
    /// 自分の端末をサーバーから削除（多くのサーバーはアカウントのパスワードが必要）
    DeleteDevice { device: OwnedDeviceId, password: Option<Zeroizing<String>> },
    /// /me
    Emote { room: OwnedRoomId, body: String },
    /// /join #alias:server または !id:server
    Join { target: String },
    Leave { room: OwnedRoomId },
    SetSettings(Settings),
    /// 起動時のパスフレーズを設定／変更（None で解除してキーリングに戻す）
    SetLock { passphrase: Option<Zeroizing<String>> },
    /// 偽パスフレーズを設定（None で解除）
    SetDuress { passphrase: Option<Zeroizing<String>> },
    /// 端末をブロック（部屋の鍵を渡さない）
    BlockDevice { user: OwnedUserId, device: OwnedDeviceId },
    /// 身元の変更を確認済みにする
    AckIdentity { user: OwnedUserId },
    /// ファイル選択ダイアログを開いて送信
    PickAndSend { room: OwnedRoomId },
    /// 指定ファイルを送信（ドラッグ＆ドロップ）
    SendFiles { room: OwnedRoomId, paths: Vec<PathBuf> },
    /// タイムライン表示用のプレビュー画像を取得
    FetchPreview { event_id: OwnedEventId, media: Media },
    /// フルサイズをダウンロードして既定のアプリで開く
    OpenMedia { media: Media },
    /// 保存ダイアログを出してダウンロード
    SaveMedia { media: Media },
    LoadHistory { room: OwnedRoomId, from: Option<String> },
    /// ルームをここまで読んだ（端末内だけに保存し、サーバーには送らない）
    MarkRead { room: OwnedRoomId, ts: u64 },
    SetDisplayName { name: String },
    /// 画像を選んでアイコンにする
    PickAvatar,
    RemoveAvatar,
    /// 登録済みのメールアドレス・電話番号を読む
    ListThreePids,
    AddEmail { email: String },
    /// country は ISO 3166 の 2 文字（JP など）
    AddPhone { country: String, number: String },
    /// SMS で届いた確認コード
    SubmitPhoneCode { code: String },
    /// 確認が済んだアドレスをアカウントに加える（サーバーがパスワードを求めたら password を付けて再送）
    FinishThreePid { password: Option<Zeroizing<String>> },
    CancelThreePid,
    RemoveThreePid { medium: String, address: String },
    VerifySelf,
    AcceptRequest,
    SasConfirm,
    SasMismatch,
    /// QR コードをやめて絵文字で検証する
    VerifyWithEmoji,
    /// 相手の端末が QR コードを読み取ったことを確かめた
    QrConfirm,
    CancelVerification,
}

#[derive(Clone, Copy, PartialEq)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
    File,
}

#[derive(Clone)]
pub struct Media {
    pub kind: MediaKind,
    pub source: MediaSource,
    /// 送信側が付けたサムネイル（あれば）
    pub thumb: Option<MediaSource>,
    pub filename: String,
    pub size: Option<u64>,
}

/// メッセージ送信元の信頼状態
#[derive(Clone, PartialEq)]
pub enum Trust {
    /// 暗号化されているが、この端末では復号できない
    Locked,
    /// 復号できたが、鍵をバックアップやファイルから取り出したので、送信者を確かめられない
    Restored,
    /// 暗号化されていない
    Plain,
    /// 暗号化され、送信者を検証済み
    Verified,
    /// 暗号化されているが、送信者の身元を未検証（よくある状態）
    Unverified,
    /// 危険：署名のない端末、身元の変更、端末不明など
    Insecure(String),
}

/// ログイン中のアカウント
#[derive(Clone)]
pub struct AccountInfo {
    pub dir: String,
    pub user_id: String,
    pub active: bool,
}

/// 自分のアカウントの端末
#[derive(Clone)]
pub struct DeviceRow {
    pub id: OwnedDeviceId,
    pub name: Option<String>,
    pub last_seen: Option<u64>,
    pub ip: Option<String>,
    /// クロス署名で検証済みか（不明なら None）
    pub verified: Option<bool>,
    pub current: bool,
    /// 端末の署名鍵（Ed25519 公開鍵、base64）。手動で検証するときに見比べる
    pub key: Option<String>,
}

#[derive(Clone)]
pub struct Msg {
    pub event_id: OwnedEventId,
    pub sender_id: OwnedUserId,
    /// サーバー受信時刻（UNIX ミリ秒）
    pub ts: u64,
    pub body: String,
    pub media: Option<Media>,
    pub trust: Trust,
    /// 返信先
    pub reply_to: Option<OwnedEventId>,
    /// これは編集イベント：対象のメッセージ（body が新しい本文）
    pub edit_of: Option<OwnedEventId>,
    /// これは削除イベント：対象のメッセージ
    pub redacts: Option<OwnedEventId>,
    /// 編集済み（最後の編集の時刻）
    pub edited: Option<u64>,
    pub deleted: bool,
    /// これはリアクション：(対象, キー, ショートコード)
    pub reaction: Option<(OwnedEventId, String, Option<String>)>,
    /// このメッセージへのリアクション（UI 側で集める）
    pub reactions: Vec<Reaction>,
    /// 本文中のカスタム絵文字 (代替テキスト, mxc URI)
    pub emotes: Vec<(String, String)>,
    /// ステッカー（m.sticker）
    pub sticker: bool,
    /// 書式付きの本文（HTML を解釈したもの）。書式が無ければ None で、body をそのまま出す
    pub rich: Option<Arc<Vec<crate::richtext::Block>>>,
    /// 投票（MSC3381）
    pub poll: Option<Box<Poll>>,
    /// これは投票への回答：(投票, 選んだ選択肢)
    pub vote: Option<(OwnedEventId, Vec<String>)>,
    /// これは投票の締め切り：対象の投票
    pub ends_poll: Option<OwnedEventId>,
}

/// 投票の内容と集計（集計は UI 側で回答を集める）
#[derive(Clone)]
pub struct Poll {
    pub question: String,
    /// (ID, 表示)
    pub answers: Vec<(String, String)>,
    /// 選べる数
    pub max: usize,
    /// 締め切り前から結果を見せる
    pub disclosed: bool,
    /// 人ごとの最新の回答 (時刻, 選択肢)
    pub votes: std::collections::HashMap<OwnedUserId, (u64, Vec<String>)>,
    /// 締め切られた時刻
    pub ended: Option<u64>,
    /// 安定版（m.poll.start）か。回答・締め切りは同じ形式で送る
    pub stable: bool,
}

impl Poll {
    /// 選択肢ごとの票数（無効な回答は数えない）
    pub fn counts(&self) -> Vec<usize> {
        let mut n = vec![0; self.answers.len()];
        for (_, picks) in self.votes.values() {
            for p in picks {
                if let Some(i) = self.answers.iter().position(|(id, _)| id == p) {
                    n[i] += 1;
                }
            }
        }
        n
    }

    /// 回答を数える。締め切り後のものや古いものは無視し、選びすぎた分は先頭から max 個だけ使う
    pub fn add_vote(&mut self, user: OwnedUserId, ts: u64, picks: Vec<String>) {
        if self.ended.is_some_and(|e| ts > e) {
            return;
        }
        if self.votes.get(&user).is_some_and(|(t, _)| *t > ts) {
            return;
        }
        let mut valid: Vec<String> = Vec::new();
        for p in picks {
            if self.answers.iter().any(|(id, _)| *id == p) && !valid.contains(&p) {
                valid.push(p);
            }
        }
        valid.truncate(self.max.max(1));
        self.votes.insert(user, (ts, valid));
    }
}

/// 同じキーのリアクションをまとめたもの
#[derive(Clone)]
pub struct Reaction {
    pub key: String,
    pub shortcode: Option<String>,
    /// (送った人, リアクションのイベント)
    pub by: Vec<(OwnedUserId, OwnedEventId)>,
}

impl Msg {
    pub fn new(event_id: OwnedEventId, sender_id: OwnedUserId, ts: u64, body: String, trust: Trust) -> Self {
        Msg {
            event_id,
            sender_id,
            ts,
            body,
            media: None,
            trust,
            reply_to: None,
            edit_of: None,
            redacts: None,
            edited: None,
            deleted: false,
            reaction: None,
            reactions: Vec::new(),
            emotes: Vec::new(),
            sticker: false,
            rich: None,
            poll: None,
            vote: None,
            ends_poll: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum AlertKind {
    NewDevice,
    IdentityChanged,
}

/// 端末・身元の変化の通知
#[derive(Clone)]
pub struct Alert {
    pub kind: AlertKind,
    pub user: OwnedUserId,
    pub device: Option<OwnedDeviceId>,
    pub text: String,
    /// 自分のアカウントのこと
    pub own: bool,
    /// 重大（検証済みだった相手の身元変更、自分のアカウントへの新しい端末）
    pub severe: bool,
}

/// 登録済みのメールアドレス・電話番号
#[derive(Clone)]
pub struct ThreePid {
    /// "email" か "msisdn"
    pub medium: String,
    pub address: String,
}

/// メールアドレス・電話番号を加える手順の今の段階
pub enum ThreePidStep {
    /// 確認メールを送った（宛先）
    EmailSent(String),
    /// SMS を送った（宛先）
    CodeSent(String),
    NeedsPassword,
    Done,
}

/// 端末内に保存する既読位置（サーバーには送らない）
#[derive(serde::Serialize, serde::Deserialize, Default, Clone)]
pub struct ReadMarkers {
    /// 初めて使った時刻。既読位置の無いルームはこれより新しいものを未読にする
    pub default: u64,
    pub rooms: std::collections::HashMap<OwnedRoomId, u64>,
}

/// 通知を出すかの判断に使う、画面の今の状態（UI が毎フレーム書き込む）
#[derive(Clone, PartialEq)]
pub struct Attention {
    pub focused: bool,
    pub room: Option<OwnedRoomId>,
    pub locked: bool,
    pub enabled: bool,
    pub preview: bool,
}

static ATTENTION: std::sync::Mutex<Attention> =
    std::sync::Mutex::new(Attention { focused: false, room: None, locked: false, enabled: false, preview: false });
/// 通知済みのイベント（同じものを二度通知しない）
static NOTIFIED: std::sync::Mutex<std::collections::VecDeque<OwnedEventId>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

pub fn set_attention(a: Attention) {
    let mut g = ATTENTION.lock().unwrap();
    if *g != a {
        *g = a;
    }
}

pub struct RoomEntry {
    pub id: OwnedRoomId,
    pub name: String,
    pub encrypted: bool,
    pub is_space: bool,
    /// スペースのとき：中に入っているルーム
    pub children: Vec<OwnedRoomId>,
    /// ピン留めされたメッセージ
    pub pinned: Vec<OwnedEventId>,
}

/// 届いている招待
#[derive(Clone)]
pub struct InviteEntry {
    pub id: OwnedRoomId,
    pub name: String,
    pub inviter: Option<OwnedUserId>,
    pub inviter_name: Option<String>,
    pub is_space: bool,
    /// 1 対 1 の会話への招待
    pub direct: bool,
}

/// メンション補完に使うルームのメンバー
#[derive(Clone)]
pub struct Member {
    pub id: OwnedUserId,
    pub name: String,
}

/// ルームの設定画面に出す情報
pub struct RoomAdmin {
    pub room: OwnedRoomId,
    pub name: String,
    pub topic: String,
    pub members: Vec<MemberRow>,
    /// 自分の権限レベル（None はルームの作成者＝最上位）
    pub my_power: Option<i64>,
    pub can_name: bool,
    pub can_topic: bool,
    pub can_avatar: bool,
    pub can_invite: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Membership {
    Join,
    Invite,
    Ban,
}

pub struct MemberRow {
    pub id: OwnedUserId,
    pub name: String,
    /// None はルームの作成者（room v12 以降。変えられない）
    pub power: Option<i64>,
    pub membership: Membership,
    pub can_kick: bool,
    pub can_ban: bool,
    pub can_power: bool,
}

/// 公開ルーム一覧の 1 件
#[derive(Clone)]
pub struct PublicRoom {
    pub id: OwnedRoomId,
    pub alias: Option<String>,
    pub name: String,
    pub topic: String,
    pub members: u64,
    /// 誰でも参加できる（ノックなどが要らない）
    pub joinable: bool,
    /// 一覧を取ったサーバー（参加のときの via に使う）
    pub via: Option<String>,
}

pub enum VerifyUi {
    Incoming(String),
    Waiting(String),
    Emojis(Vec<(String, String)>),
    /// 相手に読んでもらう QR コード（width×width の黒白）
    Qr { modules: Vec<bool>, width: usize },
    /// 相手が QR コードを読み取った：相手の画面で成功したか確かめてもらう
    QrScanned,
    Done,
    Cancelled(String),
}

/// バックエンド -> UI
pub enum Ev {
    /// ログイン画面を出す。`keyring` が false ならパスフレーズ入力欄も出す
    NeedLogin { keyring: bool },
    /// ブラウザでのサインイン待ち
    OAuthWaiting { url: String },
    OAuthFailed(String),
    /// サーバーが OAuth に対応していない（パスワードでのログインに切り替える）
    OAuthUnsupported,
    /// 使っている同期方式
    SyncMode(String),
    /// ログイン中のアカウント一覧
    Accounts(Vec<AccountInfo>),
    /// パスフレーズ入力画面を出す
    NeedUnlock { user_id: String },
    /// この端末がクロス署名で検証済みか
    OwnDevice { verified: bool },
    Settings(Settings),
    /// 設定画面用：起動時ロック・偽パスフレーズ・キーリングの状態
    Security { lock: bool, duress: bool, keyring: bool, duress_remote: bool },
    /// ロック解除の結果
    LockChecked(bool),
    /// OS の画面がロックされた・スリープに入る
    ScreenLocked,
    /// 作成した回復キー（一度だけ表示する）
    RecoveryKey(Zeroizing<String>),
    Devices(Vec<DeviceRow>),
    /// 端末の削除にパスワードが必要
    DeviceNeedsPassword(OwnedDeviceId),
    /// 署名鍵を登録するのに、サーバーがパスワードを求めている
    IdentityNeedsPassword,
    /// ホームサーバーとの TLS で合意した鍵交換方式（Err は確認失敗）
    Tls(Result<String, String>),
    Alert(Alert),
    /// 表示名とアイコン（ルームごとに違うこともあるが、ここではユーザー単位で扱う）
    Profile { user: OwnedUserId, name: Option<String>, avatar: Option<Arc<[u8]>> },
    RoomAvatar { room: OwnedRoomId, avatar: Option<Arc<[u8]>> },
    OwnProfile { name: Option<String>, avatar: Option<Arc<[u8]>> },
    /// 鍵のバックアップの状態
    Recovery { enabled: bool, state: String, backup_on_server: bool },
    /// 鍵が増えた：表示中のメッセージを読み込み直す
    KeysRestored,
    /// 偽パスフレーズが入力された：ローカルデータは消去済み。空の画面を見せる
    Decoy { user_id: String },
    LoggedIn { user_id: String },
    Status(String),
    Rooms(Vec<RoomEntry>),
    Invites(Vec<InviteEntry>),
    Members { room: OwnedRoomId, list: Vec<Member> },
    /// ルームの設定画面の中身
    RoomAdmin(Box<RoomAdmin>),
    /// 公開ルームの検索結果（term は検索した語）。Err はエラー文
    PublicRooms { term: String, result: Result<Vec<PublicRoom>, String> },
    /// ユーザー検索の結果（term は検索した語）
    UserResults { term: String, list: Vec<Member> },
    /// 無視しているユーザー
    Ignored(Vec<OwnedUserId>),
    /// ピン留めされたメッセージ（ピン留めの順）
    Pinned { room: OwnedRoomId, msgs: Vec<Msg> },
    Message { room: OwnedRoomId, msg: Msg },
    /// 古い順。`end` は次にさらに遡るためのトークン
    /// cached: ローカルのイベントキャッシュから出した仮の表示（end は使わない）
    History { room: OwnedRoomId, msgs: Vec<Msg>, end: Option<String>, cached: bool },
    Verify(VerifyUi),
    ReadMarkers(ReadMarkers),
    /// 通知が押された：そのルームを開く
    OpenRoom(OwnedRoomId),
    /// manage_url があるときは、サーバーのアカウントページでしか変更できない
    ThreePids { list: Vec<ThreePid>, manage_url: Option<String> },
    ThreePidStep(ThreePidStep),
    /// プレビュー画像のバイト列（None は取得失敗／プレビュー無し）
    Preview { event_id: OwnedEventId, bytes: Option<Arc<[u8]>> },
    /// 絵文字パック。room が None なら自分のパック（と全ルーム用）が変わった
    Packs { room: Option<OwnedRoomId>, packs: Vec<Pack> },
    /// カスタム絵文字の画像
    Emote { url: String, bytes: Option<Arc<[u8]>> },
}

#[derive(Clone)]
struct Ui {
    tx: std::sync::mpsc::Sender<Ev>,
    ctx: egui::Context,
    /// どのアカウントのイベントか（None はアプリ全体）
    tag: Option<Arc<str>>,
    /// 画面に出しているアカウント
    active: Arc<std::sync::RwLock<Option<String>>>,
}

impl Ui {
    fn send(&self, ev: Ev) {
        if let Some(tag) = &self.tag {
            let shown = self.active.read().unwrap().as_deref() == Some(&**tag);
            // 裏のアカウントは、端末・身元の警告だけ届ける
            if !shown && !matches!(ev, Ev::Alert(_)) {
                return;
            }
        }
        let _ = self.tx.send(ev);
        self.ctx.request_repaint();
    }

    /// 画面に出しているアカウントのものか
    fn shown(&self) -> bool {
        match &self.tag {
            Some(tag) => self.active.read().unwrap().as_deref() == Some(&**tag),
            None => true,
        }
    }

    fn tagged(&self, dir: &str) -> Ui {
        Ui { tag: Some(Arc::from(dir)), ..self.clone() }
    }
}

#[derive(Clone, Default)]
struct VerifyState {
    request: Arc<Mutex<Option<VerificationRequest>>>,
    sas: Arc<Mutex<Option<SasVerification>>>,
    qr: Arc<Mutex<Option<QrVerification>>>,
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("ginzo")
}

/// 改名前（matrix-gui）のデータがあれば、新しい場所へ移す
pub fn migrate_old_data_dir() {
    let new = data_dir();
    let Some(parent) = new.parent() else { return };
    let old = parent.join("matrix-gui");
    if old.is_dir() && !new.exists() {
        let _ = std::fs::rename(&old, &new);
    }
}
fn store_dir() -> PathBuf {
    data_dir().join("store")
}
/// 旧バージョンの平文セッション
fn legacy_session_file() -> PathBuf {
    data_dir().join("session.json")
}
/// アカウント情報（アクセストークンは暗号化済み）
fn account_file() -> PathBuf {
    data_dir().join("account.json")
}
/// 複数アカウントの保管庫
fn vault_file() -> PathBuf {
    data_dir().join("vault.json")
}
/// アカウントのストア（dir は保管庫に記録された相対パス）
fn account_store(dir: &str) -> PathBuf {
    data_dir().join(dir)
}
fn load_vault() -> anyhow::Result<Option<Vault>> {
    match std::fs::read_to_string(vault_file()) {
        Ok(data) => Ok(Some(Vault::parse(&data)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
/// 新しい ginZO が作った保管庫があるなら失敗する。
/// サインインの前にも呼ぶ（新しい保管庫を作ると、キーリングの鍵まで置き換えてしまうため）
fn check_vault_not_newer() -> anyhow::Result<()> {
    match std::fs::read_to_string(vault_file()) {
        Ok(data) => Ok(Vault::check_version(&data)?),
        Err(_) => Ok(()),
    }
}
fn save_vault(v: &Vault) -> anyhow::Result<()> {
    check_vault_not_newer()?;
    secure::private_dir(&data_dir())?;
    secure::private_write(&vault_file(), serde_json::to_string(v)?.as_bytes())?;
    Ok(())
}

/// 古い鍵導出（PBKDF2）で包まれた保管庫を Argon2id で包み直して保存する
fn upgrade_vault(vault: &mut Vault, u: &Unlocked, pass: &str, ui: &Ui) {
    match vault.upgrade_wrap(u, pass) {
        Ok(true) => {
            if let Err(e) = save_vault(vault) {
                eprintln!("upgrade vault: {e}");
            }
        }
        Ok(false) => {}
        Err(e) => eprintln!("upgrade vault: {e}"),
    }
    if vault.duress_outdated() {
        ui.send(Ev::Status(t("Please set your duress passphrase again to upgrade its protection.").into()));
    }
}

/// ロック解除済みの保管庫
struct VaultState {
    vault: Vault,
    u: Unlocked,
}
type SharedVault = Arc<std::sync::Mutex<Option<VaultState>>>;

/// 保管庫を書き換えて保存する
fn with_vault<R>(vs: &SharedVault, f: impl FnOnce(&mut VaultState) -> anyhow::Result<R>) -> anyhow::Result<R> {
    let mut g = vs.lock().unwrap();
    let st = g.as_mut().ok_or(anyhow::anyhow!("Locked"))?;
    let r = f(st)?;
    save_vault(&st.vault)?;
    Ok(r)
}

/// 偽パスフレーズ用のログアウト情報を、全アカウントの今のトークンで作り直す
fn refresh_duress(st: &mut VaultState) -> anyhow::Result<()> {
    if !st.vault.has_duress() {
        return Ok(());
    }
    let mut infos = Vec::new();
    for e in st.vault.accounts.clone() {
        let sec = st.vault.secret(&st.u, &e.dir)?;
        infos.push(match &sec.session {
            StoredSession::Matrix(m) => LogoutInfo {
                homeserver: e.homeserver.clone(),
                access_token: m.tokens.access_token.clone(),
                revoke: None,
            },
            StoredSession::OAuth(o) => LogoutInfo {
                homeserver: e.homeserver.clone(),
                access_token: o.user.tokens.access_token.clone(),
                revoke: match (&e.revocation_endpoint, &o.user.tokens.refresh_token) {
                    (Some(ep), Some(rt)) => Some(Revoke {
                        endpoint: ep.clone(),
                        client_id: o.client_id.as_str().to_owned(),
                        refresh_token: rt.clone(),
                    }),
                    _ => None,
                },
            },
        });
    }
    st.vault.set_duress_logout(&st.u, &infos)
}

/// 新しいアカウント用のストアの場所と鍵
fn new_account_dir() -> anyhow::Result<(String, Zeroizing<String>)> {
    let id = secure::random_passphrase()?;
    Ok((format!("accounts/{}", &id[..16]), secure::random_passphrase()?))
}

fn check_https(hs: &str) -> anyhow::Result<()> {
    let url = matrix_sdk::reqwest::Url::parse(hs)?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if url.scheme() != "https" && !local {
        anyhow::bail!("{}", i18n::tf("Refusing to connect over unencrypted {}://. Use https://", &[&url.scheme()]));
    }
    Ok(())
}

fn check_passphrase(p: &Option<Zeroizing<String>>) -> anyhow::Result<()> {
    if p.as_ref().is_some_and(|p| p.chars().count() < 8) {
        anyhow::bail!(t("Passphrase must be at least 8 characters"));
    }
    Ok(())
}

/// サインインに成功したアカウントを保管庫に入れる（保管庫が無ければ作る）
async fn finish_new_account(
    vs: &SharedVault,
    user_passphrase: Option<Zeroizing<String>>,
    c: &Client,
    dir: &str,
    store_key: &str,
    session: StoredSession,
    revocation: Option<String>,
) -> anyhow::Result<Option<String>> {
    check_vault_not_newer()?;
    let need_new = vs.lock().unwrap().is_none();
    let created = if need_new {
        Some(match user_passphrase {
            Some(p) => Vault::new(KeySource::Wrapped, &p)?,
            None => {
                let k = secure::random_passphrase()?;
                let k2 = k.clone();
                tokio::task::spawn_blocking(move || secure::keyring_set(&k2)).await??;
                Vault::new(KeySource::Keyring, &k)?
            }
        })
    } else {
        None
    };
    let old = {
        let mut g = vs.lock().unwrap();
        if let Some((vault, u)) = created {
            *g = Some(VaultState { vault, u });
        }
        let st = g.as_mut().unwrap();
        let secret = AccountSecret { session, store_key: store_key.to_owned() };
        let old = st.vault.put(&st.u, dir, c.homeserver().as_str(), &secret)?;
        st.vault.set_revocation(dir, revocation);
        st.vault.active = Some(dir.to_owned());
        refresh_duress(st)?;
        save_vault(&st.vault)?;
        old
    };
    Ok(old.map(|o| o.dir))
}

/// 保管庫のアカウントを開く
async fn open_entry(vs: &SharedVault, dir: &str, settings: &Settings) -> anyhow::Result<Client> {
    let (hs, session, store_key) = {
        let g = vs.lock().unwrap();
        let st = g.as_ref().ok_or(anyhow::anyhow!("Locked"))?;
        let e = st.vault.accounts.iter().find(|a| a.dir == dir).ok_or(anyhow::anyhow!(t("Unknown account")))?;
        let sec = st.vault.secret(&st.u, dir)?;
        (e.homeserver.clone(), sec.session.clone(), Zeroizing::new(sec.store_key.clone()))
    };
    let c = build_client(&hs, &account_store(dir), Some(&store_key), settings).await?;
    match session {
        StoredSession::Matrix(s) => c.restore_session(s).await?,
        StoredSession::OAuth(s) => c.restore_session(s).await?,
    }
    Ok(c)
}

/// 旧形式（account.json）を保管庫に移す
fn migrate_account(acc: &Account, pass: &str) -> anyhow::Result<VaultState> {
    let Opened { session, store_key } = acc.open(pass)?;
    let ks = if acc.key_source == KeySource::Keyring { KeySource::Keyring } else { KeySource::Wrapped };
    let (mut vault, u) = Vault::new(ks, pass)?;
    let secret = AccountSecret { session: StoredSession::Matrix(session), store_key: store_key.to_string() };
    vault.put(&u, "store", &acc.homeserver, &secret)?;
    vault.active = Some("store".into());
    save_vault(&vault)?;
    let _ = std::fs::remove_file(account_file());
    Ok(VaultState { vault, u })
}

fn active_user(v: &Vault) -> String {
    v.active
        .as_ref()
        .and_then(|d| v.accounts.iter().find(|a| &a.dir == d))
        .or_else(|| v.accounts.first())
        .map(|a| a.user_id.clone())
        .unwrap_or_default()
}

/// 偽パスフレーズ：サーバー側のセッションを終わらせ、ローカルを全部消して空の画面を見せる
async fn duress_wipe(infos: Vec<LogoutInfo>, settings: &Settings, ui: &Ui, user_id: String) {
    wipe_local_data();
    for info in infos {
        let s = settings.clone();
        tokio::spawn(async move { logout_remote(info, &s).await });
    }
    tokio::task::spawn_blocking(secure::keyring_delete).await.ok();
    ui.send(Ev::Decoy { user_id });
}

fn settings_file() -> PathBuf {
    data_dir().join("settings.json")
}

fn load_settings() -> Settings {
    std::fs::read_to_string(settings_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_settings(s: &Settings) -> anyhow::Result<()> {
    secure::private_dir(&data_dir())?;
    secure::private_write(&settings_file(), serde_json::to_string(s)?.as_bytes())?;
    Ok(())
}


/// 開いたメディアの一時置き場。$XDG_RUNTIME_DIR は tmpfs で本人専用、OS のログアウトで消える
pub fn media_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir)
        .join("ginzo/media")
}

/// 復号済みメディアの一時ファイルを消す（起動時・ログアウト時・終了時）
pub fn cleanup_media() {
    let _ = std::fs::remove_dir_all(media_dir());
    // 改名前の置き場も消す
    if let Some(base) = media_dir().parent().and_then(|p| p.parent()) {
        let _ = std::fs::remove_dir_all(base.join("matrix-gui/media"));
    }
}

fn wipe_local_data() {
    let _ = std::fs::remove_file(vault_file());
    let _ = std::fs::remove_dir_all(data_dir().join("accounts"));
    let _ = std::fs::remove_file(account_file());
    let _ = std::fs::remove_file(legacy_session_file());
    let _ = std::fs::remove_dir_all(store_dir());
    cleanup_media();
}

async fn keyring_available() -> bool {
    tokio::task::spawn_blocking(secure::keyring_available).await.unwrap_or(false)
}

/// 送信キュー。順番を保ったまま、必要なら送信前に少し待つ
struct Outgoing {
    client: Client,
    room: OwnedRoomId,
    content: RoomMessageEventContent,
    jitter: bool,
}

/// ログイン中に保持するもの
struct Session {
    client: Client,
    /// 保管庫でのアカウントのディレクトリ
    dir: String,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    sync_mode: String,
    ui: Ui,
}

/// ログイン中のすべてのアカウント。全部同期し続け、画面には active だけを出す
#[derive(Default)]
struct Sessions {
    map: std::collections::HashMap<String, Session>,
    active: Option<String>,
}

impl Sessions {
    fn client(&self) -> Option<Client> {
        self.map.get(self.active.as_ref()?).map(|s| s.client.clone())
    }
    fn stop_all(&mut self) -> Vec<Client> {
        self.active = None;
        self.map
            .drain()
            .map(|(_, mut s)| {
                s.stop();
                s.client
            })
            .collect()
    }
}

/// 表示するアカウントを切り替え、そのアカウントの状態を画面に送り直す
async fn switch_to(dir: &str, sessions: &mut Sessions, ui: &Ui, vs: &SharedVault) {
    let Some(s) = sessions.map.get(dir) else { return };
    sessions.active = Some(dir.to_owned());
    *ui.active.write().unwrap() = Some(dir.to_owned());
    let _ = with_vault(vs, |st| {
        st.vault.active = Some(dir.to_owned());
        Ok(())
    });
    let c = s.client.clone();
    let tui = s.ui.clone();
    ui.send(Ev::LoggedIn { user_id: c.user_id().map(|u| u.to_string()).unwrap_or_default() });
    ui.send(Ev::SyncMode(s.sync_mode.clone()));
    tui.send(Ev::ReadMarkers(load_markers(&c).await));
    send_rooms(&c, &tui).await;
    send_own_device(&c, &tui).await;
    send_security(ui, vs).await;
    send_accounts(sessions, ui);
    let strict = load_settings().strict_pq;
    tokio::spawn(async move {
        if let Err(e) = setup_identity(&c, &tui, None).await {
            tui.send(Ev::Status(i18n::tf("Error: {}", &[&e])));
        }
        send_recovery(&c, &tui).await;
        let acc = c.account();
        let name = acc.get_display_name().await.ok().flatten();
        let avatar = small_image(acc.get_avatar(avatar_format()).await.ok().flatten());
        tui.send(Ev::OwnProfile { name, avatar });
        tui.send(Ev::Tls(net::probe(c.homeserver().as_str(), strict).await.map_err(|e| e.to_string())));
    });
}

fn send_accounts(sessions: &Sessions, ui: &Ui) {
    let mut list: Vec<AccountInfo> = sessions
        .map
        .values()
        .map(|s| AccountInfo {
            dir: s.dir.clone(),
            user_id: s.client.user_id().map(|u| u.to_string()).unwrap_or_default(),
            active: sessions.active.as_deref() == Some(s.dir.as_str()),
        })
        .collect();
    list.sort_by(|a, b| a.user_id.cmp(&b.user_id));
    ui.send(Ev::Accounts(list));
}

/// 保管庫のアカウントをすべて開き、最後に使ったものを表示する
async fn open_all(
    vs: &SharedVault,
    sessions: &mut Sessions,
    ui: &Ui,
    verify: &VerifyState,
    settings: &Settings,
) {
    let (accounts, active) = {
        let g = vs.lock().unwrap();
        let Some(st) = g.as_ref() else { return };
        (st.vault.accounts.clone(), st.vault.active.clone())
    };
    for e in accounts {
        match open_entry(vs, &e.dir, settings).await {
            Ok(c) => {
                let s = begin(c, e.dir.clone(), ui, verify, settings, vs).await;
                sessions.map.insert(e.dir.clone(), s);
            }
            Err(err) => ui.send(Ev::Status(i18n::tf("Error: could not open {}: {}", &[&e.user_id, &err]))),
        }
    }
    let first = active
        .filter(|a| sessions.map.contains_key(a))
        .or_else(|| sessions.map.keys().min().cloned());
    match first {
        Some(d) => switch_to(&d, sessions, ui, vs).await,
        None => ui.send(Ev::NeedLogin { keyring: keyring_available().await }),
    }
}

/// 新しくサインインしたアカウントを加えて表示する（同じユーザーの古いセッションは閉じる）
async fn add_session(
    c: Client,
    dir: String,
    old: Option<String>,
    sessions: &mut Sessions,
    ui: &Ui,
    verify: &VerifyState,
    settings: &Settings,
    vs: &SharedVault,
) {
    if let Some(od) = old.filter(|od| od != &dir) {
        if let Some(mut s) = sessions.map.remove(&od) {
            s.stop();
        }
        let _ = std::fs::remove_dir_all(account_store(&od));
    }
    let s = begin(c, dir.clone(), ui, verify, settings, vs).await;
    sessions.map.insert(dir.clone(), s);
    switch_to(&dir, sessions, ui, vs).await;
}

/// ブラウザでのサインインの結果
pub struct OAuthDone {
    client: Client,
    dir: String,
    store_key: Zeroizing<String>,
    passphrase: Option<Zeroizing<String>>,
    revocation: Option<String>,
}

impl Session {
    fn stop(&mut self) {
        for t in self.tasks.drain(..) {
            t.abort();
        }
    }
}

pub async fn run(
    mut cmd_rx: mpsc::UnboundedReceiver<Cmd>,
    tx: std::sync::mpsc::Sender<Ev>,
    ctx: egui::Context,
) {
    let ui = Ui { tx, ctx, tag: None, active: Arc::new(std::sync::RwLock::new(None)) };
    // 自動ロックの判定のため、操作が無くても 10 秒ごとに画面を更新する
    {
        let ctx = ui.ctx.clone();
        tokio::spawn(async move {
            let mut t = tokio::time::interval(Duration::from_secs(10));
            loop {
                t.tick().await;
                ctx.request_repaint();
            }
        });
    }
    let verify = VerifyState::default();
    migrate_old_data_dir();
    {
        let ui = ui.clone();
        crate::screenlock::watch(move || ui.send(Ev::ScreenLocked));
    }
    let mut settings = load_settings();
    i18n::set_language(settings.language);
    ui.send(Ev::Settings(settings.clone()));
    let mut sessions = Sessions::default();
    let vs: SharedVault = Arc::new(std::sync::Mutex::new(None));
    let (int_tx, mut int_rx) = mpsc::unbounded_channel::<Cmd>();
    let mut oauth_cancel: Option<matrix_sdk::utils::local_server::LocalServerShutdownHandle> = None;

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Outgoing>();
    {
        let ui = ui.clone();
        tokio::spawn(async move {
            while let Some(o) = out_rx.recv().await {
                if o.jitter {
                    // 送信時刻からの行動推定を難しくするため 0.5〜4 秒ずらす
                    tokio::time::sleep(Duration::from_millis(secure::random_ms(500, 4000))).await;
                }
                if let Some(r) = o.client.get_room(&o.room) {
                    if let Err(e) = r.send(o.content).await {
                        ui.send(Ev::Status(error_text(&e.to_string())));
                    }
                }
            }
        });
    }

    // 起動時：保存済みセッションの復元を試す
    match startup(&ui, &settings, &vs).await {
        Ok(true) => open_all(&vs, &mut sessions, &ui, &verify, &settings).await,
        Ok(false) => {}
        Err(e) => {
            ui.send(Ev::NeedLogin { keyring: keyring_available().await });
            ui.send(Ev::Status(if e.is::<NewerVault>() {
                e.to_string()
            } else {
                i18n::tf("Failed to restore session: {}", &[&e])
            }));
        }
    }

    // メールアドレス・電話番号の確認中のもの
    let mut pending_3pid: Option<PendingThreePid> = None;
    loop {
        let cmd = tokio::select! {
            c = cmd_rx.recv() => match c {
                Some(c) => c,
                None => break,
            },
            Some(c) = int_rx.recv() => c,
        };
        let client = sessions.client();
        let res: anyhow::Result<()> = async {
            match cmd {
                Cmd::Login { hs, user, pass, passphrase } => {
                    check_vault_not_newer()?;
                    check_https(&hs)?;
                    check_passphrase(&passphrase)?;
                    let (dir, store_key) = new_account_dir()?;
                    let res: anyhow::Result<(Client, Option<String>)> = async {
                        let c = build_client(&hs, &account_store(&dir), Some(&store_key), &settings).await?;
                        let device_name = if settings.low_metadata { GENERIC_NAME } else { APP_NAME };
                        c.matrix_auth().login_username(&user, &pass).initial_device_display_name(device_name).await?;
                        let session = c.matrix_auth().session().ok_or(anyhow::anyhow!(t("Failed to get session")))?;
                        let old =
                            finish_new_account(&vs, passphrase, &c, &dir, &store_key, StoredSession::Matrix(session), None)
                                .await?;
                        Ok((c, old))
                    }
                    .await;
                    match res {
                        Ok((c, old)) => {
                            add_session(c, dir, old, &mut sessions, &ui, &verify, &settings, &vs).await;
                        }
                        Err(e) => {
                            let _ = std::fs::remove_dir_all(account_store(&dir));
                            return Err(e);
                        }
                    }
                }
                Cmd::OAuthLogin { hs, create, passphrase } => {
                    check_vault_not_newer()?;
                    check_https(&hs)?;
                    check_passphrase(&passphrase)?;
                    let (dir, store_key) = new_account_dir()?;
                    let c = build_client(&hs, &account_store(&dir), Some(&store_key), &settings).await?;
                    let Ok(meta) = c.oauth().server_metadata().await else {
                        let _ = std::fs::remove_dir_all(account_store(&dir));
                        ui.send(Ev::OAuthUnsupported);
                        return Ok(());
                    };
                    let (redirect, handle) = matrix_sdk::utils::local_server::LocalServerBuilder::new().spawn().await?;
                    let reg = client_registration(&redirect, settings.low_metadata)?;
                    let mut b = c.oauth().login(redirect, None, Some(reg), None);
                    use matrix_sdk::ruma::api::client::discovery::get_authorization_server_metadata::v1::Prompt;
                    if create && meta.prompt_values_supported.contains(&Prompt::Create) {
                        b = b.prompt(vec![Prompt::Create]);
                    }
                    let data = b.build().await?;
                    oauth_cancel = Some(handle.shutdown_handle());
                    let url = data.url.to_string();
                    secure::open_url(&url)?;
                    ui.send(Ev::OAuthWaiting { url });
                    let revocation = Some(meta.revocation_endpoint.to_string());
                    let int_tx = int_tx.clone();
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        let res: anyhow::Result<()> = async {
                            let q = tokio::time::timeout(Duration::from_secs(15 * 60), handle.into_future())
                                .await
                                .ok()
                                .flatten()
                                .ok_or(anyhow::anyhow!(t("Sign-in was cancelled or timed out")))?;
                            c.oauth().finish_login(matrix_sdk::utils::UrlOrQuery::Query(q.0)).await?;
                            Ok(())
                        }
                        .await;
                        match res {
                            Ok(()) => {
                                let done = OAuthDone { client: c, dir, store_key, passphrase, revocation };
                                let _ = int_tx.send(Cmd::OAuthDone(Box::new(done)));
                            }
                            Err(e) => {
                                let _ = std::fs::remove_dir_all(account_store(&dir));
                                ui.send(Ev::OAuthFailed(e.to_string()));
                            }
                        }
                    });
                }
                Cmd::CancelOAuth => {
                    if let Some(h) = oauth_cancel.take() {
                        h.shutdown();
                    }
                }
                Cmd::OAuthDone(done) => {
                    oauth_cancel = None;
                    let OAuthDone { client: c, dir, store_key, passphrase, revocation } = *done;
                    let session = c.oauth().full_session().ok_or(anyhow::anyhow!(t("Failed to get session")))?;
                    match finish_new_account(&vs, passphrase, &c, &dir, &store_key, StoredSession::OAuth(session), revocation)
                        .await
                    {
                        Ok(old) => add_session(c, dir, old, &mut sessions, &ui, &verify, &settings, &vs).await,
                        Err(e) => {
                            let _ = c.logout().await;
                            let _ = std::fs::remove_dir_all(account_store(&dir));
                            return Err(e);
                        }
                    }
                }
                Cmd::SwitchAccount { dir } => {
                    switch_to(&dir, &mut sessions, &ui, &vs).await;
                }
                Cmd::Unlock { passphrase } => {
                    if let Some(mut vault) = load_vault()? {
                        match vault.unlock(&passphrase) {
                            Ok(u) => {
                                upgrade_vault(&mut vault, &u, &passphrase, &ui);
                                *vs.lock().unwrap() = Some(VaultState { vault, u });
                                open_all(&vs, &mut sessions, &ui, &verify, &settings).await;
                            }
                            Err(e) => {
                                if vault.is_duress(&passphrase) {
                                    duress_wipe(vault.duress_logout(&passphrase), &settings, &ui, active_user(&vault)).await;
                                } else {
                                    tokio::time::sleep(Duration::from_secs(1)).await;
                                    return Err(e);
                                }
                            }
                        }
                    } else {
                        // 旧形式
                        let acc = load_account()?.ok_or(anyhow::anyhow!(t("No saved account")))?;
                        if acc.open(&passphrase).is_ok() {
                            let had_duress = acc.has_duress();
                            *vs.lock().unwrap() = Some(migrate_account(&acc, &passphrase)?);
                            open_all(&vs, &mut sessions, &ui, &verify, &settings).await;
                            if had_duress {
                                ui.send(Ev::Status(t("Storage was upgraded. Please set your duress passphrase again.").into()));
                            }
                        } else if acc.is_duress(&passphrase) {
                            let infos = acc
                                .duress_logout(&passphrase)
                                .map(|l| LogoutInfo {
                                    homeserver: l.homeserver.clone(),
                                    access_token: l.access_token.clone(),
                                    revoke: None,
                                })
                                .into_iter()
                                .collect();
                            duress_wipe(infos, &settings, &ui, acc.user_id.clone()).await;
                        } else {
                            tokio::time::sleep(Duration::from_secs(1)).await;
                            anyhow::bail!(t("Wrong passphrase"));
                        }
                    }
                }
                Cmd::CheckLock { passphrase } => {
                    let (ok, duress, infos, user) = {
                        let g = vs.lock().unwrap();
                        let st = g.as_ref().ok_or(anyhow::anyhow!("Locked"))?;
                        let ok = st.vault.unlock(&passphrase).is_ok();
                        let duress = !ok && st.vault.is_duress(&passphrase);
                        let infos = if duress { st.vault.duress_logout(&passphrase) } else { Vec::new() };
                        (ok, duress, infos, active_user(&st.vault))
                    };
                    if ok {
                        ui.send(Ev::LockChecked(true));
                    } else if duress {
                        // ロック画面で偽パスフレーズ：今のセッションもサーバーからログアウトする
                        for c in sessions.stop_all() {
                            tokio::spawn(async move {
                                let _ = tokio::time::timeout(Duration::from_secs(15), c.logout()).await;
                            });
                        }
                        *ui.active.write().unwrap() = None;
                        *vs.lock().unwrap() = None;
                        duress_wipe(infos, &settings, &ui, user).await;
                    } else {
                        // 総当たりを遅くする
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        ui.send(Ev::LockChecked(false));
                    }
                }
                Cmd::SetupBackup => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        if c.encryption().backups().fetch_exists_on_server().await.unwrap_or(false) {
                            ui.send(Ev::Status(
                                t("Error: a key backup already exists. Restore it with your recovery key instead.").into(),
                            ));
                        } else {
                            ui.send(Ev::Status(t("Setting up key backup…").into()));
                            match c.encryption().recovery().enable().await {
                                Ok(key) => ui.send(Ev::RecoveryKey(Zeroizing::new(key))),
                                Err(e) => ui.send(Ev::Status(i18n::tf("Error: could not set up key backup: {}", &[&e]))),
                            }
                        }
                        send_recovery(&c, &ui).await;
                    });
                }
                Cmd::SetupIdentity { password } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    setup_identity(&c, &ui, Some(password)).await?;
                }
                Cmd::ListDevices => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    send_devices(&c, &ui).await?;
                }
                Cmd::DeleteDevice { device, password } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    delete_device(&c, &ui, device, password).await?;
                    send_devices(&c, &ui).await?;
                }
                Cmd::Reset => {
                    sessions.stop_all();
                    *ui.active.write().unwrap() = None;
                    *vs.lock().unwrap() = None;
                    wipe_local_data();
                    tokio::task::spawn_blocking(secure::keyring_delete).await.ok();
                    ui.send(Ev::NeedLogin { keyring: keyring_available().await });
                    ui.send(Ev::Status(
                        t("Local data deleted. The old session stays listed on the server until you remove it from another client.").into(),
                    ));
                }
                Cmd::Logout => {
                    let active = sessions.active.take();
                    *ui.active.write().unwrap() = None;
                    if let Some(mut s) = active.and_then(|d| sessions.map.remove(&d)) {
                        s.stop();
                        let _ = s.client.logout().await;
                        let _ = with_vault(&vs, |st| {
                            st.vault.remove(&s.dir);
                            refresh_duress(st)
                        });
                        let _ = std::fs::remove_dir_all(account_store(&s.dir));
                    }
                    let empty = vs.lock().unwrap().as_ref().is_none_or(|st| st.vault.accounts.is_empty());
                    if empty {
                        *vs.lock().unwrap() = None;
                        wipe_local_data();
                        tokio::task::spawn_blocking(secure::keyring_delete).await.ok();
                        ui.send(Ev::NeedLogin { keyring: keyring_available().await });
                    } else if let Some(d) = sessions.map.keys().min().cloned() {
                        switch_to(&d, &mut sessions, &ui, &vs).await;
                    } else {
                        // 保管庫にはあるが開けていないアカウントしか残っていない
                        open_all(&vs, &mut sessions, &ui, &verify, &settings).await;
                    }
                }
                Cmd::Send { room, body, html, reply_to, mentions } => {
                    use matrix_sdk::ruma::events::Mentions;
                    let client = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    // m.mentions は常に付ける（空なら、本文中の名前で通知されることも無い）
                    let mentions = Mentions::with_user_ids(mentions);
                    let content = match reply_to {
                        None => {
                            let mut c = match html {
                                Some(h) => RoomMessageEventContent::text_html(body, h),
                                None => RoomMessageEventContent::text_plain(body),
                            };
                            c.mentions = Some(mentions);
                            c
                        }
                        Some(event_id) => {
                            use matrix_sdk::room::reply::{EnforceThread, Reply};
                            use matrix_sdk::ruma::events::room::message::{
                                AddMentions, RoomMessageEventContentWithoutRelation,
                            };
                            let r = client.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                            let mut c = match html {
                                Some(h) => RoomMessageEventContentWithoutRelation::text_html(body, h),
                                None => RoomMessageEventContentWithoutRelation::text_plain(body),
                            };
                            // 返信先の送信者はこれに加えられる
                            c.mentions = Some(mentions);
                            r.make_reply_event(
                                c,
                                Reply { event_id, enforce_thread: EnforceThread::MaybeThreaded, add_mentions: AddMentions::Yes },
                            )
                            .await
                            .map_err(|e| anyhow::anyhow!("{}", i18n::tf("could not build the reply: {}", &[&e])))?
                        }
                    };
                    let _ = out_tx.send(Outgoing { client, room, content, jitter: settings.low_metadata });
                }
                Cmd::Edit { room, event_id, body, html, mentions } => {
                    use matrix_sdk::room::edit::EditedContent;
                    use matrix_sdk::ruma::events::{
                        AnyMessageLikeEventContent, room::message::RoomMessageEventContentWithoutRelation,
                    };
                    let client = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let r = client.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    let edit = r
                        .make_edit_event(
                            &event_id,
                            EditedContent::RoomMessage({
                                let mut c = match html {
                                    Some(h) => RoomMessageEventContentWithoutRelation::text_html(body, h),
                                    None => RoomMessageEventContentWithoutRelation::text_plain(body),
                                };
                                c.mentions = Some(matrix_sdk::ruma::events::Mentions::with_user_ids(mentions));
                                c
                            }),
                        )
                        .await
                        .map_err(|e| anyhow::anyhow!("{}", i18n::tf("could not edit: {}", &[&e])))?;
                    let AnyMessageLikeEventContent::RoomMessage(content) = edit else {
                        anyhow::bail!(t("could not edit this message"));
                    };
                    let _ = out_tx.send(Outgoing { client, room, content, jitter: settings.low_metadata });
                }
                Cmd::React { room, event_id, key, shortcode } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let mut content = serde_json::json!({
                        "m.relates_to": { "rel_type": "m.annotation", "event_id": event_id, "key": key }
                    });
                    if let Some(sc) = shortcode {
                        content[emoji::REACTION_SHORTCODE] = format!(":{sc}:").into();
                    }
                    let raw = Raw::new(&content)?.cast_unchecked::<matrix_sdk::ruma::events::AnyMessageLikeEventContent>();
                    let jitter = settings.low_metadata;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        if jitter {
                            tokio::time::sleep(Duration::from_millis(secure::random_ms(500, 4000))).await;
                        }
                        if let Some(r) = c.get_room(&room) {
                            if let Err(e) = r.send_raw("m.reaction", raw).await {
                                ui.send(Ev::Status(error_text(&e.to_string())));
                            }
                        }
                    });
                }
                Cmd::SendSticker { room, emote } => {
                    use matrix_sdk::ruma::events::{room::ImageInfo, sticker::StickerEventContent};
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let mut info = ImageInfo::new();
                    if let Some(i) = &emote.info {
                        let n = |k: &str| i.get(k).and_then(serde_json::Value::as_u64).and_then(|v| UInt::try_from(v).ok());
                        info.width = n("w");
                        info.height = n("h");
                        info.size = n("size");
                        info.mimetype = i.get("mimetype").and_then(|v| v.as_str()).map(str::to_owned);
                    }
                    let body = emote.body.clone().unwrap_or_else(|| emote.shortcode.clone());
                    let url = matrix_sdk::ruma::OwnedMxcUri::from(emote.url.as_str());
                    let content = StickerEventContent::new(body, info, url);
                    let jitter = settings.low_metadata;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        if jitter {
                            tokio::time::sleep(Duration::from_millis(secure::random_ms(500, 4000))).await;
                        }
                        if let Some(r) = c.get_room(&room) {
                            if let Err(e) = r.send(content).await {
                                ui.send(Ev::Status(error_text(&e.to_string())));
                            }
                        }
                    });
                }
                Cmd::LoadPacks { room } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        let packs = load_packs(&c, room.as_deref()).await;
                        ui.send(Ev::Packs { room, packs });
                    });
                }
                Cmd::AddEmote { shortcode, usage } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        match add_emote(&c, &ui, &shortcode, usage).await {
                            Ok(true) => {
                                ui.send(Ev::Status(i18n::tf("Added :{}:", &[&shortcode])));
                                ui.send(Ev::Packs { room: None, packs: load_packs(&c, None).await });
                            }
                            Ok(false) => {}
                            Err(e) => ui.send(Ev::Status(i18n::tf("Error: {}", &[&e]))),
                        }
                    });
                }
                Cmd::RemoveEmote { shortcode } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let v = fetch_user_pack(&c).await?;
                    set_user_pack(&c, &emoji::pack_without(v, &shortcode)).await?;
                    ui.send(Ev::Status(i18n::tf("Removed :{}:", &[&shortcode])));
                    ui.send(Ev::Packs { room: None, packs: load_packs(&c, None).await });
                }
                Cmd::SetPackGlobal { room, state_key, on } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ty = matrix_sdk::ruma::events::GlobalAccountDataEventType::from(emoji::EMOTE_ROOMS);
                    let mut v = match c.account().fetch_account_data(ty.clone()).await? {
                        Some(raw) => serde_json::from_str::<serde_json::Value>(raw.json().get()).unwrap_or_default(),
                        None => serde_json::Value::Null,
                    };
                    if !v.is_object() {
                        v = serde_json::json!({});
                    }
                    if !v["rooms"].is_object() {
                        v["rooms"] = serde_json::json!({});
                    }
                    let rooms = v["rooms"].as_object_mut().unwrap();
                    let entry = rooms.entry(room.to_string()).or_insert_with(|| serde_json::json!({}));
                    if !entry.is_object() {
                        *entry = serde_json::json!({});
                    }
                    if on {
                        entry[state_key.as_str()] = serde_json::json!({});
                    } else {
                        entry.as_object_mut().unwrap().remove(&state_key);
                        if entry.as_object().unwrap().is_empty() {
                            rooms.remove(room.as_str());
                        }
                    }
                    c.account().set_account_data_raw(ty, Raw::new(&v)?.cast_unchecked()).await?;
                    ui.send(Ev::Packs { room: None, packs: load_packs(&c, None).await });
                }
                Cmd::FetchEmote { url } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        let bytes = fetch_emote(&c, &url).await.map(Arc::from);
                        ui.send(Ev::Emote { url, bytes });
                    });
                }
                Cmd::AcceptInvite { room } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let r = c.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    r.join().await?;
                    send_rooms(&c, &ui).await;
                    ui.send(Ev::OpenRoom(room));
                }
                Cmd::DeclineInvite { room, ignore } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    if let Some(r) = c.get_room(&room) {
                        r.leave().await?;
                    }
                    if let Some(u) = ignore {
                        c.account().ignore_user(&u).await?;
                        send_ignored(&c, &ui).await;
                        ui.send(Ev::Status(i18n::tf("Declined the invite and ignored {}", &[&u])));
                    } else {
                        ui.send(Ev::Status(t("Declined the invite").into()));
                    }
                    send_rooms(&c, &ui).await;
                }
                Cmd::LoadMembers { room } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        let Some(r) = c.get_room(&room) else { return };
                        match r.members(matrix_sdk::RoomMemberships::JOIN).await {
                            Ok(members) => {
                                let me = c.user_id().map(|u| u.to_owned());
                                let list = members
                                    .iter()
                                    .filter(|m| Some(m.user_id()) != me.as_deref())
                                    .map(|m| Member { id: m.user_id().to_owned(), name: m.name().to_owned() })
                                    .collect();
                                ui.send(Ev::Members { room, list });
                            }
                            Err(e) => ui.send(Ev::Status(i18n::tf("Error: could not load the members: {}", &[&e]))),
                        }
                    });
                }
                Cmd::SendImageData { room, png } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let r = c.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    let jitter = settings.low_metadata;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        if jitter {
                            tokio::time::sleep(Duration::from_millis(secure::random_ms(500, 4000))).await;
                        }
                        if let Err(e) = send_png(&r, &ui, png).await {
                            ui.send(Ev::Status(i18n::tf("Failed to send {}: {}", &[&"image.png", &e])));
                        }
                    });
                }
                Cmd::LoadRoomAdmin { room } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        match room_admin(&c, &room).await {
                            Ok(a) => ui.send(Ev::RoomAdmin(Box::new(a))),
                            Err(e) => ui.send(Ev::Status(i18n::tf("Error: could not load the room settings: {}", &[&e]))),
                        }
                    });
                }
                Cmd::SetRoomName { room, name } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let r = c.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    r.set_name(name.trim().to_owned()).await?;
                    ui.send(Ev::Status(t("Room name changed").into()));
                    send_rooms(&c, &ui).await;
                }
                Cmd::SetRoomTopic { room, topic } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let r = c.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    r.set_room_topic(topic.trim()).await?;
                    ui.send(Ev::Status(t("Room topic changed").into()));
                }
                Cmd::PickRoomAvatar { room } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let r = c.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        let res = async {
                            let Some((mime, data)) = choose_image(t("Choose a room picture")).await? else { return Ok(false) };
                            ui.send(Ev::Status(t("Uploading room picture…").into()));
                            r.upload_avatar(&mime, data, None).await?;
                            anyhow::Ok(true)
                        }
                        .await;
                        match res {
                            Ok(true) => {
                                ui.send(Ev::Status(t("Room picture updated").into()));
                                // 同期で新しいアイコンが届くまで少し待ってから読み直す
                                tokio::time::sleep(Duration::from_secs(2)).await;
                                let avatar = small_image(r.avatar(avatar_format()).await.ok().flatten());
                                ui.send(Ev::RoomAvatar { room, avatar });
                            }
                            Ok(false) => {}
                            Err(e) => ui.send(Ev::Status(i18n::tf("Error: {}", &[&e]))),
                        }
                    });
                }
                Cmd::Kick { room, user, reason } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let r = c.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    r.kick_user(&user, reason.as_deref()).await?;
                    ui.send(Ev::Status(i18n::tf("Removed {} from the room", &[&user])));
                    reload_admin(&c, &ui, room);
                }
                Cmd::Ban { room, user, reason } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let r = c.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    r.ban_user(&user, reason.as_deref()).await?;
                    ui.send(Ev::Status(i18n::tf("Banned {}", &[&user])));
                    reload_admin(&c, &ui, room);
                }
                Cmd::Unban { room, user } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let r = c.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    r.unban_user(&user, None).await?;
                    ui.send(Ev::Status(i18n::tf("Unbanned {}", &[&user])));
                    reload_admin(&c, &ui, room);
                }
                Cmd::SetPower { room, user, level } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let r = c.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    let level = matrix_sdk::ruma::Int::new(level).ok_or(anyhow::anyhow!("bad level"))?;
                    r.update_power_levels(vec![(&user, level)]).await?;
                    ui.send(Ev::Status(i18n::tf("Changed the role of {}", &[&user])));
                    reload_admin(&c, &ui, room);
                }
                Cmd::SearchPublicRooms { term, server } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        let result = public_rooms(&c, &term, server.as_deref()).await.map_err(|e| e.to_string());
                        ui.send(Ev::PublicRooms { term, result });
                    });
                }
                Cmd::JoinPublic { room, alias, via } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        let target: OwnedRoomOrAliasId = match alias.as_deref().and_then(|a| OwnedRoomOrAliasId::try_from(a).ok()) {
                            Some(a) => a,
                            None => room.clone().into(),
                        };
                        let via: Vec<matrix_sdk::ruma::OwnedServerName> =
                            via.into_iter().filter_map(|s| matrix_sdk::ruma::OwnedServerName::try_from(s).ok()).collect();
                        match c.join_room_by_id_or_alias(&target, &via).await {
                            Ok(r) => {
                                send_rooms(&c, &ui).await;
                                ui.send(Ev::OpenRoom(r.room_id().to_owned()));
                                ui.send(Ev::Status(i18n::tf("Joined {}", &[&target])));
                            }
                            Err(e) => ui.send(Ev::Status(i18n::tf("Error: could not join {}: {}", &[&target, &e]))),
                        }
                    });
                }
                Cmd::SearchUsers { term } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        match c.search_users(&term, 20).await {
                            Ok(res) => {
                                let me = c.user_id().map(|u| u.to_owned());
                                let list = res
                                    .results
                                    .into_iter()
                                    .filter(|u| Some(&u.user_id) != me.as_ref())
                                    .map(|u| Member { name: u.display_name.unwrap_or_else(|| u.user_id.to_string()), id: u.user_id })
                                    .collect();
                                ui.send(Ev::UserResults { term, list });
                            }
                            Err(e) => {
                                ui.send(Ev::UserResults { term, list: Vec::new() });
                                ui.send(Ev::Status(i18n::tf("Error: could not search users: {}", &[&e])));
                            }
                        }
                    });
                }
                Cmd::Invite { room, user } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let r = c.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        match r.invite_user_by_id(&user).await {
                            Ok(()) => ui.send(Ev::Status(i18n::tf("Invited {}", &[&user]))),
                            Err(e) => ui.send(Ev::Status(i18n::tf("Error: could not invite {}: {}", &[&user, &e]))),
                        }
                    });
                }
                Cmd::StartDm { user } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    if c.user_id() == Some(user.as_ref()) {
                        anyhow::bail!("{}", t("You can't start a chat with yourself"));
                    }
                    // 既にあればそれを開く
                    if let Some(r) = c.get_dm_room(&user) {
                        ui.send(Ev::OpenRoom(r.room_id().to_owned()));
                        return Ok(());
                    }
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        ui.send(Ev::Status(i18n::tf("Starting a chat with {}…", &[&user])));
                        match c.create_dm(&user).await {
                            Ok(r) => {
                                send_rooms(&c, &ui).await;
                                ui.send(Ev::OpenRoom(r.room_id().to_owned()));
                                ui.send(Ev::Status(i18n::tf("Invited {} to a new encrypted chat", &[&user])));
                            }
                            Err(e) => ui.send(Ev::Status(i18n::tf("Error: could not start a chat with {}: {}", &[&user, &e]))),
                        }
                    });
                }
                Cmd::IgnoreUser { user } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    c.account().ignore_user(&user).await?;
                    send_ignored(&c, &ui).await;
                    ui.send(Ev::Status(i18n::tf("Ignored {}", &[&user])));
                }
                Cmd::UnignoreUser { user } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    c.account().unignore_user(&user).await?;
                    send_ignored(&c, &ui).await;
                    ui.send(Ev::Status(i18n::tf("Stopped ignoring {}", &[&user])));
                }
                Cmd::Forward { from, event_id, to, text } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let src = c.get_room(&from).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    let ev = src.load_or_fetch_event(&event_id, None).await?;
                    let content = forward_content(&ev, text)?;
                    let target = c.get_room(&to).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    let jitter = settings.low_metadata;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        if jitter {
                            tokio::time::sleep(Duration::from_millis(secure::random_ms(500, 4000))).await;
                        }
                        match target.send(content).await {
                            Ok(_) => ui.send(Ev::Status(t("Forwarded").into())),
                            Err(e) => ui.send(Ev::Status(error_text(&e.to_string()))),
                        }
                    });
                }
                Cmd::LoadPinned { room } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        let Some(r) = c.get_room(&room) else { return };
                        let mut msgs = Vec::new();
                        // 新しくピン留めしたものから（多すぎるときは 20 件まで）
                        for id in r.pinned_event_ids().unwrap_or_default().iter().rev().take(20) {
                            let m = match r.load_or_fetch_event(id, None).await {
                                Ok(ev) => timeline_to_msg(&ev),
                                Err(_) => None,
                            };
                            msgs.push(m.unwrap_or_else(|| {
                                let mut m = Msg::new(id.clone(), c.user_id().unwrap().to_owned(), 0, String::new(), Trust::Plain);
                                m.deleted = true;
                                m
                            }));
                        }
                        ui.send(Ev::Pinned { room, msgs });
                    });
                }
                Cmd::SetPinned { room, event_id, pin } => {
                    use matrix_sdk::ruma::events::room::pinned_events::RoomPinnedEventsEventContent;
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let r = c.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    let mut ids = r.pinned_event_ids().unwrap_or_default();
                    ids.retain(|e| e != &event_id);
                    if pin {
                        ids.push(event_id);
                    }
                    r.send_state_event(RoomPinnedEventsEventContent::new(ids)).await?;
                    ui.send(Ev::Status(if pin { t("Pinned") } else { t("Unpinned") }.into()));
                }
                Cmd::SendPoll { room, question, answers, disclosed } => {
                    use matrix_sdk::ruma::events::poll::unstable_start::{
                        NewUnstablePollStartEventContent, UnstablePollAnswer, UnstablePollAnswers,
                        UnstablePollStartContentBlock,
                    };
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let list: Vec<UnstablePollAnswer> = answers
                        .iter()
                        .enumerate()
                        .map(|(i, a)| UnstablePollAnswer::new(format!("a{i}"), a.clone()))
                        .collect();
                    let answers = UnstablePollAnswers::try_from(list)
                        .map_err(|_| anyhow::anyhow!(t("A poll needs 2 to 20 options")))?;
                    // 古いクライアント向けの文字での表示
                    let mut text = question.clone();
                    for (i, a) in answers.iter().enumerate() {
                        text.push_str(&format!("\n{}. {}", i + 1, a.text));
                    }
                    let mut block = UnstablePollStartContentBlock::new(question, answers);
                    if !disclosed {
                        block.kind = matrix_sdk::ruma::events::poll::start::PollKind::Undisclosed;
                    }
                    let content = NewUnstablePollStartEventContent::plain_text(text, block);
                    let r = c.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    r.send(content).await?;
                }
                Cmd::Vote { room, poll, answers, stable } => {
                    use matrix_sdk::ruma::events::poll::{
                        response::PollResponseEventContent, unstable_response::UnstablePollResponseEventContent,
                    };
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let r = c.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    let jitter = settings.low_metadata;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        if jitter {
                            tokio::time::sleep(Duration::from_millis(secure::random_ms(500, 4000))).await;
                        }
                        let sent = if stable {
                            r.send(PollResponseEventContent::new(answers.into(), poll)).await
                        } else {
                            r.send(UnstablePollResponseEventContent::new(answers, poll)).await
                        };
                        if let Err(e) = sent {
                            ui.send(Ev::Status(error_text(&e.to_string())));
                        }
                    });
                }
                Cmd::EndPoll { room, poll, stable } => {
                    use matrix_sdk::ruma::events::{
                        message::TextContentBlock,
                        poll::{end::PollEndEventContent, unstable_end::UnstablePollEndEventContent},
                    };
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let r = c.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    if stable {
                        r.send(PollEndEventContent::new(TextContentBlock::plain("The poll has ended."), poll)).await?;
                    } else {
                        r.send(UnstablePollEndEventContent::new("The poll has ended.", poll)).await?;
                    }
                }
                Cmd::Delete { room, event_id } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let r = c.get_room(&room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
                    r.redact(&event_id, None, None).await?;
                }
                Cmd::Emote { room, body } => {
                    let client = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let content = RoomMessageEventContent::emote_plain(body);
                    let _ = out_tx.send(Outgoing { client, room, content, jitter: settings.low_metadata });
                }
                Cmd::Join { target } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let id = OwnedRoomOrAliasId::try_from(target.trim())
                        .map_err(|_| anyhow::anyhow!("{}", i18n::tf("Not a room address: {} (use #alias:server or !id:server)", &[&target])))?;
                    c.join_room_by_id_or_alias(&id, &[]).await?;
                    send_rooms(&c, &ui).await;
                    ui.send(Ev::Status(i18n::tf("Joined {}", &[&target])));
                }
                Cmd::Leave { room } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    if let Some(r) = c.get_room(&room) {
                        r.leave().await?;
                    }
                    send_rooms(&c, &ui).await;
                    ui.send(Ev::Status(t("Left the room").into()));
                }
                Cmd::CreateSpace { name, topic, public, rooms } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    ui.send(Ev::Status(i18n::tf("Creating space {}…", &[&name])));
                    let space = create_room(&c, &name, &topic, public, true, false).await?;
                    let mut failed = 0;
                    for r in &rooms {
                        if link_to_space(&c, space.room_id(), r).await.is_err() {
                            failed += 1;
                        }
                    }
                    send_rooms(&c, &ui).await;
                    ui.send(Ev::Status(if failed == 0 {
                        i18n::tf("Created space {}", &[&name])
                    } else {
                        i18n::tf("Created space {}, but {} room(s) could not be added", &[&name, &failed])
                    }));
                }
                Cmd::CreateRoom { name, topic, public, encrypted, space } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let room = create_room(&c, &name, &topic, public, false, encrypted).await?;
                    if let Some(sp) = &space {
                        link_to_space(&c, sp, room.room_id()).await?;
                    }
                    send_rooms(&c, &ui).await;
                    ui.send(Ev::Status(i18n::tf("Created room {}", &[&name])));
                }
                Cmd::AddToSpace { space, rooms } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    for r in &rooms {
                        link_to_space(&c, &space, r).await?;
                    }
                    send_rooms(&c, &ui).await;
                    ui.send(Ev::Status(i18n::tf("Added {} room(s) to the space", &[&rooms.len()])));
                }
                Cmd::RemoveFromSpace { space, room } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let sp = c.get_room(&space).ok_or(anyhow::anyhow!(t("Unknown space")))?;
                    // via を空にした m.space.child がスペースからの削除
                    sp.send_state_event_for_key(&room, SpaceChildEventContent::new(vec![])).await?;
                    if let Some(child) = c.get_room(&room) {
                        let _ = child.send_state_event_for_key(&space, SpaceParentEventContent::new(vec![])).await;
                    }
                    send_rooms(&c, &ui).await;
                    ui.send(Ev::Status(t("Removed from the space").into()));
                }
                Cmd::RestoreBackup { key } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        if let Err(e) = restore_backup(&c, &ui, &key).await {
                            ui.send(Ev::Status(i18n::tf("Error: could not restore the key backup: {}", &[&e])));
                        }
                        send_recovery(&c, &ui).await;
                    });
                }
                Cmd::ImportKeysFile { passphrase } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        let Some(file) = rfd::AsyncFileDialog::new()
                            .set_title(t("Import room keys"))
                            .pick_file()
                            .await
                        else {
                            return;
                        };
                        ui.send(Ev::Status(t("Importing keys…").into()));
                        match c.encryption().import_room_keys(file.path().to_path_buf(), &passphrase).await {
                            Ok(r) => {
                                ui.send(Ev::Status(i18n::tf("Imported {} of {} keys. Older messages are being decrypted.", &[&r.imported_count, &r.total_count])));
                                ui.send(Ev::KeysRestored);
                            }
                            Err(e) => ui.send(Ev::Status(i18n::tf("Error: could not import the key file ({}). Check the file and its passphrase.", &[&e]))),
                        }
                    });
                }
                Cmd::ExportKeysFile { passphrase } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        let Some(file) = rfd::AsyncFileDialog::new()
                            .set_title(t("Export room keys"))
                            .set_file_name("ginzo-keys.txt")
                            .save_file()
                            .await
                        else {
                            return;
                        };
                        let path = file.path().to_path_buf();
                        if let Err(e) = crate::sandbox::check_save_path(&path) {
                            ui.send(Ev::Status(i18n::tf("Error: could not export keys: {}", &[&e])));
                            return;
                        }
                        ui.send(Ev::Status(t("Exporting keys…").into()));
                        match c.encryption().export_room_keys(path.clone(), &passphrase, |_| true).await {
                            Ok(()) => {
                                // 中身は暗号化済みだが、念のため自分だけが読めるようにする
                                #[cfg(unix)]
                                {
                                    use std::os::unix::fs::PermissionsExt;
                                    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
                                }
                                ui.send(Ev::Status(i18n::tf("Keys exported to {}", &[&path.display()])));
                            }
                            Err(e) => ui.send(Ev::Status(i18n::tf("Error: could not export keys: {}", &[&e]))),
                        }
                    });
                }
                Cmd::SetSettings(new) => {
                    if new.low_metadata != settings.low_metadata {
                        if let Some(c) = &client {
                            if let Some(dev) = c.device_id() {
                                let name = if new.low_metadata { GENERIC_NAME } else { APP_NAME };
                                c.rename_device(dev, name).await?;
                            }
                        }
                    }
                    let restart = new.network_differs(&settings);
                    i18n::set_language(new.language);
                    settings = new;
                    save_settings(&settings)?;
                    ui.send(Ev::Settings(settings.clone()));
                    if restart {
                        ui.send(Ev::Status(t("Settings saved. Network changes apply after restart.").into()));
                    }
                }
                Cmd::SetLock { passphrase } => {
                    match passphrase {
                        Some(p) => {
                            check_passphrase(&Some(p.clone()))?;
                            let was_keyring = with_vault(&vs, |st| {
                                if st.vault.is_duress(&p) {
                                    anyhow::bail!(t("This is your duress passphrase; choose a different one"));
                                }
                                let was = st.vault.key_source == KeySource::Keyring;
                                st.vault.rewrap(&st.u, KeySource::Wrapped, &p)?;
                                Ok(was)
                            })?;
                            if was_keyring {
                                tokio::task::spawn_blocking(secure::keyring_delete).await.ok();
                            }
                            ui.send(Ev::Status(t("Startup passphrase set").into()));
                        }
                        None => {
                            if !keyring_available().await {
                                anyhow::bail!(t("No system keyring available; the passphrase cannot be removed"));
                            }
                            let k = secure::random_passphrase()?;
                            let k2 = k.clone();
                            tokio::task::spawn_blocking(move || secure::keyring_set(&k2)).await??;
                            with_vault(&vs, |st| {
                                st.vault.rewrap(&st.u, KeySource::Keyring, &k)?;
                                // ロックが無ければ偽パスフレーズも意味が無いので消す
                                st.vault.set_duress(&st.u, None)
                            })?;
                            ui.send(Ev::Status(t("Startup passphrase removed; using the system keyring").into()));
                        }
                    }
                    send_security(&ui, &vs).await;
                }
                Cmd::SetDuress { passphrase } => {
                    if passphrase.is_some() {
                        check_passphrase(&passphrase)?;
                    }
                    with_vault(&vs, |st| {
                        if st.vault.key_source == KeySource::Keyring {
                            anyhow::bail!(t("Set a startup passphrase first"));
                        }
                        if let Some(p) = &passphrase {
                            if st.vault.unlock(p).is_ok() {
                                anyhow::bail!(t("The duress passphrase must differ from your real passphrase"));
                            }
                        }
                        st.vault.set_duress(&st.u, passphrase.as_deref().map(|p| p.as_str()))?;
                        refresh_duress(st)
                    })?;
                    ui.send(Ev::Status(if passphrase.is_some() {
                        t("Duress passphrase set").into()
                    } else {
                        t("Duress passphrase removed").into()
                    }));
                    send_security(&ui, &vs).await;
                }
                Cmd::BlockDevice { user, device } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let d = c
                        .encryption()
                        .get_device(&user, &device)
                        .await?
                        .ok_or(anyhow::anyhow!(t("Unknown device")))?;
                    d.set_local_trust(matrix_sdk::encryption::LocalTrust::BlackListed).await?;
                    ui.send(Ev::Status(i18n::tf("Blocked device {} of {}: it will not receive room keys", &[&device, &user])));
                }
                Cmd::AckIdentity { user } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    if let Some(id) = c.encryption().get_user_identity(&user).await? {
                        if id.has_verification_violation() {
                            id.withdraw_verification().await?;
                        } else {
                            id.pin().await?;
                        }
                    }
                    ui.send(Ev::Status(i18n::tf("Accepted the new identity of {}", &[&user])));
                }
                Cmd::PickAndSend { room } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    let anon = settings.low_metadata;
                    tokio::spawn(async move {
                        let files = rfd::AsyncFileDialog::new()
                            .set_title(t("Send files"))
                            .pick_files()
                            .await;
                        if let Some(files) = files {
                            let paths = files.iter().map(|f| f.path().to_path_buf()).collect();
                            send_files(&c, &ui, &room, paths, anon).await;
                        }
                    });
                }
                Cmd::SendFiles { room, paths } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    let anon = settings.low_metadata;
                    tokio::spawn(async move { send_files(&c, &ui, &room, paths, anon).await });
                }
                Cmd::FetchProfile { room, user } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        let (name, avatar) = fetch_profile(&c, &room, &user).await;
                        ui.send(Ev::Profile { user, name, avatar });
                    });
                }
                Cmd::MarkRead { room, ts } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    mark_read(&c, room, ts).await;
                }
                Cmd::SetDisplayName { name } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let name = name.trim();
                    c.account().set_display_name((!name.is_empty()).then_some(name)).await?;
                    send_own_profile(&c, &ui).await;
                    ui.send(Ev::Status(t("Display name updated").into()));
                }
                Cmd::PickAvatar => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        if let Err(e) = pick_avatar(&c, &ui).await {
                            ui.send(Ev::Status(error_text(&e.to_string())));
                        }
                    });
                }
                Cmd::RemoveAvatar => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    c.account().set_avatar_url(None).await?;
                    send_own_profile(&c, &ui).await;
                    ui.send(Ev::Status(t("Profile picture removed").into()));
                }
                Cmd::ListThreePids => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    send_threepids(&c, &ui).await?;
                }
                Cmd::AddEmail { email } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    pending_3pid = Some(add_email(&c, &ui, &email).await?);
                }
                Cmd::AddPhone { country, number } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    pending_3pid = Some(add_phone(&c, &ui, &country, &number).await?);
                }
                Cmd::SubmitPhoneCode { code } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let p = pending_3pid.as_mut().ok_or(anyhow::anyhow!(t("No phone number is waiting for a code")))?;
                    submit_phone_code(p, &code, &settings).await?;
                    if finish_threepid(&c, p, None).await? {
                        pending_3pid = None;
                        ui.send(Ev::ThreePidStep(ThreePidStep::Done));
                        send_threepids(&c, &ui).await?;
                    } else {
                        ui.send(Ev::ThreePidStep(ThreePidStep::NeedsPassword));
                    }
                }
                Cmd::FinishThreePid { password } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let p = pending_3pid.as_mut().ok_or(anyhow::anyhow!(t("Nothing is waiting to be confirmed")))?;
                    let asked = password.is_some();
                    match finish_threepid(&c, p, password).await {
                        Ok(true) => {
                            pending_3pid = None;
                            ui.send(Ev::ThreePidStep(ThreePidStep::Done));
                            send_threepids(&c, &ui).await?;
                        }
                        Ok(false) => ui.send(Ev::ThreePidStep(ThreePidStep::NeedsPassword)),
                        Err(e) => {
                            if asked {
                                ui.send(Ev::ThreePidStep(ThreePidStep::NeedsPassword));
                            }
                            return Err(e);
                        }
                    }
                }
                Cmd::CancelThreePid => pending_3pid = None,
                Cmd::RemoveThreePid { medium, address } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let medium = matrix_sdk::ruma::thirdparty::Medium::from(medium.as_str());
                    c.account().delete_3pid(&address, medium, None).await?;
                    send_threepids(&c, &ui).await?;
                    ui.send(Ev::Status(i18n::tf("Removed {}", &[&address])));
                }
                Cmd::FetchRoomAvatar { room } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        let avatar = match c.get_room(&room) {
                            Some(r) => small_image(r.avatar(avatar_format()).await.ok().flatten()),
                            None => None,
                        };
                        ui.send(Ev::RoomAvatar { room, avatar });
                    });
                }
                Cmd::FetchPreview { event_id, media } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        let bytes = fetch_preview(&c, &media).await.map(Arc::from);
                        ui.send(Ev::Preview { event_id, bytes });
                    });
                }
                Cmd::OpenMedia { media } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        if let Err(e) = open_media(&c, &ui, &media).await {
                            ui.send(Ev::Status(i18n::tf("Error: {}", &[&e])));
                        }
                    });
                }
                Cmd::SaveMedia { media } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        if let Err(e) = save_media(&c, &ui, &media).await {
                            ui.send(Ev::Status(i18n::tf("Error: {}", &[&e])));
                        }
                    });
                }
                Cmd::LoadHistory { room, from } => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let ui = ui.clone();
                    // サーバーへの問い合わせで他の操作を待たせないよう、別タスクで読む
                    tokio::spawn(async move {
                        let Some(r) = c.get_room(&room) else { return };
                        // 最初の表示は、同期で保存済みのイベントキャッシュからすぐ出す
                        if from.is_none()
                            && let Some(ec) = c.event_cache()
                            && let Ok((cache, _drop)) = ec.room(&room).await
                            && let Ok(events) = cache.events().await
                        {
                            let msgs: Vec<Msg> = events.iter().filter_map(timeline_to_msg).collect();
                            if !msgs.is_empty() {
                                ui.send(Ev::History { room: room.clone(), msgs, end: None, cached: true });
                            }
                        }
                        let mut opts = MessagesOptions::backward();
                        opts.from = from;
                        opts.limit = UInt::from(50u32);
                        match r.messages(opts).await {
                            Ok(res) => {
                                let mut msgs: Vec<Msg> =
                                    res.chunk.iter().filter_map(timeline_to_msg).collect();
                                msgs.reverse();
                                ui.send(Ev::History { room, msgs, end: res.end, cached: false });
                            }
                            Err(e) => ui.send(Ev::Status(i18n::tf("Error: {}", &[&e]))),
                        }
                    });
                }
                Cmd::VerifySelf => {
                    let c = client.ok_or(anyhow::anyhow!(t("Not logged in")))?;
                    let me = c.user_id().ok_or(anyhow::anyhow!("Unknown user_id"))?.to_owned();
                    let identity = c
                        .encryption()
                        .request_user_identity(&me)
                        .await?
                        .ok_or(anyhow::anyhow!(
                            t("Cross-signing is not set up. Set it up in another client (e.g. Element) first")
                        ))?;
                    let req = identity.request_verification().await?;
                    ui.send(Ev::Verify(VerifyUi::Waiting(
                        t("Accept the verification request on your other device").into(),
                    )));
                    track_request(req, ui.clone(), verify.clone()).await;
                }
                Cmd::AcceptRequest => {
                    let req = verify.request.lock().await.clone();
                    if let Some(req) = req {
                        req.accept().await?;
                        ui.send(Ev::Verify(VerifyUi::Waiting(t("Waiting for the other device to start…").into())));
                    }
                }
                Cmd::SasConfirm => {
                    if let Some(sas) = verify.sas.lock().await.clone() {
                        sas.confirm().await?;
                        ui.send(Ev::Verify(VerifyUi::Waiting(t("Waiting for the other device to confirm…").into())));
                    }
                }
                Cmd::SasMismatch => {
                    if let Some(sas) = verify.sas.lock().await.clone() {
                        sas.mismatch().await?;
                    }
                }
                Cmd::VerifyWithEmoji => {
                    let req = verify.request.lock().await.clone();
                    if let Some(req) = req {
                        ui.send(Ev::Verify(VerifyUi::Waiting(t("Waiting for the other device…").into())));
                        // 状態の変化（SasV1 への移行）は track_request が受け取る
                        if req.start_sas().await?.is_none() {
                            anyhow::bail!(t("The other device can't compare emoji"));
                        }
                    }
                }
                Cmd::QrConfirm => {
                    if let Some(qr) = verify.qr.lock().await.clone() {
                        qr.confirm().await?;
                        ui.send(Ev::Verify(VerifyUi::Waiting(t("Finishing verification…").into())));
                    }
                }
                Cmd::CancelVerification => {
                    if let Some(qr) = verify.qr.lock().await.take() {
                        let _ = qr.cancel().await;
                    }
                    if let Some(sas) = verify.sas.lock().await.take() {
                        let _ = sas.cancel().await;
                    }
                    if let Some(req) = verify.request.lock().await.take() {
                        let _ = req.cancel().await;
                    }
                    ui.send(Ev::Verify(VerifyUi::Cancelled("Cancelled".into())));
                }
            }
            Ok(())
        }
        .await;
        if let Err(e) = res {
            ui.send(Ev::Status(error_text(&e.to_string())));
        }
    }
}

async fn send_security(ui: &Ui, vs: &SharedVault) {
    let (lock, duress) = {
        let g = vs.lock().unwrap();
        match g.as_ref() {
            Some(st) => (st.vault.key_source != KeySource::Keyring, st.vault.has_duress()),
            None => (false, false),
        }
    };
    ui.send(Ev::Security { lock, duress, keyring: keyring_available().await, duress_remote: duress });
}

async fn begin(
    client: Client,
    dir: String,
    ui: &Ui,
    verify: &VerifyState,
    settings: &Settings,
    vs: &SharedVault,
) -> Session {
    let ui = &ui.tagged(&dir);
    let mut tasks = Vec::new();
    // OAuth のトークンは更新されるので、そのたびに保管庫へ書き戻す
    {
        let mut rx = client.subscribe_to_session_changes();
        let c = client.clone();
        let ui = ui.clone();
        let vs = vs.clone();
        let dir = dir.clone();
        tasks.push(tokio::spawn(async move {
            while let Ok(ch) = rx.recv().await {
                match ch {
                    matrix_sdk::SessionChange::TokensRefreshed => {
                        if let Some(s) = c.oauth().full_session() {
                            let _ = with_vault(&vs, |st| {
                                st.vault.update_session(&st.u, &dir, StoredSession::OAuth(s))?;
                                refresh_duress(st)
                            });
                        }
                    }
                    matrix_sdk::SessionChange::UnknownToken(_) => ui.send(Ev::Status(
                        t("Error: this session has ended on the server. Log out and sign in again.").into(),
                    )),
                }
            }
        }));
    }
    // 保存してあるトークンが古いかもしれないので、偽パスフレーズ用の情報を作り直す
    let _ = with_vault(vs, refresh_duress);
    // 暗号ストアの場所と鍵（古い to-device トークンを消すときに使う）
    let crypto = {
        let g = vs.lock().unwrap();
        g.as_ref()
            .and_then(|st| st.vault.secret(&st.u, &dir).ok())
            .map(|sec| CryptoStoreRef { path: account_store(&dir), key: Zeroizing::new(sec.store_key.clone()) })
    };
    let sync_mode = start(&client, ui, verify, &mut tasks, settings, crypto).await;
    tasks.push(tokio::spawn(watch_devices(client.clone(), ui.clone())));
    {
        let ui = ui.clone();
        let hs = client.homeserver().to_string();
        let strict = settings.strict_pq;
        tasks.push(tokio::spawn(async move {
            ui.send(Ev::Tls(net::probe(&hs, strict).await.map_err(|e| e.to_string())));
        }));
    }
    send_security(ui, vs).await;
    {
        let ui = ui.clone();
        let c = client.clone();
        tasks.push(tokio::spawn(async move { send_recovery(&c, &ui).await }));
    }
    {
        let ui = ui.clone();
        let c = client.clone();
        tasks.push(tokio::spawn(async move {
            let acc = c.account();
            let name = acc.get_display_name().await.ok().flatten();
            let avatar = small_image(acc.get_avatar(avatar_format()).await.ok().flatten());
            ui.send(Ev::OwnProfile { name, avatar });
        }));
    }
    // メディアのキャッシュは 150MB・30 日未使用で削除（既定は 400MB・60 日）
    {
        use matrix_sdk::media::MediaRetentionPolicy;
        let policy = MediaRetentionPolicy::new()
            .with_max_cache_size(Some(150 * 1024 * 1024))
            .with_last_access_expiry(Some(Duration::from_secs(30 * 24 * 3600)));
        let _ = client.media().set_media_retention_policy(policy).await;
    }
    Session { client, dir, tasks, sync_mode, ui: ui.clone() }
}

fn avatar_format() -> MediaFormat {
    MediaFormat::Thumbnail(MediaThumbnailSettings::new(UInt::from(96u32), UInt::from(96u32)))
}

/// 表示してよい大きさの画像だけを通す
fn small_image(b: Option<Vec<u8>>) -> Option<Arc<[u8]>> {
    let b = b.filter(|b| secure::preview_ok(b))?;
    // 縦横比が違うアイコンがつぶれないよう、中央を正方形に切り出して 96px にする
    let img = image::load_from_memory(&b).ok()?;
    let side = img.width().min(img.height());
    let x = (img.width() - side) / 2;
    let y = (img.height() - side) / 2;
    let sq = img.crop_imm(x, y, side, side).resize_exact(96, 96, image::imageops::FilterType::Triangle);
    let mut out = Vec::new();
    sq.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(Arc::from(out))
}

/// SDK のエラーを、何をすればよいか分かる文に直す
fn error_text(e: &str) -> String {
    if e.contains("your device is not verified") {
        t("Can't send: this device is not verified yet. Click \"Verify this device\" and confirm on your other device.").into()
    } else if e.contains("unsigned device") || e.contains("UnsignedDevice") {
        t("Can't send: a verified user has a device they haven't verified. Check Alerts.").into()
    } else if e.contains("changed identity") || e.contains("ChangedIdentity") {
        t("Can't send: a verified user's identity changed. Check Alerts and accept or re-verify.").into()
    } else {
        i18n::tf("Error: {}", &[&e])
    }
}

async fn fetch_profile(
    c: &Client,
    room: &OwnedRoomId,
    user: &OwnedUserId,
) -> (Option<String>, Option<Arc<[u8]>>) {
    let Some(r) = c.get_room(room) else { return (None, None) };
    let member = match r.get_member_no_sync(user).await {
        Ok(Some(m)) => Some(m),
        _ => r.get_member(user).await.ok().flatten(),
    };
    let Some(m) = member else { return (None, None) };
    let name = m.display_name().map(str::to_owned);
    let avatar = small_image(m.avatar(avatar_format()).await.ok().flatten());
    (name, avatar)
}

async fn send_recovery(c: &Client, ui: &Ui) {
    use matrix_sdk::encryption::recovery::RecoveryState;
    let state = c.encryption().recovery().state();
    let backup_on_server = c.encryption().backups().fetch_exists_on_server().await.unwrap_or(false);
    let state_text = match state {
        RecoveryState::Enabled => t("Restored — this device has the backup key"),
        RecoveryState::Incomplete => t("Partly set up"),
        RecoveryState::Disabled => t("Not set up on this account"),
        RecoveryState::Unknown => t("Not restored on this device"),
    };
    ui.send(Ev::Recovery {
        enabled: state == RecoveryState::Enabled,
        state: state_text.into(),
        backup_on_server,
    });
}

/// 回復キーで秘密情報（クロス署名の鍵・バックアップの鍵）を取り出し、全ルームの鍵をダウンロードする
async fn restore_backup(c: &Client, ui: &Ui, key: &str) -> anyhow::Result<()> {
    ui.send(Ev::Status(t("Unlocking key backup…").into()));
    c.encryption()
        .recovery()
        .recover(key.trim())
        .await
        .map_err(|e| anyhow::anyhow!("{}", i18n::tf("{}. Check the recovery key or security phrase", &[&e])))?;
    // 秘密情報を取り込むと、この端末はクロス署名でも検証済みになる
    send_own_device(c, ui).await;

    let backups = c.encryption().backups();
    if !backups.are_enabled().await {
        ui.send(Ev::Status(
            t("Secrets restored, but there is no key backup on the server, so older messages can't be recovered.").into(),
        ));
        return Ok(());
    }
    let rooms: Vec<Room> = c.joined_rooms().into_iter().filter(|r| r.encryption_state().is_encrypted()).collect();
    let n = rooms.len();
    let mut failed = 0;
    for (i, r) in rooms.iter().enumerate() {
        ui.send(Ev::Status(i18n::tf("Downloading keys… room {}/{}", &[&(i + 1), &n])));
        if backups.download_room_keys_for_room(r.room_id()).await.is_err() {
            failed += 1;
        }
    }
    ui.send(Ev::KeysRestored);
    ui.send(Ev::Status(if failed == 0 {
        t("Key backup restored. Older messages are being decrypted.").into()
    } else {
        i18n::tf("Key backup restored ({} room(s) failed). Older messages are being decrypted.", &[&failed])
    }));
    Ok(())
}

/// 偽パスフレーズ用：保存しておいたトークンでサーバーからログアウトする
async fn logout_remote(info: LogoutInfo, settings: &Settings) {
    let Ok(http) = net::http_client(settings.strict_pq, GENERIC_NAME) else { return };
    let req = match &info.revoke {
        Some(r) => {
            // application/x-www-form-urlencoded の本文を Url の機能で作る
            let mut u = matrix_sdk::reqwest::Url::parse("http://localhost/").unwrap();
            u.query_pairs_mut()
                .append_pair("token", &r.refresh_token)
                .append_pair("token_type_hint", "refresh_token")
                .append_pair("client_id", &r.client_id);
            let body = u.query().unwrap_or_default().to_owned();
            http.post(&r.endpoint).header("Content-Type", "application/x-www-form-urlencoded").body(body)
        }
        None => http
            .post(format!("{}/_matrix/client/v3/logout", info.homeserver.trim_end_matches('/')))
            .bearer_auth(&info.access_token)
            .header("Content-Type", "application/json")
            .body("{}"),
    };
    let _ = tokio::time::timeout(Duration::from_secs(15), req.send()).await;
}

async fn send_devices(c: &Client, ui: &Ui) -> anyhow::Result<()> {
    let me = c.user_id().ok_or(anyhow::anyhow!("Unknown user_id"))?.to_owned();
    let own = c.device_id().map(|d| d.to_owned());
    let res = c.devices().await?;
    let crypto = c.encryption().get_user_devices(&me).await.ok();
    let mut rows: Vec<DeviceRow> = res
        .devices
        .into_iter()
        .map(|d| DeviceRow {
            verified: crypto.as_ref().and_then(|u| u.get(&d.device_id)).map(|x| x.is_cross_signed_by_owner()),
            key: crypto.as_ref().and_then(|u| u.get(&d.device_id)).and_then(|x| x.ed25519_key()).map(|k| k.to_base64()),
            current: own.as_ref() == Some(&d.device_id),
            name: d.display_name,
            last_seen: d.last_seen_ts.map(|t| u64::from(t.0)),
            ip: d.last_seen_ip,
            id: d.device_id,
        })
        .collect();
    rows.sort_by(|a, b| b.current.cmp(&a.current).then(b.last_seen.cmp(&a.last_seen)));
    ui.send(Ev::Devices(rows));
    Ok(())
}

/// まだ一度も作られていないアカウントにだけ、クロス署名の鍵を作る。
/// 鍵が無いと暗号化メッセージを送れない。すでにある鍵は決して置き換えない
async fn setup_identity(c: &Client, ui: &Ui, password: Option<Zeroizing<String>>) -> anyhow::Result<()> {
    use matrix_sdk::ruma::api::client::uiaa;
    let me = c.user_id().ok_or(anyhow::anyhow!("Unknown user_id"))?.to_owned();
    let enc = c.encryption();
    if enc.request_user_identity(&me).await?.is_some() {
        return Ok(());
    }
    if let Err(e) = enc.bootstrap_cross_signing(None).await {
        let Some(info) = e.as_uiaa_response() else { return Err(e.into()) };
        let Some(pw) = password else {
            ui.send(Ev::IdentityNeedsPassword);
            return Ok(());
        };
        let mut auth = uiaa::Password::new(
            uiaa::UserIdentifier::Matrix(uiaa::MatrixUserIdentifier::new(me.to_string())),
            pw.to_string(),
        );
        auth.session = info.session.clone();
        if let Err(e) = enc.bootstrap_cross_signing(Some(uiaa::AuthData::Password(auth))).await {
            if e.as_uiaa_response().is_some() {
                ui.send(Ev::IdentityNeedsPassword);
                anyhow::bail!(t("wrong password"));
            }
            return Err(e.into());
        }
    }
    send_own_device(c, ui).await;
    Ok(())
}

async fn delete_device(
    c: &Client,
    ui: &Ui,
    device: OwnedDeviceId,
    password: Option<Zeroizing<String>>,
) -> anyhow::Result<()> {
    use matrix_sdk::ruma::api::client::uiaa;
    if c.device_id() == Some(&*device) {
        anyhow::bail!(t("This is the device you are using. Use Log out instead."));
    }
    let ids = vec![device.clone()];
    let err = match c.delete_devices(&ids, None).await {
        Ok(_) => {
            ui.send(Ev::Status(i18n::tf("Removed device {}", &[&device])));
            return Ok(());
        }
        Err(e) => e,
    };
    let info = err.as_uiaa_response();
    let password_ok = info.is_some_and(|i| {
        i.flows.iter().any(|f| f.stages.len() == 1 && f.stages[0] == uiaa::AuthType::Password)
    });
    if !password_ok {
        // OAuth（MAS）を使うサーバーは、アカウントのページでしか端末を消せない
        let url = c.oauth().server_metadata().await.ok().and_then(|m| m.account_management_uri);
        return match url {
            Some(u) if u.scheme() == "https" => {
                secure::open_url(u.as_str())?;
                ui.send(Ev::Status(
                    t("Your server only allows removing devices on its account page. It was opened in your browser.").into(),
                ));
                Ok(())
            }
            _ => Err(anyhow::anyhow!("{}", i18n::tf("could not remove the device: {}", &[&err]))),
        };
    }
    let Some(pw) = password else {
        ui.send(Ev::DeviceNeedsPassword(device));
        return Ok(());
    };
    let me = c.user_id().ok_or(anyhow::anyhow!("Unknown user_id"))?.to_string();
    let mut auth = uiaa::Password::new(
        uiaa::UserIdentifier::Matrix(uiaa::MatrixUserIdentifier::new(me)),
        pw.to_string(),
    );
    auth.session = info.and_then(|i| i.session.clone());
    match c.delete_devices(&ids, Some(uiaa::AuthData::Password(auth))).await {
        Ok(_) => {
            ui.send(Ev::Status(i18n::tf("Removed device {}", &[&device])));
            Ok(())
        }
        Err(e) if e.as_uiaa_response().is_some() => {
            ui.send(Ev::DeviceNeedsPassword(device));
            Err(anyhow::anyhow!(t("wrong password")))
        }
        Err(e) => Err(e.into()),
    }
}

/// 端末と身元の変化を監視して通知する
async fn watch_devices(c: Client, ui: Ui) {
    let enc = c.encryption();
    let (Ok(devs), Ok(ids)) = (enc.devices_stream().await, enc.user_identities_stream().await) else {
        return;
    };
    let mut devs = std::pin::pin!(devs);
    let mut ids = std::pin::pin!(ids);
    let me = c.user_id().map(|u| u.to_owned());
    let my_dev = c.device_id().map(|d| d.to_owned());
    loop {
        tokio::select! {
            Some(u) = devs.next() => {
                for (user, new) in u.new {
                    // そのユーザーの端末を初めて取得しただけなら通知しない
                    let total = enc.get_user_devices(&user).await.map(|d| d.devices().count()).unwrap_or(0);
                    if total <= new.len() {
                        continue;
                    }
                    let own = me.as_ref() == Some(&user);
                    for (id, d) in new {
                        if own && my_dev.as_ref() == Some(&id) {
                            continue;
                        }
                        let name = d.display_name().unwrap_or("unnamed").to_owned();
                        let text = if own {
                            i18n::tf("A new device signed in to YOUR account: \"{}\" ({}). If this was not you, change your password and block it now.", &[&name, &id])
                        } else {
                            i18n::tf("{} has a new device: \"{}\" ({})", &[&user, &name, &id])
                        };
                        ui.send(Ev::Alert(Alert {
                            kind: AlertKind::NewDevice,
                            user: user.clone(),
                            device: Some(id),
                            text,
                            own,
                            severe: own,
                        }));
                    }
                }
            }
            Some(u) = ids.next() => {
                for (user, id) in u.changed {
                    let own = me.as_ref() == Some(&user);
                    let severe = id.has_verification_violation() || own;
                    let text = if id.has_verification_violation() {
                        i18n::tf("{} was verified, but their identity has changed. Their account may be compromised; verify them again.", &[&user])
                    } else if own {
                        t("Your own cryptographic identity was reset. If you did not do this, your account may be compromised.").into()
                    } else {
                        i18n::tf("{} reset their encryption identity", &[&user])
                    };
                    ui.send(Ev::Alert(Alert { kind: AlertKind::IdentityChanged, user, device: None, text, own, severe }));
                }
            }
            else => break,
        }
    }
}

async fn build_client(
    hs: &str,
    store: &std::path::Path,
    passphrase: Option<&str>,
    settings: &Settings,
) -> anyhow::Result<Client> {
    let ua = if settings.low_metadata { GENERIC_NAME.to_owned() } else { format!("{APP_NAME}/{}", env!("CARGO_PKG_VERSION")) };
    let c = Client::builder()
        .homeserver_url(hs)
        // TLS は PQ ハイブリッド鍵交換（X25519MLKEM768）を優先
        .http_client(net::http_client(settings.strict_pq, &ua)?)
        // ストア（暗号鍵・メッセージ・メディアキャッシュ）をパスフレーズで暗号化する
        .sqlite_store(store, passphrase)
        // 部屋の鍵は「持ち主が署名した端末」にだけ配る（署名のない不審な端末には渡さない）
        .with_room_key_recipient_strategy(CollectStrategy::IdentityBasedStrategy)
        // 受信側も同じ基準：持ち主が署名していない端末からのメッセージは表示しない（MSC4153）
        .with_decryption_settings(matrix_sdk_crypto::DecryptionSettings {
            sender_device_trust_requirement: matrix_sdk_crypto::TrustRequirement::CrossSignedOrLegacy,
        })
        // 復号できない鍵があればバックアップから取ってくる（バックアップを復元済みのとき）
        .with_encryption_settings(matrix_sdk::encryption::EncryptionSettings {
            auto_enable_cross_signing: false,
            backup_download_strategy: matrix_sdk::encryption::BackupDownloadStrategy::AfterDecryptionFailure,
            auto_enable_backups: false,
        })
        .build()
        .await?;
    // メディアのキャッシュは小さめに：全体 100MB、1 ファイル 10MB まで、14 日使わなければ消す
    let policy = matrix_sdk::media::MediaRetentionPolicy::default()
        .with_max_cache_size(Some(100 << 20))
        .with_max_file_size(Some(10 << 20))
        .with_last_access_expiry(Some(Duration::from_secs(14 * 24 * 3600)));
    let _ = c.media().set_media_retention_policy(policy).await;
    Ok(c)
}

fn load_account() -> anyhow::Result<Option<Account>> {
    match std::fs::read_to_string(account_file()) {
        Ok(data) => Ok(Some(serde_json::from_str(&data)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// 起動時の処理。開けたら (Client, アカウントの dir) を返し、できなければ UI に次の画面を指示する
async fn startup(ui: &Ui, _settings: &Settings, vs: &SharedVault) -> anyhow::Result<bool> {
    cleanup_media();
    migrate_legacy(ui).await;

    if let Some(vault) = load_vault()? {
        if vault.accounts.is_empty() {
            ui.send(Ev::NeedLogin { keyring: keyring_available().await });
            return Ok(false);
        }
        return match vault.key_source {
            KeySource::Keyring => {
                let pass = keyring_pass().await?;
                let mut vault = vault;
                let u = vault.unlock(&pass)?;
                upgrade_vault(&mut vault, &u, &pass, ui);
                *vs.lock().unwrap() = Some(VaultState { vault, u });
                Ok(true)
            }
            _ => {
                ui.send(Ev::NeedUnlock { user_id: active_user(&vault) });
                Ok(false)
            }
        };
    }
    let Some(acc) = load_account()? else {
        ui.send(Ev::NeedLogin { keyring: keyring_available().await });
        return Ok(false);
    };
    match acc.key_source {
        KeySource::Keyring => {
            let pass = keyring_pass().await?;
            *vs.lock().unwrap() = Some(migrate_account(&acc, &pass)?);
            Ok(true)
        }
        KeySource::UserPassphrase | KeySource::Wrapped => {
            ui.send(Ev::NeedUnlock { user_id: acc.user_id.clone() });
            Ok(false)
        }
    }
}

async fn keyring_pass() -> anyhow::Result<Zeroizing<String>> {
    tokio::task::spawn_blocking(secure::keyring_get).await?.map_err(|e| {
        anyhow::anyhow!("{}", i18n::tf("could not read the key from the system keyring ({}). Unlock your keyring and restart, or log in again", &[&e]))
    })
}

/// OAuth 2.0 の動的クライアント登録に使う、このアプリの情報
fn client_registration(
    redirect: &matrix_sdk::reqwest::Url,
    low_metadata: bool,
) -> anyhow::Result<matrix_sdk::authentication::oauth::ClientRegistrationData> {
    use matrix_sdk::authentication::oauth::registration::{ApplicationType, ClientMetadata, Localized, OAuthGrantType};
    let uri = std::env::var("GINZO_CLIENT_URI").unwrap_or_else(|_| CLIENT_URI.to_owned());
    let mut m = ClientMetadata::new(
        ApplicationType::Native,
        vec![OAuthGrantType::AuthorizationCode { redirect_uris: vec![redirect.clone()] }],
        Localized::new(matrix_sdk::reqwest::Url::parse(&uri)?, []),
    );
    let name = if low_metadata { GENERIC_NAME } else { APP_NAME };
    m.client_name = Some(Localized::new(name.to_owned(), []));
    Ok(matrix_sdk::authentication::oauth::ClientRegistrationData::new(Raw::new(&m)?))
}

/// 旧バージョン（平文の session.json と暗号化なしストア）からの移行。
/// 暗号化なしのストアは後から暗号化できないので、サーバー側でログアウトしてから消す
async fn migrate_legacy(ui: &Ui) {
    let Ok(data) = std::fs::read_to_string(legacy_session_file()) else { return };
    #[derive(serde::Deserialize)]
    struct Legacy {
        homeserver: String,
        session: MatrixSession,
    }
    if let Ok(old) = serde_json::from_str::<Legacy>(&data) {
        if let Ok(c) = build_client(&old.homeserver, &store_dir(), None, &Settings::default()).await {
            if c.restore_session(old.session).await.is_ok() {
                let _ = c.logout().await;
            }
        }
    }
    wipe_local_data();
    ui.send(Ev::Status(
        t("Local storage is now encrypted. Please log in again and re-verify this device.").into(),
    ));
}

/// ログイン後の共通処理：ハンドラ登録・初回同期・継続同期
async fn start(
    c: &Client,
    ui: &Ui,
    verify: &VerifyState,
    tasks: &mut Vec<tokio::task::JoinHandle<()>>,
    app_settings: &Settings,
    crypto: Option<CryptoStoreRef>,
) -> String {
    // 低メタデータモードでは在席状態を常に offline にする
    let low = app_settings.low_metadata;
    let base = move || {
        use matrix_sdk::ruma::api::client::{filter::FilterDefinition, sync::sync_events};
        // メンバー一覧は必要になったときだけ取得し、各ルームの最新は 20 件だけもらう
        let mut f = FilterDefinition::with_lazy_loading();
        f.room.timeline.limit = Some(UInt::from(20u32));
        let s = SyncSettings::default().filter(sync_events::v3::Filter::FilterDefinition(f));
        if low { s.set_presence(PresenceState::Offline) } else { s }
    };
    ui.send(Ev::LoggedIn {
        user_id: c.user_id().map(|u| u.to_string()).unwrap_or_default(),
    });
    ui.send(Ev::ReadMarkers(load_markers(c).await));
    // これより前のメッセージ（起動時の同期で届く分）は通知しない
    let since = now_ms().saturating_sub(5000);

    // メッセージ受信（ルーム内の検証リクエストもここに来る）
    {
        let ui = ui.clone();
        let verify = verify.clone();
        c.add_event_handler(
            move |ev: OriginalSyncRoomMessageEvent,
                  room: Room,
                  client: Client,
                  enc: Option<EncryptionInfo>| {
                let ui = ui.clone();
                let verify = verify.clone();
                async move {
                    if let MessageType::VerificationRequest(_) = &ev.content.msgtype {
                        if let Some(req) = client
                            .encryption()
                            .get_verification_request(&ev.sender, &ev.event_id)
                            .await
                        {
                            incoming_request(req, ui.clone(), verify).await;
                        }
                    }
                    let msg = msg_of(
                        ev.event_id.clone(),
                        ev.sender.clone(),
                        u64::from(ev.origin_server_ts.0),
                        &ev.content,
                        trust_of(enc.as_ref()),
                    );
                    if !matches!(ev.content.msgtype, MessageType::VerificationRequest(_)) {
                        notify_message(&client, &room, &ui, since, &msg).await;
                    }
                    ui.send(Ev::Message { room: room.room_id().to_owned(), msg });
                }
            },
        );
    }

    // リアクション（ショートコードは型に無いので生の JSON から読む）
    {
        let ui = ui.clone();
        c.add_event_handler(
            move |ev: matrix_sdk::ruma::events::reaction::OriginalSyncReactionEvent,
                  room: Room,
                  raw: matrix_sdk::event_handler::RawEvent| {
                let ui = ui.clone();
                async move {
                    let mut m = Msg::new(
                        ev.event_id.clone(),
                        ev.sender.clone(),
                        u64::from(ev.origin_server_ts.0),
                        String::new(),
                        Trust::Plain,
                    );
                    m.reaction = Some((
                        ev.content.relates_to.event_id.clone(),
                        ev.content.relates_to.key.clone(),
                        reaction_shortcode(raw.get()),
                    ));
                    ui.send(Ev::Message { room: room.room_id().to_owned(), msg: m });
                }
            },
        );
    }

    // ステッカー
    {
        let ui = ui.clone();
        c.add_event_handler(
            move |ev: matrix_sdk::ruma::events::sticker::OriginalSyncStickerEvent,
                  room: Room,
                  client: Client,
                  enc: Option<EncryptionInfo>| {
                let ui = ui.clone();
                async move {
                    let m = sticker_msg(
                        ev.event_id.clone(),
                        ev.sender.clone(),
                        u64::from(ev.origin_server_ts.0),
                        &ev.content,
                        trust_of(enc.as_ref()),
                    );
                    notify_message(&client, &room, &ui, since, &m).await;
                    ui.send(Ev::Message { room: room.room_id().to_owned(), msg: m });
                }
            },
        );
    }

    // 復号できなかった新着
    {
        let ui = ui.clone();
        c.add_event_handler(
            move |ev: matrix_sdk::ruma::events::room::encrypted::OriginalSyncRoomEncryptedEvent, room: Room, client: Client| {
                let ui = ui.clone();
                async move {
                    let m = Msg::new(
                        ev.event_id.clone(),
                        ev.sender.clone(),
                        u64::from(ev.origin_server_ts.0),
                        UTD.into(),
                        Trust::Locked,
                    );
                    notify_message(&client, &room, &ui, since, &m).await;
                    ui.send(Ev::Message { room: room.room_id().to_owned(), msg: m });
                }
            },
        );
    }

    // メッセージの削除
    {
        let ui = ui.clone();
        c.add_event_handler(
            move |ev: matrix_sdk::ruma::events::room::redaction::OriginalSyncRoomRedactionEvent, room: Room| {
                let ui = ui.clone();
                async move {
                    if let Some(target) = ev.redacts.clone().or(ev.content.redacts.clone()) {
                        let mut m = Msg::new(
                            ev.event_id.clone(),
                            ev.sender.clone(),
                            u64::from(ev.origin_server_ts.0),
                            String::new(),
                            Trust::Plain,
                        );
                        m.redacts = Some(target);
                        ui.send(Ev::Message { room: room.room_id().to_owned(), msg: m });
                    }
                }
            },
        );
    }

    // 無視リストが変わった（他の端末で変えた場合も）
    {
        let ui = ui.clone();
        c.add_event_handler(
            move |_: matrix_sdk::ruma::events::ignored_user_list::IgnoredUserListEvent, client: Client| {
                let ui = ui.clone();
                async move { send_ignored(&client, &ui).await }
            },
        );
    }
    send_ignored(c, ui).await;

    // 投票・回答・締め切り
    {
        let ui = ui.clone();
        c.add_event_handler(
            move |ev: matrix_sdk::ruma::events::poll::unstable_start::OriginalSyncUnstablePollStartEvent,
                  room: Room,
                  client: Client,
                  enc: Option<EncryptionInfo>| {
                let ui = ui.clone();
                async move {
                    let m = poll_msg(
                        ev.event_id.clone(),
                        ev.sender.clone(),
                        u64::from(ev.origin_server_ts.0),
                        &ev.content,
                        trust_of(enc.as_ref()),
                    );
                    if m.edit_of.is_none() {
                        notify_message(&client, &room, &ui, since, &m).await;
                    }
                    ui.send(Ev::Message { room: room.room_id().to_owned(), msg: m });
                }
            },
        );
    }
    {
        let ui = ui.clone();
        c.add_event_handler(
            move |ev: matrix_sdk::ruma::events::poll::unstable_response::OriginalSyncUnstablePollResponseEvent,
                  room: Room| {
                let ui = ui.clone();
                async move {
                    let mut m = Msg::new(ev.event_id.clone(), ev.sender.clone(), u64::from(ev.origin_server_ts.0), String::new(), Trust::Plain);
                    m.vote = Some((ev.content.relates_to.event_id.clone(), ev.content.poll_response.answers.clone()));
                    ui.send(Ev::Message { room: room.room_id().to_owned(), msg: m });
                }
            },
        );
    }
    {
        let ui = ui.clone();
        c.add_event_handler(
            move |ev: matrix_sdk::ruma::events::poll::unstable_end::OriginalSyncUnstablePollEndEvent, room: Room| {
                let ui = ui.clone();
                async move {
                    let mut m = Msg::new(ev.event_id.clone(), ev.sender.clone(), u64::from(ev.origin_server_ts.0), String::new(), Trust::Plain);
                    m.ends_poll = Some(ev.content.relates_to.event_id.clone());
                    ui.send(Ev::Message { room: room.room_id().to_owned(), msg: m });
                }
            },
        );
    }

    // 安定版の投票（m.poll.*）
    {
        let ui = ui.clone();
        c.add_event_handler(
            move |ev: matrix_sdk::ruma::events::poll::start::OriginalSyncPollStartEvent,
                  room: Room,
                  client: Client,
                  enc: Option<EncryptionInfo>| {
                let ui = ui.clone();
                async move {
                    let m = stable_poll_msg(
                        ev.event_id.clone(),
                        ev.sender.clone(),
                        u64::from(ev.origin_server_ts.0),
                        &ev.content,
                        trust_of(enc.as_ref()),
                    );
                    if m.edit_of.is_none() {
                        notify_message(&client, &room, &ui, since, &m).await;
                    }
                    ui.send(Ev::Message { room: room.room_id().to_owned(), msg: m });
                }
            },
        );
    }
    {
        let ui = ui.clone();
        c.add_event_handler(
            move |ev: matrix_sdk::ruma::events::poll::response::OriginalSyncPollResponseEvent, room: Room| {
                let ui = ui.clone();
                async move {
                    let mut m = Msg::new(ev.event_id.clone(), ev.sender.clone(), u64::from(ev.origin_server_ts.0), String::new(), Trust::Plain);
                    m.vote = Some((ev.content.relates_to.event_id.clone(), ev.content.selections.to_vec()));
                    ui.send(Ev::Message { room: room.room_id().to_owned(), msg: m });
                }
            },
        );
    }
    {
        let ui = ui.clone();
        c.add_event_handler(
            move |ev: matrix_sdk::ruma::events::poll::end::OriginalSyncPollEndEvent, room: Room| {
                let ui = ui.clone();
                async move {
                    let mut m = Msg::new(ev.event_id.clone(), ev.sender.clone(), u64::from(ev.origin_server_ts.0), String::new(), Trust::Plain);
                    m.ends_poll = Some(ev.content.relates_to.event_id.clone());
                    ui.send(Ev::Message { room: room.room_id().to_owned(), msg: m });
                }
            },
        );
    }

    // to-device の検証リクエスト（自分の別端末からの検証は通常こちら）
    {
        let ui = ui.clone();
        let verify = verify.clone();
        c.add_event_handler(
            move |ev: ToDeviceKeyVerificationRequestEvent, client: Client| {
                let ui = ui.clone();
                let verify = verify.clone();
                async move {
                    if let Some(req) = client
                        .encryption()
                        .get_verification_request(&ev.sender, &ev.content.transaction_id)
                        .await
                    {
                        incoming_request(req, ui, verify).await;
                    }
                }
            },
        );
    }

    // 前回までに保存済みのルームはすぐ出す
    send_rooms(c, ui).await;
    ui.send(Ev::Status(t("Syncing…").into()));

    // 低メタデータモードでは在席状態を offline にできる従来の /sync を使う
    if !low {
        if let Some(v) = c.available_sliding_sync_versions().await.into_iter().next() {
            match sliding_sync(c, v).await {
                Ok(ss) => {
                    let mode = "Simplified Sliding Sync (MSC4186)".to_owned();
                    ui.send(Ev::SyncMode(mode.clone()));
                    let c2 = c.clone();
                    let ui2 = ui.clone();
                    tasks.push(tokio::spawn(async move {
                        let mut first = true;
                        let mut reset = false;
                        loop {
                            {
                                let stream = ss.sync();
                                futures_util::pin_mut!(stream);
                                while let Some(r) = stream.next().await {
                                    match r {
                                        Ok(_) => {
                                            send_rooms(&c2, &ui2).await;
                                            send_own_device(&c2, &ui2).await;
                                            if first {
                                                first = false;
                                                ui2.send(Ev::Status(t("Synced").into()));
                                            }
                                        }
                                        Err(e) => {
                                            // 従来の /sync が残した形式のトークンは Synapse の Sliding Sync に拒否される。
                                            // SDK の自動削除は matrix.org の今のエラー文と合わないので、ここで消してすぐつなぎ直す
                                            if e.to_string().contains("to_device.since")
                                                && let Some(cs) = &crypto
                                                && cs.reset_to_device_token().await.is_ok()
                                            {
                                                reset = true;
                                                break;
                                            }
                                            ui2.send(Ev::Status(format!("sync: {e}")));
                                            break;
                                        }
                                    }
                                }
                            }
                            if std::mem::take(&mut reset) {
                                continue;
                            }
                            // 切れたら少し待ってつなぎ直す
                            tokio::time::sleep(Duration::from_secs(5)).await;
                        }
                    }));
                    return mode;
                }
                Err(e) => ui.send(Ev::Status(i18n::tf("Sliding sync unavailable ({}); using classic sync", &[&e]))),
            }
        }
    }
    let mode = if low {
        "Classic /sync (low-metadata mode)".to_owned()
    } else {
        "Classic /sync (server has no sliding sync)".to_owned()
    };
    ui.send(Ev::SyncMode(mode.clone()));
    // 初回はサーバーに新着を待たせない（既定では最大 30 秒待つ）
    let token = match c.sync_once(base().timeout(Duration::ZERO)).await {
        Ok(r) => Some(r.next_batch),
        Err(e) => {
            ui.send(Ev::Status(format!("sync: {e}")));
            None
        }
    };
    send_rooms(c, ui).await;
    send_own_device(c, ui).await;
    ui.send(Ev::Status(t("Synced").into()));

    let c2 = c.clone();
    let ui2 = ui.clone();
    tasks.push(tokio::spawn(async move {
        let mut settings = base();
        if let Some(t) = token {
            settings = settings.token(t);
        }
        // ルームの増減を反映するため、毎回の同期後にルーム一覧を送る
        let res = c2
            .sync_with_callback(settings, |_| {
                let c = c2.clone();
                let ui = ui2.clone();
                async move {
                    send_rooms(&c, &ui).await;
                    send_own_device(&c, &ui).await;
                    matrix_sdk::LoopCtrl::Continue
                }
            })
            .await;
        if let Err(e) = res {
            ui2.send(Ev::Status(format!("sync: {e}")));
        }
    }));
    mode
}

/// アカウントの暗号ストア（SQLite）の場所と鍵
struct CryptoStoreRef {
    path: PathBuf,
    key: Zeroizing<String>,
}

impl CryptoStoreRef {
    /// 保存されている to-device の since トークンを消す（次の同期はトークンなしで始まり、届いていない分はサーバーがまとめて送る）
    async fn reset_to_device_token(&self) -> anyhow::Result<()> {
        use matrix_sdk_crypto::store::CryptoStore;
        let s = matrix_sdk::SqliteCryptoStore::open(&self.path, Some(self.key.as_str())).await?;
        s.delete_next_batch_token().await?;
        Ok(())
    }
}

/// Simplified Sliding Sync の設定：全ルームを 50 件ずつ、最新 20 件のメッセージと必要な状態だけもらう
async fn sliding_sync(c: &Client, version: matrix_sdk::sliding_sync::Version) -> anyhow::Result<matrix_sdk::sliding_sync::SlidingSync> {
    use matrix_sdk::ruma::events::StateEventType;
    use matrix_sdk::sliding_sync::{SlidingSyncList, SlidingSyncMode};
    let state = |t: StateEventType, k: &str| (t, k.to_owned());
    let list = SlidingSyncList::builder("all_rooms")
        .sync_mode(SlidingSyncMode::new_growing(50))
        .timeline_limit(20)
        .required_state(vec![
            state(StateEventType::RoomCreate, ""),
            state(StateEventType::RoomName, ""),
            state(StateEventType::RoomAvatar, ""),
            state(StateEventType::RoomCanonicalAlias, ""),
            state(StateEventType::RoomEncryption, ""),
            state(StateEventType::RoomPowerLevels, ""),
            state(StateEventType::RoomJoinRules, ""),
            state(StateEventType::RoomPinnedEvents, ""),
            state(StateEventType::SpaceChild, "*"),
            state(StateEventType::SpaceParent, "*"),
            state(StateEventType::from(emoji::ROOM_EMOTES), "*"),
            state(StateEventType::RoomMember, "$LAZY"),
            state(StateEventType::RoomMember, "$ME"),
        ]);
    Ok(c.sliding_sync("ginzo")?
        .version(version)
        .with_all_extensions()
        .poll_timeout(Duration::from_secs(30))
        .network_timeout(Duration::from_secs(30))
        .add_list(list)
        .build()
        .await?)
}

async fn send_rooms(c: &Client, ui: &Ui) {
    let mut rooms = Vec::new();
    for r in c.joined_rooms() {
        let name = r
            .display_name()
            .await
            .map(|n| n.to_string())
            .unwrap_or_else(|_| r.room_id().to_string());
        let encrypted = r.encryption_state().is_encrypted();
        let is_space = r.is_space();
        let children = if is_space { space_children(&r).await } else { Vec::new() };
        let pinned = r.pinned_event_ids().unwrap_or_default();
        rooms.push(RoomEntry { id: r.room_id().to_owned(), name, encrypted, is_space, children, pinned });
    }
    rooms.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    ui.send(Ev::Rooms(rooms));

    let mut invites = Vec::new();
    for r in c.invited_rooms() {
        let name = r
            .display_name()
            .await
            .map(|n| n.to_string())
            .unwrap_or_else(|_| r.room_id().to_string());
        let (inviter, inviter_name) = match r.invite_details().await {
            Ok(d) => (Some(d.inviter_id), d.inviter.map(|m| m.name().to_owned())),
            Err(_) => (None, None),
        };
        let direct = r.is_direct().await.unwrap_or(false);
        invites.push(InviteEntry { id: r.room_id().to_owned(), name, inviter, inviter_name, is_space: r.is_space(), direct });
    }
    invites.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    ui.send(Ev::Invites(invites));
}

/// 無視しているユーザーの一覧を UI へ
async fn send_ignored(c: &Client, ui: &Ui) {
    use matrix_sdk::ruma::events::ignored_user_list::IgnoredUserListEventContent;
    let list = match c.account().account_data::<IgnoredUserListEventContent>().await {
        Ok(Some(raw)) => raw.deserialize().map(|c| c.ignored_users.into_keys().collect()).unwrap_or_default(),
        _ => Vec::new(),
    };
    ui.send(Ev::Ignored(list));
}

/// 転送する内容：返信・スレッドなどの関係を外した、元のメッセージの中身
fn forward_content(
    ev: &TimelineEvent,
    text: Option<String>,
) -> anyhow::Result<matrix_sdk::ruma::events::AnyMessageLikeEventContent> {
    use matrix_sdk::ruma::events::AnyMessageLikeEventContent as C;
    let Ok(AnySyncTimelineEvent::MessageLike(ev)) = ev.raw().deserialize() else {
        anyhow::bail!(t("This message can't be forwarded"));
    };
    Ok(match ev {
        AnySyncMessageLikeEvent::RoomMessage(SyncMessageLikeEvent::Original(m)) => {
            let msgtype = match (text, m.content.msgtype) {
                // 編集された文字のメッセージは、今の本文を送る
                (Some(t), MessageType::Text(_)) => MessageType::text_plain(t),
                (_, MessageType::VerificationRequest(_)) => anyhow::bail!(t("This message can't be forwarded")),
                (_, other) => other,
            };
            let mut c = RoomMessageEventContent::new(msgtype);
            c.mentions = Some(matrix_sdk::ruma::events::Mentions::new());
            C::RoomMessage(c)
        }
        AnySyncMessageLikeEvent::Sticker(SyncMessageLikeEvent::Original(st)) => C::Sticker(st.content),
        _ => anyhow::bail!(t("This message can't be forwarded")),
    })
}

/// スペースの m.space.child を読み、中のルームを返す（via が空のものは削除済み）
async fn space_children(r: &Room) -> Vec<OwnedRoomId> {
    #[derive(serde::Deserialize)]
    struct Child {
        state_key: String,
        #[serde(default)]
        content: ChildContent,
    }
    #[derive(serde::Deserialize, Default)]
    struct ChildContent {
        #[serde(default)]
        via: Vec<String>,
    }
    let Ok(evs) = r.get_state_events_static::<SpaceChildEventContent>().await else {
        return Vec::new();
    };
    evs.iter()
        .filter_map(|e| {
            let c: Child = match e {
                RawSyncOrStrippedState::Sync(raw) => raw.deserialize_as_unchecked().ok()?,
                RawSyncOrStrippedState::Stripped(raw) => raw.deserialize_as_unchecked().ok()?,
            };
            if c.content.via.is_empty() {
                return None;
            }
            OwnedRoomId::try_from(c.state_key).ok()
        })
        .collect()
}

async fn create_room(
    c: &Client,
    name: &str,
    topic: &str,
    public: bool,
    space: bool,
    encrypted: bool,
) -> anyhow::Result<Room> {
    use create_room::v3::{CreationContent, Request, RoomPreset};
    let mut req = Request::new();
    req.name = Some(name.to_owned());
    if !topic.trim().is_empty() {
        req.topic = Some(topic.trim().to_owned());
    }
    // public でも部屋一覧（ディレクトリ）には載せない。リンク／アドレスを知っていれば参加できる
    req.preset = Some(if public { RoomPreset::PublicChat } else { RoomPreset::PrivateChat });
    if space {
        let mut cc = CreationContent::new();
        cc.room_type = Some(RoomType::Space);
        req.creation_content = Some(Raw::new(&cc)?);
    }
    if encrypted {
        req.initial_state = vec![
            InitialStateEvent::with_empty_state_key(RoomEncryptionEventContent::with_recommended_defaults())
                .to_raw_any(),
        ];
    }
    Ok(c.create_room(req).await?)
}

/// スペースにルームを入れる（スペース側の m.space.child と、できればルーム側の m.space.parent）
async fn link_to_space(c: &Client, space: &matrix_sdk::ruma::RoomId, room: &matrix_sdk::ruma::RoomId) -> anyhow::Result<()> {
    let server = c.user_id().ok_or(anyhow::anyhow!("Unknown user_id"))?.server_name().to_owned();
    let sp = c.get_room(space).ok_or(anyhow::anyhow!(t("Unknown space")))?;
    sp.send_state_event_for_key(room, SpaceChildEventContent::new(vec![server.clone()])).await?;
    if let Some(child) = c.get_room(room) {
        let mut parent = SpaceParentEventContent::new(vec![server]);
        parent.canonical = true;
        // ルームの管理権限が無いと失敗するが、スペース側に入っていれば十分
        let _ = child.send_state_event_for_key(space, parent).await;
    }
    Ok(())
}

async fn send_own_device(c: &Client, ui: &Ui) {
    if let Ok(Some(d)) = c.encryption().get_own_device().await {
        ui.send(Ev::OwnDevice { verified: d.is_cross_signed_by_owner() });
    }
}

fn trust_of(enc: Option<&EncryptionInfo>) -> Trust {
    let Some(enc) = enc else { return Trust::Plain };
    match &enc.verification_state {
        VerificationState::Verified => Trust::Verified,
        VerificationState::Unverified(level) => match level {
            VerificationLevel::UnverifiedIdentity => Trust::Unverified,
            VerificationLevel::VerificationViolation => Trust::Insecure(
                t("The sender's identity changed since you verified them").into(),
            ),
            VerificationLevel::UnsignedDevice => Trust::Insecure(
                t("Sent from a device its owner has not verified").into(),
            ),
            VerificationLevel::None(matrix_sdk::deserialized_responses::DeviceLinkProblem::InsecureSource) => Trust::Restored,
            VerificationLevel::None(_) => {
                Trust::Insecure(t("Sent from an unknown or deleted device").into())
            }
            other => Trust::Insecure(format!("{other}")),
        },
    }
}

fn body_of(m: &MessageType) -> String {
    match m {
        MessageType::Text(t) => t.body.clone(),
        MessageType::Notice(t) => t.body.clone(),
        MessageType::Emote(t) => format!("* {}", t.body),
        // メディアはファイル名を UI 側で出すので、ここはキャプションだけ
        MessageType::Image(i) => i.caption().unwrap_or_default().to_owned(),
        MessageType::Video(v) => v.caption().unwrap_or_default().to_owned(),
        MessageType::Audio(a) => a.caption().unwrap_or_default().to_owned(),
        MessageType::File(f) => f.caption().unwrap_or_default().to_owned(),
        MessageType::VerificationRequest(_) => t("[Verification request]").into(),
        other => format!("[{}]", other.msgtype()),
    }
}

fn media_of(m: &MessageType) -> Option<Media> {
    let size = |s: Option<UInt>| s.map(u64::from);
    Some(match m {
        MessageType::Image(i) => Media {
            kind: MediaKind::Image,
            source: i.source.clone(),
            thumb: i.info.as_ref().and_then(|x| x.thumbnail_source.clone()),
            filename: i.filename().to_owned(),
            size: size(i.info.as_ref().and_then(|x| x.size)),
        },
        MessageType::Video(v) => Media {
            kind: MediaKind::Video,
            source: v.source.clone(),
            thumb: v.info.as_ref().and_then(|x| x.thumbnail_source.clone()),
            filename: v.filename().to_owned(),
            size: size(v.info.as_ref().and_then(|x| x.size)),
        },
        MessageType::Audio(a) => Media {
            kind: MediaKind::Audio,
            source: a.source.clone(),
            thumb: None,
            filename: a.filename().to_owned(),
            size: size(a.info.as_ref().and_then(|x| x.size)),
        },
        MessageType::File(f) => Media {
            kind: MediaKind::File,
            source: f.source.clone(),
            thumb: f.info.as_ref().and_then(|x| x.thumbnail_source.clone()),
            filename: f.filename().to_owned(),
            size: size(f.info.as_ref().and_then(|x| x.size)),
        },
        _ => return None,
    })
}

fn anonymous_name(path: &Path) -> String {
    let mime = mime_guess2::from_path(path).first_or_octet_stream();
    let stem = match mime.type_() {
        mime::IMAGE => "image",
        mime::VIDEO => "video",
        mime::AUDIO => "audio",
        _ => "file",
    };
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if ext.len() <= 5 && ext.chars().all(|c| c.is_ascii_alphanumeric()) => {
            format!("{stem}.{}", ext.to_ascii_lowercase())
        }
        _ => stem.to_owned(),
    }
}

/// 1 ファイルずつアップロードして送信する（暗号化ルームなら SDK が暗号化する）
async fn send_files(c: &Client, ui: &Ui, room: &OwnedRoomId, paths: Vec<PathBuf>, low_metadata: bool) {
    let Some(r) = c.get_room(room) else { return };
    for path in paths {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".into());
        if low_metadata {
            tokio::time::sleep(Duration::from_millis(secure::random_ms(500, 4000))).await;
        }
        // 低メタデータモードでは元のファイル名（撮影日時などを含みがち）を送らない
        let name = if low_metadata { anonymous_name(&path) } else { name };
        if let Err(e) = send_one(&r, ui, &path, &name).await {
            ui.send(Ev::Status(i18n::tf("Failed to send {}: {}", &[&name, &e])));
        }
    }
}

async fn send_one(r: &Room, ui: &Ui, path: &Path, name: &str) -> anyhow::Result<()> {
    if tokio::fs::metadata(path).await?.is_dir() {
        anyhow::bail!(t("folders cannot be sent"));
    }
    let mut data = tokio::fs::read(path).await?;
    let mime = mime_guess2::from_path(path).first_or_octet_stream();
    let mut note = "";
    if mime.type_() == mime::IMAGE {
        // 位置情報などが漏れないよう、送る前に EXIF 等を取り除く
        match secure::strip_metadata(&data) {
            Ok(Stripped::Done(clean)) => data = clean,
            Ok(Stripped::Unsupported) => note = t(" (metadata NOT removed: unsupported format)"),
            Err(e) => anyhow::bail!("{}", i18n::tf("could not remove metadata: {}", &[&e])),
        }
    }
    let size = UInt::new(data.len() as u64);
    ui.send(Ev::Status(i18n::tf("Uploading {} ({})…", &[&name, &human_size(data.len() as u64)])));

    let info = match mime.type_() {
        mime::IMAGE => {
            let dims = image::ImageReader::new(std::io::Cursor::new(&data))
                .with_guessed_format()
                .ok()
                .and_then(|r| r.into_dimensions().ok());
            AttachmentInfo::Image(BaseImageInfo {
                width: dims.and_then(|d| UInt::new(d.0.into())),
                height: dims.and_then(|d| UInt::new(d.1.into())),
                size,
                ..Default::default()
            })
        }
        mime::VIDEO => AttachmentInfo::Video(BaseVideoInfo { size, ..Default::default() }),
        _ => AttachmentInfo::File(BaseFileInfo { size }),
    };
    r.send_attachment(name, &mime, data, AttachmentConfig::new().info(info)).await?;
    ui.send(Ev::Status(i18n::tf("Sent {}{}", &[&name, &note])));
    Ok(())
}

/// 貼り付けた画像を送る（クリップボードの画像は UI 側で PNG にしたもので、メタデータは無い）
async fn send_png(r: &Room, ui: &Ui, png: Vec<u8>) -> anyhow::Result<()> {
    let name = "image.png";
    let dims = image::ImageReader::new(std::io::Cursor::new(&png))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok());
    ui.send(Ev::Status(i18n::tf("Uploading {} ({})…", &[&name, &human_size(png.len() as u64)])));
    let info = AttachmentInfo::Image(BaseImageInfo {
        width: dims.and_then(|d| UInt::new(d.0.into())),
        height: dims.and_then(|d| UInt::new(d.1.into())),
        size: UInt::new(png.len() as u64),
        ..Default::default()
    });
    r.send_attachment(name, &mime::IMAGE_PNG, png, AttachmentConfig::new().info(info)).await?;
    ui.send(Ev::Status(i18n::tf("Sent {}{}", &[&name, &""])));
    Ok(())
}

/// タイムラインに出す小さい画像を取る。送信側サムネイル > サーバー生成サムネイル > 原寸
async fn fetch_preview(c: &Client, m: &Media) -> Option<Vec<u8>> {
    let b = fetch_preview_raw(c, m).await.filter(|b| secure::preview_ok(b))?;
    tokio::task::spawn_blocking(move || shrink_preview(b)).await.ok().flatten()
}

/// 大きな画像はプレビュー用に縮める（表示は最大 380×300。高 DPI 用に余裕を持たせる）。
/// 4000×3000 の写真なら展開後 48MB → 約 3MB になる
fn shrink_preview(b: Vec<u8>) -> Option<Vec<u8>> {
    shrink_to(b, 900)
}

fn shrink_to(b: Vec<u8>, max: u32) -> Option<Vec<u8>> {
    let r = image::ImageReader::new(std::io::Cursor::new(&b)).with_guessed_format().ok()?;
    let (w, h) = r.into_dimensions().ok()?;
    if w <= max && h <= max {
        return Some(b);
    }
    let img = image::load_from_memory(&b).ok()?.thumbnail(max, max);
    let mut out = Vec::new();
    let cur = &mut std::io::Cursor::new(&mut out);
    if img.color().has_alpha() {
        img.write_to(cur, image::ImageFormat::Png).ok()?;
    } else {
        image::codecs::jpeg::JpegEncoder::new_with_quality(cur, 85).encode_image(&img.to_rgb8()).ok()?;
    }
    Some(out)
}

async fn fetch_preview_raw(c: &Client, m: &Media) -> Option<Vec<u8>> {
    let media = c.media();
    if let Some(t) = &m.thumb {
        let req = MediaRequestParameters { source: t.clone(), format: MediaFormat::File };
        if let Ok(b) = media.get_media_content(&req, true).await {
            return Some(b);
        }
    }
    if m.kind != MediaKind::Image {
        return None;
    }
    // 暗号化されていない画像ならサーバーにサムネイルを作ってもらう
    if let MediaSource::Plain(_) = &m.source {
        let req = MediaRequestParameters {
            source: m.source.clone(),
            format: MediaFormat::Thumbnail(MediaThumbnailSettings::new(
                UInt::from(800u32),
                UInt::from(600u32),
            )),
        };
        if let Ok(b) = media.get_media_content(&req, true).await {
            return Some(b);
        }
    }
    let req = MediaRequestParameters { source: m.source.clone(), format: MediaFormat::File };
    media.get_media_content(&req, true).await.ok()
}

async fn download(c: &Client, ui: &Ui, m: &Media) -> anyhow::Result<Vec<u8>> {
    ui.send(Ev::Status(i18n::tf("Downloading {}…", &[&m.filename])));
    let req = MediaRequestParameters { source: m.source.clone(), format: MediaFormat::File };
    // 原寸はキャッシュに残さない（ディスクを使い続けないように）
    Ok(c.media().get_media_content(&req, false).await?)
}

async fn open_media(c: &Client, ui: &Ui, m: &Media) -> anyhow::Result<()> {
    let data = download(c, ui, m).await?;
    // ファイル名ではなく中身で種別を判定し、画像・動画・音声以外は開かない
    let Some(ext) = secure::openable_extension(&data) else {
        anyhow::bail!("{}", i18n::tf("{} is not an image, video or audio file, so it was not opened. Use Save… if you trust it", &[&m.filename]));
    };
    // 同名ファイルの衝突を避けるため、メディアの URI ごとにディレクトリを分ける
    let key: String = match &m.source {
        MediaSource::Plain(u) => u.to_string(),
        MediaSource::Encrypted(f) => f.url.to_string(),
    }
    .chars()
    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
    .collect();
    let dir = media_dir().join(key);
    secure::private_dir(&dir)?;
    let stem = Path::new(&secure::safe_name(&m.filename))
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let path = dir.join(format!("{stem}.{ext}"));
    secure::private_write(&path, &data)?;
    crate::sandbox::open_file(&path)?;
    ui.send(Ev::Status(i18n::tf("Opened {}", &[&m.filename])));
    Ok(())
}

async fn save_media(c: &Client, ui: &Ui, m: &Media) -> anyhow::Result<()> {
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_title(t("Save file"))
        .set_file_name(secure::safe_name(&m.filename))
        .save_file()
        .await
    else {
        return Ok(());
    };
    crate::sandbox::check_save_path(file.path())?;
    let data = download(c, ui, m).await?;
    tokio::fs::write(file.path(), data).await?;
    ui.send(Ev::Status(i18n::tf("Saved to {}", &[&file.path().display()])));
    Ok(())
}

pub fn human_size(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1} GB", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.1} MB", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.0} KB", n as f64 / 1024.0),
        n => format!("{n} B"),
    }
}

fn timeline_to_msg(ev: &TimelineEvent) -> Option<Msg> {
    use matrix_sdk::ruma::events::room::redaction::SyncRoomRedactionEvent;
    let trust = trust_of(ev.encryption_info().map(|a| a.as_ref()));
    let untrusted = matches!(
        &ev.kind,
        matrix_sdk::deserialized_responses::TimelineEventKind::UnableToDecrypt { utd_info, .. }
            if matches!(utd_info.reason, matrix_sdk::deserialized_responses::UnableToDecryptReason::SenderIdentityNotTrusted(_))
    );
    let raw_json = ev.raw().json();
    let ev = ev.raw().deserialize().ok()?;
    let event_id = ev.event_id().to_owned();
    let sender_id = ev.sender().to_owned();
    let ts = u64::from(ev.origin_server_ts().0);
    Some(match ev {
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(
            SyncMessageLikeEvent::Original(m),
        )) => msg_of(event_id, sender_id, ts, &m.content, trust),
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(
            SyncMessageLikeEvent::Redacted(_),
        )) => {
            let mut m = Msg::new(event_id, sender_id, ts, String::new(), trust);
            m.deleted = true;
            m
        }
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomRedaction(
            SyncRoomRedactionEvent::Original(r),
        )) => {
            let mut m = Msg::new(event_id, sender_id, ts, String::new(), trust);
            m.redacts = Some(r.redacts.clone().or(r.content.redacts.clone())?);
            m
        }
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::Reaction(SyncMessageLikeEvent::Original(r))) => {
            let mut m = Msg::new(event_id, sender_id, ts, String::new(), trust);
            m.reaction = Some((
                r.content.relates_to.event_id.clone(),
                r.content.relates_to.key.clone(),
                reaction_shortcode(raw_json.get()),
            ));
            m
        }
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::Sticker(SyncMessageLikeEvent::Original(st))) => {
            sticker_msg(event_id, sender_id, ts, &st.content, trust)
        }
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::UnstablePollStart(SyncMessageLikeEvent::Original(p))) => {
            poll_msg(event_id, sender_id, ts, &p.content, trust)
        }
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::UnstablePollResponse(SyncMessageLikeEvent::Original(p))) => {
            let mut m = Msg::new(event_id, sender_id, ts, String::new(), trust);
            m.vote = Some((p.content.relates_to.event_id.clone(), p.content.poll_response.answers.clone()));
            m
        }
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::UnstablePollEnd(SyncMessageLikeEvent::Original(p))) => {
            let mut m = Msg::new(event_id, sender_id, ts, String::new(), trust);
            m.ends_poll = Some(p.content.relates_to.event_id.clone());
            m
        }
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::PollStart(SyncMessageLikeEvent::Original(p))) => {
            stable_poll_msg(event_id, sender_id, ts, &p.content, trust)
        }
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::PollResponse(SyncMessageLikeEvent::Original(p))) => {
            let mut m = Msg::new(event_id, sender_id, ts, String::new(), trust);
            m.vote = Some((p.content.relates_to.event_id.clone(), p.content.selections.to_vec()));
            m
        }
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::PollEnd(SyncMessageLikeEvent::Original(p))) => {
            let mut m = Msg::new(event_id, sender_id, ts, String::new(), trust);
            m.ends_poll = Some(p.content.relates_to.event_id.clone());
            m
        }
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomEncrypted(_)) => {
            Msg::new(event_id, sender_id, ts, if untrusted { UTD_UNTRUSTED } else { UTD }.into(), Trust::Locked)
        }
        _ => return None,
    })
}

/// m.room.message を Msg にする（返信・編集の関係も読む）
fn msg_of(
    event_id: OwnedEventId,
    sender_id: OwnedUserId,
    ts: u64,
    content: &RoomMessageEventContent,
    trust: Trust,
) -> Msg {
    use matrix_sdk::ruma::events::room::message::Relation;
    let mut m = Msg::new(event_id, sender_id, ts, body_of(&content.msgtype), trust);
    m.media = media_of(&content.msgtype);
    m.emotes = emotes_of(&content.msgtype);
    m.rich = rich_of(&content.msgtype);
    match &content.relates_to {
        Some(Relation::Reply(r)) => m.reply_to = Some(r.in_reply_to.event_id.clone()),
        Some(Relation::Thread(t)) => {
            m.reply_to = t.in_reply_to.as_ref().map(|r| r.event_id.clone());
        }
        Some(Relation::Replacement(r)) => {
            m.edit_of = Some(r.event_id.clone());
            m.body = body_of(&r.new_content.msgtype);
            m.emotes = emotes_of(&r.new_content.msgtype);
            m.rich = rich_of(&r.new_content.msgtype);
            m.media = None;
        }
        _ => {}
    }
    if m.reply_to.is_some() {
        m.body = strip_reply_fallback(&m.body);
    }
    m
}

/// 投票の開始（編集なら edit_of を立てて、新しい内容を入れる）
fn poll_msg(
    event_id: OwnedEventId,
    sender_id: OwnedUserId,
    ts: u64,
    content: &matrix_sdk::ruma::events::poll::unstable_start::UnstablePollStartEventContent,
    trust: Trust,
) -> Msg {
    use matrix_sdk::ruma::events::poll::{start::PollKind, unstable_start::UnstablePollStartEventContent as C};
    let block = content.poll_start();
    let mut m = Msg::new(event_id, sender_id, ts, block.question.text.clone(), trust);
    if let C::Replacement(r) = content {
        m.edit_of = Some(r.relates_to.event_id.clone());
    }
    m.poll = Some(Box::new(Poll {
        question: block.question.text.clone(),
        answers: block.answers.iter().map(|a| (a.id.clone(), a.text.clone())).collect(),
        max: usize::try_from(u64::from(block.max_selections)).unwrap_or(1).max(1),
        disclosed: block.kind != PollKind::Undisclosed,
        votes: Default::default(),
        ended: None,
        stable: false,
    }));
    m
}

/// 安定版の投票（m.poll.start）
fn stable_poll_msg(
    event_id: OwnedEventId,
    sender_id: OwnedUserId,
    ts: u64,
    content: &matrix_sdk::ruma::events::poll::start::PollStartEventContent,
    trust: Trust,
) -> Msg {
    use matrix_sdk::ruma::events::{poll::start::PollKind, room::message::Relation};
    let block = &content.poll;
    let question = block.question.text.find_plain().unwrap_or_default().to_owned();
    let mut m = Msg::new(event_id, sender_id, ts, question.clone(), trust);
    if let Some(Relation::Replacement(r)) = &content.relates_to {
        m.edit_of = Some(r.event_id.clone());
    }
    m.poll = Some(Box::new(Poll {
        question,
        answers: block.answers.iter().map(|a| (a.id.clone(), a.text.find_plain().unwrap_or_default().to_owned())).collect(),
        max: usize::try_from(u64::from(block.max_selections)).unwrap_or(1).max(1),
        disclosed: block.kind != PollKind::Undisclosed,
        votes: Default::default(),
        ended: None,
        stable: true,
    }));
    m
}

/// 本文の HTML を描画用に解釈する（書式が無ければ None）
fn rich_of(m: &MessageType) -> Option<Arc<Vec<crate::richtext::Block>>> {
    use matrix_sdk::ruma::events::room::message::MessageFormat;
    let f = match m {
        MessageType::Text(t) => t.formatted.as_ref(),
        MessageType::Notice(t) => t.formatted.as_ref(),
        _ => None,
    }?;
    if f.format != MessageFormat::Html {
        return None;
    }
    let blocks = crate::richtext::parse(&f.body)?;
    (!crate::richtext::is_plain(&blocks)).then(|| Arc::new(blocks))
}

/// 本文の HTML に入っているカスタム絵文字
fn emotes_of(m: &MessageType) -> Vec<(String, String)> {
    let f = match m {
        MessageType::Text(t) => t.formatted.as_ref(),
        MessageType::Notice(t) => t.formatted.as_ref(),
        MessageType::Emote(t) => t.formatted.as_ref(),
        _ => None,
    };
    f.map(|f| emoji::emotes_in_html(&f.body)).unwrap_or_default()
}

/// リアクションの生 JSON からショートコード（MSC4027）を読む
fn reaction_shortcode(raw: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(raw).ok()?;
    let sc = v.get("content")?.get(emoji::REACTION_SHORTCODE)?.as_str()?;
    Some(sc.trim_matches(':').to_owned()).filter(|s| !s.is_empty())
}

fn sticker_msg(
    event_id: OwnedEventId,
    sender_id: OwnedUserId,
    ts: u64,
    content: &matrix_sdk::ruma::events::sticker::StickerEventContent,
    trust: Trust,
) -> Msg {
    let mut m = Msg::new(event_id, sender_id, ts, String::new(), trust);
    m.sticker = true;
    m.media = Some(Media {
        kind: MediaKind::Image,
        source: content.source.clone().into(),
        thumb: content.info.thumbnail_source.clone(),
        filename: content.body.clone(),
        size: content.info.size.map(u64::from),
    });
    m
}

async fn fetch_user_pack(c: &Client) -> anyhow::Result<serde_json::Value> {
    let ty = matrix_sdk::ruma::events::GlobalAccountDataEventType::from(emoji::USER_EMOTES);
    Ok(match c.account().fetch_account_data(ty).await? {
        Some(raw) => serde_json::from_str(raw.json().get()).unwrap_or_default(),
        None => serde_json::Value::Null,
    })
}

async fn set_user_pack(c: &Client, v: &serde_json::Value) -> anyhow::Result<()> {
    let ty = matrix_sdk::ruma::events::GlobalAccountDataEventType::from(emoji::USER_EMOTES);
    c.account().set_account_data_raw(ty, Raw::new(v)?.cast_unchecked()).await?;
    Ok(())
}

/// ルームのパック（状態イベント）を (state_key, 内容) で
async fn room_packs(r: &Room) -> Vec<(String, serde_json::Value)> {
    use matrix_sdk::ruma::events::StateEventType;
    let mut out = Vec::new();
    for raw in r.get_state_events(StateEventType::from(emoji::ROOM_EMOTES)).await.unwrap_or_default() {
        let json = match &raw {
            matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState::Sync(s) => s.json().get(),
            matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState::Stripped(s) => s.json().get(),
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { continue };
        let key = v.get("state_key").and_then(|k| k.as_str()).unwrap_or_default().to_owned();
        if let Some(content) = v.get("content").filter(|c| c.get("images").is_some() || c.get("emoticons").is_some()) {
            out.push((key, content.clone()));
        }
    }
    out
}

/// 使える絵文字パック：自分のパック、全ルーム用に選んだパック、今のルームのパック
async fn load_packs(c: &Client, room: Option<&matrix_sdk::ruma::RoomId>) -> Vec<Pack> {
    let mut packs = Vec::new();
    // 自分のパックは編集直後でも新しいものを使うよう、サーバーから読む
    let user = match fetch_user_pack(c).await {
        Ok(v) => v,
        Err(_) => {
            let ty = matrix_sdk::ruma::events::GlobalAccountDataEventType::from(emoji::USER_EMOTES);
            c.account()
                .account_data_raw(ty)
                .await
                .ok()
                .flatten()
                .and_then(|r| serde_json::from_str(r.json().get()).ok())
                .unwrap_or_default()
        }
    };
    packs.push(emoji::parse_pack(&user, PackSource::User, i18n::t("My emoji")));
    let ty = matrix_sdk::ruma::events::GlobalAccountDataEventType::from(emoji::EMOTE_ROOMS);
    let global: serde_json::Value = match c.account().fetch_account_data(ty).await {
        Ok(Some(raw)) => serde_json::from_str(raw.json().get()).unwrap_or_default(),
        _ => serde_json::Value::Null,
    };
    let mut wanted: Vec<(OwnedRoomId, String, bool)> = Vec::new();
    if let Some(rooms) = global.get("rooms").and_then(|r| r.as_object()) {
        for (rid, keys) in rooms {
            let Ok(rid) = OwnedRoomId::try_from(rid.as_str()) else { continue };
            for k in keys.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default() {
                wanted.push((rid.clone(), k, true));
            }
        }
    }
    for (rid, _, _) in wanted.clone() {
        if Some(rid.as_ref()) == room {
            continue;
        }
        let Some(r) = c.get_room(&rid) else { continue };
        let name = r.name().unwrap_or_else(|| rid.to_string());
        for (key, content) in room_packs(&r).await {
            if wanted.iter().any(|(w, k, _)| w == &rid && k == &key) {
                let mut p = emoji::parse_pack(&content, PackSource::Room { room: rid.clone(), state_key: key }, &name);
                p.global = true;
                packs.push(p);
            }
        }
    }
    if let Some(r) = room.and_then(|id| c.get_room(id)) {
        let name = r.name().unwrap_or_else(|| r.room_id().to_string());
        for (key, content) in room_packs(&r).await {
            let global = wanted.iter().any(|(w, k, _)| w == r.room_id() && k == &key);
            let mut p =
                emoji::parse_pack(&content, PackSource::Room { room: r.room_id().to_owned(), state_key: key }, &name);
            p.global = global;
            packs.push(p);
        }
    }
    packs
}

/// 画像を選んで自分のパックに加える。選ばなかったら Ok(false)
async fn add_emote(c: &Client, ui: &Ui, shortcode: &str, usage: Option<&'static [&'static str]>) -> anyhow::Result<bool> {
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_title(t("Choose an image"))
        .add_filter("Images", &["png", "jpg", "jpeg", "gif", "webp"])
        .pick_file()
        .await
    else {
        return Ok(false);
    };
    if tokio::fs::metadata(file.path()).await?.len() > 5 << 20 {
        anyhow::bail!(t("Error: the image is too large (max 5 MB)"));
    }
    let data = tokio::fs::read(file.path()).await?;
    let ctype = match infer::get(&data).map(|t| t.mime_type()) {
        Some(m @ ("image/png" | "image/jpeg" | "image/gif" | "image/webp")) => m,
        _ => anyhow::bail!(t("Error: not a supported image (PNG, JPEG, GIF or WebP)")),
    };
    let existing = fetch_user_pack(c).await?;
    if emoji::parse_pack(&existing, PackSource::User, "").emotes.iter().any(|e| e.shortcode == shortcode) {
        anyhow::bail!(i18n::tf("Error: :{}: already exists", &[&shortcode]));
    }
    // 位置情報などのメタデータは除いてから上げる
    let data = match secure::strip_metadata(&data)? {
        Stripped::Done(d) => d,
        Stripped::Unsupported => data,
    };
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(&data))
        .with_guessed_format()?
        .into_dimensions()?;
    ui.send(Ev::Status(t("Uploading emoji…").into()));
    let size = data.len();
    let mime: mime::Mime = ctype.parse()?;
    let res = c.media().upload(&mime, data, None).await?;
    let info = serde_json::json!({ "w": w, "h": h, "size": size, "mimetype": mime.essence_str() });
    let v = emoji::pack_with(existing, shortcode, res.content_uri.as_str(), info, usage)
        .map_err(|_| anyhow::anyhow!("{}", i18n::tf("Error: :{}: already exists", &[&shortcode])))?;
    set_user_pack(c, &v).await?;
    Ok(true)
}

/// カスタム絵文字の画像（表示用に小さくしたもの）
async fn fetch_emote(c: &Client, url: &str) -> Option<Vec<u8>> {
    // 絵文字は小さく出すだけなので、まずサーバーに縮小版を作ってもらう（通信量とメモリを節約）
    const MAX_BYTES: usize = 2 << 20;
    let source = MediaSource::Plain(matrix_sdk::ruma::OwnedMxcUri::from(url));
    let thumb = MediaRequestParameters {
        source: source.clone(),
        format: MediaFormat::Thumbnail(MediaThumbnailSettings::new(UInt::from(96u32), UInt::from(96u32))),
    };
    let b = match c.media().get_media_content(&thumb, true).await {
        Ok(b) => b,
        Err(_) => {
            let req = MediaRequestParameters { source, format: MediaFormat::File };
            c.media().get_media_content(&req, true).await.ok()?
        }
    };
    let b = Some(b).filter(|b| b.len() <= MAX_BYTES && secure::preview_ok(b))?;
    tokio::task::spawn_blocking(move || shrink_to(b, 128)).await.ok().flatten()
}

/// 古いクライアントが本文の先頭に付ける「> 引用」を取り除く
fn strip_reply_fallback(body: &str) -> String {
    if !body.starts_with("> ") {
        return body.to_owned();
    }
    let mut lines = body.lines().skip_while(|l| l.starts_with('>'));
    match lines.next() {
        Some(l) if l.is_empty() => lines.collect::<Vec<_>>().join("\n"),
        Some(l) => std::iter::once(l).chain(lines).collect::<Vec<_>>().join("\n"),
        None => String::new(),
    }
}

async fn incoming_request(req: VerificationRequest, ui: Ui, verify: VerifyState) {
    if req.we_started() {
        return;
    }
    ui.send(Ev::Verify(VerifyUi::Incoming(req.other_user_id().to_string())));
    track_request(req, ui, verify).await;
}

/// 検証リクエストの状態を監視する。準備ができたら QR コードを出し（相手が読めるなら）、
/// 出せなければ SAS（絵文字）へ進める
async fn track_request(req: VerificationRequest, ui: Ui, verify: VerifyState) {
    *verify.request.lock().await = Some(req.clone());
    tokio::spawn(async move {
        let mut changes = req.changes();
        let mut qr_shown = false;
        while let Some(state) = changes.next().await {
            match state {
                VerificationRequestState::Ready { .. } => {
                    // 相手の端末がカメラで読めるなら、こちらは QR コードを表示する
                    let can_scan = req
                        .their_supported_methods()
                        .is_some_and(|m| m.contains(&matrix_sdk::ruma::events::key::verification::VerificationMethod::QrCodeScanV1));
                    if can_scan && !qr_shown {
                        match req.generate_qr_code().await {
                            // 状態の変化（QrV1 への移行）として続きを受け取る
                            Ok(Some(_)) => continue,
                            Ok(None) => {}
                            Err(e) => eprintln!("qr code: {e}"),
                        }
                    }
                    // 自分から始めた場合は SAS を開始する（相手から来たときは相手が選ぶのを待つ）
                    if req.we_started() {
                        if let Err(e) = req.start_sas().await {
                            ui.send(Ev::Verify(VerifyUi::Cancelled(e.to_string())));
                            break;
                        }
                    }
                }
                VerificationRequestState::Transitioned { verification: Verification::QrV1(qr) } => {
                    if !qr_shown {
                        qr_shown = true;
                        // 絵文字に切り替えられるよう、リクエストの監視は続ける
                        tokio::spawn(track_qr(qr, ui.clone(), verify.clone()));
                    }
                }
                VerificationRequestState::Transitioned { verification: Verification::SasV1(sas) } => {
                    // QR コードは使わなくなった
                    *verify.qr.lock().await = None;
                    track_sas(sas, ui.clone(), verify.clone()).await;
                    break;
                }
                VerificationRequestState::Done => break,
                VerificationRequestState::Cancelled(info) => {
                    ui.send(Ev::Verify(VerifyUi::Cancelled(info.reason().to_string())));
                    break;
                }
                _ => {}
            }
        }
        *verify.request.lock().await = None;
    });
}

/// 同じ相手の端末との QR 検証か
fn same_qr(a: &QrVerification, b: &QrVerification) -> bool {
    a.other_user_id() == b.other_user_id() && a.other_device().device_id() == b.other_device().device_id()
}

/// QR コードでの検証：コードを表示し、相手が読み取ったら確認してもらう
async fn track_qr(qr: QrVerification, ui: Ui, verify: VerifyState) {
    let code = match qr.to_qr_code() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("qr code: {e}");
            return;
        }
    };
    let width = code.width();
    let modules = code.to_colors().into_iter().map(|c| c == matrix_sdk_crypto::matrix_sdk_qrcode::qrcode::Color::Dark).collect();
    *verify.qr.lock().await = Some(qr.clone());
    ui.send(Ev::Verify(VerifyUi::Qr { modules, width }));
    let mut changes = qr.changes();
    while let Some(state) = changes.next().await {
        match state {
            QrVerificationState::Scanned => ui.send(Ev::Verify(VerifyUi::QrScanned)),
            QrVerificationState::Done { .. } => {
                ui.send(Ev::Verify(VerifyUi::Done));
                break;
            }
            QrVerificationState::Cancelled(info) => {
                // 絵文字に切り替えたときは、SAS の画面を消さない
                if verify.qr.lock().await.as_ref().is_some_and(|q| same_qr(q, &qr)) {
                    ui.send(Ev::Verify(VerifyUi::Cancelled(info.reason().to_string())));
                }
                break;
            }
            _ => {}
        }
    }
    let mut g = verify.qr.lock().await;
    if g.as_ref().is_some_and(|q| same_qr(q, &qr)) {
        *g = None;
    }
}

async fn track_sas(sas: SasVerification, ui: Ui, verify: VerifyState) {
    *verify.sas.lock().await = Some(sas.clone());
    // 相手が SAS を開始した場合はこちらで受け入れる
    if !sas.we_started() {
        if let Err(e) = sas.accept().await {
            ui.send(Ev::Verify(VerifyUi::Cancelled(e.to_string())));
            return;
        }
    }
    let mut changes = sas.changes();
    while let Some(state) = changes.next().await {
        match state {
            SasState::KeysExchanged { emojis, decimals } => {
                let list = match emojis {
                    Some(e) => e
                        .emojis
                        .iter()
                        .map(|e| (e.symbol.to_string(), e.description.to_string()))
                        .collect(),
                    None => vec![(
                        format!("{} {} {}", decimals.0, decimals.1, decimals.2),
                        "Numbers".into(),
                    )],
                };
                ui.send(Ev::Verify(VerifyUi::Emojis(list)));
            }
            SasState::Done { .. } => {
                ui.send(Ev::Verify(VerifyUi::Done));
                break;
            }
            SasState::Cancelled(info) => {
                ui.send(Ev::Verify(VerifyUi::Cancelled(info.reason().to_string())));
                break;
            }
            _ => {}
        }
    }
    *verify.sas.lock().await = None;
}

// ---------------------------------------------------------------------------
// 未読と通知
// ---------------------------------------------------------------------------

const READ_KEY: &[u8] = b"ginzo.read_markers";

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 既読位置は暗号化された端末内のストアに置く（既読通知はサーバーに送らないため）
async fn load_markers(c: &Client) -> ReadMarkers {
    let mut m: ReadMarkers = match c.state_store().get_custom_value(READ_KEY).await {
        Ok(Some(b)) => serde_json::from_slice(&b).unwrap_or_default(),
        _ => ReadMarkers::default(),
    };
    if m.default == 0 {
        m.default = now_ms();
        save_markers(c, &m).await;
    }
    m
}

async fn save_markers(c: &Client, m: &ReadMarkers) {
    if let Ok(b) = serde_json::to_vec(m) {
        let _ = c.state_store().set_custom_value_no_read(READ_KEY, b).await;
    }
}

async fn mark_read(c: &Client, room: OwnedRoomId, ts: u64) {
    let mut m = load_markers(c).await;
    let e = m.rooms.entry(room).or_insert(0);
    if ts > *e {
        *e = ts;
        save_markers(c, &m).await;
    }
}

/// 通知の本文に入れる文字（通知サーバーが解釈する簡単な HTML を無効にする）
fn notify_escape(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control() || *c == '\n').take(200).collect();
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// 新着メッセージをデスクトップ通知で知らせる。since より古いもの（起動時の同期で届く分）は通知しない
async fn notify_message(c: &Client, room: &Room, ui: &Ui, since: u64, m: &Msg) {
    use matrix_sdk::notification_settings::RoomNotificationMode;
    if m.ts < since || m.edit_of.is_some() || m.reaction.is_some() || m.redacts.is_some() || m.deleted {
        return;
    }
    if c.user_id() == Some(&*m.sender_id) || !ui.shown() {
        return;
    }
    let att = ATTENTION.lock().unwrap().clone();
    if !att.enabled || (att.focused && !att.locked && att.room.as_deref() == Some(room.room_id())) {
        return;
    }
    {
        let mut seen = NOTIFIED.lock().unwrap();
        if seen.contains(&m.event_id) {
            return;
        }
        if seen.len() >= 256 {
            seen.pop_front();
        }
        seen.push_back(m.event_id.clone());
    }
    let me = room.get_member_no_sync(c.user_id().unwrap_or(&m.sender_id)).await.ok().flatten();
    match room.notification_mode().await {
        Some(RoomNotificationMode::Mute) => return,
        Some(RoomNotificationMode::MentionsAndKeywordsOnly) => {
            // 自分の ID か表示名が本文にあるときだけ
            let body = m.body.to_lowercase();
            let mentioned = c.user_id().is_some_and(|u| body.contains(&u.as_str().to_lowercase()))
                || me.as_ref().is_some_and(|me| body.contains(&me.name().to_lowercase()));
            if !mentioned {
                return;
            }
        }
        _ => {}
    }
    ui.ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
    let (summary, body) = if att.preview && !att.locked {
        let room_name = room.cached_display_name().map(|n| n.to_string()).unwrap_or_else(|| room.room_id().to_string());
        let who = match room.get_member_no_sync(&m.sender_id).await {
            Ok(Some(mem)) => mem.name().to_owned(),
            _ => m.sender_id.localpart().to_owned(),
        };
        let text = if m.body == UTD || m.body == UTD_UNTRUSTED {
            t("Encrypted message").to_owned()
        } else if m.sticker {
            t("Sticker").to_owned()
        } else if m.media.is_some() {
            t("Sent a file").to_owned()
        } else {
            m.body.clone()
        };
        (room_name, notify_escape(&format!("{who}: {text}")))
    } else {
        (APP_NAME.to_owned(), t("New message").to_owned())
    };
    let ui = ui.clone();
    let room_id = room.room_id().to_owned();
    tokio::spawn(async move {
        let mut n = notify_rust::Notification::new();
        n.appname(APP_NAME)
            .summary(&summary)
            .body(&body)
            .icon(crate::desktop_id())
            .hint(notify_rust::Hint::DesktopEntry(crate::desktop_id().into()))
            .hint(notify_rust::Hint::Category("im.received".into()))
            .action("default", t("Open"));
        if let Ok(h) = n.show_async().await {
            h.wait_for_action_async(|r| {
                if matches!(r, notify_rust::NotificationResponse::Default) {
                    ui.send(Ev::OpenRoom(room_id.clone()));
                }
            })
            .await;
        }
    });
}

// ---------------------------------------------------------------------------
// プロフィール（アイコン・表示名・メールアドレス・電話番号）
// ---------------------------------------------------------------------------

/// メールアドレス・電話番号の確認中の状態
pub(crate) struct PendingThreePid {
    secret: matrix_sdk::ruma::OwnedClientSecret,
    sid: matrix_sdk::ruma::OwnedSessionId,
    /// 電話番号の確認コードを送る先（サーバーが返したもの）
    submit_url: Option<String>,
    uiaa_session: Option<String>,
}

async fn send_own_profile(c: &Client, ui: &Ui) {
    let acc = c.account();
    let name = acc.get_display_name().await.ok().flatten();
    let avatar = small_image(acc.get_avatar(avatar_format()).await.ok().flatten());
    ui.send(Ev::OwnProfile { name, avatar });
}

/// アイコンにする画像を選び、位置情報などを除いてから送る
async fn pick_avatar(c: &Client, ui: &Ui) -> anyhow::Result<()> {
    let Some((mime, data)) = choose_image(t("Choose a profile picture")).await? else { return Ok(()) };
    ui.send(Ev::Status(t("Uploading profile picture…").into()));
    c.account().upload_avatar(&mime, data).await?;
    send_own_profile(c, ui).await;
    ui.send(Ev::Status(t("Profile picture updated").into()));
    Ok(())
}

/// アイコン用の画像を選ぶ。大きすぎるもの・画像でないものは断り、位置情報などを除く
async fn choose_image(title: &str) -> anyhow::Result<Option<(mime::Mime, Vec<u8>)>> {
    let Some(f) = rfd::AsyncFileDialog::new()
        .set_title(title)
        .add_filter(t("Images"), &["png", "jpg", "jpeg", "gif", "webp"])
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    let data = tokio::fs::read(f.path()).await?;
    if data.len() > 10 << 20 {
        anyhow::bail!(t("The image is too large (max 10 MB)"));
    }
    if !secure::preview_ok(&data) {
        anyhow::bail!(t("This file is not a supported image"));
    }
    let mime: mime::Mime = infer::get(&data)
        .map(|t| t.mime_type())
        .unwrap_or("application/octet-stream")
        .parse()?;
    let data = match secure::strip_metadata(&data)? {
        secure::Stripped::Done(d) => d,
        secure::Stripped::Unsupported => data,
    };
    Ok(Some((mime, data)))
}

/// ルームの設定画面の中身を集める
async fn room_admin(c: &Client, room: &OwnedRoomId) -> anyhow::Result<RoomAdmin> {
    use matrix_sdk::RoomMemberships;
    use matrix_sdk::ruma::events::{StateEventType, room::{member::MembershipState, power_levels::UserPowerLevel}};
    let r = c.get_room(room).ok_or(anyhow::anyhow!(t("Unknown room")))?;
    let me = c.user_id().ok_or(anyhow::anyhow!(t("Not logged in")))?.to_owned();
    let pl = r.power_levels().await?;
    let level = |u: &matrix_sdk::ruma::UserId| match pl.for_user(u) {
        UserPowerLevel::Infinite => None,
        UserPowerLevel::Int(i) => Some(i64::from(i)),
        _ => Some(0),
    };
    let mut members: Vec<MemberRow> = r
        .members(RoomMemberships::JOIN | RoomMemberships::INVITE | RoomMemberships::BAN)
        .await?
        .iter()
        .filter_map(|m| {
            let membership = match m.membership() {
                MembershipState::Join => Membership::Join,
                MembershipState::Invite => Membership::Invite,
                MembershipState::Ban => Membership::Ban,
                _ => return None,
            };
            let id = m.user_id().to_owned();
            let other = id != me;
            Some(MemberRow {
                name: m.name().to_owned(),
                power: level(&id),
                membership,
                can_kick: other && membership != Membership::Ban && pl.user_can_kick_user(&me, &id),
                can_ban: other
                    && if membership == Membership::Ban { pl.user_can_unban_user(&me, &id) } else { pl.user_can_ban_user(&me, &id) },
                can_power: membership == Membership::Join && pl.user_can_change_user_power_level(&me, &id),
                id,
            })
        })
        .collect();
    // 管理者が上、次に名前順
    members.sort_by(|a, b| {
        (a.membership, std::cmp::Reverse(a.power.unwrap_or(i64::MAX)), a.name.to_lowercase())
            .cmp(&(b.membership, std::cmp::Reverse(b.power.unwrap_or(i64::MAX)), b.name.to_lowercase()))
    });
    Ok(RoomAdmin {
        room: room.clone(),
        name: r.name().unwrap_or_default(),
        topic: r.topic().unwrap_or_default(),
        members,
        my_power: level(&me),
        can_name: pl.user_can_send_state(&me, StateEventType::RoomName),
        can_topic: pl.user_can_send_state(&me, StateEventType::RoomTopic),
        can_avatar: pl.user_can_send_state(&me, StateEventType::RoomAvatar),
        can_invite: pl.user_can_invite(&me),
    })
}

/// メンバーを変えたあと、設定画面を読み直す（同期で反映されるのを少し待つ）
fn reload_admin(c: &Client, ui: &Ui, room: OwnedRoomId) {
    let (c, ui) = (c.clone(), ui.clone());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(800)).await;
        if let Ok(a) = room_admin(&c, &room).await {
            ui.send(Ev::RoomAdmin(Box::new(a)));
        }
    });
}

/// 公開ルーム一覧を検索する
async fn public_rooms(c: &Client, term: &str, server: Option<&str>) -> anyhow::Result<Vec<PublicRoom>> {
    use matrix_sdk::ruma::{
        api::client::directory::get_public_rooms_filtered::v3::Request,
        directory::Filter,
        room::JoinRuleKind,
    };
    let mut req = Request::new();
    let mut filter = Filter::new();
    if !term.trim().is_empty() {
        filter.generic_search_term = Some(term.trim().to_owned());
    }
    req.filter = filter;
    req.limit = Some(UInt::from(50u32));
    let server = match server.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => Some(matrix_sdk::ruma::OwnedServerName::try_from(s).map_err(|_| anyhow::anyhow!("{}", i18n::tf("Not a server name: {}", &[&s])))?),
        None => None,
    };
    req.server = server.clone();
    let res = c.public_rooms_filtered(req).await?;
    Ok(res
        .chunk
        .into_iter()
        .filter(|r| r.room_type.is_none())
        .map(|r| PublicRoom {
            name: r
                .name
                .clone()
                .or_else(|| r.canonical_alias.as_ref().map(|a| a.to_string()))
                .unwrap_or_else(|| r.room_id.to_string()),
            alias: r.canonical_alias.map(|a| a.to_string()),
            topic: r.topic.unwrap_or_default(),
            members: u64::from(r.num_joined_members),
            joinable: r.join_rule == JoinRuleKind::Public,
            via: server.as_ref().map(|s| s.to_string()),
            id: r.room_id,
        })
        .collect())
}

/// 認証を OAuth（MAS）に任せているサーバーは、メール・電話番号をアカウントページで管理する。
/// パスワードでサインインしたアカウントでも同じ（matrix.org など。クライアント用の API は 404 になる）
async fn manage_url(c: &Client) -> Option<String> {
    c.oauth()
        .server_metadata()
        .await
        .ok()
        .and_then(|m| m.account_management_uri)
        .filter(|u| u.scheme() == "https")
        .map(|u| u.to_string())
}

async fn send_threepids(c: &Client, ui: &Ui) -> anyhow::Result<()> {
    let manage = manage_url(c).await;
    let list = c
        .account()
        .get_3pids()
        .await?
        .threepids
        .into_iter()
        .map(|p| ThreePid { medium: p.medium.to_string(), address: p.address })
        .collect();
    ui.send(Ev::ThreePids { list, manage_url: manage });
    Ok(())
}

/// サーバーがこの API を持たないときのエラーを分かりやすくする
fn unsupported(e: matrix_sdk::Error) -> anyhow::Error {
    let s = e.to_string();
    if s.contains("M_UNRECOGNIZED") || s.contains("404") {
        anyhow::anyhow!(t("This server doesn't let apps change email addresses or phone numbers. Use your server's account page."))
    } else {
        e.into()
    }
}

fn client_secret() -> anyhow::Result<matrix_sdk::ruma::OwnedClientSecret> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("{e}"))?;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(matrix_sdk::ruma::ClientSecret::parse(hex)?)
}

async fn add_email(c: &Client, ui: &Ui, email: &str) -> anyhow::Result<PendingThreePid> {
    let email = email.trim();
    if !email.contains('@') || email.chars().any(char::is_whitespace) {
        anyhow::bail!(t("Enter a valid email address"));
    }
    let secret = client_secret()?;
    let r = c.account().request_3pid_email_token(&secret, email, UInt::from(1u32)).await.map_err(unsupported)?;
    ui.send(Ev::ThreePidStep(ThreePidStep::EmailSent(email.to_owned())));
    Ok(PendingThreePid { secret, sid: r.sid, submit_url: None, uiaa_session: None })
}

async fn add_phone(c: &Client, ui: &Ui, country: &str, number: &str) -> anyhow::Result<PendingThreePid> {
    let country = country.trim().to_uppercase();
    let number: String = number.chars().filter(|ch| ch.is_ascii_digit() || *ch == '+').collect();
    if country.len() != 2 || number.len() < 4 {
        anyhow::bail!(t("Enter a country code (like JP) and a phone number"));
    }
    let secret = client_secret()?;
    let r = c.account().request_3pid_msisdn_token(&secret, &country, &number, UInt::from(1u32)).await.map_err(unsupported)?;
    let Some(url) = r.submit_url.filter(|u| u.starts_with("https://")) else {
        anyhow::bail!(t("This server can't check phone numbers by SMS code"));
    };
    ui.send(Ev::ThreePidStep(ThreePidStep::CodeSent(number)));
    Ok(PendingThreePid { secret, sid: r.sid, submit_url: Some(url), uiaa_session: None })
}

/// SMS のコードをサーバーが指定した URL へ送る
async fn submit_phone_code(p: &PendingThreePid, code: &str, settings: &Settings) -> anyhow::Result<()> {
    let url = p.submit_url.as_deref().ok_or(anyhow::anyhow!(t("No phone number is waiting for a code")))?;
    let ua = if settings.low_metadata { GENERIC_NAME.to_owned() } else { format!("{APP_NAME}/{}", env!("CARGO_PKG_VERSION")) };
    let http = net::http_client(settings.strict_pq, &ua)?;
    let body = serde_json::json!({ "sid": p.sid.as_str(), "client_secret": p.secret.as_str(), "token": code.trim() });
    let r = http
        .post(url)
        .header("Content-Type", "application/json")
        .body(serde_json::to_vec(&body)?)
        .send()
        .await?;
    let v: serde_json::Value = serde_json::from_slice(&r.bytes().await?).unwrap_or_default();
    if v.get("success").and_then(|s| s.as_bool()) != Some(true) {
        anyhow::bail!(t("The code was not accepted"));
    }
    Ok(())
}

/// 確認が済んだアドレスをアカウントに加える。Ok(true) で完了、Ok(false) はパスワード待ち
async fn finish_threepid(c: &Client, p: &mut PendingThreePid, password: Option<Zeroizing<String>>) -> anyhow::Result<bool> {
    use matrix_sdk::ruma::api::client::uiaa;
    let auth = match password {
        Some(pw) => {
            let me = c.user_id().ok_or(anyhow::anyhow!("Unknown user_id"))?.to_string();
            let mut a = uiaa::Password::new(uiaa::UserIdentifier::Matrix(uiaa::MatrixUserIdentifier::new(me)), pw.to_string());
            a.session = p.uiaa_session.clone();
            Some(uiaa::AuthData::Password(a))
        }
        None => None,
    };
    let had_auth = auth.is_some();
    match c.account().add_3pid(&p.secret, &p.sid, auth).await {
        Ok(_) => Ok(true),
        Err(e) => match e.as_uiaa_response() {
            Some(info) => {
                if had_auth && info.auth_error.is_some() {
                    p.uiaa_session = info.session.clone();
                    anyhow::bail!(t("wrong password"));
                }
                p.uiaa_session = info.session.clone();
                Ok(false)
            }
            None => {
                let s = e.to_string();
                if s.contains("M_THREEPID_AUTH_FAILED") || s.contains("not been validated") {
                    anyhow::bail!(t("Not confirmed yet. Open the link in the email first."));
                }
                Err(e.into())
            }
        },
    }
}
