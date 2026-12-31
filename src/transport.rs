use crate::config::{read_body, Instance};
use crate::xmpp::escape;
use anyhow::{bail, ensure, Context, Result};
use futures_util::{
    stream::{FuturesOrdered, FuturesUnordered},
    SinkExt, StreamExt,
};
use reqwest::Client;
use roxmltree::Document;
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use tokio::{
    net::{lookup_host, TcpStream},
    sync::mpsc,
    time::timeout,
};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{client::IntoClientRequest, protocol::WebSocketConfig, Message, Utf8Bytes},
    WebSocketStream,
};

pub enum Packet {
    Open,
    Stanza(String),
    Close,
}

pub type Sender = mpsc::UnboundedSender<Packet>;

const BATCH_SIZE: usize = 16;

pub fn retry_delay(attempt: u32) -> Duration {
    let seconds = (1 << attempt.min(4)).min(12);
    Duration::from_secs(seconds) + Duration::from_millis(fastrand::u64(0..500))
}

pub async fn run(
    server: &Instance,
    http: &Client,
    out: mpsc::UnboundedReceiver<Packet>,
    incoming: mpsc::Sender<Utf8Bytes>,
) -> Result<()> {
    let config = WebSocketConfig::default()
        .max_frame_size(Some(2_097_152))
        .max_message_size(Some(2_097_152));
    let handshake = || async {
        let mut request = server.websocket.as_str().into_client_request()?;
        request
            .headers_mut()
            .insert("Origin", server.origin.parse()?);
        request
            .headers_mut()
            .insert("Sec-WebSocket-Protocol", "xmpp".parse()?);
        Ok::<_, anyhow::Error>(connect_async_with_config(request, Some(config), true).await?)
    };
    let connection = if server.token.is_empty() {
        timeout(Duration::from_secs(3), crate::config::retry_slow(handshake)).await
    } else {
        // Never race requests carrying a JWT
        timeout(Duration::from_secs(5), handshake()).await
    };
    let Ok(Ok((socket, _))) = connection else {
        return bosh(server, http, out, incoming)
            .await
            .context("Не удалось подключиться через WebSocket и BOSH");
    };
    xmpp_socket(socket, &server.domain, out, incoming).await
}

async fn xmpp_socket<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    mut socket: WebSocketStream<S>,
    domain: &str,
    mut out: mpsc::UnboundedReceiver<Packet>,
    incoming: mpsc::Sender<Utf8Bytes>,
) -> Result<()> {
    let mut batch = Vec::new();
    loop {
        tokio::select! {
            count = out.recv_many(&mut batch, BATCH_SIZE) => {
                if count == 0 {
                    batch.push(Packet::Close);
                }
                for msg in batch.drain(..) {
                    let text = match msg {
                        Packet::Open => format!("<open xmlns='urn:ietf:params:xml:ns:xmpp-framing' to='{domain}' version='1.0'/>"),
                        Packet::Stanza(xml) => xml,
                        Packet::Close => {
                            socket.send(Message::Text("<close xmlns='urn:ietf:params:xml:ns:xmpp-framing'/>".into())).await?;
                            socket.close(None).await?;
                            return Ok(());
                        }
                    };
                    socket.feed(Message::Text(text.into())).await?;
                }
                socket.flush().await?;
            }
            msg = socket.next() => match msg.context("Сервер закрыл соединение")?? {
                Message::Text(xml) if !xml.trim().is_empty() => incoming.send(xml).await?,
                Message::Close(_) => bail!("Сервер закрыл соединение"),
                _ => {}
            }
        }
    }
}

async fn post(http: &Client, server: &Instance, body: String) -> Result<String> {
    let response = http
        .post(server.bosh.clone())
        .header("Origin", &server.origin)
        .header("Content-Type", "text/xml; charset=utf-8")
        .body(body)
        .timeout(Duration::from_secs(38))
        .send()
        .await
        .map_err(|e| e.without_url())?;
    read_body(response).await
}

