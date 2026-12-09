//! 通信まわり：ポスト量子（PQ）ハイブリッド鍵交換を使う TLS 設定と、その確認。

use std::{sync::Arc, time::Duration};

use rustls::crypto::aws_lc_rs::{self, kx_group};
use rustls_platform_verifier::BuilderVerifierExt;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Default)]
pub enum Theme {
    /// OS の設定に合わせる
    #[default]
    System,
    Dark,
    Light,
}

/// 色のテーマ（アイコンの犬の色）。Classic は元の白黒のアイコンと青
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub enum Accent {
    #[default]
    Classic,
    Red,
    Blue,
    Brown,
    Green,
    Purple,
}

impl Accent {
    pub const ALL: [Accent; 6] = [Accent::Classic, Accent::Red, Accent::Blue, Accent::Brown, Accent::Green, Accent::Purple];
}

/// 永続化する設定（秘密は含まない）
#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Settings {
    /// メタデータを減らすモード
    #[serde(default)]
    pub low_metadata: bool,
    /// PQ ハイブリッド鍵交換が使えないサーバーには接続しない
    #[serde(default)]
    pub strict_pq: bool,
    #[serde(default)]
    pub theme: Theme,
    /// 色のテーマ
    #[serde(default)]
    pub accent: Accent,
    /// 背景の不透明度（0.3〜1.0）。文字は常に不透明
    #[serde(default = "full_opacity")]
    pub opacity: f32,
    /// 操作が無いときに自動でロックするまでの分数（0 で無効）
    #[serde(default = "default_auto_lock")]
    pub auto_lock_mins: u32,
    /// OS の画面ロック・スリープと一緒にロックする
    #[serde(default = "yes")]
    pub lock_with_screen: bool,
    /// UI の言語
    #[serde(default)]
    pub language: crate::i18n::Language,
    /// 起動中に新着メッセージをデスクトップ通知で知らせる
    #[serde(default = "yes")]
    pub notifications: bool,
    /// 通知にルーム名・送信者・本文を出す（オフなら「新着メッセージ」だけ）
    #[serde(default = "yes")]
    pub notify_preview: bool,
    /// 送るメッセージの Markdown（**太字** など）を書式にする
    #[serde(default = "yes")]
    pub markdown: bool,
}

fn yes() -> bool {
    true
}

fn default_auto_lock() -> u32 {
    5
}

fn full_opacity() -> f32 {
    1.0
}

impl Default for Settings {
    fn default() -> Self {
        Self { low_metadata: false, strict_pq: false, theme: Theme::System, accent: Accent::Classic, opacity: 1.0, auto_lock_mins: default_auto_lock(), lock_with_screen: true, language: Default::default(), notifications: true, notify_preview: true, markdown: true }
    }
}

impl Settings {
    /// 再起動が必要な（通信に関わる）設定が違うか
    pub fn network_differs(&self, o: &Settings) -> bool {
        self.low_metadata != o.low_metadata || self.strict_pq != o.strict_pq
    }
}

/// TLS 設定。X25519MLKEM768（X25519 と ML-KEM-768 のハイブリッド）を最優先で提示する。
/// strict なら PQ ハイブリッドだけ（＝TLS 1.3 のみ）にする
pub fn tls_config(strict: bool) -> anyhow::Result<rustls::ClientConfig> {
    let mut provider = aws_lc_rs::default_provider();
    provider.kx_groups = if strict {
        vec![kx_group::X25519MLKEM768]
    } else {
        vec![
            kx_group::X25519MLKEM768,
            kx_group::X25519,
            kx_group::SECP256R1,
            kx_group::SECP384R1,
        ]
    };
    let versions: &[&rustls::SupportedProtocolVersion] =
        if strict { &[&rustls::version::TLS13] } else { rustls::DEFAULT_VERSIONS };
    let mut cfg = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(versions)?
        .with_platform_verifier()?
        .with_no_client_auth();
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(cfg)
}

pub fn http_client(strict: bool, user_agent: &str) -> anyhow::Result<matrix_sdk::reqwest::Client> {
    Ok(matrix_sdk::reqwest::Client::builder()
        .use_preconfigured_tls(tls_config(strict)?)
        .user_agent(user_agent)
        .timeout(Duration::from_secs(30))
        .build()?)
}

/// 同じ TLS 設定でホームサーバーに接続し、実際に合意された鍵交換方式を返す
pub async fn probe(homeserver: &str, strict: bool) -> anyhow::Result<String> {
    let url = matrix_sdk::reqwest::Url::parse(homeserver)?;
    if url.scheme() != "https" {
        anyhow::bail!("not using TLS ({}://)", url.scheme());
    }
    let host = url.host_str().ok_or(anyhow::anyhow!("no host"))?.to_owned();
    let port = url.port_or_known_default().unwrap_or(443);

    let mut cfg = tls_config(strict)?;
    cfg.alpn_protocols.clear();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(cfg));
    let limit = Duration::from_secs(10);
    let tcp = tokio::time::timeout(limit, tokio::net::TcpStream::connect((host.as_str(), port))).await??;
    let name = rustls::pki_types::ServerName::try_from(host)?;
    let tls = tokio::time::timeout(limit, connector.connect(name, tcp)).await??;
    let group = tls
        .get_ref()
        .1
        .negotiated_key_exchange_group()
        .map(|g| format!("{:?}", g.name()))
        .unwrap_or_else(|| "unknown".into());
    Ok(group)
}

pub fn is_pq(group: &str) -> bool {
    group.contains("MLKEM")
}

#[cfg(test)]
mod tests {
    /// 実サーバーに接続するので通常は実行しない: cargo test -- --ignored
    #[tokio::test]
    #[ignore]
    async fn probe_matrix_org() {
        let g = super::probe("https://matrix-client.matrix.org", false).await.unwrap();
        println!("negotiated: {g}");
        let strict = super::probe("https://matrix-client.matrix.org", true).await;
        println!("strict: {strict:?}");
    }
}
