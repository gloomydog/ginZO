//! GINZO_DEMO=1 のときに使う見本データ（画面確認用）。

use std::sync::Arc;

use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId, OwnedUserId, events::room::MediaSource, owned_mxc_uri};

use crate::backend::{Media, MediaKind, Msg, RoomEntry, Trust};
use crate::{App, Preview, Profile, Screen};

fn png(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> Arc<[u8]> {
    let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb(f(x, y)));
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    Arc::from(out)
}

impl App {
    pub fn demo(&mut self) {
        let me: OwnedUserId = "@you:example.org".try_into().unwrap();
        let alice: OwnedUserId = "@alice:example.org".try_into().unwrap();
        let bob: OwnedUserId = "@bob:example.org".try_into().unwrap();
        // バックエンドを起動しないので、コマンドはどこにも送られない
        self.screen = Screen::Main;
        self.me = me.to_string();
        self.own_name = Some("You".into());
        self.own_verified = Some(true);
        self.security = (true, false, true);
        self.recovery = Some((false, "Not set up on this account".into(), false));
        self.tls = Some(Ok("X25519MLKEM768".into()));
        self.status = "Synced".into();

        let room: OwnedRoomId = "!general:example.org".try_into().unwrap();
        let entry = |id: &str, name: &str, encrypted: bool| RoomEntry {
            id: id.try_into().unwrap(),
            name: name.into(),
            encrypted,
            is_space: false,
            children: Vec::new(),
        };
        let dev: OwnedRoomId = "!dev:example.org".try_into().unwrap();
        self.rooms = vec![
            entry(room.as_str(), "General", true),
            entry(dev.as_str(), "Development", true),
            entry("!pub:example.org", "Public lobby", false),
            entry("!jp:example.org", "日本語ルーム", true),
            RoomEntry {
                id: "!work:example.org".try_into().unwrap(),
                name: "Work".into(),
                encrypted: false,
                is_space: true,
                children: vec![room.clone(), dev.clone()],
            },
            RoomEntry {
                id: "!friends:example.org".try_into().unwrap(),
                name: "Friends".into(),
                encrypted: false,
                is_space: true,
                children: Vec::new(),
            },
        ];
        // GINZO_DEMO=light / GINZO_DEMO=0.8 などで見た目を試せる
        if let Ok(v) = std::env::var("GINZO_DEMO") {
            if v.contains("light") {
                self.settings.theme = crate::net::Theme::Light;
            }
            if let Some(o) = v.split(',').find_map(|x| x.parse::<f32>().ok()) {
                self.settings.opacity = o;
            }
            if v.contains("settings") {
                self.show_settings = true;
            }
            if let Some(tab) = v.split(',').find_map(|x| x.strip_prefix("tab=")) {
                self.settings_tab = match tab {
                    "privacy" => crate::SettingsTab::Privacy,
                    "security" => crate::SettingsTab::Security,
                    "network" => crate::SettingsTab::Network,
                    "devices" => crate::SettingsTab::Devices,
                    "emoji" => crate::SettingsTab::Emoji,
                    "account" => crate::SettingsTab::Account,
                    "notifications" => crate::SettingsTab::Notifications,
                    _ => crate::SettingsTab::Appearance,
                };
            }
            if v.contains("welcome") {
                self.screen = Screen::Login;
                // ログイン前なので同期の表示は出さない
                self.status.clear();
                self.keyring = !v.contains("nokeyring");
                if v.contains("wait") {
                    self.oauth_wait = Some("https://account.example.org/authorize?…".into());
                }
                if v.contains("password") {
                    self.password_login = true;
                }
            }
            if v.contains("accounts") {
                use crate::backend::AccountInfo;
                self.accounts = vec![
                    AccountInfo { dir: "accounts/a".into(), user_id: "@you:example.org".into(), active: true },
                    AccountInfo { dir: "accounts/b".into(), user_id: "@work-you:company.example".into(), active: false },
                ];
            }
            if v.contains("adding") {
                self.screen = Screen::Login;
                self.adding_account = true;
                self.keyring = true;
            }
            if v.contains("locked") {
                self.locked = true;
            }
            if v.contains("link") {
                // 見た目と行き先が違う、国際化ドメインの http リンク
                self.pending_link = Some("http://pаypal.com@xn--pypal-4ve.example/login".into());
            }
            if v.contains("newkey") {
                self.new_recovery_key = Some(zeroize::Zeroizing::new("EsTj 3yST y93F SLpB jJsz eAXc 2XzA ygD3 w69H fGaN TKBj jXEd".into()));
            }
            if v.contains("tab=devices") {
                use crate::backend::DeviceRow;
                let now = chrono::Utc::now().timestamp_millis() as u64;
                let dev = |id: &str, name: &str, ago: u64, verified: bool, current: bool| DeviceRow {
                    id: id.into(),
                    name: Some(name.into()),
                    last_seen: Some(now - ago * 60_000),
                    ip: Some("203.0.113.24".into()),
                    verified: Some(verified),
                    current,
                    key: Some("3nQpZbXk9Vd2LwYh7RtE5cMa1JfGs8UoKqPi4NxBzCy".into()),
                };
                self.devices_requested = true;
                self.devices = Some(vec![
                    dev("ABCDEFGHIJ", "ginZO", 0, true, true),
                    dev("KLMNOPQRST", "Element (Firefox, Linux)", 90, true, false),
                    dev("UVWXYZABCD", "Element X (Android)", 3 * 24 * 60, false, false),
                ]);
            }
            if v.contains("toast") {
                self.toast("Can't send: this device is not verified yet. Click \"Verify this device\" and confirm on your other device.".into());
                self.toast("Sent image.jpg".into());
            }
            if v.contains("ja") {
                self.settings.language = crate::i18n::Language::Japanese;
            }
            if v.contains("tab=account") {
                use crate::backend::ThreePid;
                self.threepids_requested = true;
                self.threepids = Some((
                    vec![ThreePid { medium: "email".into(), address: "you@example.org".into() }],
                    None,
                ));
                if v.contains("emailsent") {
                    self.tp_step = Some(crate::backend::ThreePidStep::EmailSent("new@example.org".into()));
                }
            }
            if v.contains("space") {
                self.space = Some("!work:example.org".try_into().unwrap());
            }
        }
        for r in &self.rooms {
            self.room_avatars.insert(r.id.clone(), None);
        }
        // 未読数の見本
        for (room, n) in [("!dev:example.org", 3), ("!jp:example.org", 128)] {
            let u = self.unread.entry(room.try_into().unwrap()).or_default();
            for i in 0..n {
                u.insert(format!("$unread{room}{i}").try_into().unwrap(), i);
            }
        }
        let avatar = png(96, 96, |x, y| [(x * 2) as u8 + 60, 120, (y * 2) as u8 + 60]);
        self.profiles.insert(alice.clone(), Profile { name: Some("Alice".into()), avatar: Some(avatar) });
        self.profiles.insert(bob.clone(), Profile { name: Some("Bob Smith".into()), avatar: None });
        self.profiles.insert(me.clone(), Profile { name: Some("You".into()), avatar: None });

        let now = chrono::Utc::now().timestamp_millis() as u64;
        let day = 24 * 3600 * 1000;
        let mut n = 0;
        let mut msg = |who: &OwnedUserId, ago: u64, body: &str, trust: Trust, media: Option<Media>| {
            n += 1;
            let id: OwnedEventId = format!("$demo{n}").try_into().unwrap();
            let mut m = Msg::new(id, who.clone(), now - ago, body.into(), trust);
            m.media = media;
            m
        };
        let photo = Media {
            kind: MediaKind::Image,
            source: MediaSource::Plain(owned_mxc_uri!("mxc://example.org/photo")),
            thumb: None,
            filename: "image.jpg".into(),
            size: Some(482_000),
        };
        let min = 60 * 1000;
        let msgs = vec![
            msg(&alice, day + 50 * min, "Hi! Did the new build work for you?", Trust::Verified, None),
            msg(&me, day + 48 * min, "Yes, it runs fine now.", Trust::Verified, None),
            msg(&bob, 41 * min, crate::backend::UTD, Trust::Unverified, None),
            msg(&bob, 40 * min, "Good morning everyone", Trust::Unverified, None),
            msg(&bob, 39 * min, "I pushed the fix for the login screen. It should now remember the homeserver, and the error message is clearer when the password is wrong. Details: https://example.org/pr/42 (see the second commit).", Trust::Unverified, None),
            msg(&alice, 20 * min, "Here's the screenshot from yesterday", Trust::Verified, Some(photo.clone())),
            msg(&me, 18 * min, "Looks great 👍", Trust::Verified, None),
            msg(&me, 17 * min, "日本語の表示も確認しました。長いメッセージは吹き出しの中で折り返されます。詳しくは https://github.com/gloomydog/ginZO を見てください。", Trust::Verified, None),
            msg(&alice, 5 * min, "This one came from a device she hasn't verified", Trust::Insecure("Sent from a device its owner has not verified".into()), None),
        ];
        let preview = png(400, 260, |x, y| [(x / 2) as u8, (y / 2) as u8 + 40, 180]);
        self.previews.insert(msgs[5].event_id.clone(), Preview::Ready(preview));
        let mut msgs = msgs;
        // 返信・編集済み・削除済みの見本
        let mut reply = msg(&me, 3 * min, "Thanks, I'll check it after lunch", Trust::Verified, None);
        reply.reply_to = Some(msgs[4].event_id.clone());
        msgs.push(reply);
        let mut gone = msg(&bob, 2 * min, "", Trust::Unverified, None);
        gone.deleted = true;
        msgs.push(gone);
        msgs[6].edited = Some(now);
        // カスタム絵文字（MSC2545）とリアクション、ステッカーの見本
        use crate::emoji::{Emote, Pack, PackSource};
        let emote = |sc: &str, url: &str, emoticon: bool, sticker: bool| Emote {
            shortcode: sc.into(),
            url: url.into(),
            body: None,
            emoticon,
            sticker,
            info: None,
        };
        let shiba = "mxc://example.org/shiba";
        let party = "mxc://example.org/party";
        self.emote_imgs.insert(shiba.into(), Preview::Ready(Arc::from(crate::ICON_PNG)));
        self.emote_imgs.insert(party.into(), Preview::Ready(png(64, 64, |x, y| [200, (x * 3) as u8, (y * 3) as u8 + 40])));
        let pack = Pack {
            source: PackSource::User,
            name: "My emoji".into(),
            emotes: vec![emote("shiba", shiba, true, true), emote("party", party, true, false)],
            global: false,
        };
        self.user_packs = Some(vec![pack.clone()]);
        self.packs.insert(room.clone(), vec![pack]);
        self.packs_requested.insert(room.clone());
        let react = |m: &mut Msg, key: &str, sc: Option<&str>, by: &[&OwnedUserId]| {
            m.reactions.push(crate::backend::Reaction {
                key: key.into(),
                shortcode: sc.map(str::to_owned),
                by: by.iter().enumerate().map(|(i, u)| ((*u).clone(), format!("$r{i}{}:example.org", key.len()).try_into().unwrap())).collect(),
            });
        };
        react(&mut msgs[4], "👍", None, &[&alice, &me]);
        react(&mut msgs[4], shiba, Some("shiba"), &[&alice]);
        react(&mut msgs[5], "❤️", None, &[&bob]);
        let mut custom = msg(&alice, 90 * 1000, "Lunch time :shiba: :party:", Trust::Verified, None);
        custom.emotes = vec![(":shiba:".into(), shiba.into()), (":party:".into(), party.into())];
        let mut sticker = msg(&bob, 60 * 1000, "", Trust::Unverified, Some(Media {
            kind: MediaKind::Image,
            source: MediaSource::Plain(owned_mxc_uri!("mxc://example.org/shiba")),
            thumb: None,
            filename: "shiba".into(),
            size: None,
        }));
        sticker.sticker = true;
        self.previews.insert(sticker.event_id.clone(), Preview::Ready(Arc::from(crate::ICON_PNG)));
        react(&mut custom, "🎉", None, &[&me, &bob]);
        react(&mut custom, shiba, Some("shiba"), &[&bob]);
        msgs.push(custom);
        msgs.push(sticker);
        let v = self.views.entry(room.clone()).or_default();
        v.history_requested = true;
        v.at_start = true;
        v.msgs = msgs;
        self.selected = Some(room.clone());
        if std::env::var("GINZO_DEMO").is_ok_and(|v| v.contains("reply")) {
            let id = self.views[&room].msgs[8].event_id.clone();
            self.msg_act(crate::MsgAct::Reply(id));
        }
        if std::env::var("GINZO_DEMO").is_ok_and(|v| v.contains("picker")) {
            let id = self.views[&room].msgs[4].event_id.clone();
            let target = if std::env::var("GINZO_DEMO").is_ok_and(|v| v.contains("compose")) {
                crate::PickFor::Composer
            } else {
                crate::PickFor::Message(id)
            };
            self.picker = Some(crate::Picker { target, pos: [520.0, 300.0].into(), query: String::new(), opened: 0 });
        }
    }
}