async fn bosh_packet(
    out: &mut mpsc::UnboundedReceiver<Packet>,
    pending: &mut Option<Packet>,
) -> Packet {
    let first = match pending.take() {
        Some(packet) => packet,
        None => out.recv().await.unwrap_or(Packet::Close),
    };
    let Packet::Stanza(mut body) = first else {
        return first;
    };
    for _ in 1..BATCH_SIZE {
        match out.try_recv() {
            Ok(Packet::Stanza(next)) if body.len() + next.len() <= 16 * 1024 => {
                body.push_str(&next);
            }
            Ok(packet) => {
                *pending = Some(packet);
                break;
            }
            Err(_) => break,
        }
    }
    Packet::Stanza(body)
}

async fn bosh(
    server: &Instance,
    http: &Client,
    mut out: mpsc::UnboundedReceiver<Packet>,
    incoming: mpsc::Sender<Utf8Bytes>,
) -> Result<()> {
    let mut rid = fastrand::u64(1..(1 << 48));
    let mut sid = String::new();
    let mut requests = FuturesOrdered::new();
    let mut pending = None;
    let mut closing = false;
    loop {
        // XEP-0124 hold=1 permits one long poll and one concurrent send
        let packet = tokio::select! {
            biased;
            reply = requests.next(), if !requests.is_empty() => {
                let xml: String = reply.unwrap()?;
                if closing && requests.is_empty() { return Ok(()); }
                let doc = Document::parse(&xml)?;
                let body = doc.root_element();
                ensure!(body.has_tag_name("body"), "Некорректный ответ BOSH");
                if body.attribute("type") == Some("terminate") {
                    let error = anyhow::anyhow!("BOSH: {}", body.attribute("condition").unwrap_or("сеанс закрыт"));
                    if body.children().any(|c| c.is_element()) {
                        incoming.send(xml.into()).await?;
                    }
                    return Err(error);
                }
                if sid.is_empty() { sid = escape(body.attribute("sid").context("Нет BOSH sid")?); }
                if body.children().any(|c|c.is_element()) { incoming.send(xml.into()).await?; }
                continue;
            }
            next = bosh_packet(&mut out, &mut pending), if !closing && (requests.is_empty() || (!sid.is_empty() && requests.len() < 2)) => next,
            _ = std::future::ready(()), if requests.is_empty() && !sid.is_empty() => Packet::Stanza(String::new()),
        };
        rid += 1;
        let mut attrs = if sid.is_empty() {
            String::new()
        } else {
            format!(" sid='{sid}'")
        };
        let mut data = String::new();
        match packet {
            Packet::Open => {
                attrs.push_str(&format!(
                    " to='{}' xmlns:xmpp='urn:xmpp:xbosh' xmpp:version='1.0'",
                    server.domain
                ));
                attrs.push_str(if sid.is_empty() {
                    " wait='25' hold='1' ver='1.6' xml:lang='en'"
                } else {
                    " xmpp:restart='true'"
                });
            }
            Packet::Stanza(s) => data = s,
            Packet::Close => {
                if sid.is_empty() {
                    return Ok(());
                }
                closing = true;
                attrs.push_str(" type='terminate'");
            }
        }
        let body = format!(
            "<body xmlns='http://jabber.org/protocol/httpbind' rid='{rid}'{attrs}>{data}</body>"
        );
        requests.push_back(post(http, server, body));
    }
}

#[derive(Clone, Default, PartialEq)]
pub struct VideoState {
    pub camera: bool,
    pub desktop: bool,
    pub screen_height: u32,
    pub screens: Vec<String>,
    pub paused: Vec<String>,
    pub starting: Vec<String>,
    pub overrides: std::collections::BTreeMap<String, i32>,
    pub priority: Vec<String>,
    pub audio: Option<(bool, Vec<String>)>,
}

