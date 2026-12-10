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
            pinned: Vec::new(),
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
                pinned: Vec::new(),
            },
            RoomEntry {
                id: "!friends:example.org".try_into().unwrap(),
                name: "Friends".into(),
                encrypted: false,
                is_space: true,
                children: Vec::new(),
            pinned: Vec::new(),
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
            if v.contains("identity") {
                self.identity_pass = Some(Default::default());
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
            msg(&bob, 41 * min, crate::backend::UTD, Trust::Locked, None),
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
        // 書式付きメッセージの見本
        let rich = |m: &mut Msg, html: &str| m.rich = crate::richtext::parse(html).map(Arc::new);
        let mut fmt1 = msg(&alice, 45 * 1000, "Release notes", Trust::Verified, None);
        rich(&mut fmt1, "<h3>Release notes</h3><ul><li><strong>Bold</strong>, <em>italic</em> and <del>old</del></li>\
            <li>Run <code>cargo build --release</code></li><li>See https://example.org/notes</li></ul>\
            <blockquote>Quoted text from the issue</blockquote>");
        msgs.push(fmt1);
        let mut fmt2 = msg(&me, 40 * 1000, "", Trust::Verified, None);
        rich(&mut fmt2, "<a href=\"https://matrix.to/#/@alice:example.org\">Alice</a> <strong>太字</strong>も読めます\
            <pre><code>fn main() {\n    println!(\"hi\");\n}\n</code></pre>");
        msgs.push(fmt2);
        // 投票の見本
        let mut poll = msg(&alice, 30 * 1000, "Where should we have lunch?", Trust::Verified, None);
        poll.poll = Some(Box::new(crate::backend::Poll {
            question: "Where should we have lunch?".into(),
            answers: vec![("a0".into(), "Ramen".into()), ("a1".into(), "Sushi".into()), ("a2".into(), "Curry".into())],
            max: 1,
            disclosed: true,
            votes: [(&me, "a0"), (&bob, "a0"), (&alice, "a2")]
                .into_iter()
                .map(|(u, a)| (u.clone(), (now, vec![a.to_owned()])))
                .collect(),
            ended: None,
            stable: false,
        }));
        msgs.push(poll.clone());
        // ピン留めの見本
        let pinned = vec![msgs[4].event_id.clone(), poll.event_id.clone()];
        if let Some(r) = self.rooms.iter_mut().find(|r| r.id == room) {
            r.pinned = pinned.clone();
        }
        self.pinned.insert(room.clone(), (pinned, Some(vec![poll.clone(), msgs[4].clone()])));
        // 招待・無視・メンション候補の見本
        use crate::backend::{InviteEntry, Member};
        self.invites = vec![
            InviteEntry {
                id: "!design:example.org".try_into().unwrap(),
                name: "Design review".into(),
                inviter: Some(alice.clone()),
                inviter_name: Some("Alice".into()),
                is_space: false,
                direct: false,
            },
            InviteEntry {
                id: "!dm:spam.example".try_into().unwrap(),
                name: "Free crypto!!!".into(),
                inviter: Some("@promo:spam.example".try_into().unwrap()),
                inviter_name: None,
                is_space: false,
                direct: true,
            },
        ];
        self.ignored = vec!["@noisy:spam.example".try_into().unwrap()];
        self.members.insert(
            room.clone(),
            vec![
                Member { id: alice.clone(), name: "Alice".into() },
                Member { id: bob.clone(), name: "Bob Smith".into() },
                Member { id: "@alex:example.org".try_into().unwrap(), name: "Alex".into() },
            ],
        );
        self.members_requested.insert(room.clone());
        let v = self.views.entry(room.clone()).or_default();
        v.history_requested = true;
        v.at_start = true;
        v.msgs = msgs;
        self.selected = Some(room.clone());
        let opt = |k: &str| std::env::var("GINZO_DEMO").is_ok_and(|v| v.split(',').any(|x| x == k));
        if opt("pinned") {
            self.show_pinned = true;
        }
        if opt("mention") {
            self.input = "Thanks @al".into();
            let items = self.members[&room].iter().filter(|m| m.name.to_lowercase().contains("al")).cloned().collect();
            self.mention = Some(crate::MentionPopup { at: 7, end: self.input.len(), items, sel: 0 });
        }
        if opt("forward") {
            let id = self.views[&room].msgs[5].event_id.clone();
            self.msg_act(crate::MsgAct::Forward(id));
            if let Some(crate::Dialog::Forward { pick, .. }) = &mut self.dialog {
                *pick = Some("!pub:example.org".try_into().unwrap());
            }
        }
        if opt("newpoll") {
            self.dialog = Some(crate::Dialog::NewPoll {
                question: "Next meetup?".into(),
                answers: vec!["Friday".into(), "Saturday".into(), String::new()],
                disclosed: true,
            });
        }
        if opt("invite") || opt("dm") {
            let list: Vec<crate::Member> = [("@alice:example.org", "Alice"), ("@alan:matrix.org", "Alan Smith"), ("@alva:example.org", "Alva")]
                .iter()
                .map(|(id, name)| crate::Member { id: (*id).try_into().unwrap(), name: (*name).into() })
                .collect();
            self.user_results = Some(("al".into(), list.clone()));
            self.dialog = Some(crate::Dialog::FindUser {
                room: if opt("invite") { Some(room.clone()) } else { None },
                query: "al".into(),
                pick: Some(list[1].clone()),
                edited: 0.0,
                searched: "al".into(),
                focus: false,
            });
        }
        for (k, a) in [("red", crate::net::Accent::Red), ("blue", crate::net::Accent::Blue), ("brown", crate::net::Accent::Brown), ("green", crate::net::Accent::Green), ("purple", crate::net::Accent::Purple)] {
            if opt(k) {
                self.settings.accent = a;
            }
        }
        if opt("admin") {
            use crate::backend::{MemberRow, Membership, RoomAdmin};
            let row = |id: &str, name: &str, power: Option<i64>, membership: Membership, other: bool| MemberRow {
                id: id.try_into().unwrap(),
                name: name.into(),
                power,
                membership,
                can_kick: other,
                can_ban: other,
                can_power: other && membership == Membership::Join,
            };
            self.room_admin = Some(crate::AdminUi {
                room: room.clone(),
                name: "General".into(),
                topic: "Everything about the project".into(),
                filter: String::new(),
                confirm: None,
                data: Some(Box::new(RoomAdmin {
                    room: room.clone(),
                    name: "General".into(),
                    topic: "Everything about the project".into(),
                    members: vec![
                        row(me.as_str(), "You", Some(100), Membership::Join, false),
                        row("@alice:example.org", "Alice", Some(50), Membership::Join, true),
                        row("@bob:example.org", "Bob", Some(0), Membership::Join, true),
                        row("@carol:example.org", "Carol", Some(0), Membership::Invite, true),
                        row("@spam:bad.example", "Spammer", Some(0), Membership::Ban, true),
                    ],
                    my_power: Some(100),
                    can_name: true,
                    can_topic: true,
                    can_avatar: true,
                    can_invite: true,
                })),
            });
        }
        if opt("explore") {
            use crate::backend::PublicRoom;
            let pr = |id: &str, alias: &str, name: &str, topic: &str, members: u64, joinable: bool| PublicRoom {
                id: id.try_into().unwrap(),
                alias: Some(alias.into()),
                name: name.into(),
                topic: topic.into(),
                members,
                joinable,
                via: None,
            };
            self.public_rooms = Some((
                String::new(),
                Ok(vec![
                    pr("!pub:example.org", "#lobby:example.org", "Public lobby", "Say hi! Be nice.", 1342, true),
                    pr("!rust:example.org", "#rust:example.org", "Rust", "The Rust programming language", 8210, true),
                    pr("!jp:example.org", "#japanese:example.org", "日本語チャット", "日本語で話しましょう", 512, true),
                    pr("!knock:example.org", "#vip:example.org", "VIP lounge", "Ask to join", 42, false),
                ]),
            ));
            self.dialog = Some(crate::Dialog::Explore { query: String::new(), server: String::new(), edited: 0.0, searched: "\n".into(), focus: false });
        }
        if opt("search") {
            self.search = Some(crate::SearchUi { query: "release".into(), all: false, focus: false });
        }
        if opt("paste") {
            let png: std::sync::Arc<[u8]> = std::sync::Arc::from(include_bytes!("../assets/themes/shiba-green-256.png").as_slice());
            self.dialog = Some(crate::Dialog::PasteImage { room: room.clone(), png, uri: "bytes://paste-demo.png".into(), size: [256, 256] });
        }
        if opt("ignore") {
            self.confirm_ignore = Some(bob.clone());
        }
        if opt("qr") {
            let code = matrix_sdk_crypto::matrix_sdk_qrcode::qrcode::QrCode::new(b"MATRIX demo verification code for screenshots")
                .unwrap();
            let width = code.width();
            let modules = code
                .to_colors()
                .into_iter()
                .map(|c| c == matrix_sdk_crypto::matrix_sdk_qrcode::qrcode::Color::Dark)
                .collect();
            self.verify = Some(crate::VerifyUi::Qr { modules, width });
        }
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