static VIDEO_DEBUG: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| std::env::var_os("JITSI_NATIVE_VIDEO").is_some());

pub fn video_log(event: &'static str, count: usize) {
    if *VIDEO_DEBUG {
        use std::io::Write;
        // Write the whole line at once alongside GStreamer's stderr output
        let line = format!("video: {event} {count}\n");
        let _ = std::io::stderr().write_all(line.as_bytes());
    }
}

impl VideoState {
    fn log_forwarded(&self, text: &str) {
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(text) else {
            return;
        };
        if let Some(list) = msg["forwardedSources"].as_array() {
            video_log("forwarded sources", list.len());
            video_log(
                "forwarded screens",
                list.iter()
                    .filter(|v| self.screens.iter().any(|key| *v == key))
                    .count(),
            );
        }
    }

    pub fn constraints(&self) -> serde_json::Value {
        let mut constraints = serde_json::json!({});
        let height = if self.screen_height == 0 {
            1080
        } else {
            self.screen_height
        };
        for name in &self.screens {
            let height = if self.paused.contains(name) {
                0
            } else {
                height
            };
            constraints[name] = serde_json::json!({"maxHeight": height});
        }
        for (name, height) in &self.overrides {
            if *height >= 0 && !self.paused.contains(name) {
                constraints[name] = serde_json::json!({"maxHeight":height});
            }
        }
        // Keep the subscription while the first keyframe is incomplete.
        for name in &self.starting {
            if constraints[name]["maxHeight"]
                .as_u64()
                .is_some_and(|h| h > 360)
            {
                constraints[name]["maxHeight"] = serde_json::json!(360);
            }
        }
        let mut on_stage = Vec::new();
        for name in self.priority.iter().chain(&self.screens) {
            if !on_stage.contains(name) && constraints[name]["maxHeight"] != 0 {
                on_stage.push(name.clone());
            }
        }
        serde_json::json!({
            "colibriClass": "ReceiverVideoConstraints",
            "lastN": -1,
            "defaultConstraints": {"maxHeight": 720},
            "onStageSources": on_stage,
            "selectedSources": on_stage,
            "constraints": constraints
        })
    }
}

fn public_bridge_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, _, _] = ip.octets();
            a != 0
                && a < 224
                && !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && !(a == 100 && (64..128).contains(&b))
                && !(a == 198 && (18..=19).contains(&b))
                && !ip.octets().starts_with(&[192, 0, 0])
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            (0x2000..0x4000).contains(&a) && a != 0x2002 && !(a == 0x2001 && matches!(b, 0 | 0xdb8))
        }
    }
}

fn bridge_url(server: &Instance, address: &str) -> Option<url::Url> {
    let url = url::Url::parse(address).ok()?;
    let remote = url.host_str() != server.websocket.host_str();
    if url.scheme() != server.websocket.scheme()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || (remote
            && (url.scheme() != "wss"
                || !server.origin.starts_with("https://")
                || !url.path().contains("/colibri-ws/")))
    {
        return None;
    }
    Some(url)
}

// Colibri preferences can fail without interrupting the media connection
pub type Bridge = (tokio::sync::watch::Sender<VideoState>, mpsc::Sender<String>);

pub fn bridge(
    tasks: &mut tokio::task::JoinSet<Option<()>>,
    server: &Instance,
    address: &str,
    endpoint: &str,
    events: mpsc::UnboundedSender<crate::media::Event>,
) -> Option<Bridge> {
    let url = bridge_url(server, address)?;
    let remote = url.host_str() != server.websocket.host_str();
    let origin = server.origin.clone();
    let endpoint = endpoint.to_owned();
    let (tx, mut videos) = tokio::sync::watch::channel(VideoState::default());
    let (marks, mut outgoing) = mpsc::channel::<String>(8);
    tasks.spawn(async move {
        let mut attempt = 0;
        loop {
            let started = tokio::time::Instant::now();
            let session = bridge_session(
                &url,
                remote,
                &origin,
                &endpoint,
                &events,
                &mut videos,
                &mut outgoing,
            );
            tokio::select! {
                _ = events.closed() => return None,
                _ = session => {}
            }
            if videos.has_changed().is_err() {
                return None;
            }
            if started.elapsed() >= Duration::from_secs(30) {
                attempt = 0;
            }
            tokio::select! {
                _ = events.closed() => return None,
                _ = tokio::time::sleep(retry_delay(attempt)) => attempt += 1,
            }
        }
    });
    Some((tx, marks))
}

async fn connect_bridge<T, F: std::future::Future<Output = Option<T>>>(
    addresses: &[SocketAddr],
    connect: impl Fn(SocketAddr) -> F,
) -> Option<T> {
    let mut pending = FuturesUnordered::new();
    let mut addresses = addresses.iter();
    pending.push(connect(*addresses.next()?));
    for &address in addresses {
        let delay = tokio::time::sleep(Duration::from_millis(250));
        tokio::pin!(delay);
        while !pending.is_empty() {
            tokio::select! {
                result = pending.next() => if let Some(Some(socket)) = result {
                    return Some(socket);
                },
                _ = &mut delay => break,
            }
        }
        video_log("bridge address fallback", 1);
        pending.push(connect(address));
    }
    while let Some(result) = pending.next().await {
        if result.is_some() {
            return result;
        }
    }
    None
}

async fn bridge_session(
    url: &url::Url,
    remote: bool,
    origin: &str,
    endpoint: &str,
    events: &mpsc::UnboundedSender<crate::media::Event>,
    videos: &mut tokio::sync::watch::Receiver<VideoState>,
    outgoing: &mut mpsc::Receiver<String>,
) -> Option<()> {
    let open = async {
        let request = || {
            let mut request = url.as_str().into_client_request().ok()?;
            request.headers_mut().insert("Origin", origin.parse().ok()?);
            Some(request)
        };
        if !remote {
            return connect_async_with_config(request()?, None, true).await.ok();
        }
        // Dial only checked addresses, keeping the hostname for TLS
        let host = url.domain()?;
        let mut addresses: Vec<_> = lookup_host((host, url.port_or_known_default()?))
            .await
            .ok()?
            .filter(|a| public_bridge_ip(a.ip()))
            .collect();
        video_log("public bridge addresses", addresses.len());
        // A second WebSocket could replace the first session
        loop {
            let (addr, stream) = connect_bridge(&addresses, |addr| async move {
                Some((addr, TcpStream::connect(addr).await.ok()?))
            })
            .await?;
            addresses.retain(|a| *a != addr);
            stream.set_nodelay(true).ok()?;
            video_log("bridge TCP connected", 1);
            let handshake = tokio_tungstenite::client_async_tls(request()?, stream);
            if addresses.is_empty() {
                return handshake.await.ok();
            }
            match timeout(Duration::from_secs(2), handshake).await {
                Err(_) | Ok(Err(tokio_tungstenite::tungstenite::Error::Io(_))) => {
                    video_log("bridge address fallback", 1);
                }
                Ok(result) => return result.ok(),
            }
        }
    };
    let Ok(Some((socket, _))) = timeout(Duration::from_secs(8), open).await else {
        video_log("bridge connect failed", 1);
        return None;
    };
    video_log("bridge connected", 1);
    let result = sync_bridge(socket, endpoint, events, videos, outgoing).await;
    let _ = events.send(bridge_ready(false));
    result
}

fn bridge_ready(ready: bool) -> crate::media::Event {
    crate::media::Event {
        kind: "bridge-ready".into(),
        id: u32::from(ready),
        value: String::new(),
    }
}

async fn sync_bridge<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    mut socket: WebSocketStream<S>,
    endpoint: &str,
    events: &mpsc::UnboundedSender<crate::media::Event>,
    videos: &mut tokio::sync::watch::Receiver<VideoState>,
    outgoing: &mut mpsc::Receiver<String>,
) -> Option<()> {
    while outgoing.try_recv().is_ok() {}
    let mut audio = None;
    let mut constraints = None;
    let mut sources = [None; 2];
    let mut heartbeat = tokio::time::interval(Duration::from_secs(15));
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    heartbeat.tick().await;
    let mut awaiting_pong = false;
    loop {
        let mut state = videos.borrow_and_update().clone();
        if audio != state.audio {
            audio = state.audio.take();
            let (mode, list) = match &audio {
                Some((true, list)) => ("Include", list.as_slice()),
                Some((false, list)) => ("Exclude", list.as_slice()),
                None => ("All", &[][..]),
            };
            let request = serde_json::json!({"colibriClass":"ReceiverAudioSubscription","mode":mode,"list":list});
            socket
                .feed(Message::Text(request.to_string().into()))
                .await
                .ok()?;
        }
        let initial = constraints.is_none();
        let next = state.constraints();
        if constraints.as_ref() != Some(&next) {
            socket
                .feed(Message::Text(next.to_string().into()))
                .await
                .ok()?;
            constraints = Some(next);
            video_log("requested screens", state.screens.len());
        }
        for (index, kind) in [
            (0, if state.camera { "camera" } else { "none" }),
            (1, if state.desktop { "desktop" } else { "none" }),
        ] {
            if sources[index].replace(kind) == Some(kind) {
                continue;
            }
            let info = serde_json::json!({"colibriClass":"SourceVideoTypeMessage","sourceName":format!("{endpoint}-v{index}"),"videoType":kind});
            socket
                .feed(Message::Text(info.to_string().into()))
                .await
                .ok()?;
        }
        socket.flush().await.ok()?;
        if initial {
            events.send(bridge_ready(true)).ok()?;
        }
        loop {
            tokio::select! {
                result = videos.changed() => { result.ok()?; break; }
                mark = outgoing.recv() => socket.send(Message::Text(mark?.into())).await.ok()?,
                _ = heartbeat.tick() => {
                    if awaiting_pong { return None; }
                    socket.send(Message::Ping(Default::default())).await.ok()?;
                    awaiting_pong = true;
                }
                incoming = socket.next() => match incoming?.ok()? {
                    Message::Close(_) => return None::<()>,
                    Message::Pong(_) => awaiting_pong = false,
                    Message::Text(text) if *VIDEO_DEBUG && text.contains("ForwardedSources") => {
                        state.log_forwarded(&text);
                    }
                    Message::Text(text) if text.len() <= 8192 &&
                        (text.contains("EndpointMessage") || text.contains("EndpointStats")) => {
                        let _ = events.send(crate::media::Event {kind:"bridge".into(),id:0,value:text.to_string()});
                    }
                    _ => {}
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_tungstenite::tungstenite::protocol::Role;

    #[tokio::test]
    async fn stalled_websocket_can_recover_before_bosh() -> Result<()> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let server = Instance::from_config(
            format!("http://{}/", listener.local_addr()?).parse()?,
            "room".into(),
            String::new(),
            false,
            "hosts:{domain:'meet.test'}",
        )?;
        let (tx, out) = mpsc::unbounded_channel();
        let (incoming, _rx) = mpsc::channel(1);
        let http = Client::builder().no_proxy().build()?;
        tx.send(Packet::Open)?;
        tx.send(Packet::Close)?;
        let exchange = async {
            let (_stalled, _) = listener.accept().await?;
            let (socket, _) = listener.accept().await?;
            let mut socket = tokio_tungstenite::accept_hdr_async(
                socket,
                |_: &_, mut reply: tokio_tungstenite::tungstenite::handshake::server::Response| {
                    reply
                        .headers_mut()
                        .insert("Sec-WebSocket-Protocol", "xmpp".parse().unwrap());
                    Ok(reply)
                },
            )
            .await?;
            assert!(socket
                .next()
                .await
                .unwrap()?
                .to_text()?
                .starts_with("<open "));
            assert!(socket
                .next()
                .await
                .unwrap()?
                .to_text()?
                .starts_with("<close "));
            Ok::<_, anyhow::Error>(())
        };
        timeout(Duration::from_millis(1800), async {
            tokio::try_join!(run(&server, &http, out, incoming), exchange)
        })
        .await??;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn xmpp_flushes_isolated_frames_and_preserves_bursts_on_close() -> Result<()> {
        let (a, b) = tokio::io::duplex(128);
        let client = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
        let mut server = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
        let (tx, out) = mpsc::unbounded_channel();
        let (incoming, mut rx) = mpsc::channel(1);
        let exchange = async {
            tx.send(Packet::Open)?;
            assert!(server
                .next()
                .await
                .unwrap()?
                .to_text()?
                .starts_with("<open "));
            server.send(Message::Text(" ".into())).await?;
            server
                .send(Message::Text("<message>ёж</message>".into()))
                .await?;
            assert_eq!(rx.recv().await.unwrap(), "<message>ёж</message>");
            let count = 2 * BATCH_SIZE + 1;
            for i in 0..count {
                tx.send(Packet::Stanza(format!("<iq id='{i}'/>")))?;
            }
            tx.send(Packet::Close)?;
            for i in 0..count {
                assert_eq!(
                    server.next().await.unwrap()?.to_text()?,
                    format!("<iq id='{i}'/>")
                );
            }
            assert!(server
                .next()
                .await
                .unwrap()?
                .to_text()?
                .starts_with("<close "));
            assert!(server.next().await.unwrap()?.is_close());
            Ok::<_, anyhow::Error>(())
        };
        timeout(Duration::from_secs(1), async {
            tokio::try_join!(xmpp_socket(client, "meet.test", out, incoming), exchange)
        })
        .await??;
        Ok(())
    }

    #[tokio::test]
    async fn bosh_combines_stanzas_without_crossing_restart_or_size_limit() {
        let (tx, mut out) = mpsc::unbounded_channel();
        let mut pending = None;
        let big = "x".repeat(16 * 1024);
        for packet in [
            Packet::Stanza("<iq/>".into()),
            Packet::Stanza("<presence/>".into()),
            Packet::Open,
            Packet::Stanza("<bind/>".into()),
            Packet::Stanza(big.clone()),
            Packet::Close,
        ] {
            tx.send(packet).unwrap();
        }
        drop(tx);
        assert!(
            matches!(bosh_packet(&mut out, &mut pending).await, Packet::Stanza(s) if s == "<iq/><presence/>")
        );
        assert!(matches!(
            bosh_packet(&mut out, &mut pending).await,
            Packet::Open
        ));
        assert!(
            matches!(bosh_packet(&mut out, &mut pending).await, Packet::Stanza(s) if s == "<bind/>")
        );
        assert!(matches!(bosh_packet(&mut out, &mut pending).await, Packet::Stanza(s) if s == big));
        assert!(matches!(
            bosh_packet(&mut out, &mut pending).await,
            Packet::Close
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_bridge_address_leaves_time_for_the_next() {
        let first = SocketAddr::from(([192, 0, 2, 1], 443));
        let second = SocketAddr::from(([192, 0, 2, 2], 443));
        let dial = |addr| async move {
            if addr == first {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            Some(addr)
        };
        let result = timeout(
            Duration::from_millis(500),
            connect_bridge(&[first, second], dial),
        )
        .await;
        assert_eq!(result, Ok(Some(second)));
        assert_eq!(connect_bridge(&[first], dial).await, Some(first));
        assert_eq!(connect_bridge(&[second, first], dial).await, Some(second));
        let slow_or_failed = |addr| async move {
            if addr == second {
                return None;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
            Some(addr)
        };
        assert_eq!(
            connect_bridge(&[first, second], slow_or_failed).await,
            Some(first)
        );
        assert_eq!(connect_bridge(&[], dial).await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn reconnect_bridge_restores_subscriptions_and_drops_old_marks() {
        let (settings, mut videos) = tokio::sync::watch::channel(VideoState {
            camera: true,
            desktop: true,
            screens: vec!["alice-v1".into()],
            screen_height: 720,
            audio: Some((true, vec!["alice".into()])),
            ..Default::default()
        });
        let (marks, mut outgoing) = mpsc::channel(8);
        let (events, mut rx) = mpsc::unbounded_channel::<crate::media::Event>();
        let initial = settings.borrow().clone();
        for _ in 0..2 {
            settings.send_replace(initial.clone());
            let (a, b) = tokio::io::duplex(8192);
            let client = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
            let mut server = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
            marks.try_send("stale".into()).unwrap();
            let receive = async {
                let mut messages = Vec::new();
                for _ in 0..4 {
                    let frame = server.next().await.unwrap().unwrap();
                    messages.push(
                        serde_json::from_slice::<serde_json::Value>(&frame.into_data()).unwrap(),
                    );
                }
                assert_eq!(messages[0]["mode"], "Include");
                assert_eq!(messages[0]["list"][0], "alice");
                assert_eq!(messages[1]["constraints"]["alice-v1"]["maxHeight"], 720);
                assert_eq!(messages[2]["videoType"], "camera");
                assert_eq!(messages[3]["videoType"], "desktop");
                let ready = rx.try_recv().unwrap();
                assert_eq!((ready.kind.as_str(), ready.id), ("bridge-ready", 1));
                settings.send_modify(|s| s.audio = None);
                let next = server.next().await.unwrap().unwrap();
                assert!(next.to_text().unwrap().contains(r#""mode":"All""#));
                settings.send_modify(|s| s.camera = false);
                let next = server.next().await.unwrap().unwrap();
                assert!(next.to_text().unwrap().contains(r#""sourceName":"bob-v0""#));
                assert!(next.to_text().unwrap().contains(r#""videoType":"none""#));
                settings.send_modify(|s| s.screen_height = 360);
                let next = server.next().await.unwrap().unwrap();
                assert!(next.to_text().unwrap().contains(r#""maxHeight":360"#));
                assert!(server.next().await.unwrap().unwrap().is_ping());
                server.close(None).await.unwrap();
            };
            tokio::join!(
                sync_bridge(client, "bob", &events, &mut videos, &mut outgoing),
                receive
            );
        }
    }

    #[test]
    fn colibri_can_run_on_a_separate_server() -> Result<()> {
        let server = Instance::from_config(
            "https://meet.example.org/".parse()?,
            "room".into(),
            "private".into(),
            false,
            "hosts:{domain:'meet.example.org'}",
        )?;
        let addr = "wss://jvb.example.net/colibri-ws/1/room/bob?pwd=bridge";
        assert_eq!(
            bridge_url(&server, addr).map(|u| u.to_string()).as_deref(),
            Some(addr)
        );
        assert!(bridge_url(&server, "wss://meet.example.org/custom").is_some());
        for bad in [
            "ws://jvb.example.net/colibri-ws/1/room/bob",
            "wss://user@jvb.example.net/colibri-ws/1/room/bob",
            "wss://other.example.net/anything",
        ] {
            assert!(bridge_url(&server, bad).is_none());
        }
        for address in [
            "127.0.0.1",
            "169.254.169.254",
            "10.0.0.1",
            "192.168.10.2",
            "::1",
            "fc00::1",
            "::ffff:127.0.0.1",
            "fe80::1",
        ] {
            assert!(!public_bridge_ip(address.parse()?));
        }
        assert!(public_bridge_ip("1.1.1.1".parse()?));
        assert!(public_bridge_ip("2606:4700:4700::1111".parse()?));
        Ok(())
    }
}
