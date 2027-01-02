use crate::{
    config::Instance,
    jingle::{self, Offer, H264},
    media::{ffi, Event, Events, MAX_GAIN_PERCENT},
    portal::{self, Screen},
    transport::{self, Packet, Sender},
    ui::{emit, Command, Join, Window},
};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use reqwest::Client;
use roxmltree::{Document, Node};
use serde_json::json;
use sha1::{Digest, Sha1};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    time::Duration,
};
use tokio::{
    sync::mpsc,
    time::{timeout, Instant},
};
use tokio_tungstenite::tungstenite::Utf8Bytes;

mod files;

const REACTIONS: &str = "urn:xmpp:reactions:0";
const REPLY: &str = "urn:xmpp:reply:0";
const DISCO_INFO: &str = "http://jabber.org/protocol/disco#info";
const SESSION: &str = "urn:ietf:params:xml:ns:xmpp-session";
const FEATURES: &[&str] = &[
    "http://jitsi.org/receive-multiple-video-streams",
    "http://jitsi.org/source-name",
    "urn:ietf:rfc:5761",
    "urn:ietf:rfc:5888",
    "urn:xmpp:jingle:1",
    "urn:xmpp:jingle:apps:dtls:0",
    "urn:xmpp:jingle:apps:rtp:1",
    "urn:xmpp:jingle:apps:rtp:audio",
    "urn:xmpp:jingle:apps:rtp:video",
    "urn:xmpp:jingle:transports:ice-udp:1",
    "urn:xmpp:ping",
    REACTIONS,
    REPLY,
];

fn capabilities(red: bool) -> impl Iterator<Item = &'static str> {
    red.then_some("http://jitsi.org/opus-red")
        .into_iter()
        .chain(FEATURES.iter().copied())
}

fn caps(red: bool) -> String {
    let identity = format!(
        "client/pc//Jitsi Native<{}<",
        capabilities(red).collect::<Vec<_>>().join("<")
    );
    STANDARD.encode(Sha1::digest(identity.as_bytes()))
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('\'', "&apos;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn tag<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.descendants()
        .find(|c| c.has_tag_name(name))
        .and_then(|n| n.text())
}

fn source_parts<'a>(name: &'a str, separator: &str) -> Option<(&'a str, &'a str)> {
    let (owner, index) = name.rsplit_once(separator)?;
    (!owner.is_empty() && !index.is_empty() && index.bytes().all(|c| c.is_ascii_digit()))
        .then_some((owner, index))
}

fn desktop(kind: &str) -> bool {
    matches!(kind, "desktop" | "desktop_high_fps")
}

fn message_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 512 && !id.chars().any(char::is_control)
}

fn chat_message(room: &str, text: &str, stanza: &str, actor: &str, quote: &str) -> String {
    let room = escape(room);
    let mut prefix = String::new();
    let mut reply = String::new();
    if !quote.is_empty() {
        prefix = format!("> {quote}\n");
        // XEP-0461 requires the room-assigned ID in a group chat.
        if message_id(stanza) && message_id(actor) {
            reply = format!(
                "<reply xmlns='{REPLY}' to='{room}/{}' id='{}'/>\
                 <fallback xmlns='urn:xmpp:fallback:0' for='{REPLY}'><body start='0' end='{}'/></fallback>",
                escape(actor), escape(stanza), prefix.chars().count()
            );
        }
    }
    format!(
        "<message xmlns='jabber:client' type='groupchat' to='{room}' id='{:x}'><body>{}{}</body>{reply}</message>",
        fastrand::u64(..), escape(&prefix), escape(text.trim())
    )
}

const EMOJI_PATTERN: &str = concat!(
    r"(?:\p{Regional_Indicator}{2}|[0-9#*]\u{FE0F}?\u{20E3}|\p{Emoji_Modifier}|",
    r"\u{1F3F4}[\u{E0061}-\u{E007A}]{5}\u{E007F}|",
    r"\p{Extended_Pictographic}\u{FE0F}?\p{Emoji_Modifier}?",
    r"(?:\u{200D}\p{Extended_Pictographic}\u{FE0F}?\p{Emoji_Modifier}?)*)"
);

fn is_emoji(text: &str) -> bool {
    static EMOJI: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(&format!("^{EMOJI_PATTERN}$")).unwrap());
    text.len() <= 128 && EMOJI.is_match(text)
}

fn formatted_message(body: &str) -> String {
    static PARTS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(&format!(
            r#"(?i:\b((?:https?://|www\.)[^\s<>"'\\\p{{Pi}}\p{{Pf}}\p{{Extended_Pictographic}}\p{{Control}}]+))|{EMOJI_PATTERN}+"#
        )).unwrap()
    });
    let mut html = String::new();
    let mut end = 0;
    for parts in PARTS.captures_iter(body) {
        let part = parts.get(0).unwrap();
        let before = &body[end..part.start()];
        if let Some(link) = parts.get(1) {
            let mut url = link
                .as_str()
                .trim_end_matches(['.', ',', '!', '?', ':', ';', '\u{2026}']);
            for (open, close) in [('(', ')'), ('[', ']')] {
                let extra = url
                    .matches(close)
                    .count()
                    .saturating_sub(url.matches(open).count());
                for _ in 0..extra {
                    let Some(shorter) = url.strip_suffix(close) else {
                        break;
                    };
                    url = shorter;
                }
            }
            let Ok(target) = crate::config::parse_url(url) else {
                continue;
            };
            html.push_str(&escape(before));
            html.push_str(&format!(
                r#"<a href="{}">{}</a>"#,
                escape(target.as_str()),
                escape(url)
            ));
            end = part.start() + url.len();
        } else {
            let size = if part.len() == body.len() { 7 } else { 5 };
            html.push_str(&escape(before));
            html.push_str(&format!(r#"<font size="{size}">{}</font>"#, part.as_str()));
            end = part.end();
        }
    }
    if end == 0 {
        return String::new();
    }
    html.push_str(&escape(&body[end..]));
    html.replace('\n', "<br>")
}

fn after(seconds: u64) -> Instant {
    Instant::now() + Duration::from_secs(seconds)
}

fn send(tx: &Sender, xml: String) -> Result<()> {
    tx.send(Packet::Stanza(xml))
        .context("Нет соединения с XMPP")
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Login,
    Auth,
    Restart,
    Bind { optional_session: bool },
    Session,
    Services,
    Focus,
    Joining,
    Lobby,
    Room,
}

enum ScreenWait {
    Packets,
    First(Instant),
    Retry(Instant),
    Receiving(Instant),
    Done,
}

enum IceChecks {
    Waiting,
    AwaitingAck(u64),
    Started,
}

struct Call {
    lossless: bool,
    downloads: HashMap<String, Download>,
    peer: cxx::UniquePtr<ffi::Media>,
    events: mpsc::UnboundedReceiver<Event>,
    offer: Offer,
    trickle_answer: Option<String>,
    bridge_candidate: Option<&'static str>,
    accept_id: u64,
    sid: String,
    from: String,
    bridge_id: Option<String>,
    bridge: Option<tokio::sync::watch::Sender<transport::VideoState>>,
    bridge_ready: bool,
    marks: Option<mpsc::Sender<String>>,
    waiting_for_screen: HashMap<String, ScreenWait>,
    refresh_screen: bool,
    checks: IceChecks,
    setup: Option<Setup>,
    connected_at: Option<Instant>,
    disconnected: Option<Instant>,
    tcp_limited: bool,
}

#[derive(Default)]
struct Download {
    last: Option<Instant>,
    severity: u8,
}

impl Download {
    fn recent(&self, now: Instant) -> bool {
        self.last
            .is_some_and(|t| now.duration_since(t) <= Duration::from_secs(15))
    }

    fn update(&mut self, loss: f64, now: Instant) {
        if self
            .last
            .is_some_and(|last| now.duration_since(last) < Duration::from_secs(1))
        {
            return;
        }
        if !self.recent(now) {
            self.severity = 0;
        }
        self.last = Some(now);
        self.severity = if loss >= 15.0 && self.severity >= 4 {
            5
        } else if loss >= 8.0 {
            4
        } else if loss >= 3.0 {
            (self.severity + 1).min(4)
        } else {
            self.severity.saturating_sub(1)
        };
    }

    fn limit(&self, now: Instant) -> u8 {
        if !self.recent(now) {
            return 100;
        }
        [100, 100, 75, 55, 35, 20][self.severity as usize]
    }
}

struct Setup {
    since: Instant,
    last_stall: Option<&'static str>,
    acknowledged: bool,
    local: bool,
    remote: bool,
    relay: bool,
    ice_ready: bool,
}

impl Setup {
    fn stalled(&self) -> &'static str {
        if self.ice_ready {
            "Согласование DTLS не завершено"
        } else if !self.acknowledged {
            "Нет подтверждения Jicofo"
        } else if !self.remote {
            "Нет ICE-адресов сервера"
        } else if !self.local {
            "Нет локальных ICE-адресов"
        } else if !self.relay {
            "Нет связи по ICE, нет адреса TURN"
        } else {
            "Нет связи по ICE через TURN"
        }
    }
}

impl Call {
    fn stable(&self) -> bool {
        self.connected_at
            .is_some_and(|at| at.elapsed() >= Duration::from_secs(10))
    }

    fn check_screens(&mut self, screens: &BTreeSet<String>, now: Instant) {
        let Some(bridge) = &self.bridge else {
            return;
        };
        self.waiting_for_screen
            .retain(|key, _| screens.contains(key));
        let mut paused = Vec::new();
        let mut starting = Vec::new();
        for key in screens {
            let source = key.replace('/', "-");
            if bridge.borrow().overrides.get(&source) == Some(&0) {
                self.waiting_for_screen.remove(key);
                continue;
            }
            let wait = self
                .waiting_for_screen
                .entry(key.clone())
                .or_insert_with(|| ScreenWait::First(now + Duration::from_secs(2)));
            match wait {
                ScreenWait::Packets => {
                    *wait = ScreenWait::Receiving(now + Duration::from_secs(2));
                    continue;
                }
                ScreenWait::Receiving(at) if now >= *at => {
                    if now.duration_since(*at) < Duration::from_secs(8) {
                        starting.push(source);
                    } else {
                        *wait = ScreenWait::Done;
                    }
                    continue;
                }
                ScreenWait::First(at) if now >= *at => {
                    *wait = ScreenWait::Retry(now + Duration::from_secs(4));
                }
                ScreenWait::Retry(at) if now >= *at => *wait = ScreenWait::Done,
                _ => continue,
            }
            paused.push(source);
        }
        bridge.send_if_modified(|state| {
            if state.paused == paused && state.starting == starting {
                return false;
            }
            if state.paused != paused {
                transport::video_log("paused screens", paused.len());
            }
            if state.starting != starting {
                transport::video_log("starting screens", starting.len());
            }
            state.paused = paused;
            state.starting = starting;
            true
        });
    }

    fn checks_deadline(&self) -> Option<Instant> {
        let setup = self.setup.as_ref()?;
        if matches!(self.checks, IceChecks::Started) {
            return None;
        }
        let wait = if self.bridge_candidate.is_some() && setup.acknowledged {
            Duration::from_millis(350)
        } else {
            Duration::from_secs(1)
        };
        Some(setup.since + wait)
    }

    fn start_checks(&mut self, reason: &'static str) {
        self.checks = IceChecks::Started;
        if !self.offer.candidates.is_empty() {
            transport::video_log(reason, self.offer.candidates.len());
        }
        for (index, candidate) in self.offer.candidates.drain(..) {
            self.peer.pin_mut().candidate(index, &candidate);
        }
    }

    fn jingle(&self, action: &str, data: &str, jid: &str) -> String {
        self.jingle_with_id(action, data, jid, fastrand::u64(..))
    }

    fn jingle_with_id(&self, action: &str, data: &str, jid: &str, id: u64) -> String {
        let from = escape(&self.from);
        let sid = escape(&self.sid);
        format!("<iq xmlns='jabber:client' to='{from}' type='set' id='{action}-{sid}-{id}'><jingle xmlns='urn:xmpp:jingle:1' action='{action}' sid='{sid}' initiator='{from}' responder='{}'>{data}</jingle></iq>",escape(jid))
    }
}

struct Occupant {
    native: bool,
    vp9: bool,
    hevc: bool,
    name: String,
    mic: bool,
    moderator: bool,
    cameras: Option<BTreeSet<String>>,
    audio: Vec<String>,
}

impl Occupant {
    fn supports(&self, mode: jingle::Desktop) -> bool {
        if mode.hevc {
            self.hevc
        } else {
            self.vp9
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum IceRoute {
    Auto,
    UdpRelay,
    Relay,
}

#[derive(Clone, Copy, PartialEq)]
enum UdpHint {
    None,
    Testing,
    Preferred,
    Failed,
}

fn udp_key(server: &Instance) -> String {
    STANDARD.encode(Sha1::digest(server.origin.as_bytes()))
}

fn recent_udp(path: &str, server: &Instance) -> bool {
    !path.is_empty()
        && std::fs::metadata(path).is_ok_and(|file| {
            file.len() <= 64
                && file.modified().is_ok_and(|time| {
                    time.elapsed()
                        .is_ok_and(|age| age < Duration::from_secs(30 * 60))
                })
        })
        && std::fs::read_to_string(path).is_ok_and(|key| key == udp_key(server))
}

impl IceRoute {
    fn for_offer(self, mode: &str, servers: &[String]) -> Self {
        match mode {
            "1" if self == Self::UdpRelay && udp_relay(servers).is_some() => Self::UdpRelay,
            "1" => Self::Relay,
            "udp" if self != Self::Relay && udp_relay(servers).is_some() => Self::UdpRelay,
            "udp" => Self::Relay,
            _ if self == Self::UdpRelay && udp_relay(servers).is_none() => Self::Auto,
            _ if self == Self::Relay && relay(servers).is_err() => Self::Auto,
            _ => self,
        }
    }

    fn next(self, mode: &str, servers: &[String]) -> Option<Self> {
        let preferred = relay(servers).ok()?;
        match self {
            Self::Auto if udp_relay(servers).is_some() => Some(Self::UdpRelay),
            Self::Relay
                if mode == "1" && udp_relay(servers).is_some_and(|udp| udp != preferred) =>
            {
                Some(Self::UdpRelay)
            }
            Self::UdpRelay if udp_relay(servers) == Some(preferred) => None,
            Self::Auto | Self::UdpRelay => Some(Self::Relay),
            Self::Relay if mode.is_empty() => Some(Self::Auto),
            Self::Relay => None,
        }
    }
}

struct Room<'a> {
    window: &'a Window,
    server: &'a Instance,
    join: Join,
    tx: Sender,
    stage: Stage,
    reconnecting: bool,
    changed_endpoint: bool,
    reconnect_cause: Option<&'static str>,
    had_media: bool,
    endpoint: String,
    jid: String,
    focus_user: String,
    focus_muc: String,
    room_check_at: Instant,
    mic_retry_at: Instant,
    room_ping: Option<(String, bool)>,
    check_time_on_first_peer: bool,
    files: files::Sharing,
    lobby: String,
    retry: Option<Instant>,
    call: Option<Call>,
    screen: Option<Screen>,
    screen_share: cxx::SharedPtr<ffi::ScreenShare>,
    chooser: tokio::task::JoinSet<Result<Option<Screen>>>,
    screen_height: u32,
    share_rtt: bool,
    tasks: tokio::task::JoinSet<Option<()>>,
    ice_servers: Vec<String>,
    route: IceRoute,
    udp_hint: UdpHint,
    tried_udp_on_stall: bool,
    last_auto_failure: Option<Instant>,
    early_failures: u8,
    restart_allowed: Instant,
    pending_restart: Option<String>,
    restarting_until: Option<Instant>,
    moderator: bool,
    hand: u128,
    users: HashMap<String, Occupant>,
    levels: BTreeMap<String, u32>,
    solo: BTreeSet<String>,
    video: BTreeMap<String, (i32, bool)>,
    // Keep retired SSRCs until the session ends to ignore queued frames
    sources: HashMap<u32, Option<String>>,
    screens: BTreeSet<String>,
    votes: VecDeque<(String, Vec<String>)>,
}

impl<'a> Room<'a> {
    fn new(window: &'a Window, server: &'a Instance, join: Join, tx: Sender) -> Self {
        Self {
            window,
            server,
            join,
            tx,
            stage: Stage::Login,
            reconnecting: false,
            changed_endpoint: false,
            reconnect_cause: None,
            had_media: false,
            endpoint: format!("{:08x}", fastrand::u32(..)),
            jid: String::new(),
            focus_user: String::new(),
            focus_muc: String::new(),
            room_check_at: after(8),
            mic_retry_at: Instant::now(),
            room_ping: None,
            check_time_on_first_peer: false,
            files: files::Sharing::default(),
            lobby: String::new(),
            retry: None,
            call: None,
            screen: None,
            screen_share: ffi::new_screen_share(),
            chooser: tokio::task::JoinSet::new(),
            screen_height: 0,
            share_rtt: false,
            tasks: tokio::task::JoinSet::new(),
            ice_servers: Vec::new(),
            route: IceRoute::Auto,
            udp_hint: UdpHint::None,
            tried_udp_on_stall: false,
            last_auto_failure: None,
            early_failures: 0,
            restart_allowed: Instant::now(),
            pending_restart: None,
            restarting_until: None,
            moderator: false,
            hand: 0,
            users: HashMap::new(),
            levels: BTreeMap::new(),
            solo: BTreeSet::new(),
            video: BTreeMap::new(),
            sources: HashMap::new(),
            screens: BTreeSet::new(),
            votes: VecDeque::new(),
        }
    }

    fn resume_route(&self, call: &Call) -> IceRoute {
        if call.tcp_limited && udp_relay(&self.ice_servers).is_some() {
            IceRoute::UdpRelay
        } else {
            self.route
        }
    }

    fn reconnect(&mut self, tx: Sender, attempt: u32) {
        if !self.files.jobs.is_empty() {
            emit(
                self.window,
                "warning",
                "Связь прервалась во время передачи файла",
            );
        }
        let cause = self.reconnect_cause.unwrap_or("manual");
        emit(
            self.window,
            "reconnecting",
            json!([attempt, cause]).to_string(),
        );
        let resume_relay = self.route != IceRoute::Auto
            && match &self.call {
                Some(call) => call.stable() && call.disconnected.is_none(),
                // XMPP can close during a route change
                None => {
                    self.had_media
                        && (self.reconnecting
                            || self.early_failures >= 3
                            || self.restarting_until.is_some()
                            || self.pending_restart.is_some())
                }
            };
        if let Some(call) = self.call.take() {
            if resume_relay {
                self.route = self.resume_route(&call);
            }
            drop(call);
            self.renew_screen();
        }
        // Keep user choices, discard all session-specific addresses and tasks
        *self = Self {
            reconnecting: true,
            had_media: resume_relay,
            tried_udp_on_stall: self.tried_udp_on_stall,
            last_auto_failure: self.last_auto_failure,
            route: if resume_relay {
                self.route
            } else {
                IceRoute::Auto
            },
            endpoint: std::mem::take(&mut self.endpoint),
            screen: self.screen.take(),
            screen_share: self.screen_share.clone(),
            chooser: std::mem::take(&mut self.chooser),
            screen_height: self.screen_height,
            share_rtt: self.share_rtt,
            hand: self.hand,
            levels: std::mem::take(&mut self.levels),
            solo: std::mem::take(&mut self.solo),
            video: std::mem::take(&mut self.video),
            votes: std::mem::take(&mut self.votes),
            ..Self::new(self.window, self.server, std::mem::take(&mut self.join), tx)
        };
    }

    fn receive(&mut self, xml: &str) -> Result<()> {
        let doc = Document::parse(xml).context("Ошибка XML от сервера")?;
        let root = doc.root_element();
        if root.has_tag_name("body") {
            for n in root.children().filter(Node::is_element) {
                self.handle(n)?;
            }
        } else {
            self.handle(root)?;
        }
        Ok(())
    }

    fn status(&self, s: &'static str) {
        emit(self.window, "status", s);
    }

    fn focus(&mut self) -> Result<()> {
        self.stage = Stage::Focus;
        self.retry = None;
        self.status("Запрос конференции...");
        let s = self.server;
        let token = if s.token.is_empty() {
            String::new()
        } else {
            format!(" token='{}'", escape(&s.token))
        };
        send(&self.tx,format!("<iq xmlns='jabber:client' to='{}' id='focus' type='set'><conference xmlns='http://jitsi.org/protocol/focus' room='{}' machine-uid='{}'{token}><property name='rtcstatsEnabled' value='false'/></conference></iq>",s.focus,s.jid(),self.endpoint))
    }

    fn quality(&mut self, height: u32) {
        if !matches!(height, 0 | 360 | 720 | 900 | 1080) || self.screen_height == height {
            return;
        }
        self.screen_height = height;
        if let Some(call) = &mut self.call {
            call.peer.pin_mut().quality(height);
        }
        self.sync_video();
    }

    fn sync_mix(&mut self) {
        if let Some(call) = &mut self.call {
            for (&ssrc, owner) in &self.sources {
                if let Some(id) = owner.as_ref().filter(|s| !s.contains('/')) {
                    let volume = if self.solo.is_empty() || self.solo.contains(id) {
                        self.levels.get(id).copied().unwrap_or(100)
                    } else {
                        0
                    };
                    call.peer.pin_mut().volume(ssrc, volume);
                }
            }
        }
        self.sync_video();
    }

    fn mix(&mut self, key: &str, volume: u32, solo: bool) {
        let Some(id) = key
            .strip_prefix("peer:")
            .filter(|id| self.reconnecting || self.users.contains_key(*id))
        else {
            return;
        };
        self.levels
            .insert(id.to_owned(), volume.min(MAX_GAIN_PERCENT));
        if solo {
            self.solo.insert(id.to_owned());
        } else {
            self.solo.remove(id);
        }
        self.sync_mix();
    }

    fn receive_video(&mut self, key: &str, height: i32, priority: bool) {
        let Some(id) = key.strip_prefix("peer:") else {
            return;
        };
        if !matches!(height, -1 | 0 | 180 | 360 | 720 | 900 | 1080)
            || !(self.reconnecting || self.users.contains_key(id) || self.screens.contains(id))
        {
            return;
        }
        if matches!(self.video.get(id), Some((0, _))) {
            if let Some(call) = &mut self.call {
                call.waiting_for_screen.remove(id);
            }
        }
        if height == -1 && !priority {
            self.video.remove(id);
        } else {
            self.video
                .insert(id.to_owned(), (height, priority && height != 0));
        }
        if self.reconnecting {
            return;
        }
        if self
            .call
            .as_ref()
            .and_then(|c| c.bridge.as_ref())
            .is_none_or(|b| b.is_closed())
        {
            emit(
                self.window,
                "warning",
                "Мост недоступен. Изменить качество на сервере не удалось",
            );
        }
        self.sync_video();
    }

    fn sync_video(&self) {
        if let Some(bridge) = self.call.as_ref().and_then(|c| c.bridge.as_ref()) {
            let mut state = transport::VideoState {
                camera: self.join.camera,
                desktop: self.screen.is_some(),
                screen_height: self.screen_height,
                paused: Vec::new(),
                screens: self
                    .screens
                    .iter()
                    .map(|name| name.replace('/', "-"))
                    .collect(),
                ..Default::default()
            };
            for (key, &(height, priority)) in &self.video {
                let mut add = |name: String| {
                    if priority {
                        state.priority.push(name.clone());
                    }
                    state.overrides.insert(name, height);
                };
                if key.contains('/') {
                    add(key.replace('/', "-"));
                } else if let Some(cams) = self.users.get(key).and_then(|u| u.cameras.as_ref()) {
                    for cam in cams {
                        add(cam.replace('/', "-"));
                    }
                } else {
                    let name = format!("{key}-v0");
                    if !state.screens.contains(&name) {
                        add(name);
                    }
                }
            }
            let include = !self.solo.is_empty();
            let mut list = Vec::new();
            for (id, user) in &self.users {
                let audible =
                    self.levels.get(id) != Some(&0) && (!include || self.solo.contains(id));
                if audible == include {
                    list.extend_from_slice(&user.audio);
                }
            }
            list.sort_unstable();
            if include || !list.is_empty() {
                state.audio = Some((include, list));
            }
            bridge.send_if_modified(|old| {
                if self.call.as_ref().is_some_and(|c| c.bridge_ready) {
                    for name in &old.starting {
                        if state.screens.contains(name) && state.overrides.get(name) != Some(&0) {
                            state.starting.push(name.clone());
                        }
                    }
                }
                if *old == state {
                    return false;
                }
                *old = state;
                true
            });
        }
    }

    fn clear_screens(&mut self, id: &str) -> bool {
        let before = self.screens.len();
        self.screens.retain(|key| key.split('/').next() != Some(id));
        self.screens.len() != before
    }

    fn video_key(&mut self, owner: &str, source: Node) -> String {
        let index = source
            .attribute("name")
            .and_then(|name| source_parts(name, "-v"))
            .map(|p| p.1);
        let kind = source.attribute("videoType");
        let cameras = self.users.get(owner).and_then(|user| user.cameras.as_ref());
        if index.is_none() && kind.map_or(cameras.is_some_and(BTreeSet::is_empty), desktop) {
            let mut active = self
                .screens
                .iter()
                .filter(|key| key.split('/').next() == Some(owner));
            if let (Some(key), None) = (active.next(), active.next()) {
                return key.clone();
            }
        }
        let index = index.unwrap_or("0");
        let key = format!("{owner}/v{index}");
        if cameras.is_none() && kind.map_or(index != "0", desktop) {
            self.screens.insert(key.clone());
        }
        key
    }

    fn show_screens(&mut self) {
        self.video
            .retain(|key, _| !key.contains('/') || self.screens.contains(key));
        transport::video_log("announced screens", self.screens.len());
        transport::video_log(
            "mapped screen ssrcs",
            self.sources
                .values()
                .flatten()
                .filter(|s| self.screens.contains(*s))
                .count(),
        );
        let screens: Vec<_> = self
            .screens
            .iter()
            .filter_map(|key| {
                let (owner, _) = key.split_once('/')?;
                let user = self.users.get(owner)?;
                Some(json!([format!("peer:{key}"), user.name]))
            })
            .collect();
        emit(self.window, "screens", json!(screens).to_string());
        self.sync_video();
    }

    fn presence(&self, initial: bool) -> Result<()> {
        if !initial && self.stage != Stage::Room {
            return Ok(());
        }
        let id = &self.endpoint;
        let mut x = String::new();
        if initial {
            x.push_str("<x xmlns='http://jabber.org/protocol/muc'>");
            if !self.join.password.is_empty() {
                ensure!(
                    self.server.origin.starts_with("https://"),
                    "Для пароля комнаты нужна ссылка HTTPS"
                );
                x.push_str(&format!(
                    "<password>{}</password>",
                    escape(&self.join.password)
                ));
            }
            x.push_str("</x>");
        }
        let audio = !self.join.mic;
        let sharing = self.screen.is_some() && self.call.is_some();
        let video = !self.join.camera && !sharing;
        self.sync_video();
        let mut info = json!({
            format!("{id}-a0"):{"muted":audio},
            format!("{id}-v0"):{"muted":!self.join.camera,"videoType":"camera"}
        });
        if sharing {
            info[format!("{id}-v1")] = json!({"muted":false,"videoType":"desktop"});
        }
        let hand = self.hand;
        let mut codecs = String::from("vp8");
        if let Some(call) = &self.call {
            if call.offer.h264 != 0 {
                codecs = if call.offer.extra_vp8 != 0 {
                    "h264,vp8"
                } else {
                    "h264"
                }
                .into();
            } else if call.offer.extra_h264.is_some() {
                codecs.push_str(",h264");
            }
            if let Some(mode) = call.offer.desktop {
                codecs.push_str(if mode.hevc { ",h265" } else { ",vp9" });
            }
        }
        send(&self.tx,format!("<presence xmlns='jabber:client' to='{}/{id}'>{x}<c xmlns='http://jabber.org/protocol/caps' hash='sha-1' node='urn:jitsi-native' ver='{}'/><nick xmlns='http://jabber.org/protocol/nick'>{}</nick><audiomuted xmlns='http://jitsi.org/jitmeet/audio'>{audio}</audiomuted><videomuted xmlns='http://jitsi.org/jitmeet/video'>{video}</videomuted><jitsi_participant_codecList>{codecs}</jitsi_participant_codecList><jitsi_participant_raisedHand>{hand}</jitsi_participant_raisedHand><SourceInfo xmlns='http://jitsi.org/jitmeet'>{info}</SourceInfo></presence>",self.server.jid(),caps(self.join.audio.red),escape(&self.join.name)))
    }

    fn raise_hand(&mut self, up: bool) -> Result<()> {
        if self.stage != Stage::Room {
            return Ok(());
        }
        self.hand = if up {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis()
        } else {
            0
        };
        self.presence(false)?;
        emit(self.window, "hand", up.to_string());
        Ok(())
    }

    fn moderate(&self, action: &str, key: &str) -> Result<()> {
        let warn = |text| emit(self.window, "warning", text);
        if self.stage != Stage::Room || !self.moderator {
            warn("Нужны права модератора");
            return Ok(());
        }
        let room = self.server.jid();
        let request = |target: &str, body: String| {
            let seq = fastrand::u64(..);
            send(
                &self.tx,
                format!(
                    "<iq xmlns='jabber:client' type='set' to='{}' id='moderate-{seq}'>{body}</iq>",
                    escape(target)
                ),
            )
        };
        let mute = |id: &str, media: &str| {
            if self.focus_muc.is_empty() {
                warn("Ожидание подключения Jicofo");
                return Ok(());
            }
            request(
                &self.focus_muc,
                format!(
                    "<mute xmlns='http://jitsi.org/jitmeet/{media}' jid='{}/{}'>true</mute>",
                    escape(&room),
                    escape(id)
                ),
            )
        };
        if action == "mute-all" {
            for (id, person) in &self.users {
                if person.mic {
                    mute(id, "audio")?;
                }
            }
            return Ok(());
        }
        let Some(id) = key.strip_prefix("peer:") else {
            return Ok(());
        };
        let Some(person) = self.users.get(id) else {
            warn("Участник уже вышел");
            return Ok(());
        };
        match action {
            "audio" | "video" => mute(id, action),
            "kick" | "promote" => {
                if action == "promote" && person.moderator {
                    return Ok(());
                }
                let role = if action == "kick" {
                    "none"
                } else {
                    "moderator"
                };
                request(&room, format!("<query xmlns='http://jabber.org/protocol/muc#admin'><item nick='{}' role='{role}'/></query>",escape(id)))
            }
            _ => Ok(()),
        }
    }

    fn renew_screen(&mut self) {
        if let Some(screen) = self.screen.take() {
            self.chooser.spawn(screen.reopen());
        }
    }

    fn report_screen(&self) {
        let state = if ffi::screen_paused(&self.screen_share) {
            "paused"
        } else if self.screen.is_none() || self.call.is_none() {
            "ready"
        } else {
            "on"
        };
        emit(self.window, "share", state);
    }

    fn pause_screen(&mut self, paused: bool) {
        if self.screen.is_none() && self.chooser.is_empty() {
            return;
        }
        ffi::pause_screen(&self.screen_share, paused);
        if let Some(call) = self.call.as_mut().filter(|_| !paused) {
            call.peer.pin_mut().refresh_screen();
        }
        self.report_screen();
    }

    fn sound(&mut self, name: &str) {
        if let Some(call) = &mut self.call {
            let Some((pcm, chat)) = crate::media::notification_pcm(name) else {
                return;
            };
            match call.peer.pin_mut().chime(pcm, chat) {
                Ok(true) => return,
                Ok(false) => {}
                Err(error) => {
                    emit(self.window, "warning", error.to_string());
                    return;
                }
            }
        }
        emit(self.window, "sound", name);
    }

    fn prepare_share(&mut self, selecting: bool) {
        if let Some(call) = &mut self.call {
            call.peer.pin_mut().prepare_screen(selecting);
        }
    }

    fn start_screen(&mut self) -> Result<()> {
        let Some(screen) = &self.screen else {
            return Ok(());
        };
        let Some(call) = &mut self.call else {
            self.report_screen();
            return Ok(());
        };
        let mut start = || -> Result<()> {
            if call.lossless {
                let mode = call
                    .offer
                    .desktop
                    .context("Сервер или кодировщик не поддерживает показ без потерь")?;
                ensure!(
                    self.users.values().all(|u| u.supports(mode)),
                    "Не все участники подтвердили поддержку {}. Показ без потерь не запущен",
                    mode.codec()
                );
            }
            let body = call.offer.screen(&self.endpoint)?;
            let (fd, node, serial) = screen.target();
            call.peer
                .pin_mut()
                .screen(fd, node, serial, self.screen_share.clone())?;
            send(&self.tx, call.jingle("source-add", &body, &self.jid))
        };
        if let Err(e) = start() {
            emit(self.window, "warning", e.to_string());
            return self.stop_screen();
        }
        self.report_screen();
        self.presence(false)
    }

    fn stop_screen(&mut self) -> Result<()> {
        self.chooser = tokio::task::JoinSet::new();
        self.prepare_share(false);
        self.screen_share = ffi::new_screen_share();
        if let Some(screen) = self.screen.take() {
            if let Some(call) = self.call.as_mut() {
                call.peer
                    .pin_mut()
                    .screen(-1, 0, 0, cxx::SharedPtr::null())?;
                if let Ok(body) = call.offer.screen(&self.endpoint) {
                    send(&self.tx, call.jingle("source-remove", &body, &self.jid))?;
                }
            }
            self.tasks.spawn(screen.close());
            self.presence(false)?;
        }
        emit(self.window, "share", "off");
        Ok(())
    }

    fn audio(&mut self, change: ffi::AudioChange, options: ffi::AudioOptions) -> Result<()> {
        // Keep the negotiated Opus settings through media restarts.
        self.join.audio.auto_mic = options.auto_mic;
        if let Some(call) = &mut self.call {
            call.peer.pin_mut().update_audio(change);
        }
        if self.join.audio.echo_cancel == options.echo_cancel
            && self.join.audio.noise_suppression == options.noise_suppression
        {
            return Ok(());
        }
        self.join.audio.echo_cancel = options.echo_cancel;
        self.join.audio.noise_suppression = options.noise_suppression;
        if let Some(call) = &mut self.call {
            if let Err(error) = call
                .peer
                .pin_mut()
                .filters(options.echo_cancel, options.noise_suppression)
            {
                emit(self.window, "warning", error.to_string());
                return self.devices(false, self.join.camera);
            }
        }
        Ok(())
    }

    fn input_lost(&mut self, failed: bool) -> Result<()> {
        if !self.join.mic {
            return Ok(());
        }
        if self.join.audio.auto_mic {
            if Instant::now() >= self.mic_retry_at {
                self.mic_retry_at = after(5);
                if let Some(call) = &mut self.call {
                    call.peer.pin_mut().capture(false, false)?;
                }
                emit(
                    self.window,
                    "warning",
                    "Микрофон отключён. Переключаемся на системный.",
                );
                return self.devices(true, self.join.camera);
            }
            if !failed {
                return Ok(());
            }
        }
        emit(
            self.window,
            "warning",
            "Микрофон недоступен. Передача звука выключена.",
        );
        self.devices(false, self.join.camera)
    }

    fn devices(&mut self, mic: bool, camera: bool) -> Result<()> {
        self.join.mic = mic;
        self.join.camera = camera;
        if let Some(call) = self.call.as_mut() {
            for (video, on) in [(false, mic), (true, camera)] {
                if let Err(e) = call.peer.pin_mut().capture(video, on) {
                    if video {
                        self.join.camera = false;
                    } else {
                        self.join.mic = false;
                    }
                    emit(
                        self.window,
                        if video { "camera-error" } else { "warning" },
                        e.to_string(),
                    );
                }
            }
        }
        emit(
            self.window,
            "devices",
            json!([self.join.mic, self.join.camera]).to_string(),
        );
        self.presence(false)
    }

    fn handle(&mut self, n: Node) -> Result<()> {
        match (n.tag_name().name(), &self.stage) {
            ("features", Stage::Login) => {
                let supports = |name| {
                    n.descendants()
                        .any(|c| c.has_tag_name("mechanism") && c.text() == Some(name))
                };
                let auth = if let Some((login, secret)) = self.join.account.take() {
                    ensure!(
                        self.server.websocket.scheme() == "wss"
                            && self.server.bosh.scheme() == "https",
                        "Для входа нужен TLS"
                    );
                    ensure!(
                        supports("PLAIN"),
                        "Сервер не поддерживает XMPP PLAIN через TLS"
                    );
                    let user = login
                        .split_once('@')
                        .map_or(login.as_str(), |(name, _)| name);
                    ensure!(
                        !user.is_empty() && !user.contains('\0') && !secret.contains('\0'),
                        "Проверьте логин и пароль"
                    );
                    let data = STANDARD.encode(format!("\0{user}\0{secret}"));
                    format!("<auth xmlns='urn:ietf:params:xml:ns:xmpp-sasl' mechanism='PLAIN'>{data}</auth>")
                } else {
                    ensure!(supports("ANONYMOUS"), "Сервер требует учётную запись XMPP");
                    "<auth xmlns='urn:ietf:params:xml:ns:xmpp-sasl' mechanism='ANONYMOUS'/>".into()
                };
                self.stage = Stage::Auth;
                send(&self.tx, auth)
            }
            ("success", Stage::Auth) => {
                self.stage = Stage::Restart;
                self.tx.send(Packet::Open)?;
                Ok(())
            }
            ("features", Stage::Restart) => {
                let optional_session = n.children().any(|s| {
                    s.has_tag_name((SESSION, "session"))
                        && s.children().any(|c| c.has_tag_name((SESSION, "optional")))
                });
                self.stage = Stage::Bind { optional_session };
                send(&self.tx,"<iq xmlns='jabber:client' type='set' id='bind'><bind xmlns='urn:ietf:params:xml:ns:xmpp-bind'/></iq>".into())
            }
            ("iq", _) => self.iq(n),
            ("presence", _) => self.participant(n),
            ("message", _) => self.message(n),
            ("failure", _) => bail!("Сервер отклонил вход. Проверьте учётные данные или токен"),
            ("close", _) => {
                self.reconnect_cause.get_or_insert("xmpp-close");
                Ok(())
            }
            ("error", _)
                if n.children().any(|e| {
                    e.has_tag_name("connection-timeout") || e.has_tag_name("system-shutdown")
                }) =>
            {
                self.reconnect_cause = Some("xmpp-stream-error");
                Ok(())
            }
            ("error", _) => {
                bail!("XMPP: {}", tag(n, "text").unwrap_or("соединение закрыто"))
            }
            _ => Ok(()),
        }
    }

    fn discover_services(&self, version: u8) -> Result<()> {
        let host = &self.server.services_domain;
        send(&self.tx,format!("<iq xmlns='jabber:client' type='get' to='{host}' id='services-{version}'><services xmlns='urn:xmpp:extdisco:{version}'/></iq>"))
    }

    fn request_room_info(&self) -> Result<()> {
        send(&self.tx, format!(
            "<iq xmlns='jabber:client' type='get' to='{}' id='room-info'><query xmlns='{DISCO_INFO}'/></iq>",
            escape(&self.server.jid())
        ))
    }

    // The XMPP connection can outlive room membership (XEP-0410)
    fn check_membership(&mut self) -> Result<()> {
        if Instant::now() < self.room_check_at {
            return Ok(());
        }
        let retry = match &self.room_ping {
            None => false,
            Some((_, false)) => true,
            Some((_, true)) => {
                self.reconnect_cause = Some("room-ping-timeout");
                return Ok(());
            }
        };
        let id = format!("room-ping-{:x}", fastrand::u64(..));
        send(&self.tx, format!(
            "<iq xmlns='jabber:client' type='get' to='{}/{}' id='{id}'><ping xmlns='urn:xmpp:ping'/></iq>",
            escape(&self.server.jid()), self.endpoint
        ))?;
        self.room_ping = Some((id, retry));
        self.room_check_at = after(10);
        Ok(())
    }

    fn iq(&mut self, n: Node) -> Result<()> {
        let id = n.attribute("id").unwrap_or("");
        let from = n.attribute("from").unwrap_or("");
        let typ = n.attribute("type").unwrap_or("");
        let reply = |body: &str| {
            send(
                &self.tx,
                format!(
                    "<iq xmlns='jabber:client' id='{}' to='{}' type='result'>{body}</iq>",
                    escape(id),
                    escape(from)
                ),
            )
        };
        if typ == "get" {
            if let Some(q) = n.children().find(|n| n.has_tag_name((DISCO_INFO, "query"))) {
                let features = capabilities(self.join.audio.red)
                    .map(|f| format!("<feature var='{f}'/>"))
                    .collect::<String>();
                let node = q
                    .attribute("node")
                    .map(|v| format!(" node='{}'", escape(v)))
                    .unwrap_or_default();
                return reply(&format!("<query xmlns='{DISCO_INFO}'{node}><identity category='client' type='pc' name='Jitsi Native'/>{features}</query>"));
            }
            if n.children().any(|n| n.has_tag_name("ping")) {
                return reply("");
            }
        }
        if typ == "set" {
            if self.stage == Stage::Room && !from.is_empty() && from == self.focus_muc {
                if let Some(mute) = n.children().find(|c| {
                    c.has_tag_name(("http://jitsi.org/jitmeet/audio", "mute"))
                        || c.has_tag_name(("http://jitsi.org/jitmeet/video", "mute"))
                }) {
                    reply("")?;
                    if mute.text() == Some("true") {
                        let audio =
                            mute.tag_name().namespace() == Some("http://jitsi.org/jitmeet/audio");
                        self.devices(self.join.mic && !audio, self.join.camera && audio)?;
                        emit(
                            self.window,
                            "warning",
                            if audio {
                                "Модератор выключил ваш микрофон"
                            } else {
                                "Модератор выключил вашу камеру"
                            },
                        );
                    }
                    return Ok(());
                }
            }
            if let Some(j) = n
                .children()
                .find(|c| c.has_tag_name(("urn:xmpp:jingle:1", "jingle")))
            {
                if self.stage == Stage::Room
                    && !from.is_empty()
                    && (from == self.focus_muc || self.is_focus(from))
                {
                    reply("")?;
                    return self.jingle(j, from);
                }
            }
            return send(&self.tx,format!("<iq xmlns='jabber:client' type='error' to='{}' id='{}'><error type='cancel'><service-unavailable xmlns='urn:ietf:params:xml:ns:xmpp-stanzas'/></error></iq>",escape(from),escape(id)));
        }
        if typ != "result" && typ != "error" {
            return Ok(());
        }
        if self
            .room_ping
            .as_ref()
            .is_some_and(|(pending, _)| pending == id)
            && from == format!("{}/{}", self.server.jid(), self.endpoint)
        {
            if typ == "error" {
                let condition = n
                    .children()
                    .filter(|e| e.has_tag_name("error"))
                    .flat_map(|error| error.children())
                    .find(|e| {
                        e.tag_name().namespace() == Some("urn:ietf:params:xml:ns:xmpp-stanzas")
                            && !e.has_tag_name("text")
                    });
                match condition.map(|e| e.tag_name().name()) {
                    Some("service-unavailable" | "feature-not-implemented" | "item-not-found") => {}
                    Some("remote-server-not-found" | "remote-server-timeout") | None => {
                        return Ok(())
                    }
                    Some(_) => {
                        self.reconnect_cause = Some("room-ping-rejected");
                        return Ok(());
                    }
                }
            }
            self.room_ping = None;
            self.room_check_at = after(8);
            return Ok(());
        }
        if id == "focus"
            && self.stage == Stage::Focus
            && (from.is_empty() || from == self.server.focus)
        {
            let conf = n.children().find(|c| c.has_tag_name("conference"));
            if n.descendants().any(|c| c.has_tag_name("not-authorized"))
                || (typ == "result" && conf.and_then(|c| c.attribute("ready")) == Some("false"))
            {
                self.status("Ждём организатора...");
                self.retry = Some(after(5));
                return Ok(());
            }
            ensure!(
                typ == "result",
                "Jicofo: {}",
                tag(n, "text").unwrap_or("не удалось открыть комнату")
            );
            let c = conf.context("Некорректный ответ Jicofo")?;
            self.focus_user = c
                .attribute("focusjid")
                .unwrap_or_default()
                .split('/')
                .next()
                .unwrap_or_default()
                .to_owned();
            self.stage = Stage::Joining;
            self.status("Вход в комнату...");
            return self.presence(true);
        }
        if self.server.files.is_some()
            && (from == self.server.services_domain || from.is_empty())
            && self.file_iq(n, id, typ)
        {
            return Ok(());
        }
        let reply_to = |action: &str| {
            self.call.as_ref().is_some_and(|c| {
                c.from == from
                    && id
                        .rsplit_once('-')
                        .is_some_and(|(key, _)| key == format!("{action}-{}", c.sid))
            })
        };
        match (id, &self.stage) {
            ("room-info", Stage::Room) if typ == "result" && from == self.server.jid() => {
                let query = n.children().find(|q| q.has_tag_name((DISCO_INFO, "query")));
                let field = |key: &str| {
                    query
                        .and_then(|q| {
                            q.descendants().find(|f| {
                                f.has_tag_name(("jabber:x:data", "field"))
                                    && f.attribute("var") == Some(key)
                            })
                        })
                        .and_then(|f| tag(f, "value"))
                };
                if let Some(id) = field("muc#roominfo_meetingId").filter(|s| !s.is_empty()) {
                    self.file_meeting(id);
                    let mut code = String::new();
                    for byte in &Sha1::digest(id)[..5] {
                        use std::fmt::Write;
                        write!(code, "{byte:02x}")?;
                    }
                    emit(self.window, "meeting-code", code);
                }
                let start = field("muc#roominfo_created_timestamp")
                    .and_then(|v| v.trim().parse::<u64>().ok());
                if let Some(ms) = start.filter(|&ms| ms >= 1_000_000_000_000) {
                    self.check_time_on_first_peer = false;
                    emit(self.window, "meeting-start", ms.to_string());
                }
                Ok(())
            }
            _ if typ == "error"
                && id.starts_with("moderate-")
                && (from == self.server.jid() || from == self.focus_muc) =>
            {
                emit(
                    self.window,
                    "warning",
                    "Сервер отклонил действие модератора",
                );
                Ok(())
            }
            ("bind", Stage::Bind { optional_session }) => {
                self.jid = tag(n, "jid").context("Сервер не выдал XMPP-адрес")?.into();
                if *optional_session {
                    return self.start_discovery();
                }
                self.stage = Stage::Session;
                send(&self.tx,format!("<iq xmlns='jabber:client' type='set' id='session'><session xmlns='{SESSION}'/></iq>"))
            }
            ("session", Stage::Session) => self.start_discovery(),
            ("services-2" | "services-1", _)
                if from == self.server.services_domain || from.is_empty() =>
            {
                if typ == "error" && id == "services-2" {
                    return self.discover_services(1);
                }
                if typ == "result" {
                    self.ice_servers = n
                        .descendants()
                        .filter(|x| x.has_tag_name("service"))
                        .filter_map(ice_server)
                        .collect();
                }
                if self.stage == Stage::Services {
                    return self.focus();
                }
                Ok(())
            }
            _ if typ == "error" && reply_to("source-add") => {
                emit(self.window, "warning", "Сервер отклонил второй видеопоток");
                self.stop_screen()
            }
            _ if typ == "result" && reply_to("transport-info") => {
                if let Some(call) = self.call.as_mut().filter(|c| {
                    matches!(c.checks, IceChecks::AwaitingAck(expected)
                        if id.ends_with(&format!("-{expected}")))
                }) {
                    call.start_checks("ICE checks after ack");
                }
                Ok(())
            }
            _ if reply_to("session-accept") => {
                let Some(call) = self
                    .call
                    .as_mut()
                    .filter(|c| id.ends_with(&format!("-{}", c.accept_id)))
                else {
                    return Ok(());
                };
                ensure!(typ == "result", "Jicofo отклонил медиасеанс");
                if let Some(setup) = &mut call.setup {
                    setup.acknowledged = true;
                    if call.trickle_answer.is_none() && matches!(call.checks, IceChecks::Waiting) {
                        call.start_checks("ICE checks after accept");
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn start_discovery(&mut self) -> Result<()> {
        self.stage = Stage::Services;
        if self.server.files.is_some() {
            send(&self.tx, format!("<iq xmlns='jabber:client' type='get' to='{}' id='file-service'><query xmlns='{DISCO_INFO}'/></iq>", self.server.services_domain))?;
        }
        self.status("Поиск серверов ICE...");
        self.retry = Some(after(2));
        self.discover_services(2)
    }

    fn is_focus(&self, jid: &str) -> bool {
        !self.focus_user.is_empty()
            && (jid == self.focus_user
                || jid
                    .strip_prefix(&self.focus_user)
                    .is_some_and(|s| s.starts_with('/')))
    }

    fn participant(&mut self, n: Node) -> Result<()> {
        let from = n.attribute("from").unwrap_or("");
        let (jid, id) = from.split_once('/').unwrap_or((from, ""));
        let typ = n.attribute("type").unwrap_or("");
        if self.stage == Stage::Lobby && jid == self.lobby && typ == "error" {
            bail!("Не удалось войти в зал ожидания");
        }
        if jid != self.server.jid() {
            return Ok(());
        }
        if typ == "error" {
            if self.reconnecting
                && self.stage == Stage::Joining
                && !self.changed_endpoint
                && n.descendants()
                    .any(|e| e.has_tag_name(("urn:ietf:params:xml:ns:xmpp-stanzas", "conflict")))
            {
                // The old TCP session may still occupy the nickname
                self.changed_endpoint = true;
                self.endpoint = format!("{:08x}", fastrand::u32(..));
                return self.presence(true);
            }
            if let Some(lobby) = tag(n, "lobbyroom").filter(|_| self.stage == Stage::Joining) {
                self.lobby = lobby.to_owned();
                self.stage = Stage::Lobby;
                self.status("В зале ожидания. Ждём приглашения...");
                return send(&self.tx,format!("<presence xmlns='jabber:client' to='{}/{}'><x xmlns='http://jabber.org/protocol/muc'/><nick xmlns='http://jabber.org/protocol/nick'>{}</nick></presence>",escape(lobby),self.endpoint,escape(&self.join.name)));
            }
            if n.descendants().any(|e| e.has_tag_name("not-authorized")) {
                bail!("Нужен правильный пароль комнаты");
            }
            bail!(
                "Вход отклонён. {}",
                tag(n, "text").unwrap_or("Проверьте доступ к комнате")
            );
        }
        if id.is_empty() || id.contains('/') {
            return Ok(());
        }
        let muc = "http://jabber.org/protocol/muc#user";
        let item = n
            .children()
            .filter(|c| c.has_tag_name((muc, "x")))
            .flat_map(|x| x.children())
            .find(|c| c.has_tag_name((muc, "item")));
        let moderator = item.and_then(|m| m.attribute("role")) == Some("moderator");
        if id == self.endpoint {
            if typ == "unavailable"
                && n.descendants()
                    .any(|e| e.has_tag_name((muc, "status")) && e.attribute("code") == Some("307"))
            {
                bail!("Модератор удалил вас из встречи");
            }
            ensure!(typ != "unavailable", "Вы покинули конференцию");
            if self.moderator != moderator {
                self.moderator = moderator;
                emit(self.window, "moderator", moderator.to_string());
            }
            if self.stage == Stage::Joining {
                self.stage = Stage::Room;
                self.room_check_at = after(8);
                if std::mem::take(&mut self.reconnecting) {
                    self.levels.retain(|id, _| self.users.contains_key(id));
                    self.solo.retain(|id| self.users.contains_key(id));
                    self.video
                        .retain(|key, _| self.users.contains_key(key.split('/').next().unwrap()));
                    let peers: Vec<_> = self.users.keys().map(|id| format!("peer:{id}")).collect();
                    emit(self.window, "rejoined", json!(peers).to_string());
                    self.show_screens();
                } else {
                    emit(self.window, "joined", &self.server.room);
                    self.sound("joined");
                }
                let bosh = n.parent_element().is_some_and(|p| p.has_tag_name("body"));
                emit(self.window, "xmpp", if bosh { "BOSH" } else { "WebSocket" });
                self.status("В комнате");
                // Prosody starts the clock at the second occupant
                self.check_time_on_first_peer = self.users.is_empty();
                self.request_room_info()?;
            }
        } else if typ == "unavailable" {
            if from == self.focus_muc {
                self.focus_muc.clear();
            }
            if let Some(call) = &mut self.call {
                call.downloads.remove(id);
            }
            if self.users.remove(id).is_some() && self.stage == Stage::Room {
                self.sound("left");
            }
            for (&ssrc, source) in &mut self.sources {
                if source.as_deref().and_then(|k| k.split('/').next()) == Some(id) {
                    if let Some(call) = &mut self.call {
                        call.peer.pin_mut().remote_video(ssrc, false);
                    }
                    *source = None;
                }
            }
            self.clear_screens(id);
            self.levels.remove(id);
            self.solo.remove(id);
            self.video
                .retain(|key, _| key.split('/').next() != Some(id));
            self.sync_mix();
            emit(self.window, "remove", format!("peer:{id}"));
        } else if from == self.focus_muc
            || item
                .and_then(|m| m.attribute("jid"))
                .is_some_and(|v| self.is_focus(v))
        {
            self.focus_muc = from.to_owned();
        } else {
            let name = tag(n, "nick").unwrap_or(id);
            let info = tag(n, "SourceInfo")
                .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok());
            // A guest who entered muted may have no audio source at all
            let mic = match info.as_ref().and_then(serde_json::Value::as_object) {
                Some(sources) => sources.iter().any(|(name, source)| {
                    source_parts(name, "-a").is_some_and(|(owner, _)| owner == id)
                        && source.is_object()
                        && source.get("muted").is_none_or(|m| m == false)
                }),
                None => matches!(tag(n, "audiomuted").map(str::trim), Some("false" | "0")),
            };
            let mut camera = tag(n, "videomuted") != Some("true");
            let mut cameras = None;
            let mut had_screen = false;
            if let Some(sources) = info.as_ref().and_then(serde_json::Value::as_object) {
                had_screen = self.clear_screens(id);
                let mut active = BTreeSet::new();
                for (name, source) in sources {
                    let Some((owner, index)) = source_parts(name, "-v") else {
                        continue;
                    };
                    if owner != id || !source.is_object() || source["muted"] == true {
                        continue;
                    }
                    if source["videoType"].as_str().map_or(index != "0", desktop) {
                        self.screens.insert(format!("{id}/v{index}"));
                    } else {
                        active.insert(format!("{id}/v{index}"));
                    }
                }
                camera = !active.is_empty();
                cameras = Some(active);
            } else if let Some(kind) = tag(n, "videoType") {
                had_screen = self.screens.remove(&format!("{id}/v0"));
                if desktop(kind) && camera {
                    self.screens.insert(format!("{id}/v0"));
                    camera = false;
                }
            }
            let hand = tag(n, "jitsi_participant_raisedHand")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or_default()
                > 0;
            let mut audio: Vec<_> = info
                .as_ref()
                .and_then(|v| v.as_object())
                .into_iter()
                .flat_map(|o| o.keys())
                .filter(|k| source_parts(k, "-a").is_some_and(|p| p.0 == id))
                .cloned()
                .collect();
            if audio.is_empty() {
                audio.push(format!("{id}-a0"));
            }
            let codecs = tag(n, "jitsi_participant_codecList").unwrap_or_default();
            let supports = |name| {
                codecs
                    .split(',')
                    .any(|s| s.trim().eq_ignore_ascii_case(name))
            };
            let previous = self.users.insert(
                id.to_owned(),
                Occupant {
                    native: n.children().any(|c| {
                        c.has_tag_name("c") && c.attribute("node") == Some("urn:jitsi-native")
                    }),
                    vp9: supports("vp9"),
                    hevc: supports("h265"),
                    name: name.to_owned(),
                    mic,
                    moderator,
                    cameras,
                    audio,
                },
            );
            if previous.is_none() && self.stage == Stage::Room {
                if std::mem::take(&mut self.check_time_on_first_peer) {
                    self.request_room_info()?;
                }
                if let Some(call) = self.call.as_mut().filter(|_| self.screen.is_some()) {
                    call.refresh_screen = true;
                    if call.lossless
                        && call
                            .offer
                            .desktop
                            .is_some_and(|mode| !self.users[id].supports(mode))
                    {
                        emit(
                            self.window,
                            "warning",
                            "Новый участник может не видеть показ без потерь",
                        );
                    }
                }
                self.sound("joined");
            }
            emit(
                self.window,
                "participant",
                json!({
                    "key":format!("peer:{id}"),"name":name,"mic":mic,"camera":camera,
                    "moderator":moderator, "hand":hand
                })
                .to_string(),
            );
            if !self.reconnecting
                && (had_screen
                    || !self.screens.is_empty()
                    || !self.video.is_empty()
                    || !self.solo.is_empty()
                    || !self.levels.is_empty())
            {
                self.show_screens();
            }
        }
        Ok(())
    }

    fn react(&mut self, message: &str, emoji: &str) -> Result<()> {
        if self.stage != Stage::Room || !message_id(message) || !is_emoji(emoji) {
            return Ok(());
        }
        // Include pending clicks before the room echoes the previous set
        let mut votes = self
            .votes
            .iter()
            .position(|(id, _)| id == message)
            .and_then(|i| self.votes.remove(i))
            .map(|(_, set)| set)
            .unwrap_or_default();
        if let Some(i) = votes.iter().position(|v| v == emoji) {
            votes.remove(i);
        } else if votes.len() < 64 {
            votes.push(emoji.into());
        }
        let reactions: String = votes
            .iter()
            .map(|v| format!("<reaction>{v}</reaction>"))
            .collect();
        if !votes.is_empty() {
            if self.votes.len() == 500 {
                self.votes.pop_front();
            }
            self.votes.push_back((message.into(), votes));
        }
        send(
            &self.tx,
            format!(
                "<message xmlns='jabber:client' type='groupchat' to='{}' id='{:x}'>\
             <reactions xmlns='{REACTIONS}' id='{}'>{reactions}</reactions>\
             <store xmlns='urn:xmpp:hints'/></message>",
                escape(&self.server.jid()),
                fastrand::u64(..),
                escape(message)
            ),
        )
    }

    fn message(&mut self, n: Node) -> Result<()> {
        let from = n.attribute("from").unwrap_or("");
        if !from.is_empty() && from == self.files.component {
            self.file_event(n);
            return Ok(());
        }
        let (jid, id) = from.split_once('/').unwrap_or((from, ""));
        if jid != self.server.jid() {
            return Ok(());
        }
        let reactions = n
            .children()
            .find(|c| c.has_tag_name((REACTIONS, "reactions")));
        if n.attribute("type") == Some("error") {
            if self.stage == Stage::Room && id.is_empty() {
                let reason = if reactions.is_some() {
                    "Не удалось отправить реакцию"
                } else {
                    "Не удалось отправить сообщение"
                };
                emit(self.window, "warning", reason);
            }
            return Ok(());
        }
        if self.stage == Stage::Lobby
            && id.is_empty()
            && n.descendants().any(|c| c.has_tag_name("invite"))
        {
            self.stage = Stage::Joining;
            self.join.password = tag(n, "password").unwrap_or("").into();
            self.depart(&self.lobby)?;
            return self.presence(true);
        }
        if n.attribute("type") == Some("groupchat") && !id.is_empty() {
            let mine = id == self.endpoint;
            let name = if mine {
                &self.join.name
            } else {
                self.users.get(id).map_or(id, |p| p.name.as_str())
            };
            if let Some(group) = reactions {
                if let Some(target) = group.attribute("id").filter(|s| message_id(s)) {
                    let mut emojis = Vec::new();
                    for child in group
                        .children()
                        .filter(|c| c.has_tag_name((REACTIONS, "reaction")))
                    {
                        let Some(emoji) = child.text().filter(|s| is_emoji(s)) else {
                            return Ok(());
                        };
                        if emojis.len() == 64 {
                            return Ok(());
                        }
                        if !emojis.contains(&emoji) {
                            emojis.push(emoji);
                        }
                    }
                    let mut data = json!({"messageId":target,"actor":id,"name":name,"mine":mine});
                    // Jitsi nests the store hint and sends one vote at a time
                    if emojis.len() == 1
                        && group
                            .children()
                            .any(|c| c.has_tag_name(("urn:xmpp:hints", "store")))
                    {
                        data["emoji"] = json!(emojis[0]);
                    } else {
                        data["emojis"] = json!(emojis);
                    }
                    emit(self.window, "reaction", data.to_string());
                }
            } else if let Some(body) = n
                .children()
                .find(|c| c.has_tag_name("body"))
                .and_then(|c| c.text())
            {
                let message = n.attribute("id").filter(|s| message_id(s)).unwrap_or("");
                let stanza = n
                    .children()
                    .find(|c| {
                        c.has_tag_name(("urn:xmpp:sid:0", "stanza-id"))
                            && c.attribute("by") == Some(jid)
                    })
                    .and_then(|c| c.attribute("id"))
                    .filter(|s| message_id(s))
                    .unwrap_or("");
                let reply = n
                    .children()
                    .find(|c| c.has_tag_name((REPLY, "reply")))
                    .and_then(|c| c.attribute("id"))
                    .filter(|s| message_id(s))
                    .unwrap_or("");
                let (quote, body) = body
                    .strip_prefix("> ")
                    .and_then(|s| s.split_once('\n'))
                    .filter(|(quote, text)| !quote.trim().is_empty() && !text.trim().is_empty())
                    .unwrap_or(("", body));
                let history = n.children().any(|c| {
                    c.has_tag_name(("urn:xmpp:delay", "delay"))
                        || c.has_tag_name(("jabber:x:delay", "x"))
                });
                emit(
                    self.window,
                    "message",
                    json!({"messageId":message,"actor":id,"name":name,"text":body,"mine":mine,
                           "stanzaId":stanza,"replyTo":reply,"quote":quote,
                           "history":history,"formattedText":formatted_message(body)})
                    .to_string(),
                );
            }
        }
        Ok(())
    }

    fn depart(&self, room: &str) -> Result<()> {
        send(
            &self.tx,
            format!(
                "<presence xmlns='jabber:client' to='{}/{}' type='unavailable'/>",
                escape(room),
                self.endpoint
            ),
        )
    }

    fn jingle(&mut self, j: Node, from: &str) -> Result<()> {
        let action = j.attribute("action").unwrap_or("");
        let sid = j.attribute("sid").context("Нет Jingle sid")?;
        if action == "session-initiate" {
            if self.call.is_some() {
                return Ok(());
            }
            self.status("Настройка WebRTC...");
            self.restarting_until = None;
            self.pending_restart = None;
            let (tx, events) = mpsc::unbounded_channel();
            let mut peer = ffi::new_media(Box::new(Events(tx.clone())), self.join.audio);
            let preference = std::env::var("JITSI_NATIVE_VIDEO_CODEC").unwrap_or_default();
            let lossless = matches!(preference.as_str(), "lossless" | "h265" | "vp9");
            let offered = |name| {
                j.descendants().any(|n| {
                    n.has_tag_name("payload-type")
                        && n.attribute("name")
                            .is_some_and(|s| s.eq_ignore_ascii_case(name))
                })
            };
            let hevc = offered("H265");
            let vp9 = offered("VP9");
            transport::video_log("offered h264", usize::from(offered("H264")));
            transport::video_log("offered h265", usize::from(hevc));
            transport::video_log("offered vp9", usize::from(vp9));
            let mut avc = if preference == "vp8" || (lossless && offered("VP8")) {
                H264::Disabled
            } else {
                H264::Send
            };
            let first = match preference.as_str() {
                "vp8" | "h264" => "",
                "vp9" | "h265" => preference.as_str(),
                _ if hevc && (!vp9 || self.users.values().all(|u| u.hevc)) => "h265",
                _ => "vp9",
            };
            let parse = |h264, desktop| Offer::parse_video(j, self.join.audio, h264, desktop);
            let mut offer = parse(avc, first)?;
            if avc == H264::Send {
                transport::video_log("h264 compatible level", usize::from(offer.h264));
            }
            if offer.h264 != 0 {
                let pt = offer
                    .tracks
                    .iter()
                    .find(|t| t.kind == "video")
                    .context("Не найден видеопоток H.264")?
                    .pt;
                transport::video_log("offered h264 pt", pt.into());
                if !peer.pin_mut().enable_h264(offer.h264, offer.extra_vp8) {
                    transport::video_log("h264 encoder unavailable", 1);
                    avc = if offer.extra_vp8 != 0 && peer.pin_mut().receive_h264(pt, offer.h264) {
                        H264::Receive
                    } else {
                        H264::Disabled
                    };
                    offer = parse(avc, first)?;
                }
            }
            if let Some(mode) = offer.desktop {
                if !peer.pin_mut().enable_desktop(mode.pt, mode.hevc, lossless) {
                    offer = parse(avc, "")?;
                }
            }
            if first == "h265" && preference != "h265" && offer.desktop.is_none() && vp9 {
                let fallback = parse(avc, "vp9")?;
                if fallback
                    .desktop
                    .is_some_and(|mode| peer.pin_mut().enable_desktop(mode.pt, false, lossless))
                {
                    offer = fallback;
                }
            }
            if let Some(mode) = offer.desktop {
                transport::video_log(
                    if mode.hevc {
                        "negotiated h265 pt"
                    } else {
                        "negotiated vp9 pt"
                    },
                    mode.pt.into(),
                );
                transport::video_log(
                    if mode.hevc {
                        "negotiated h265"
                    } else {
                        "negotiated vp9"
                    },
                    1,
                );
            }
            if let Some(t) = offer.tracks.iter().find(|t| t.kind == "video") {
                transport::video_log(
                    if offer.h264 != 0 {
                        "negotiated h264 pt"
                    } else {
                        "negotiated vp8 pt"
                    },
                    t.pt.into(),
                );
                if offer.extra_vp8 != 0 {
                    transport::video_log("negotiated vp8 pt", offer.extra_vp8.into());
                }
                if let Some((id, _)) = offer.extra_h264 {
                    transport::video_log("negotiated h264 pt", id.into());
                }
            }
            transport::video_log(
                if offer.h264 != 0 {
                    "negotiated h264"
                } else {
                    "negotiated vp8"
                },
                offer.tracks.iter().filter(|t| t.kind == "video").count(),
            );
            transport::video_log(
                "colibri urls",
                j.descendants()
                    .filter(|n| n.has_tag_name("web-socket"))
                    .count(),
            );
            if self.route == IceRoute::Auto
                && !self.had_media
                && self.early_failures == 0
                && self.join.relay_mode.is_empty()
                && udp_relay(&self.ice_servers).is_some()
                && recent_udp(&self.join.udp_hint_path, self.server)
            {
                self.udp_hint = UdpHint::Preferred;
                self.route = IceRoute::UdpRelay;
                transport::video_log("ICE previous UDP recovery", 1);
            }
            self.route = self
                .route
                .for_offer(&self.join.relay_mode, &self.ice_servers);
            match self.route {
                IceRoute::Auto => {
                    for server in &self.ice_servers {
                        peer.pin_mut().ice_server(server, false)?;
                    }
                }
                IceRoute::UdpRelay => peer.pin_mut().ice_server(
                    udp_relay(&self.ice_servers).context("Нет адреса TURN по UDP")?,
                    true,
                )?,
                IceRoute::Relay => peer.pin_mut().ice_server(relay(&self.ice_servers)?, true)?,
            }
            transport::video_log(
                match self.route {
                    IceRoute::Auto => "ICE auto",
                    IceRoute::UdpRelay => "ICE TURN UDP",
                    IceRoute::Relay => "ICE TURN",
                },
                usize::from(relay(&self.ice_servers).is_ok()),
            );
            for t in &offer.tracks {
                peer.pin_mut().track(
                    t.kind == "video",
                    t.pt,
                    t.ssrc,
                    offer.opus_bitrate,
                    offer.stereo,
                    offer.red,
                )?;
            }
            peer.pin_mut().quality(self.screen_height);
            let loopback = self.route == IceRoute::Auto
                && matches!(
                    self.server.websocket.host_str(),
                    Some("127.0.0.1" | "localhost")
                )
                && !offer.candidates.is_empty()
                && offer
                    .candidates
                    .iter()
                    .all(|(_, line)| line.split_ascii_whitespace().nth(4) == Some("127.0.0.1"));
            let answer = peer.pin_mut().negotiate(&offer.sdp, loopback)?;
            let accept = offer.accept(&answer, &self.endpoint)?;
            let setup = Setup {
                since: Instant::now(),
                last_stall: None,
                acknowledged: false,
                remote: !offer.candidates.is_empty(),
                local: answer.contains("\na=candidate:"),
                relay: answer.contains(" typ relay"),
                ice_ready: false,
            };
            let (bridge, marks) = j
                .descendants()
                .filter(|n| n.has_tag_name("web-socket"))
                .filter_map(|n| n.attribute("url"))
                .find_map(|url| {
                    transport::bridge(
                        &mut self.tasks,
                        self.server,
                        url,
                        &self.endpoint,
                        tx.clone(),
                    )
                })
                .unzip();
            let bridge_id = j
                .children()
                .find(|c| c.has_tag_name(("http://jitsi.org/protocol/focus", "bridge-session")))
                .and_then(|c| c.attribute("id"))
                .filter(|id| !id.is_empty())
                .map(str::to_owned);
            let bridge_candidate = match self.route {
                _ if bridge_id.is_none() || !setup.remote => None,
                IceRoute::Auto if self.ice_servers.iter().any(|s| s.starts_with("stun:")) => {
                    Some("srflx")
                }
                IceRoute::Auto => None,
                _ => Some("relay"),
            };
            let trickle_answer =
                (bridge_id.is_none() || !setup.remote || bridge_candidate.is_some())
                    .then_some(answer);
            let call = Call {
                lossless,
                downloads: HashMap::new(),
                setup: Some(setup),
                connected_at: None,
                disconnected: None,
                tcp_limited: false,
                waiting_for_screen: HashMap::new(),
                refresh_screen: false,
                checks: IceChecks::Waiting,
                peer,
                events,
                offer,
                trickle_answer,
                bridge_candidate,
                accept_id: fastrand::u64(..),
                sid: sid.into(),
                from: from.into(),
                bridge_id,
                bridge,
                bridge_ready: false,
                marks,
            };
            send(
                &self.tx,
                call.jingle_with_id("session-accept", &accept, &self.jid, call.accept_id),
            )?;
            self.status("Сбор адресов ICE...");
            transport::video_log("bridge allowed", usize::from(call.bridge.is_some()));
            emit(
                self.window,
                "codec",
                json!({"bitrate":call.offer.opus_bitrate, "h264":call.offer.h264,
                 "stereo":call.offer.stereo,"red":call.offer.red != 0})
                .to_string(),
            );
            self.call = Some(call);
            self.devices(self.join.mic, self.join.camera)?;
            self.start_screen()?;
        }
        let Some(call) = self
            .call
            .as_mut()
            .filter(|c| c.sid == sid && c.from == from)
        else {
            return Ok(());
        };
        match action {
            "session-initiate" | "source-add" | "source-remove" => {
                for c in j.descendants().filter(|n| {
                    n.has_tag_name("source")
                        && n.parent().is_some_and(|p| p.has_tag_name("description"))
                }) {
                    let Some(ssrc) = c.attribute("ssrc").and_then(|v| v.parse::<u32>().ok()) else {
                        continue;
                    };
                    if action == "source-remove" {
                        if let Some(call) = &mut self.call {
                            call.peer.pin_mut().remote_video(ssrc, false);
                        }
                        if let Some(key) = self.sources.entry(ssrc).or_default().take() {
                            if key.contains('/')
                                && !self.sources.values().flatten().any(|k| k == &key)
                            {
                                self.screens.remove(&key);
                                emit(self.window, "remove", format!("peer:{key}"));
                            }
                        }
                        emit(self.window, "remove", format!("stream-{ssrc}"));
                        continue;
                    }
                    if matches!(self.sources.get(&ssrc), Some(None)) {
                        self.sources.remove(&ssrc);
                        if let Some(call) = &mut self.call {
                            call.peer.pin_mut().remote_video(ssrc, true);
                        }
                    }
                    if let Some(owner) = c
                        .children()
                        .find(|c| c.has_tag_name("ssrc-info"))
                        .and_then(|n| n.attribute("owner"))
                        .or_else(|| {
                            c.attribute("name")
                                .and_then(|name| {
                                    source_parts(name, "-a").or_else(|| source_parts(name, "-v"))
                                })
                                .map(|p| p.0)
                        })
                    {
                        let owner = owner.rsplit('/').next().unwrap_or(owner);
                        let key = if c.parent().and_then(|p| p.attribute("media")) == Some("video")
                        {
                            if action == "source-add" {
                                emit(self.window, "remove", format!("stream-{ssrc}"));
                            }
                            self.video_key(owner, c)
                        } else {
                            owner.to_owned()
                        };
                        self.sources.insert(ssrc, Some(key));
                    }
                }
                self.sync_mix();
                self.show_screens();
            }
            "transport-info" => {
                for c in j.children().filter(|n| n.has_tag_name("content")) {
                    if let Some(i) = call
                        .offer
                        .tracks
                        .iter()
                        .position(|t| Some(t.name.as_str()) == c.attribute("name"))
                    {
                        for ice in c.descendants().filter(|n| n.has_tag_name("candidate")) {
                            if let Some(setup) = &mut call.setup {
                                setup.remote = true;
                            }
                            let candidate = jingle::candidate(ice)?;
                            if matches!(call.checks, IceChecks::Started) || call.setup.is_none() {
                                call.peer.pin_mut().candidate(i as u32, &candidate);
                            } else {
                                call.offer.candidates.push((i as u32, candidate));
                            }
                        }
                    }
                }
            }
            "session-terminate" => {
                if self.had_media
                    && j.descendants().any(|e| {
                        matches!(
                            e.tag_name().name(),
                            "connectivity-error" | "failed-transport" | "timeout"
                        )
                    })
                {
                    self.reconnect_cause = Some("jingle-terminated");
                    return Ok(());
                }
                self.call = None;
                self.stop_screen()?;
                self.sources.clear();
                self.status("Медиасеанс завершён");
            }
            _ => {}
        }
        Ok(())
    }

    fn send_pending_restart(&mut self, now: Instant) -> Result<()> {
        if now >= self.restart_allowed {
            if let Some(request) = self.pending_restart.take() {
                send(&self.tx, request)?;
                self.restart_allowed = now + Duration::from_secs(5);
                self.restarting_until = Some(now + Duration::from_secs(15));
            }
        }
        Ok(())
    }

    fn fallback_route(&self) -> Option<IceRoute> {
        match (self.udp_hint, self.route) {
            (UdpHint::Preferred, IceRoute::UdpRelay) => Some(IceRoute::Auto),
            (UdpHint::Failed, IceRoute::Auto) => IceRoute::UdpRelay.next("", &self.ice_servers),
            _ => self.route.next(&self.join.relay_mode, &self.ice_servers),
        }
    }

    fn check_setup(&mut self, now: Instant) -> Result<()> {
        self.send_pending_restart(now)?;
        if self.restarting_until.is_some_and(|time| time <= now) {
            self.media_unavailable("media-restart-timeout")?;
        }
        let fallback = self.fallback_route();
        if let Some(call) = self.call.as_mut() {
            if call.disconnected.is_some_and(|deadline| now >= deadline) {
                return self.media_failed("disconnected-timeout");
            }
            if call.checks_deadline().is_some_and(|at| now >= at) {
                call.start_checks("ICE checks by timer");
            }
            let Some(setup) = &mut call.setup else {
                if self.udp_hint == UdpHint::Testing
                    && self.route == IceRoute::UdpRelay
                    && call.stable()
                    && call.disconnected.is_none()
                {
                    if !ffi::save_download(
                        &self.join.udp_hint_path,
                        udp_key(self.server).as_bytes(),
                    ) {
                        transport::video_log("ICE UDP cache write failed", 1);
                    }
                    self.udp_hint = UdpHint::None;
                }
                if std::mem::take(&mut call.refresh_screen) {
                    call.peer.pin_mut().refresh_screen();
                }
                if call.bridge_ready {
                    call.check_screens(&self.screens, now);
                }
                return Ok(());
            };
            let elapsed = now.duration_since(setup.since);
            let wait = if self.udp_hint == UdpHint::Preferred {
                Duration::from_secs(3)
            } else if self.had_media && self.route == IceRoute::UdpRelay && fallback.is_some() {
                Duration::from_secs(5)
            } else {
                Duration::from_secs(8)
            };
            let no_relay = elapsed >= wait
                && self.route != IceRoute::Auto
                && setup.acknowledged
                && !setup.relay
                && !setup.ice_ready
                && call.bridge_id.is_some();
            if elapsed >= Duration::from_secs(30) {
                return self.media_failed("setup-timeout");
            }
            if elapsed >= Duration::from_secs(15) {
                let reason = setup.stalled();
                if setup.last_stall.replace(reason) != Some(reason) {
                    emit(self.window, "warning", reason);
                }
            }
            if no_relay && (self.had_media || fallback.is_some()) {
                transport::video_log("ICE allocation timeout", 1);
                return self.media_failed("turn-timeout");
            }
        }
        Ok(())
    }

    fn can_try_udp(&self) -> bool {
        !self.tried_udp_on_stall
            && self.call.as_ref().is_some_and(|call| {
                call.stable() && call.disconnected.is_none() && call.bridge_id.is_some()
            })
            && self.fallback_route() == Some(IceRoute::UdpRelay)
    }

    fn tcp_stalled(&mut self) -> Result<()> {
        if !self.can_try_udp() {
            return Ok(());
        }
        self.tried_udp_on_stall = true;
        transport::video_log("ICE TCP fallback", 1);
        self.media_failed("tcp-stalled")
    }

    fn media_failed(&mut self, cause: &'static str) -> Result<()> {
        let Some(call) = self.call.take() else {
            return Ok(());
        };
        let age = call.connected_at.map_or(0, |t| t.elapsed().as_millis());
        emit(
            self.window,
            "media-reset",
            format!("ice={:?} cause={cause} connectedMs={age}", self.route),
        );
        let auto_failure = self.route == IceRoute::Auto
            && self.join.relay_mode.is_empty()
            && matches!(cause, "ice-failed" | "peer-failed")
            && call.connected_at.is_some();
        let stable = call.stable();
        let repeated_auto = auto_failure
            && stable
            && self
                .last_auto_failure
                .is_some_and(|last| last.elapsed() <= Duration::from_secs(300))
            && self.fallback_route() == Some(IceRoute::UdpRelay);
        if auto_failure && stable {
            self.last_auto_failure = Some(Instant::now());
        }
        let next = if cause == "tcp-stalled" || repeated_auto {
            self.early_failures = 0;
            Some(IceRoute::UdpRelay)
        } else if stable {
            self.early_failures = 0;
            Some(self.resume_route(&call))
        } else {
            self.early_failures += 1;
            transport::video_log("ICE early failure", self.early_failures.into());
            // A short-lived connection can fail on every consent check
            if self.early_failures > 2 {
                None
            } else {
                self.fallback_route()
                    .or(call.connected_at.map(|_| self.route))
            }
        };
        let retry = call.bridge_id.as_deref().zip(next);
        if self.udp_hint == UdpHint::Preferred && self.route == IceRoute::UdpRelay && !stable {
            if recent_udp(&self.join.udp_hint_path, self.server)
                && !ffi::save_download(&self.join.udp_hint_path, &[])
            {
                transport::video_log("ICE UDP cache clear failed", 1);
            }
            self.udp_hint = UdpHint::Failed;
        } else if auto_failure
            && !stable
            && retry.is_some_and(|(_, route)| route == IceRoute::UdpRelay)
            && !self.join.udp_hint_path.is_empty()
        {
            self.udp_hint = UdpHint::Testing;
        } else {
            self.udp_hint = UdpHint::None;
        }
        if self.had_media || retry.is_some() {
            self.renew_screen();
        }
        let mut reason = String::from("<reason><connectivity-error/></reason>");
        self.sources.clear();
        if let Some((id, route)) = retry {
            reason.push_str(&format!(
                "<bridge-session xmlns='http://jitsi.org/protocol/focus' id='{}' restart='true'/>",
                escape(id)
            ));
            self.route = route;
            // Respect Jicofo's restart interval without blocking chat
            self.pending_restart = Some(call.jingle("session-terminate", &reason, &self.jid));
            self.send_pending_restart(Instant::now())?;
            if route != IceRoute::Auto {
                emit(
                    self.window,
                    "warning",
                    "Переподключаем звук и видео через TURN.",
                );
            }
            self.status(match route {
                IceRoute::Auto => "Восстанавливаем медиасвязь...",
                IceRoute::UdpRelay => "Повторное подключение через TURN по UDP...",
                IceRoute::Relay => "Повторное подключение через TURN...",
            });
        } else {
            send(
                &self.tx,
                call.jingle("session-terminate", &reason, &self.jid),
            )?;
            self.media_unavailable("media-unavailable")?;
        }
        Ok(())
    }

    fn mark(&self, key: &str, x: f64, y: f64, pin: bool) {
        let screen = match key.strip_prefix("peer:") {
            Some(key) if self.screens.contains(key) => key.to_owned(),
            None if key == "desktop" && self.screen.is_some() => format!("{}/v1", self.endpoint),
            _ => return,
        };
        if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
            return;
        }
        let msg = json!({"colibriClass":"EndpointMessage","to":"","msgPayload":{
            "type":"jitsi-native-pointer","screen":screen,"x":x,"y":y,"pin":pin
        }});
        if self
            .call
            .as_ref()
            .and_then(|c| c.marks.as_ref())
            .is_none_or(|tx| tx.try_send(msg.to_string()).is_err())
            && pin
        {
            emit(
                self.window,
                "warning",
                "Нет канала Colibri. Отметку видите только вы",
            );
        }
    }

    fn bridge_event(&mut self, text: &str) {
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(text) else {
            return;
        };
        let Some(id) = msg["from"]
            .as_str()
            .filter(|id| self.users.contains_key(*id))
        else {
            return;
        };
        let p = &msg["msgPayload"];
        let stats = msg["colibriClass"] == "EndpointStats";
        if stats
            || (msg["colibriClass"] == "EndpointMessage" && p["type"] == "jitsi-native-screen-loss")
        {
            let loss = if stats {
                &msg["packetLoss"]["download"]
            } else {
                &p["loss"]
            };
            let loss = loss.as_f64().filter(|v| (0.0..=100.0).contains(v));
            if let (Some(loss), Some(call)) = (loss, &mut self.call) {
                if self.screen.is_some() {
                    transport::video_log(
                        if stats {
                            "viewer download loss"
                        } else {
                            "viewer screen loss"
                        },
                        loss.round() as usize,
                    );
                }
                call.downloads
                    .entry(id.to_owned())
                    .or_default()
                    .update(loss, Instant::now());
            }
            if let Some(ms) = msg["jvbRTT"]
                .as_f64()
                .filter(|n| stats && (0.0..=60000.).contains(n))
            {
                emit(
                    self.window,
                    "peer-rtt",
                    json!([format!("peer:{id}"), ms.round()]).to_string(),
                );
            }
            return;
        }
        if msg["colibriClass"] != "EndpointMessage" || p["type"] != "jitsi-native-pointer" {
            return;
        }
        let (Some(key), Some(x), Some(y), Some(pin)) = (
            p["screen"].as_str(),
            p["x"].as_f64(),
            p["y"].as_f64(),
            p["pin"].as_bool(),
        ) else {
            return;
        };
        if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
            return;
        }
        let target = if self.screen.is_some() && key == format!("{}/v1", self.endpoint) {
            "desktop".to_owned()
        } else if self.screens.contains(key) {
            format!("peer:{key}")
        } else {
            return;
        };
        emit(
            self.window,
            "mark",
            json!([target, format!("peer:{id}"), x, y, pin]).to_string(),
        );
    }

    fn stats(&self, text: &str) {
        let Ok(mut stats) = serde_json::from_str::<serde_json::Value>(text) else {
            return;
        };
        let Some(rows) = stats["streams"].as_array_mut() else {
            return;
        };
        rows.retain_mut(|row| {
            let Some(ssrc) = row["ssrc"].as_u64().and_then(|n| u32::try_from(n).ok()) else {
                return false;
            };
            let Some(Some(key)) = self.sources.get(&ssrc) else {
                return false;
            };
            let id = key.split('/').next().unwrap_or(key);
            if !self.users.contains_key(id) {
                return false;
            }
            row["key"] = json!(format!("peer:{id}"));
            row["kind"] = json!(if self.screens.contains(key) {
                "screen"
            } else if key.contains('/') {
                "camera"
            } else {
                "audio"
            });
            true
        });
        if self.share_rtt {
            let bridge = self
                .call
                .as_ref()
                .filter(|call| call.bridge_ready)
                .and_then(|call| call.marks.as_ref());
            if let (Some(tx), Some(ms @ 0..=60000)) = (bridge, stats["rtt"].as_u64()) {
                let report = json!({"colibriClass":"EndpointStats","jvbRTT":ms});
                let _ = tx.try_send(report.to_string());
            }
        }
        stats["ice"] = json!(format!("{:?}", self.route));
        emit(self.window, "stats", stats.to_string());
    }

    fn media_events(&mut self, events: impl Iterator<Item = Event>) -> Result<()> {
        let mut events = events.peekable();
        let mut failure = None;
        while let Some(event) = events.next() {
            // A single batch can include the failure and its recovery
            match event.kind.as_str() {
                "ice-failed" => {
                    failure = Some(event);
                    continue;
                }
                "peer-failed" => {
                    failure.get_or_insert(event);
                    continue;
                }
                "connected" if failure.take().is_some() => {
                    emit(self.window, "diagnostic", "webrtc recovered-before-reset");
                }
                "error" | "tcp-stalled" if failure.is_some() => break,
                _ => {}
            }
            if event.kind != "ice" {
                self.media(event)?;
                continue;
            }
            let Some(call) = &mut self.call else {
                break;
            };
            let mut candidates = vec![event.value];
            while let Some(next) = events.next_if(|e| e.kind == "ice" && e.id == event.id) {
                candidates.push(next.value);
            }
            if let Some(setup) = &mut call.setup {
                setup.local = true;
                setup.relay |= candidates.iter().any(|c| c.contains(" typ relay"));
            }
            let mapped = candidates
                .iter()
                .filter(|c| {
                    matches!(
                        c.split_ascii_whitespace().nth(7),
                        Some("srflx" | "prflx" | "relay")
                    )
                })
                .count();
            transport::video_log("ICE local candidates", candidates.len());
            transport::video_log("ICE mapped candidates", mapped);
            let Some(answer) = &call.trickle_answer else {
                continue;
            };
            if let Some(kind) = call.bridge_candidate {
                // Give JVB the mapped address without revealing LAN addresses
                if !matches!(call.checks, IceChecks::Waiting) {
                    continue;
                }
                candidates.retain_mut(|line| {
                    if line.split_ascii_whitespace().nth(7) != Some(kind) {
                        return false;
                    }
                    *line = line
                        .split_ascii_whitespace()
                        .take(8)
                        .collect::<Vec<_>>()
                        .join(" ");
                    true
                });
                if candidates.is_empty() {
                    continue;
                }
            }
            let xml = call.offer.trickle(
                answer,
                event.id as usize,
                candidates.iter().map(String::as_str),
            )?;
            let id = fastrand::u64(..);
            send(
                &self.tx,
                call.jingle_with_id("transport-info", &xml, &self.jid, id),
            )?;
            // Host candidates can arrive before STUN and TURN replies
            if matches!(call.checks, IceChecks::Waiting)
                && (mapped > 0 || self.ice_servers.is_empty())
            {
                call.checks = IceChecks::AwaitingAck(id);
            }
        }
        if let Some(event) = failure {
            self.media(event)?;
        }
        Ok(())
    }

    fn media(&mut self, event: Event) -> Result<()> {
        let Some(call) = &mut self.call else {
            return Ok(());
        };
        match event.kind.as_str() {
            "bridge-ready" => {
                call.bridge_ready = event.id != 0;
                if !call.bridge_ready {
                    call.downloads.clear();
                    call.waiting_for_screen
                        .retain(|_, wait| matches!(wait, ScreenWait::Done));
                    self.sync_video();
                }
            }
            "bridge" => self.bridge_event(&event.value),
            "stats" => self.stats(&event.value),
            "tcp-stalled" if self.screen.is_some() => return self.tcp_stalled(),
            "tcp-pressure" => {
                call.tcp_limited = event.id != 0;
                transport::video_log("screen TCP limited", usize::from(call.tcp_limited));
            }
            "latency" => call.peer.pin_mut().recalculate_latency(),
            "ice-failed" => return self.media_failed("ice-failed"),
            "peer-failed" => return self.media_failed("peer-failed"),
            "ice-disconnected" if call.setup.is_none() && call.disconnected.is_none() => {
                call.disconnected = Some(after(5));
                self.status("Восстанавливаем медиасвязь...");
            }
            "ice-ready" if call.disconnected.take().is_some() => self.status("Подключено"),
            "connected" => {
                call.setup = None;
                call.connected_at.get_or_insert_with(Instant::now);
                call.disconnected = None;
                self.had_media = true;
                self.status("Подключено");
            }
            "ice-checking" if call.setup.is_some() => self.status("Проверка соединения ICE..."),
            "ice-ready" => {
                if let Some(setup) = call.setup.as_mut().filter(|s| !s.ice_ready) {
                    setup.ice_ready = true;
                    setup.since = Instant::now();
                    self.status("Согласование DTLS...");
                }
            }
            "voice" => {
                let key = if event.id == 0 && self.join.mic {
                    "local".to_owned()
                } else if let Some(owner) = self
                    .sources
                    .get(&event.id)
                    .and_then(Option::as_ref)
                    .filter(|owner| self.users.get(*owner).is_some_and(|user| user.mic))
                {
                    format!("peer:{owner}")
                } else {
                    return Ok(());
                };
                emit(
                    self.window,
                    "voice",
                    json!([key, event.value.parse::<u8>()?]).to_string(),
                );
            }
            "video-loss" if call.bridge_ready => {
                let Some(Some(key)) = self.sources.get(&event.id) else {
                    return Ok(());
                };
                let owner = key.split('/').next().unwrap_or(key);
                if self.screens.contains(key)
                    && self.users.get(owner).is_some_and(|u| u.native)
                    && !matches!(self.video.get(key), Some((0, _)))
                {
                    if let (Some(tx), Ok(loss @ 0..=100)) = (&call.marks, event.value.parse::<u8>())
                    {
                        let report = json!({"colibriClass":"EndpointMessage","to":owner,
                            "msgPayload":{"type":"jitsi-native-screen-loss","loss":loss}});
                        let _ = tx.try_send(report.to_string());
                    }
                }
            }
            "video-rtp" => {
                if matches!(self.sources.get(&event.id), Some(None)) {
                    call.peer.pin_mut().remote_video(event.id, false);
                }
                if let Some(Some(key)) = self.sources.get(&event.id) {
                    if self.screens.contains(key) {
                        let wait = call
                            .waiting_for_screen
                            .entry(key.clone())
                            .or_insert(ScreenWait::Packets);
                        match wait {
                            ScreenWait::First(at) => *wait = ScreenWait::Receiving(*at),
                            ScreenWait::Retry(_) => *wait = ScreenWait::Packets,
                            _ => {}
                        }
                    }
                }
            }
            "frame" => {
                let id = event.id;
                let key = if id == 0 {
                    if !self.join.camera {
                        return Ok(());
                    }
                    "local".into()
                } else if id == u32::MAX {
                    if self.screen.is_none() {
                        return Ok(());
                    }
                    "desktop".into()
                } else {
                    match self.sources.get(&id) {
                        None => format!("stream-{id}"),
                        Some(None) => return Ok(()),
                        Some(Some(key)) if self.screens.contains(key) => {
                            if !matches!(call.waiting_for_screen.get(key), Some(ScreenWait::Done)) {
                                call.waiting_for_screen
                                    .insert(key.clone(), ScreenWait::Done);
                            }
                            format!("peer:{key}")
                        }
                        Some(Some(key)) => {
                            let owner = key.split('/').next().unwrap_or(key);
                            if self
                                .users
                                .get(owner)
                                .and_then(|u| u.cameras.as_ref())
                                .is_some_and(|cams| !cams.contains(key))
                            {
                                return Ok(());
                            }
                            format!("peer:{owner}")
                        }
                    }
                };
                if key
                    .strip_prefix("peer:")
                    .and_then(|k| self.video.get(k))
                    .is_some_and(|(height, _)| *height == 0)
                {
                    return Ok(());
                }
                transport::video_log(
                    if key.contains('/') {
                        "screen frame"
                    } else {
                        "other frame"
                    },
                    1,
                );
                emit(self.window, "frame", json!([key, id]).to_string());
            }
            "audio-warning" => emit(self.window, "warning", event.value),
            "device" if event.id == 4 => emit(self.window, "output-error", event.value),
            "device" if event.id == 0 => {
                emit(self.window, "input-error", event.value);
                return self.input_lost(true);
            }
            "device" if event.id == 1 => {
                emit(self.window, "camera-error", event.value);
                self.devices(self.join.mic, false)?;
            }
            "device" if event.id == 2 => {
                emit(self.window, "warning", event.value);
                return self.stop_screen();
            }
            "error" => bail!("{}", event.value),
            _ => {}
        }
        Ok(())
    }

    fn media_unavailable(&mut self, cause: &'static str) -> Result<()> {
        self.restarting_until = None;
        self.pending_restart = None;
        if self.had_media {
            self.reconnect_cause = Some(cause);
            return Ok(());
        }
        emit(self.window, "warning", "Нет медиасвязи. Чат доступен");
        self.status("Только чат");
        self.stop_screen()?;
        self.devices(false, false)
    }

    fn leave(&mut self) -> Result<()> {
        if self.stage == Stage::Room {
            emit(self.window, "sound", "left");
        }
        if let Some(call) = self.call.take() {
            send(
                &self.tx,
                call.jingle(
                    "session-terminate",
                    "<reason><success/></reason>",
                    &self.jid,
                ),
            )?;
        }
        match self.stage {
            Stage::Room | Stage::Joining => self.depart(&self.server.jid())?,
            Stage::Lobby => self.depart(&self.lobby)?,
            _ => {}
        }
        self.tx.send(Packet::Close)?;
        Ok(())
    }
}

fn udp_relay(servers: &[String]) -> Option<&str> {
    servers
        .iter()
        .map(String::as_str)
        .find(|s| s.starts_with("turn:") && !s.ends_with("?transport=tcp"))
}

fn relay(servers: &[String]) -> Result<&str> {
    servers
        .iter()
        .map(String::as_str)
        .filter(|s| s.starts_with("turn:") || s.starts_with("turns:"))
        .min_by_key(|s| (!s.starts_with("turns:"), !s.ends_with("?transport=tcp")))
        .context("Сервер не предоставил адрес TURN")
}

fn ice_server(service: Node) -> Option<String> {
    let kind = service.attribute("type")?;
    let host = service.attribute("host")?;
    let port = service.attribute("port")?.parse::<u16>().ok()?;
    if !host
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c))
    {
        return None;
    }
    if kind == "stun" {
        return Some(format!("stun://{host}:{port}"));
    }
    if !matches!(kind, "turn" | "turns") {
        return None;
    }
    let encode = |key| {
        service.attribute(key).map(|v| {
            percent_encoding::utf8_percent_encode(v, percent_encoding::NON_ALPHANUMERIC).to_string()
        })
    };
    let transport = if service.attribute("transport") == Some("tcp") {
        "?transport=tcp"
    } else {
        ""
    };
    Some(format!(
        "{kind}://{}:{}@{host}:{port}{transport}",
        encode("username")?,
        encode("password")?
    ))
}

pub async fn run(
    window: &Window,
    join: Join,
    mut commands: mpsc::UnboundedReceiver<Command>,
) -> Result<()> {
    let http = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let server = tokio::select! {
        server=Instance::discover(&http,&join.link,join.account.is_some())=>server?,
        _=commands.recv()=>return Ok(()),
    };
    maintain(window, &server, &http, join, commands, |out, incoming| {
        transport::run(&server, &http, out, incoming)
    })
    .await
}

async fn maintain<F: std::future::Future<Output = Result<()>>>(
    window: &Window,
    server: &Instance,
    http: &Client,
    join: Join,
    mut commands: mpsc::UnboundedReceiver<Command>,
    mut connect: impl FnMut(mpsc::UnboundedReceiver<Packet>, mpsc::Sender<Utf8Bytes>) -> F,
) -> Result<()> {
    let account = join.account.clone();
    let (tx, mut out) = mpsc::unbounded_channel();
    let mut room = Room::new(window, server, join, tx);
    let mut start = Instant::now();
    let mut deadline = None;
    let mut attempt = 0u32;
    room.status("Подключение к XMPP...");
    loop {
        let (incoming, packets) = mpsc::channel(16);
        let wire = async {
            tokio::time::sleep_until(start).await;
            connect(out, incoming).await
        };
        let lost = serve(
            &mut room,
            http,
            &mut commands,
            packets,
            wire,
            start,
            deadline,
        )
        .await?;
        if !lost {
            return Ok(());
        }
        if room.stage == Stage::Room && start.elapsed() >= Duration::from_secs(30) {
            deadline = None;
            attempt = 0;
        }
        deadline.get_or_insert_with(|| after(300));
        start = Instant::now() + transport::retry_delay(attempt);
        attempt += 1;
        let (tx, next) = mpsc::unbounded_channel();
        room.reconnect(tx, attempt);
        room.join.account.clone_from(&account);
        out = next;
    }
}

async fn serve(
    room: &mut Room<'_>,
    http: &Client,
    commands: &mut mpsc::UnboundedReceiver<Command>,
    mut packets: mpsc::Receiver<Utf8Bytes>,
    wire: impl std::future::Future<Output = Result<()>>,
    start: Instant,
    deadline: Option<Instant>,
) -> Result<bool> {
    let window = room.window;
    let server = room.server;
    room.tx.send(Packet::Open)?;
    tokio::pin!(wire);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut since = start;
    let mut ping = false;
    let mut media = Vec::new();
    loop {
        let checks = room
            .call
            .as_ref()
            .and_then(Call::checks_deadline)
            .or_else(|| room.pending_restart.as_ref().map(|_| room.restart_allowed));
        tokio::select! {
            _ = tokio::time::sleep_until(checks.unwrap_or(start)), if checks.is_some() => {
                room.check_setup(Instant::now())?;
            }
            _ = tokio::time::sleep_until(deadline.unwrap_or(start)), if room.reconnecting => {
                bail!("Не удалось восстановить связь за 5 минут")
            }
            result=&mut wire=>{
                // A kick or auth rejection can precede EOF in the same read
                let (retired, _replies) = mpsc::unbounded_channel();
                room.tx = retired;
                while let Ok(xml) = packets.try_recv() {
                    room.receive(&xml)?;
                }
                if room.stage != Stage::Room && !room.reconnecting {
                    result?;
                    bail!("Сервер закрыл соединение");
                }
                room.reconnect_cause.get_or_insert("xmpp-transport");
                return Ok(true);
            }
            Some(xml)=packets.recv()=>{
                let before = room.stage;
                room.receive(&xml)?;
                ping = false;
                if room.stage != before || matches!(room.stage,Stage::Room|Stage::Lobby) || room.retry.is_some() {
                    since=Instant::now();
                }
            }
            1.. = async { room.call.as_mut().unwrap().events.recv_many(&mut media, 16).await }, if room.call.is_some() => {
                room.media_events(media.drain(..))?;
            }
            Some(done)=room.tasks.join_next(), if !room.tasks.is_empty()=>{done?;}
            Some(done)=room.files.jobs.join_next(), if !room.files.jobs.is_empty()=>{
                room.finish_transfer(done.context("Ошибка передачи файла").and_then(|r| r));
            }
            Some(result)=room.chooser.join_next(), if !room.chooser.is_empty()=> {
                match result? {
                    Ok(Some(screen))=>{
                        room.screen=Some(screen);
                        room.start_screen()?;
                    }
                    Ok(None)=>room.stop_screen()?,
                    Err(e)=>{
                        emit(window,"warning",format!("Показ экрана: {e}"));
                        room.stop_screen()?;
                    }
                }
            }
            _=async {room.screen.as_mut().unwrap().closed().await}, if room.screen.is_some()=>room.stop_screen()?,
            command=commands.recv()=>match command {
                Some(Command::Chat { .. } | Command::React(_,_) | Command::Moderate(_,_) | Command::Transfer(..) | Command::Share(true)) if room.stage != Stage::Room => {
                    emit(window,"warning","Дождитесь восстановления связи");
                }
                Some(Command::Quality(height))=>room.quality(height),
                Some(Command::Mix(key, volume, solo))=>room.mix(&key,volume,solo),
                Some(Command::Video(key, height, priority))=>room.receive_video(&key,height,priority),
                Some(Command::Stats)=>if let Some(call)=&mut room.call {call.peer.pin_mut().stats()},
                Some(Command::ShareRtt(enabled))=>room.share_rtt=enabled,
                Some(Command::Mark(key,x,y,pin))=>room.mark(&key,x,y,pin),
                Some(Command::PauseScreen(paused))=>room.pause_screen(paused),
                Some(Command::PrepareShare(selecting))=>room.prepare_share(selecting),
                Some(Command::Share(enable))=>{
                    if enable && room.screen.is_none() && room.chooser.is_empty() {
                        emit(window,"share","pending");
                        room.prepare_share(true);
                        room.chooser.spawn(portal::open());
                    } else if !enable {
                        room.stop_screen()?;
                    }
                }
                Some(Command::Devices(mic,camera))=>room.devices(mic,camera)?,
                Some(Command::Moderate(action,key))=>room.moderate(&action,&key)?,
                Some(Command::Hand(up))=>room.raise_hand(up)?,
                Some(Command::Audio(change))=>room.audio(change, ffi::audio_options())?,
                Some(Command::InputLost)=>room.input_lost(false)?,
                Some(Command::Chat { text, stanza, actor, quote }) => {
                    if !text.trim().is_empty() {
                        send(&room.tx,chat_message(&server.jid(), &text, &stanza, &actor, &quote))?;
                    }
                }
                Some(Command::ChatSound)=>room.sound("message"),
                Some(Command::Transfer(id,location,image))=>{
                    if let Err(error)=room.transfer_file(http,id,location,image) {
                        emit(window,"warning",error.to_string());
                    }
                }
                Some(Command::React(message,emoji))=>room.react(&message,&emoji)?,
                Some(Command::Rejoin) if room.stage != Stage::Room => {}
                Some(Command::Leave | Command::Rejoin)|None=>{
                    room.stop_screen()?;
                    room.leave()?;
                    if Instant::now() >= start {
                        let _=timeout(Duration::from_secs(2),wire).await;
                    }
                    return Ok(matches!(command, Some(Command::Rejoin)));
                }
            },
            _=tick.tick()=>{
                room.check_setup(Instant::now())?;
                let try_udp = room.screen.is_some() && room.can_try_udp();
                if let Some(call) = &mut room.call {
                    let now = Instant::now();
                    let limit = call.downloads.values().map(|d| d.limit(now)).min().unwrap_or(100);
                    call.peer.pin_mut().adapt(limit, try_udp);
                }
                if room.retry.is_some_and(|time|time<=Instant::now()) {room.focus()?;}
                let idle = since.elapsed().as_secs();
                if room.stage == Stage::Room {
                    room.check_membership()?;
                } else if !room.jid.is_empty() && !ping && idle >= 8 {
                    send(&room.tx,format!("<iq xmlns='jabber:client' to='{}' type='get' id='ping'><ping xmlns='urn:xmpp:ping'/></iq>",server.domain))?;
                    ping=true;
                }
                if room.stage == Stage::Room || room.reconnecting {
                    if idle >= 18 {
                        room.reconnect_cause.get_or_insert("xmpp-idle");
                    }
                } else {
                    ensure!(idle<60,"Сервер не отвечает");
                }
            }
        }
        if room.reconnect_cause.is_some() {
            ensure!(
                room.stage == Stage::Room || room.reconnecting,
                "Сервер закрыл соединение"
            );
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stalled_setup_reports_the_unfinished_step() {
        let mut setup = Setup {
            since: Instant::now(),
            last_stall: None,
            acknowledged: false,
            remote: true,
            local: false,
            relay: false,
            ice_ready: false,
        };
        assert!(setup.stalled().contains("Jicofo"));
        setup.acknowledged = true;
        assert!(setup.stalled().contains("локальных"));
        setup.local = true;
        assert!(setup.stalled().contains("нет адреса TURN"));
        setup.ice_ready = true;
        assert!(setup.stalled().contains("DTLS"));
    }

    fn guest(server: &Instance) -> (Room<'_>, mpsc::UnboundedReceiver<Packet>) {
        let (tx, out) = mpsc::unbounded_channel();
        let room = Room::new(&|_, _| {}, server, Join::default(), tx);
        (room, out)
    }

    fn meeting_server() -> Result<Instance> {
        Instance::from_config(
            "https://meet.test/".parse()?,
            "demo".into(),
            String::new(),
            false,
            "hosts:{domain:'meet.test'}",
        )
    }

    #[tokio::test]
    async fn screen_pause_survives_reconnect_until_stopped() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, _) = guest(&server);
        room.pause_screen(true);
        assert!(!ffi::screen_paused(&room.screen_share));
        room.chooser.spawn(std::future::pending());
        room.pause_screen(true);
        assert!(ffi::screen_paused(&room.screen_share));
        room.reconnect(mpsc::unbounded_channel().0, 1);
        assert!(ffi::screen_paused(&room.screen_share));
        room.pause_screen(false);
        assert!(!ffi::screen_paused(&room.screen_share));
        room.pause_screen(true);
        room.stop_screen()?;
        assert!(!ffi::screen_paused(&room.screen_share));
        Ok(())
    }

    async fn accept_login(
        out: &mut mpsc::UnboundedReceiver<Packet>,
        incoming: &mpsc::Sender<Utf8Bytes>,
        muted: bool,
    ) -> Result<String> {
        for (request, response) in [
            ("open", "<features><mechanism>PLAIN</mechanism></features>"),
            ("mechanism='PLAIN'", "<success/>"),
            ("open", "<features/>"),
            (
                "id='bind'",
                "<iq id='bind' type='result'><bind><jid>a@meet.test/native</jid></bind></iq>",
            ),
            ("id='session'", "<iq id='session' type='result'/>"),
            ("extdisco", "<iq id='services-2' type='result'/>"),
            (
                "id='focus'",
                "<iq id='focus' type='result'><conference ready='true'/></iq>",
            ),
        ] {
            match out.recv().await.unwrap() {
                Packet::Open => assert_eq!(request, "open"),
                Packet::Stanza(xml) => assert!(xml.contains(request), "missing {request}"),
                Packet::Close => panic!("early close"),
            }
            incoming.send(response.into()).await?;
        }
        let Some(Packet::Stanza(xml)) = out.recv().await else {
            bail!("missing presence")
        };
        let doc = Document::parse(&xml)?;
        let presence = doc.root_element();
        assert_eq!(tag(presence, "password"), Some("secret"));
        assert_eq!(
            tag(presence, "audiomuted"),
            Some(if muted { "true" } else { "false" })
        );
        let own = presence.attribute("to").unwrap().to_string();
        incoming
            .send(format!("<presence from='{own}'/>").into())
            .await?;
        assert!(matches!(out.recv().await, Some(Packet::Stanza(s)) if s.contains("room-info")));
        Ok(own)
    }

    fn reconnect_login() -> Join {
        Join {
            account: Some(("test".into(), "test".into())),
            password: "secret".into(),
            mic: true,
            ..Join::default()
        }
    }

    async fn read_room_ping(
        out: &mut mpsc::UnboundedReceiver<Packet>,
        own: &str,
    ) -> Result<String> {
        let packet = timeout(Duration::from_secs(12), out.recv())
            .await
            .expect("self-ping timed out");
        let Some(Packet::Stanza(xml)) = packet else {
            bail!("missing self-ping");
        };
        let doc = Document::parse(&xml)?;
        let ping = doc.root_element();
        assert_eq!(ping.attribute("type"), Some("get"));
        assert_eq!(ping.attribute("to"), Some(own));
        assert!(ping
            .children()
            .any(|e| e.has_tag_name(("urn:xmpp:ping", "ping"))));
        Ok(ping.attribute("id").unwrap().to_owned())
    }

    #[tokio::test(start_paused = true)]
    async fn room_ping_rejoins_when_server_is_alive_but_membership_is_lost() -> Result<()> {
        let server = meeting_server()?;
        let (tx, rx) = mpsc::unbounded_channel();
        let mut attempts = Vec::new();
        let (window, resets) = observe(&["reconnecting"]);
        maintain(
            &window,
            &server,
            &Client::new(),
            reconnect_login(),
            rx,
            |mut out, incoming| {
                attempts.push(Instant::now());
                let attempt = attempts.len();
                let tx = tx.clone();
                async move {
                    let own = accept_login(&mut out, &incoming, false).await?;
                    if attempt == 3 {
                        tx.send(Command::Leave).unwrap();
                        while !matches!(out.recv().await, Some(Packet::Close) | None) {}
                        return Ok(());
                    }
                    assert!(attempt <= 2);
                    let server_reply = "<iq from='meet.test' type='result' id='ping'/>";
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    incoming.send(server_reply.into()).await?;
                    let id = read_room_ping(&mut out, &own).await?;
                    let condition = if attempt == 1 { "not-acceptable" } else { "remote-server-timeout" };
                    incoming.send(format!("<iq from='{own}' type='error' id='{id}'><error type='cancel'><{condition} xmlns='urn:ietf:params:xml:ns:xmpp-stanzas'/></error></iq>").into()).await?;
                    if attempt == 2 {
                        let retry = read_room_ping(&mut out, &own).await?;
                        assert_ne!(id, retry);
                        incoming.send(format!("<iq from='{own}' type='result' id='{id}'/>").into()).await?;
                        incoming.send(server_reply.into()).await?;
                        tokio::time::sleep(Duration::from_secs(10)).await;
                    }
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    panic!("did not reconnect on lost membership");
                }
            },
        ).await?;
        assert_eq!(attempts.len(), 3);
        assert!((9..=11).contains(&(attempts[1] - attempts[0]).as_secs()));
        assert!((30..=32).contains(&(attempts[2] - attempts[1]).as_secs()));
        assert_eq!(resets.try_recv()?, r#"[1,"room-ping-rejected"]"#);
        assert_eq!(resets.try_recv()?, r#"[2,"room-ping-timeout"]"#);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn room_ping_checks_sender_id_and_error_condition() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, mut out) = joined(&server);
        let own = format!("{}/{}", server.jid(), room.endpoint);
        for condition in [
            "",
            "service-unavailable",
            "feature-not-implemented",
            "item-not-found",
        ] {
            tokio::time::advance(Duration::from_secs(8)).await;
            room.check_membership()?;
            let id = read_room_ping(&mut out, &own).await?;
            let result = format!("<iq from='{own}' type='result' id='{id}'/>");
            let error = |name| {
                format!("<iq from='{own}' type='error' id='{id}'><error><{name} xmlns='urn:ietf:params:xml:ns:xmpp-stanzas'/></error></iq>")
            };
            room.receive(&error("not-acceptable").replace(&own, "demo@conference.meet.test/bob"))?;
            room.receive(&result.replace(&id, "old"))?;
            room.receive(&format!(
                "<iq from='{own}' type='get' id='echo'><ping xmlns='urn:xmpp:ping'/></iq>"
            ))?;
            assert!(stanza(&mut out).contains("type='result'"));
            assert!(room.room_ping.is_some() && room.reconnect_cause.is_none());
            room.receive(&if condition.is_empty() {
                result
            } else {
                error(condition)
            })?;
            room.receive(&error("not-acceptable"))?;
            assert!(room.room_ping.is_none() && room.reconnect_cause.is_none());
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn manual_rejoin_leaves_before_opening_a_new_connection() -> Result<()> {
        let (tx, rx) = mpsc::unbounded_channel();
        let (window, updates) = observe(&["joined", "rejoined"]);
        let mut connections = 0;
        maintain(
            &window,
            &meeting_server()?,
            &Client::new(),
            reconnect_login(),
            rx,
            |mut out, incoming| {
                connections += 1;
                let attempt = connections;
                let tx = tx.clone();
                async move {
                    let own = accept_login(&mut out, &incoming, false).await?;
                    assert!(attempt <= 2);
                    tx.send(if attempt == 1 {
                        Command::Rejoin
                    } else {
                        Command::Leave
                    })?;
                    let xml = match out.recv().await {
                        Some(Packet::Stanza(xml)) => xml,
                        _ => bail!("expected unavailable presence"),
                    };
                    assert!(xml.contains("unavailable") && xml.contains(&own));
                    assert!(matches!(out.recv().await, Some(Packet::Close)));
                    Ok(())
                }
            },
        )
        .await?;
        assert_eq!(connections, 2);
        assert_eq!(updates.try_iter().collect::<Vec<_>>(), ["demo", "[]"]);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn reconnect_after_eof_and_silent_link_then_stop_on_kick() -> Result<()> {
        let (tx, rx) = mpsc::unbounded_channel();
        let (log, events) = std::sync::mpsc::channel();
        let window = move |kind: &'static str, data: String| {
            if kind == "reconnecting" {
                tx.send(Command::Devices(false, false)).unwrap();
            }
            if matches!(kind, "sound" | "reconnecting" | "rejoined") {
                log.send((kind, data)).unwrap();
            }
        };
        let mut attempts = Vec::new();
        let result = maintain(&window, &meeting_server()?, &Client::new(), reconnect_login(), rx, |mut out, incoming| {
            let n = attempts.len();
            attempts.push(Instant::now());
            async move {
                if n == 1 { bail!("offline"); }
                let own = accept_login(&mut out, &incoming, n != 0).await?;
                match n {
                    0 => bail!("socket closed"),
                    2 => {
                        assert!(matches!(out.recv().await, Some(Packet::Stanza(s)) if s.contains("urn:xmpp:ping")));
                        std::future::pending().await
                    }
                    3 => {
                        incoming.send(format!("<presence type='unavailable' from='{own}'><x xmlns='http://jabber.org/protocol/muc#user'><status code='307'/></x></presence>").into()).await?;
                        bail!("EOF after kick")
                    }
                    _ => panic!("retried a kick"),
                }
            }
        }).await;
        assert!(result.unwrap_err().to_string().contains("Модератор"));
        assert_eq!(attempts.len(), 4);
        assert!((1..=2).contains(&(attempts[1] - attempts[0]).as_secs()));
        assert!((2..=3).contains(&(attempts[2] - attempts[1]).as_secs()));
        assert!((22..=24).contains(&(attempts[3] - attempts[2]).as_secs()));
        let events: Vec<_> = events.try_iter().collect();
        assert_eq!(events.iter().filter(|(k, _)| *k == "sound").count(), 1);
        assert_eq!(events.iter().filter(|(k, _)| *k == "rejoined").count(), 2);
        let resets: Vec<_> = events
            .iter()
            .filter(|(k, _)| *k == "reconnecting")
            .map(|(_, data)| data.as_str())
            .collect();
        assert_eq!(
            resets,
            [
                r#"[1,"xmpp-transport"]"#,
                r#"[2,"xmpp-transport"]"#,
                r#"[3,"xmpp-idle"]"#
            ]
        );
        Ok(())
    }

    async fn offline_after_login(
        mut out: mpsc::UnboundedReceiver<Packet>,
        incoming: mpsc::Sender<Utf8Bytes>,
    ) -> Result<()> {
        accept_login(&mut out, &incoming, false).await?;
        bail!("offline")
    }

    #[tokio::test(start_paused = true)]
    async fn reconnect_stops_after_five_minutes_offline() -> Result<()> {
        let (_tx, rx) = mpsc::unbounded_channel();
        let start = Instant::now();
        let mut first = true;
        let result = maintain(
            &|_, _| {},
            &meeting_server()?,
            &Client::new(),
            reconnect_login(),
            rx,
            |out, incoming| {
                let join = std::mem::take(&mut first);
                async move {
                    if join {
                        return offline_after_login(out, incoming).await;
                    }
                    std::future::pending().await
                }
            },
        )
        .await;
        assert!(result.unwrap_err().to_string().contains("5 минут"));
        assert_eq!(start.elapsed().as_secs(), 300);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn reconnect_cancels_immediately_on_leave() -> Result<()> {
        let (tx, rx) = mpsc::unbounded_channel();
        let window = move |kind: &'static str, _: String| {
            if kind == "reconnecting" {
                tx.send(Command::Leave).unwrap();
            }
        };
        let mut connects = 0;
        maintain(
            &window,
            &meeting_server()?,
            &Client::new(),
            reconnect_login(),
            rx,
            |out, incoming| {
                connects += 1;
                offline_after_login(out, incoming)
            },
        )
        .await?;
        assert_eq!(connects, 1);
        Ok(())
    }

    #[test]
    fn reconnect_resolves_stale_nickname_and_keeps_latest_controls() -> Result<()> {
        let server = meeting_server()?;
        let (tx, _) = mpsc::unbounded_channel();
        let mut room = Room::new(&|_, _| {}, &server, reconnect_login(), tx);
        room.stage = Stage::Room;
        room.endpoint = "original".into();
        room.moderator = true;
        room.share_rtt = true;
        room.quality(720);
        room.levels.insert("gone".into(), 50);
        let (tx, mut out) = mpsc::unbounded_channel();
        room.reconnect(tx, 1);
        room.mix("peer:bob", 300, true);
        room.receive_video("peer:bob", 360, true);
        room.devices(false, true)?;
        assert!(out.try_recv().is_err());
        assert_eq!(room.endpoint, "original");
        room.stage = Stage::Joining;
        let jid = server.jid();
        room.receive(&format!("<presence from='{jid}/original' type='error'><error><conflict xmlns='urn:ietf:params:xml:ns:xmpp-stanzas'/></error></presence>"))?;
        assert_ne!(room.endpoint, "original");
        assert!(matches!(out.try_recv()?, Packet::Stanza(xml) if xml.contains(&room.endpoint)));
        room.receive(&format!("<presence from='{jid}/bob'/>"))?;
        room.receive(&format!("<presence from='{jid}/{}'/>", room.endpoint))?;
        assert!(!room.moderator && !room.reconnecting);
        assert!(!room.join.mic && room.join.camera);
        assert_eq!(room.screen_height, 720);
        assert!(room.share_rtt);
        assert!(!room.levels.contains_key("gone"));
        assert_eq!(room.levels.get("bob"), Some(&300));
        assert!(room.solo.contains("bob"));
        assert_eq!(room.video.get("bob"), Some(&(360, true)));
        Ok(())
    }

    #[test]
    fn catalog_reactions_are_valid() {
        let invalid: Vec<_> = crate::ui::EMOJI_CATALOG
            .lines()
            .map(|line| line.split('\t').nth(1).unwrap())
            .filter(|s| !is_emoji(s))
            .collect();
        assert!(invalid.is_empty(), "rejected emoji: {invalid:?}");
    }

    #[test]
    fn retract_one_then_all_reactions_on_another_client() -> Result<()> {
        let server = meeting_server()?;
        let (mut sender, mut out) = joined(&server);
        let (window, updates) = observe(&["reaction"]);
        let (mut viewer, _) = joined(&server);
        viewer.window = &window;
        let from = format!("from='{}/{}'", server.jid(), sender.endpoint);
        for (emoji, expected) in [
            ("🫪", json!(["🫪"])),
            ("😁", json!(["🫪", "😁"])),
            ("🫪", json!(["😁"])),
            ("😁", json!([])),
        ] {
            sender.react("target", emoji)?;
            viewer.receive(&stanza(&mut out).replace("<message ", &format!("<message {from} ")))?;
            let reaction = serde_json::from_str::<serde_json::Value>(&updates.try_recv()?)?;
            assert_eq!(reaction["actor"], sender.endpoint);
            assert_eq!(reaction["emojis"], expected);
            assert_eq!(reaction["mine"], false);
        }
        viewer.receive(&format!("<message {from} type='groupchat'><reactions xmlns='{REACTIONS}' id='target'><reaction>🌚</reaction><store xmlns='urn:xmpp:hints'/></reactions></message>"))?;
        let single = serde_json::from_str::<serde_json::Value>(&updates.try_recv()?)?;
        assert_eq!(single["emoji"], "🌚");
        assert!(single.get("emojis").is_none());
        Ok(())
    }

    fn joining<'a>(
        server: &'a Instance,
        window: &'a Window,
    ) -> (Room<'a>, mpsc::UnboundedReceiver<Packet>) {
        let (mut room, out) = guest(server);
        room.window = window;
        room.stage = Stage::Joining;
        (room, out)
    }

    #[test]
    fn file_events_require_the_advertised_component() -> Result<()> {
        let mut server = meeting_server()?;
        server.files = Some(crate::config::FileService {
            api: "https://meet.test/files".parse()?,
            limit: 1024,
        });
        let (window, updates) = observe(&["files-ready", "message", "file-removed"]);
        let (mut room, mut out) = joining(&server, &window);
        room.receive("<iq type='result' id='file-service' from='meet.test'><query xmlns='http://jabber.org/protocol/disco#info'><identity type='file-sharing' name='files.meet.test'/></query></iq>")?;
        room.receive(&format!(
            "<presence from='{}/{}'/>",
            server.jid(),
            room.endpoint
        ))?;
        assert!(stanza(&mut out).contains("id='room-info'"));
        room.receive(&format!("<iq type='result' id='room-info' from='{}'><query xmlns='{DISCO_INFO}'><x xmlns='jabber:x:data' type='result'><field var='muc#roominfo_meetingId'><value>meet-id</value></field></x></query></iq>",server.jid()))?;
        assert_eq!(updates.try_recv()?, "");
        let file = json!({"fileId":"abc", "fileName":"a & b.png", "fileSize":42, "authorParticipantId":"bob"});
        let event = |from: &str, data: serde_json::Value| {
            format!(
            "<message from='{from}'><json-message xmlns='http://jitsi.org/jitmeet'>{}</json-message></message>", escape(&data.to_string()))
        };
        let added = json!({"type":"file-sharing","event":"add","file":file});
        room.receive(&event("demo@muc.meet.test/bob", added.clone()))?;
        room.receive(&event("files.meet.test",json!({"type":"file-sharing","event":"add","file":{"fileId":"../abc","fileName":"../a","fileSize":0,"authorParticipantId":"bob"}})))?;
        assert!(updates.try_recv().is_err());
        room.receive(&event("files.meet.test", added))?;
        let message: serde_json::Value = serde_json::from_str(&updates.try_recv()?)?;
        assert_eq!(message["text"], "a & b.png");
        assert_eq!(message["history"], false);
        room.receive(&event(
            "files.meet.test",
            json!({"type":"file-sharing","event":"list","files":{"abc":file}}),
        ))?;
        let history: serde_json::Value = serde_json::from_str(&updates.try_recv()?)?;
        assert_eq!(history["history"], true);
        room.receive(&event(
            "files.meet.test",
            json!({"type":"file-sharing","event":"remove","fileId":"abc"}),
        ))?;
        assert_eq!(updates.try_recv()?, "abc");
        room.finish_transfer(Ok(files::Finished::Upload(file)));
        let posted = stanza(&mut out);
        let xml = Document::parse(&posted)?;
        assert_eq!(xml.root_element().attribute("to"), Some("files.meet.test"));
        assert!(tag(xml.root_element(), "file-sharing")
            .unwrap()
            .contains("a & b.png"));
        Ok(())
    }

    #[test]
    fn meeting_diagnostics_identify_the_session_across_transports() -> Result<()> {
        let server = meeting_server()?;
        let (window, updates) = observe(&["xmpp", "meeting-code"]);
        let mut codes = Vec::new();
        for (transport, meeting) in [
            ("WebSocket", "first-private-id"),
            ("BOSH", "first-private-id"),
            ("WebSocket", "second-private-id"),
        ] {
            let (mut room, _out) = joining(&server, &window);
            let jid = server.jid();
            let own = format!("<presence from='{jid}/{}'/>", room.endpoint);
            if transport == "BOSH" {
                room.receive(&format!(
                    "<body xmlns='http://jabber.org/protocol/httpbind'>{own}</body>"
                ))?;
            } else {
                room.receive(&own)?;
            }
            assert_eq!(updates.try_recv()?, transport);
            let response = |from: &str| {
                format!(
                "<iq type='result' id='room-info' from='{from}'><query xmlns='{DISCO_INFO}'>
                <x xmlns='jabber:x:data'><field var='muc#roominfo_meetingId'><value>{meeting}</value></field></x></query></iq>")
            };
            room.receive(&response(&format!("{jid}/guest")))?;
            assert!(updates.try_recv().is_err());
            room.receive(&response(&jid))?;
            let code = updates.try_recv()?;
            assert_eq!(code.len(), 10);
            assert!(code.bytes().all(|c| c.is_ascii_hexdigit()));
            codes.push(code);
        }
        assert_eq!(codes[0], codes[1]);
        assert_ne!(codes[0], codes[2]);
        Ok(())
    }

    #[test]
    fn meeting_start_comes_from_room_disco() -> Result<()> {
        let server = meeting_server()?;
        let (window, updates) = observe(&["meeting-start"]);
        let (mut room, mut out) = joining(&server, &window);
        let jid = server.jid();
        room.receive(&format!("<presence from='{jid}/{}'/>", room.endpoint))?;
        let request = stanza(&mut out);
        assert!(request.contains(&format!("to='{jid}'")));
        assert!(request.contains("http://jabber.org/protocol/disco#info"));
        let result = |from: &str, value: &str| {
            format!(
            "<iq type='result' id='room-info' from='{from}'><query xmlns='http://jabber.org/protocol/disco#info'>
             <x xmlns='jabber:x:data' type='result'><field var='muc#roominfo_created_timestamp'>
             <value>{value}</value></field></x></query></iq>")
        };
        room.receive(&result(&format!("{jid}/bob"), "1700000000000"))?;
        room.receive(&result(&jid, ""))?;
        room.receive(&result(&jid, "invalid"))?;
        assert!(updates.try_recv().is_err());
        room.receive(&format!("<presence from='{jid}/bob'/>"))?;
        assert!(stanza(&mut out).contains("id='room-info'"));
        room.receive(&result(&jid, "1700000000000"))?;
        assert_eq!(updates.try_recv()?, "1700000000000");
        Ok(())
    }

    #[test]
    fn chat_links_escape_markup_and_preserve_punctuation() {
        let body = r#"<img> (https://example.org/a_(b)?q=1&x=2). www.example.org! 😁"#;
        let rich = formatted_message(body);
        assert!(rich.contains(r#"&lt;img&gt; (<a href="https://example.org/a_(b)?q=1&amp;x=2">"#));
        assert!(rich.contains(r#"</a>). <a href="https://www.example.org/">www.example.org</a>!"#));
        assert!(rich.contains(r#"<font size="5">😁</font>"#));
        for unsafe_text in [
            "<img src='file:///a'>",
            "javascript:alert(1)",
            "https://x@y.test",
            "file:///etc",
        ] {
            assert!(!formatted_message(unsafe_text).contains("<a "));
        }
    }

    #[test]
    fn chat_marks_history_and_sizes_emoji_without_interpreting_remote_markup() -> Result<()> {
        let server = meeting_server()?;
        let (window, updates) = observe(&["message"]);
        let (mut room, _out) = joined(&server);
        room.window = &window;
        for (body, expected, delay) in [
            ("Привет", "", "<delay xmlns='urn:xmpp:delay'/>"),
            ("Привет", "", "<x xmlns='jabber:x:delay'/>"),
            ("<img src='x'>", "", ""),
            ("👩🏿‍💻❤️", "<font size=\"7\">👩🏿‍💻❤️</font>", ""),
            (
                "<b> &\n🫱🏻‍🫲🏽 1",
                "&lt;b&gt; &amp;<br><font size=\"5\">🫱🏻‍🫲🏽</font> 1",
                "",
            ),
        ] {
            room.receive(&format!(
                "<message type='groupchat' from='{}/bob'><body>{}</body>{delay}</message>",
                server.jid(),
                escape(body)
            ))?;
            let message: serde_json::Value = serde_json::from_str(&updates.try_recv()?)?;
            assert_eq!(message["text"], body);
            assert_eq!(message["history"], !delay.is_empty());
            assert_eq!(message["formattedText"], expected);
        }
        Ok(())
    }

    #[test]
    fn chat_errors_only_from_the_room_raise_a_warning() -> Result<()> {
        let server = meeting_server()?;
        let (window, updates) = observe(&["warning"]);
        let (mut room, _out) = joined(&server);
        room.window = &window;
        let jid = server.jid();
        room.receive(&format!("<message type='error' from='{jid}/bob'/>"))?;
        room.receive("<message type='error' from='elsewhere'/>")?;
        assert!(updates.try_recv().is_err());
        room.receive(&format!("<message type='error' from='{jid}'/>"))?;
        assert!(updates.try_recv()?.contains("сообщение"));
        room.receive(&format!(
            "<message type='error' from='{jid}'><reactions xmlns='{REACTIONS}' id='a'/></message>"
        ))?;
        assert!(updates.try_recv()?.contains("реакцию"));
        Ok(())
    }

    #[test]
    fn chat_replies_use_room_ids_and_readable_fallbacks() -> Result<()> {
        let server = meeting_server()?;
        let (window, updates) = observe(&["message"]);
        let (mut room, _out) = joined(&server);
        room.window = &window;
        let jid = server.jid();
        room.receive(&format!(
            "<message type='groupchat' from='{jid}/bob' id='client'><body>Привет</body>\
             <stanza-id xmlns='urn:xmpp:sid:0' by='other' id='wrong'/>\
             <stanza-id xmlns='urn:xmpp:sid:0' by='{jid}' id='a&amp;b'/></message>"
        ))?;
        let source: serde_json::Value = serde_json::from_str(&updates.try_recv()?)?;
        assert_eq!(source["messageId"], "client");
        assert_eq!(source["stanzaId"], "a&b");
        let quote = "Оля · Привет 👋 <&>";
        let xml = chat_message(&jid, " <ответ> ", "a&b", "bob", quote);
        let doc = Document::parse(&xml)?;
        let reply = doc
            .descendants()
            .find(|c| c.has_tag_name((REPLY, "reply")))
            .unwrap();
        assert_eq!(reply.attribute("id"), Some("a&b"));
        assert_eq!(reply.attribute("to").unwrap(), format!("{jid}/bob"));
        let range = doc
            .descendants()
            .find(|c| c.has_tag_name(("urn:xmpp:fallback:0", "body")))
            .unwrap();
        let prefix = format!("> {quote}\n");
        assert_eq!(
            range.attribute("end").unwrap(),
            prefix.chars().count().to_string()
        );
        let echo = |s: &str| s.replace("<message ", &format!("<message from='{jid}/bob' "));
        room.receive(&echo(&xml))?;
        let answer: serde_json::Value = serde_json::from_str(&updates.try_recv()?)?;
        assert_eq!(answer["replyTo"], "a&b");
        assert_eq!(answer["quote"], quote);
        assert_eq!(answer["text"], "<ответ>");
        let plain = chat_message(&jid, "Да", "", "bob", quote);
        assert!(!plain.contains("<reply"));
        assert_eq!(
            tag(Document::parse(&plain)?.root_element(), "body").unwrap(),
            format!("{prefix}Да")
        );
        room.receive(&echo(&plain))?;
        let answer: serde_json::Value = serde_json::from_str(&updates.try_recv()?)?;
        assert_eq!(answer["replyTo"], "");
        assert_eq!(answer["quote"], quote);
        Ok(())
    }

    #[test]
    fn chat_reactions_use_the_original_message_id() -> Result<()> {
        let server = meeting_server()?;
        let (tx, updates) = std::sync::mpsc::channel();
        let window = move |kind, data| tx.send((kind, data)).unwrap();
        let (mut room, mut out) = joined(&server);
        room.window = &window;
        let jid = server.jid();
        room.receive(&format!(
            "<message type='groupchat' from='{jid}/bob' id='a&amp;b'><body>Привет</body></message>"
        ))?;
        let (kind, data) = updates.try_recv()?;
        assert_eq!(kind, "message");
        let message = serde_json::from_str::<serde_json::Value>(&data)?;
        assert_eq!(message["messageId"], "a&b");
        room.react("", "👍")?;
        room.react("a&b", "💜💜")?;
        room.react("a&b", "<bad/>")?;
        assert!(out.try_recv().is_err());
        room.react("a&b", "👩🏽‍💻")?;
        let xml = stanza(&mut out);
        let doc = Document::parse(&xml)?;
        let msg = doc.root_element();
        assert_eq!(msg.attribute("to"), Some(jid.as_str()));
        assert_eq!(tag(msg, "body"), None);
        assert_eq!(tag(msg, "reaction"), Some("👩🏽‍💻"));
        let echo = |from: &str| xml.replace("<message ", &format!("<message from='{from}' "));
        room.receive(&echo("other/bob"))?;
        room.receive(&echo(&format!("{jid}/bob")).replace(REACTIONS, "wrong"))?;
        assert!(updates.try_recv().is_err());
        room.receive(&echo(&format!("{jid}/{}", room.endpoint)))?;
        let (kind, data) = updates.try_recv()?;
        assert_eq!(kind, "reaction");
        let reaction = serde_json::from_str::<serde_json::Value>(&data)?;
        assert_eq!(reaction["messageId"], "a&b");
        assert_eq!(reaction["mine"], true);
        assert_eq!(reaction["emojis"], json!(["👩🏽‍💻"]));
        Ok(())
    }

    fn joined(server: &Instance) -> (Room<'_>, mpsc::UnboundedReceiver<Packet>) {
        let (mut room, out) = guest(server);
        room.stage = Stage::Room;
        room.focus_muc = format!("{}/focus", server.jid());
        (room, out)
    }

    #[tokio::test]
    #[ignore = "requires webrtcdsp and local UDP sockets"]
    async fn notifications_use_the_echo_reference() -> Result<()> {
        let server = meeting_server()?;
        let (window, sounds) = observe(&["sound"]);
        let (mut room, _out) = joined(&server);
        room.window = &window;
        room.join.audio.echo_cancel = true;
        offer_audio(&mut room)?;
        room.call.as_mut().unwrap().peer.pin_mut().test_speakers()?;
        room.sound("message");
        let guest = format!("{}/guest", server.jid());
        room.receive(&format!("<presence from='{guest}'/>"))?;
        room.receive(&format!("<presence from='{guest}' type='unavailable'/>"))?;
        assert_eq!(sounds.try_iter().count(), 0, "bypassed call mixer");
        room.call
            .as_mut()
            .unwrap()
            .peer
            .pin_mut()
            .filters(false, false)?;
        room.sound("message");
        assert_eq!(sounds.try_recv()?, "message");
        room.leave()?;
        assert_eq!(sounds.try_recv()?, "left");
        Ok(())
    }

    #[tokio::test]
    async fn output_failure_reaches_recovery_without_changing_capture() -> Result<()> {
        let server = meeting_server()?;
        let (window, updates) = observe(&["output-error", "devices"]);
        let (mut room, _out) = incoming_call(&server)?;
        room.window = &window;
        room.media(Event {
            kind: "device".into(),
            id: 4,
            value: "speaker lost".into(),
        })?;
        assert_eq!(updates.try_recv()?, "speaker lost");
        assert!(updates.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn live_audio_keeps_codec_and_never_unmutes() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, _out) = joined(&server);
        room.join.audio.bitrate = 96000;
        room.audio(
            ffi::AudioChange {
                input: false,
                output: false,
            },
            ffi::AudioOptions {
                bitrate: 192000,
                red: true,
                stereo: true,
                noise_suppression: true,
                echo_cancel: true,
                auto_mic: true,
            },
        )?;
        let audio = room.join.audio;
        assert!(audio.noise_suppression && audio.echo_cancel);
        assert!(!audio.red && !audio.stereo);
        assert_eq!(audio.bitrate, 96000);
        room.input_lost(false)?;
        assert!(!room.join.mic);
        room.join.mic = true;
        room.input_lost(false)?;
        assert!(room.join.mic);
        room.input_lost(true)?;
        assert!(!room.join.mic);
        room.join.audio.auto_mic = false;
        room.join.mic = true;
        room.input_lost(false)?;
        assert!(!room.join.mic);
        Ok(())
    }

    fn incoming_call(server: &Instance) -> Result<(Room<'_>, mpsc::UnboundedReceiver<Packet>)> {
        let (mut room, out) = joined(server);
        offer_audio(&mut room)?;
        Ok((room, out))
    }

    fn offer_audio(room: &mut Room<'_>) -> Result<()> {
        offer_audio_with_bridge(
            room,
            "<bridge-session xmlns='http://jitsi.org/protocol/focus' id='bridge1'/>",
        )
    }

    fn offer_audio_with_bridge(room: &mut Room<'_>, bridge: &str) -> Result<()> {
        offer_audio_at(room, bridge, "192.0.2.2")
    }

    fn offer_audio_at(room: &mut Room<'_>, bridge: &str, ip: &str) -> Result<()> {
        ffi::init_gst();
        let xml = format!("<jingle action='session-initiate' sid='one'>
            {bridge}
            <content name='audio'><description media='audio'><payload-type id='111' name='opus'/></description>
            <transport ufrag='test' pwd='longEnoughPasswordForIce'>
            <candidate foundation='1' component='1' protocol='udp' priority='100' ip='{ip}' port='10000' type='host'/>
            <fingerprint hash='sha-256' setup='actpass'>{}</fingerprint></transport></content></jingle>", ["AA";32].join(":"));
        let doc = Document::parse(&xml)?;
        room.jingle(doc.root_element(), "room/focus")
    }

    #[tokio::test]
    async fn local_bridge_gathers_loopback_ice() -> Result<()> {
        let server = Instance::from_config(
            "http://127.0.0.1:18082/".parse()?,
            "demo".into(),
            String::new(),
            false,
            "hosts:{domain:'meet.jitsi'}",
        )?;
        let (mut room, _out) = joined(&server);
        offer_audio_at(&mut room, "", "127.0.0.1")?;
        let events = &mut room.call.as_mut().unwrap().events;
        timeout(Duration::from_secs(3), async {
            loop {
                let event = events.recv().await.expect("missing local candidate");
                if event.kind == "ice" {
                    let mut fields = event.value.split_ascii_whitespace();
                    if fields.nth(2).unwrap().eq_ignore_ascii_case("udp") {
                        assert!(fields.nth(1) == Some("127.0.0.1"), "expected loopback ICE");
                        break;
                    }
                }
            }
        })
        .await?;
        Ok(())
    }

    #[test]
    fn trickled_bridge_address_obeys_the_same_ice_gate() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, _out) = incoming_call(&server)?;
        let xml = "<jingle action='transport-info' sid='one'><content name='audio'>
            <transport><candidate foundation='2' component='1' protocol='udp' priority='99'
             ip='192.0.2.3' port='10001' type='host'/></transport></content></jingle>";
        let doc = Document::parse(xml)?;
        room.jingle(doc.root_element(), "room/focus")?;
        assert_eq!(room.call.as_ref().unwrap().offer.candidates.len(), 2);
        room.check_setup(after(2))?;
        assert!(room.call.as_ref().unwrap().offer.candidates.is_empty());
        room.jingle(doc.root_element(), "room/focus")?;
        assert!(room.call.as_ref().unwrap().offer.candidates.is_empty());
        Ok(())
    }

    #[test]
    fn bridge_uses_accept_ack_without_trickling_local_addresses() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, mut out) = incoming_call(&server)?;
        let accept = stanza(&mut out);
        assert!(accept.contains("action='session-accept'"));
        let doc = Document::parse(&accept)?;
        let id = doc.root_element().attribute("id").unwrap();
        let local = |kind: &str| Event {
            kind: "ice".into(),
            id: 0,
            value: format!("candidate:1 1 udp 100 192.0.2.1 40404 typ {kind}"),
        };
        room.media_events([local("host"), local("srflx")].into_iter())?;
        room.receive("<iq type='result' from='room/focus' id='session-accept-one-old'/>")?;
        let call = room.call.as_ref().unwrap();
        assert_eq!(call.offer.candidates.len(), 1);
        assert!(!call.setup.as_ref().unwrap().acknowledged);
        room.receive(&format!("<iq type='result' from='room/focus' id='{id}'/>"))?;
        room.media_events(std::iter::once(local("relay")))?;
        let call = room.call.as_ref().unwrap();
        assert!(call.offer.candidates.is_empty());
        assert!(call.setup.as_ref().unwrap().relay);
        while let Ok(Packet::Stanza(xml)) = out.try_recv() {
            assert!(!xml.contains("action='transport-info'"));
        }
        Ok(())
    }

    #[test]
    fn bridge_checks_wait_for_a_mapped_address_without_sending_the_lan() -> Result<()> {
        let server = meeting_server()?;
        for (mode, kind) in [("", "srflx"), ("udp", "relay"), ("1", "relay")] {
            let (mut room, mut out) = joined(&server);
            room.join.relay_mode = mode.into();
            room.ice_servers = vec![
                "stun://127.0.0.1:3478".into(),
                "turn://u:p@127.0.0.1:3478".into(),
                "turns://u:p@127.0.0.1:5349?transport=tcp".into(),
            ];
            offer_audio(&mut room)?;
            let accept = stanza(&mut out);
            let ack = |xml: &str| -> Result<String> {
                let doc = Document::parse(xml)?;
                let id = doc.root_element().attribute("id").unwrap();
                Ok(format!("<iq type='result' from='room/focus' id='{id}'/>"))
            };
            room.receive(&ack(&accept)?)?;
            assert_eq!(room.call.as_ref().unwrap().offer.candidates.len(), 1);
            let local = |value: &str| Event {
                kind: "ice".into(),
                id: 0,
                value: value.to_owned(),
            };
            let address = format!(
                "candidate:2 1 udp 90 192.0.2.1 40404 typ {kind} raddr 192.168.1.2 rport 5555"
            );
            let batch = [
                local("candidate:1 1 udp 100 192.168.1.2 5555 typ host"),
                local(&address),
            ];
            room.media_events(batch.into_iter())?;
            assert!(stanza(&mut out).contains("<presence"));
            let info = stanza(&mut out);
            assert!(info.contains("action='transport-info'") && info.contains("192.0.2.1"));
            assert!(!info.contains("192.168.1.2") && !info.contains("rel-port="));
            room.receive(&ack(&info)?)?;
            assert!(room.call.as_ref().unwrap().offer.candidates.is_empty());
        }
        Ok(())
    }

    #[test]
    fn missing_mapped_address_does_not_hold_up_ice() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, mut out) = joined(&server);
        room.ice_servers = vec!["stun://127.0.0.1:3478".into()];
        offer_audio(&mut room)?;
        let accept = stanza(&mut out);
        let doc = Document::parse(&accept)?;
        let id = doc.root_element().attribute("id").unwrap();
        room.receive(&format!("<iq type='result' from='room/focus' id='{id}'/>"))?;
        room.check_setup(Instant::now() + Duration::from_millis(500))?;
        assert!(room.call.as_ref().unwrap().offer.candidates.is_empty());
        Ok(())
    }

    #[test]
    fn ice_checks_wait_for_the_ack_of_the_mapped_address() -> Result<()> {
        let server = meeting_server()?;
        for mapped in [Some("srflx"), Some("relay"), None] {
            let (mut room, mut out) = joined(&server);
            offer_audio_with_bridge(&mut room, "")?;
            if mapped.is_some() {
                room.ice_servers.push("stun://stun.test:3478".into());
            }
            let mut candidate = |kind: &str| -> Result<String> {
                room.media_events(std::iter::once(Event {
                    kind: "ice".into(),
                    id: 0,
                    value: format!("candidate:1 1 udp 100 192.0.2.1 40404 typ {kind}"),
                }))?;
                loop {
                    let Packet::Stanza(xml) = out.try_recv()? else {
                        continue;
                    };
                    if xml.contains("action='transport-info'") {
                        let doc = Document::parse(&xml)?;
                        let id = doc.root_element().attribute("id").unwrap();
                        return Ok(format!("<iq type='result' from='room/focus' id='{id}'/>"));
                    }
                }
            };
            let host_ack = candidate("host")?;
            let mapped_ack = mapped.map(candidate).transpose()?;
            room.receive(&host_ack)?;
            if let Some(ack) = mapped_ack {
                assert_eq!(
                    room.call.as_ref().unwrap().offer.candidates.len(),
                    1,
                    "host ACK arrived before the mapped address was acknowledged"
                );
                room.receive(&ack)?;
            }
            assert!(room.call.as_ref().unwrap().offer.candidates.is_empty());
        }
        Ok(())
    }

    #[test]
    fn bridge_addresses_wait_for_local_candidate_delivery() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, mut out) = joined(&server);
        offer_audio_with_bridge(&mut room, "")?;
        let call = room.call.as_ref().unwrap();
        assert!(call.setup.as_ref().unwrap().remote);
        assert!(
            !call.offer.sdp.contains("a=candidate:"),
            "checks started before signaling"
        );
        assert_eq!(call.offer.candidates.len(), 1);
        room.receive("<iq type='result' from='room/focus' id='transport-info-old-42'/>")?;
        assert_eq!(
            room.call.as_ref().unwrap().offer.candidates.len(),
            1,
            "stale reply"
        );
        let candidates = [
            "candidate:1 1 udp 100 192.0.2.1 40404 typ host",
            "candidate:2 1 udp 90 192.0.2.2 40405 typ relay",
        ];
        room.media_events(candidates.iter().map(|line| Event {
            kind: "ice".into(),
            id: 0,
            value: line.to_string(),
        }))?;
        let mut trickled = 0;
        while let Ok(Packet::Stanza(xml)) = out.try_recv() {
            let doc = Document::parse(&xml)?;
            if xml.contains("action='transport-info'") {
                trickled += 1;
                let addresses = doc
                    .descendants()
                    .filter(|n| n.has_tag_name("candidate"))
                    .map(jingle::candidate)
                    .collect::<Result<Vec<_>>>()?;
                assert_eq!(addresses, candidates);
            }
            if let Some(id) = doc.root_element().attribute("id") {
                room.receive(&format!("<iq type='result' from='room/focus' id='{id}'/>"))?;
            }
        }
        let call = room.call.as_ref().unwrap();
        assert_eq!(trickled, 1);
        assert!(call.setup.as_ref().unwrap().relay);
        assert!(call.setup.as_ref().unwrap().acknowledged);
        assert!(call.offer.candidates.is_empty());
        Ok(())
    }

    fn event(kind: &str) -> Event {
        Event {
            kind: kind.into(),
            id: 0,
            value: String::new(),
        }
    }

    #[test]
    fn short_ice_break_heals_and_long_break_restarts_without_turn() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, mut out) = incoming_call(&server)?;
        room.media(event("connected"))?;
        room.media(event("ice-disconnected"))?;
        room.check_setup(after(2))?;
        room.media(event("ice-ready"))?;
        room.check_setup(after(10))?;
        assert!(room.call.is_some());
        room.media(event("ice-disconnected"))?;
        room.check_setup(after(10))?;
        assert!(room.call.is_none());
        assert!(room.reconnect_cause.is_none());
        room.check_setup(after(20))?;
        assert_eq!(room.reconnect_cause, Some("media-restart-timeout"));
        let mut restarts = 0;
        while let Ok(Packet::Stanza(xml)) = out.try_recv() {
            restarts += usize::from(xml.contains("restart='true'"));
        }
        assert_eq!(restarts, 1);
        Ok(())
    }

    #[test]
    fn turn_recovery_reports_reset_warning_and_progress() -> Result<()> {
        let server = meeting_server()?;
        let (window, updates) = observe(&["status", "media-reset", "warning"]);
        let (mut room, _out) = incoming_call(&server)?;
        room.window = &window;
        room.ice_servers = vec![
            "turn://u:p@127.0.0.1:3478".into(),
            "turns://u:p@127.0.0.1:5349?transport=tcp".into(),
        ];
        room.media(event("connected"))?;
        assert_eq!(updates.try_recv()?, "Подключено");
        room.media(event("ice-failed"))?;
        assert!(updates
            .try_recv()?
            .starts_with("ice=Auto cause=ice-failed "));
        assert_eq!(
            updates.try_recv()?,
            "Переподключаем звук и видео через TURN."
        );
        assert_eq!(
            updates.try_recv()?,
            "Повторное подключение через TURN по UDP..."
        );
        offer_audio(&mut room)?;
        room.media(event("connected"))?;
        assert_eq!(room.route, IceRoute::UdpRelay);
        assert!(room.stage == Stage::Room && room.reconnect_cause.is_none());
        assert_eq!(updates.try_iter().last().as_deref(), Some("Подключено"));
        Ok(())
    }

    #[test]
    fn ice_failure_keeps_the_room_and_requests_one_restart() -> Result<()> {
        let server = meeting_server()?;
        let (window, updates) = observe(&["warning"]);
        let (mut room, mut out) = incoming_call(&server)?;
        room.window = &window;
        room.check_setup(after(2))?;
        assert!(room.call.as_ref().unwrap().offer.candidates.is_empty());
        room.ice_servers.push("turns://u:p@relay.test:443".into());
        room.media(event("ice-ready"))?;
        for seconds in [16, 17] {
            room.check_setup(after(seconds))?;
        }
        assert!(updates.try_recv()?.contains("DTLS"));
        assert!(updates.try_recv().is_err());
        room.check_setup(after(31))?;
        assert!(
            room.restarting_until.is_some(),
            "DTLS timeout did not trigger a restart"
        );
        room.media(event("ice-failed"))?;
        assert!(updates.try_recv()?.contains("TURN"));
        assert!(updates.try_recv().is_err());
        assert!(room.stage == Stage::Room && room.call.is_none());
        let mut restarts = 0;
        while let Ok(packet) = out.try_recv() {
            let Packet::Stanza(xml) = packet else {
                bail!("room closed")
            };
            assert!(!xml.contains("unavailable"));
            if xml.contains("action='session-terminate'") {
                assert!(xml.contains("restart='true'") && xml.contains("id='bridge1'"));
                restarts += 1;
            }
        }
        assert_eq!(restarts, 1);
        room.check_setup(after(20))?;
        assert!(updates.try_recv()?.contains("Нет медиасвязи"));
        assert!(room.restarting_until.is_none());
        assert!(room.stage == Stage::Room);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn remember_udp_only_after_early_auto_failure_and_stable_recovery() -> Result<()> {
        let server = meeting_server()?;
        let path = std::env::temp_dir().join(format!("jitsi-udp-{:x}", fastrand::u128(..)));
        let open = |server| {
            let (tx, out) = mpsc::unbounded_channel();
            let join = Join {
                udp_hint_path: path.to_str().unwrap().into(),
                ..Join::default()
            };
            let mut room = Room::new(&|_, _| {}, server, join, tx);
            room.stage = Stage::Room;
            room.ice_servers = vec![
                "turn://user:secret@127.0.0.1:3478".into(),
                "turns://user:secret@127.0.0.1:5349?transport=tcp".into(),
            ];
            (room, out)
        };
        let (mut room, _out) = open(&server);
        offer_audio(&mut room)?;
        room.media(event("connected"))?;
        tokio::time::advance(Duration::from_secs(5)).await;
        room.media(event("ice-failed"))?;
        offer_audio(&mut room)?;
        assert_eq!(room.route, IceRoute::UdpRelay);
        room.media(event("connected"))?;
        tokio::time::advance(Duration::from_secs(6)).await;
        room.check_setup(Instant::now())?;
        assert!(!path.exists());
        tokio::time::advance(Duration::from_secs(5)).await;
        room.check_setup(Instant::now())?;
        let (window, warnings) = observe(&["warning"]);
        let (mut again, _out) = open(&server);
        again.window = &window;
        offer_audio(&mut again)?;
        assert_eq!(again.route, IceRoute::UdpRelay);
        assert!(warnings.try_recv().is_err());
        let saved = std::fs::read_to_string(&path)?;
        assert!(!saved.contains("secret") && !saved.contains("meet.test"));
        let mut other = meeting_server()?;
        other.origin.push_str(":8443");
        for (host, mode, udp, expected) in [
            (&other, "", true, IceRoute::Auto),
            (&server, "1", true, IceRoute::Relay),
            (&server, "", false, IceRoute::Auto),
        ] {
            let (mut fresh, _out) = open(host);
            fresh.join.relay_mode = mode.into();
            if !udp {
                fresh.ice_servers.remove(0);
            }
            offer_audio(&mut fresh)?;
            assert_eq!(fresh.route, expected);
        }
        again.media(event("ice-failed"))?;
        assert_eq!(again.route, IceRoute::Auto);
        offer_audio(&mut again)?;
        again.media(event("ice-failed"))?;
        assert_eq!(again.route, IceRoute::Relay);
        let (mut retry, _out) = open(&server);
        offer_audio(&mut retry)?;
        assert_eq!(retry.route, IceRoute::Auto);
        std::fs::write(&path, saved)?;
        std::fs::File::options()
            .write(true)
            .open(&path)?
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(31 * 60))?;
        assert!(!recent_udp(path.to_str().unwrap(), &server));
        std::fs::remove_file(path)?;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn rejoin_keeps_only_a_working_udp_route_without_credentials() -> Result<()> {
        let server = meeting_server()?;
        for (seconds, expected) in [(4, IceRoute::Auto), (10, IceRoute::UdpRelay)] {
            let (mut room, _out) = incoming_call(&server)?;
            room.route = IceRoute::UdpRelay;
            room.ice_servers.push("turn://u:p@relay.test:3478".into());
            room.media(event("connected"))?;
            tokio::time::advance(Duration::from_secs(seconds)).await;
            room.reconnect(mpsc::unbounded_channel().0, 1);
            assert!(room.ice_servers.is_empty() && room.call.is_none());
            assert_eq!(room.route, expected);
            room.reconnect(mpsc::unbounded_channel().0, 2);
            assert_eq!(room.route, expected);
            if expected == IceRoute::UdpRelay {
                let (tx, _rx) = mpsc::unbounded_channel();
                room.tx = tx;
                room.reconnecting = false;
                room.call = incoming_call(&server)?.0.call;
                room.ice_servers.push("turn://fresh.test:3478".into());
                room.media(event("ice-failed"))?;
                assert_eq!(room.reconnect_cause, Some("media-unavailable"));
                room.reconnect(mpsc::unbounded_channel().0, 1);
                assert_eq!(room.route, IceRoute::Auto);
            }
        }
        Ok(())
    }

    async fn fail_routes(room: &mut Room<'_>, first: IceRoute) -> Result<()> {
        room.ice_servers = vec![
            "turn://u:p@127.0.0.1:3478".into(),
            "turns://u:p@127.0.0.1:5349?transport=tcp".into(),
        ];
        for route in [first, IceRoute::UdpRelay, IceRoute::Relay] {
            offer_audio(room)?;
            assert_eq!(room.route, route);
            room.media(event("connected"))?;
            tokio::time::advance(Duration::from_secs(5)).await;
            room.media(event("ice-failed"))?;
        }
        assert!(room.reconnect_cause.is_some() && room.pending_restart.is_none());
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn rejoin_after_early_failures_skips_the_failed_route_cycle() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, _out) = joined(&server);
        fail_routes(&mut room, IceRoute::Auto).await?;
        let (tx, _out) = mpsc::unbounded_channel();
        room.reconnect(tx, 1);
        assert!(room.ice_servers.is_empty());
        room.ice_servers = vec!["turns://fresh:p@127.0.0.1:5349?transport=tcp".into()];
        offer_audio(&mut room)?;
        assert_eq!(room.route, IceRoute::Relay);
        room.media(event("connected"))?;
        tokio::time::advance(Duration::from_secs(5)).await;
        room.media(event("ice-failed"))?;
        assert_eq!(room.route, IceRoute::Auto);
        assert!(room.restarting_until.is_some());
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn early_ice_failure_moves_on_but_stable_calls_keep_their_route() -> Result<()> {
        let server = meeting_server()?;
        for (route, seconds, expected) in [
            (IceRoute::Auto, 4, IceRoute::UdpRelay),
            (IceRoute::UdpRelay, 4, IceRoute::Relay),
            (IceRoute::Relay, 4, IceRoute::Auto),
            (IceRoute::Auto, 10, IceRoute::Auto),
        ] {
            let (mut room, _out) = incoming_call(&server)?;
            room.route = route;
            room.ice_servers = vec![
                "turn://udp.test:3478".into(),
                "turns://tcp.test:443?transport=tcp".into(),
            ];
            room.media(event("connected"))?;
            tokio::time::advance(Duration::from_secs(seconds)).await;
            room.media(event("ice-disconnected"))?;
            room.media(event("connected"))?;
            room.media(event("ice-failed"))?;
            assert_eq!(room.route, expected);
            assert!(room.restarting_until.is_some() && room.reconnect_cause.is_none());
        }
        Ok(())
    }

    #[test]
    fn another_route_after_two_ice_failures() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, mut out) = incoming_call(&server)?;
        room.ice_servers = vec![
            "turn://udp.test:3478".into(),
            "turns://tcp.test:443?transport=tcp".into(),
        ];
        for expected in [Some(IceRoute::UdpRelay), Some(IceRoute::Relay), None] {
            room.media(event("ice-failed"))?;
            assert!(room.call.is_none() && room.stage == Stage::Room);
            if let Some(route) = expected {
                assert_eq!(room.route, route);
                assert_eq!(room.pending_restart.is_some(), route == IceRoute::Relay);
                room.check_setup(room.restart_allowed)?;
                assert!(room.pending_restart.is_none());
                assert!(room.restarting_until.is_some());
                room.call = incoming_call(&server)?.0.call;
                room.restarting_until = None;
            } else {
                assert!(room.restarting_until.is_none() && room.pending_restart.is_none());
            }
        }
        let mut restarts = 0;
        while let Ok(Packet::Stanza(xml)) = out.try_recv() {
            restarts += usize::from(xml.contains("restart='true'"));
        }
        assert_eq!(restarts, 2);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn echoed_terminate_only_affects_the_active_jingle_session() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, mut out) = incoming_call(&server)?;
        room.focus_muc = "room/focus".into();
        room.media(event("connected"))?;
        tokio::time::advance(Duration::from_secs(173)).await;
        room.restart_allowed = after(1);
        room.media(event("ice-failed"))?;
        let echo = room
            .pending_restart
            .as_ref()
            .unwrap()
            .replace("to='room/focus'", "from='room/focus'");
        assert!(echo.contains("<connectivity-error/>") && echo.contains("restart='true'"));
        room.receive(&echo)?;
        assert!(room.reconnect_cause.is_none() && room.pending_restart.is_some());
        room.check_setup(room.restart_allowed)?;
        room.receive(&echo)?;
        assert!(room.reconnect_cause.is_none() && room.restarting_until.is_some());
        let replies = std::iter::from_fn(|| out.try_recv().ok()).filter(|packet| {
            matches!(packet, Packet::Stanza(xml) if xml.contains("type='result'") && xml.contains("session-terminate-one-"))
        }).count();
        assert_eq!(replies, 2);
        offer_audio(&mut room)?;
        room.call.as_mut().unwrap().sid = "two".into();
        room.receive(&echo)?;
        assert!(room.reconnect_cause.is_none());
        room.receive(&echo.replace("sid='one'", "sid='two'"))?;
        assert_eq!(room.reconnect_cause, Some("jingle-terminated"));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn repeated_auto_failure_survives_room_reconnect() -> Result<()> {
        let server = meeting_server()?;
        for (seconds, udp, expected) in [
            (172, true, IceRoute::UdpRelay),
            (172, false, IceRoute::Auto),
            (301, true, IceRoute::Auto),
        ] {
            let (window, warnings) = observe(&["warning"]);
            let (mut room, _out) = incoming_call(&server)?;
            room.window = &window;
            room.ice_servers
                .push("turn://old:secret@127.0.0.1:3478".into());
            room.media(event("connected"))?;
            tokio::time::advance(Duration::from_secs(173)).await;
            room.media(event("ice-failed"))?;
            assert_eq!(room.route, IceRoute::Auto);
            assert!(warnings.try_recv().is_err());
            let (tx, _out) = mpsc::unbounded_channel();
            room.reconnect(tx, 1);
            assert!(room.ice_servers.is_empty());
            room.reconnecting = false;
            room.stage = Stage::Room;
            if udp {
                room.ice_servers
                    .push("turn://fresh:secret@127.0.0.1:3478".into());
            }
            offer_audio(&mut room)?;
            room.media(event("connected"))?;
            tokio::time::advance(Duration::from_secs(seconds)).await;
            room.media_events([event("ice-failed"), event("peer-failed")].into_iter())?;
            assert_eq!(room.route, expected);
            assert!(room.restarting_until.is_some());
            if expected == IceRoute::UdpRelay {
                assert!(warnings.try_recv()?.contains("TURN"));
                room.reconnect(mpsc::unbounded_channel().0, 1);
                assert_eq!(room.route, expected);
            }
            assert!(warnings.try_recv().is_err());
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn recovered_peer_in_same_batch_does_not_restart_media() -> Result<()> {
        let server = meeting_server()?;
        let (window, resets) = observe(&["media-reset", "diagnostic"]);
        let (mut room, _out) = incoming_call(&server)?;
        room.window = &window;
        room.media(event("connected"))?;
        tokio::time::advance(Duration::from_secs(173)).await;
        room.media_events(
            [
                event("ice-failed"),
                event("peer-failed"),
                event("ice-ready"),
                event("connected"),
            ]
            .into_iter(),
        )?;
        assert!(room.call.is_some() && room.restarting_until.is_none());
        assert_eq!(resets.try_recv()?, "webrtc recovered-before-reset");
        assert!(resets.try_recv().is_err());
        room.media_events([event("peer-failed"), event("ice-ready"), event("error")].into_iter())?;
        assert!(resets.try_recv()?.contains("cause=peer-failed"));
        assert!(room.restarting_until.is_some());
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_tcp_relay_changes_only_on_failure() -> Result<()> {
        let server = meeting_server()?;
        for (blocked, udp, expected) in [
            (true, true, IceRoute::UdpRelay),
            (false, true, IceRoute::Relay),
            (true, false, IceRoute::Relay),
        ] {
            let (mut room, _out) = incoming_call(&server)?;
            room.join.relay_mode = "1".into();
            room.route = IceRoute::Relay;
            room.ice_servers.push("turns://tcp.test:443".into());
            if udp {
                room.ice_servers.push("turn://udp.test:3478".into());
            }
            room.media(event("connected"))?;
            tokio::time::advance(Duration::from_secs(60)).await;
            let mut pressure = event("tcp-pressure");
            pressure.id = 1;
            room.media(pressure)?;
            if !blocked {
                room.media(event("tcp-pressure"))?;
            }
            assert!(room.call.is_some() && room.restarting_until.is_none());
            room.media(event("ice-failed"))?;
            assert_eq!(room.route, expected);
            assert!(room.restarting_until.is_some());
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn repeated_tcp_retransmissions_try_udp_once() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, mut out) = incoming_call(&server)?;
        room.join.relay_mode = "1".into();
        room.route = IceRoute::Relay;
        room.ice_servers.push("turns://tcp.test:443".into());
        room.media(event("connected"))?;
        tokio::time::advance(Duration::from_secs(30)).await;
        room.tcp_stalled()?;
        assert!(room.call.is_some());
        room.ice_servers.push("turn://udp.test:3478".into());
        let bridge = room.call.as_mut().unwrap().bridge_id.take();
        assert!(!room.can_try_udp());
        room.call.as_mut().unwrap().bridge_id = bridge;
        room.media(event("ice-disconnected"))?;
        assert!(!room.can_try_udp());
        room.media(event("ice-ready"))?;
        assert!(room.can_try_udp());
        room.media(event("tcp-stalled"))?;
        assert!(room.call.is_some(), "late event after screen stopped");
        room.tcp_stalled()?;
        assert_eq!(room.route, IceRoute::UdpRelay);
        assert!(room.restarting_until.is_some());
        let mut restarts = 0;
        while let Ok(Packet::Stanza(xml)) = out.try_recv() {
            restarts += usize::from(xml.contains("restart='true'"));
        }
        assert_eq!(restarts, 1);
        room.call = incoming_call(&server)?.0.call;
        room.media(event("connected"))?;
        room.media(event("ice-failed"))?;
        assert_eq!(room.route, IceRoute::Relay);
        room.call = incoming_call(&server)?.0.call;
        room.media(event("connected"))?;
        tokio::time::advance(Duration::from_secs(60)).await;
        room.tcp_stalled()?;
        assert!(room.call.is_some(), "repeated switch after UDP failed");
        room.reconnect(mpsc::unbounded_channel().0, 1);
        assert!(room.tried_udp_on_stall);
        Ok(())
    }

    #[test]
    fn udp_mode_starts_on_turn_and_stays_relayed_after_failure() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, _out) = joined(&server);
        room.join.relay_mode = "udp".into();
        room.ice_servers = vec![
            "turns://u:p@127.0.0.1:5349?transport=tcp".into(),
            "turn://u:p@127.0.0.1:3478".into(),
        ];
        offer_audio(&mut room)?;
        assert_eq!(room.route, IceRoute::UdpRelay);
        room.media(event("ice-failed"))?;
        offer_audio(&mut room)?;
        assert_eq!(room.route, IceRoute::Relay);
        room.call = None;
        room.ice_servers.clear();
        assert!(offer_audio(&mut room)
            .unwrap_err()
            .to_string()
            .contains("TURN"));
        Ok(())
    }

    #[test]
    fn udp_first_uses_fresh_turn_servers_and_keeps_tls_fallback() {
        use IceRoute::*;
        let udp = "turn://udp.test:3478".to_string();
        let tls = "turns://tls.test:443?transport=tcp".to_string();
        let servers = [tls, udp];
        assert_eq!(Auto.for_offer("", &servers), Auto);
        assert_eq!(Auto.for_offer("1", &servers), Relay);
        assert_eq!(Auto.for_offer("udp", &servers), UdpRelay);
        assert_eq!(UdpRelay.next("udp", &servers), Some(Relay));
        assert_eq!(Relay.next("1", &servers), Some(UdpRelay));
        assert_eq!(Relay.next("1", &servers[..1]), None);
        assert_eq!(Relay.next("1", &servers[1..]), None);
        assert_eq!(Relay.for_offer("udp", &servers), Relay);
        assert_eq!(Auto.for_offer("udp", &servers[..1]), Relay);
        assert_eq!(Auto.next("", &servers[1..]), Some(UdpRelay));
        assert_eq!(UdpRelay.next("udp", &servers[1..]), None);
        assert_eq!(UdpRelay.for_offer("", &servers[..1]), Auto);
        assert_eq!(Relay.for_offer("", &[]), Auto);
        assert_eq!(Auto.for_offer("udp", &[]), Relay);
    }

    #[tokio::test(start_paused = true)]
    async fn relay_only_escapes_early_failures_without_going_direct() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, _out) = joined(&server);
        room.join.relay_mode = "1".into();
        fail_routes(&mut room, IceRoute::Relay).await
    }

    #[test]
    fn stalled_udp_recovery_moves_to_tls_only_if_available() -> Result<()> {
        let server = meeting_server()?;
        for (tls, allocated) in [(false, false), (true, false), (true, true)] {
            let (mut room, _out) = joined(&server);
            room.had_media = true;
            room.route = IceRoute::UdpRelay;
            room.ice_servers = vec!["turn://u:p@127.0.0.1:3478".into()];
            if tls {
                room.ice_servers
                    .push("turns://u:p@127.0.0.1:5349?transport=tcp".into());
            }
            offer_audio(&mut room)?;
            assert_eq!(room.route, IceRoute::UdpRelay);
            let setup = room.call.as_mut().unwrap().setup.as_mut().unwrap();
            setup.acknowledged = true;
            setup.relay = allocated;
            room.check_setup(after(4))?;
            assert!(room.call.is_some());
            room.check_setup(after(5))?;
            assert_eq!(room.call.is_none(), tls && !allocated);
            if tls && !allocated {
                assert_eq!(room.route, IceRoute::Relay);
                assert!(room.reconnect_cause.is_none());
            }
        }
        Ok(())
    }

    #[test]
    fn stalled_turn_allocation_uses_the_other_relay() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, _out) = joined(&server);
        room.join.relay_mode = "1".into();
        room.ice_servers = vec![
            "turns://u:p@127.0.0.1:5349?transport=tcp".into(),
            "turn://u:p@127.0.0.1:3478".into(),
        ];
        offer_audio(&mut room)?;
        room.call
            .as_mut()
            .unwrap()
            .setup
            .as_mut()
            .unwrap()
            .acknowledged = true;
        room.check_setup(after(8))?;
        assert!(room.restarting_until.is_some());
        offer_audio(&mut room)?;
        assert_eq!(room.route, IceRoute::UdpRelay);
        Ok(())
    }

    #[test]
    fn relay_mode_prefers_a_single_tls_server() {
        let mut servers = vec!["stun://a:3478".into()];
        assert!(relay(&servers).is_err());
        servers.extend(["turn://b:3478".into(), "turns://c:443?transport=tcp".into()]);
        assert_eq!(relay(&servers).unwrap(), "turns://c:443?transport=tcp");
    }

    #[test]
    fn optional_session_skips_one_round_trip_after_binding() -> Result<()> {
        let server = meeting_server()?;
        for (optional, request) in [("<optional/>", "services-2"), ("", "session")] {
            let (mut room, mut out) = guest(&server);
            room.stage = Stage::Restart;
            room.receive(&format!("<features><session xmlns='urn:ietf:params:xml:ns:xmpp-session'>{optional}</session></features>"))?;
            assert!(stanza(&mut out).contains("id='bind'"));
            room.receive(
                "<iq id='bind' type='result'><bind><jid>a@meet.test/native</jid></bind></iq>",
            )?;
            assert!(stanza(&mut out).contains(&format!("id='{request}'")));
            assert!(out.is_empty());
        }
        Ok(())
    }

    #[test]
    fn guest_can_discover_turn_on_main_domain() -> Result<()> {
        let server = Instance::from_config(
            "https://meet.test/".parse()?,
            "demo".into(),
            String::new(),
            false,
            "hosts:{domain:'meet.test',anonymousdomain:'guest.meet.test'}",
        )?;
        let (mut room, mut out) = guest(&server);
        room.stage = Stage::Session;
        room.receive("<iq type='result' id='session'/>")?;
        let Packet::Stanza(request) = out.try_recv()? else {
            bail!("missing XEP-0215 request")
        };
        let doc = Document::parse(&request)?;
        assert_eq!(doc.root_element().attribute("to"), Some("meet.test"));
        let id = doc.root_element().attribute("id").unwrap();
        assert!(request.contains("extdisco:2"));
        assert!(out.is_empty(), "conference started before TURN discovery");
        room.receive(&format!("<iq from='meet.test' type='error' id='{id}'/>"))?;
        let Packet::Stanza(retry) = out.try_recv()? else {
            bail!("missing XEP-0215 fallback")
        };
        assert!(retry.contains("extdisco:1"));
        let doc = Document::parse(&retry)?;
        let id = doc.root_element().attribute("id").unwrap();
        let services=format!("<iq type='result' id='{id}' from='meet.test'><services xmlns='urn:xmpp:extdisco:1'><service host='relay.test' port='443' type='turns' transport='tcp' username='a:b' password='p/q+'/></services></iq>");
        room.receive(&services.replace("from='meet.test'", "from='other.test'"))?;
        assert!(room.ice_servers.is_empty());
        room.receive(&services)?;
        assert!(matches!(out.try_recv()?, Packet::Stanza(xml) if xml.contains("<conference ")));
        assert_eq!(
            room.ice_servers,
            ["turns://a%3Ab:p%2Fq%2B@relay.test:443?transport=tcp"]
        );
        Ok(())
    }

    fn stanza(out: &mut mpsc::UnboundedReceiver<Packet>) -> String {
        let Packet::Stanza(xml) = out.try_recv().unwrap() else {
            panic!("expected stanza")
        };
        Document::parse(&xml).unwrap();
        xml
    }

    #[test]
    fn moderation_follows_room_roles_and_targets_present_occupants() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, mut out) = joined(&server);
        let jid = server.jid();
        let own = format!("{jid}/{}", room.endpoint);
        let role = |name| {
            format!("<presence from='{own}'><x xmlns='http://jabber.org/protocol/muc#user'><item role='{name}'/></x></presence>")
        };
        room.receive(&format!(
            "<presence from='{own}'><x><item role='moderator'/></x></presence>"
        ))?;
        room.receive(&format!(
            "<presence from='{jid}/a&amp;b'><audiomuted>false</audiomuted></presence>"
        ))?;
        room.receive(&format!("<presence from='{jid}/other'><x xmlns='http://jabber.org/protocol/muc#user'><item role='moderator'/></x><audiomuted>true</audiomuted></presence>"))?;
        assert!(room.users["other"].moderator);
        room.moderate("kick", "peer:a&b")?;
        assert!(out.is_empty());
        room.receive(&role("moderator"))?;
        assert!(room.moderator);
        for key in ["local", "peer:missing", "peer:focus", "peer:a&b/screen"] {
            room.moderate("kick", key)?;
        }
        room.moderate("promote", "peer:other")?;
        assert!(out.is_empty());
        for action in ["audio", "video", "mute-all"] {
            room.moderate(action, if action == "mute-all" { "" } else { "peer:a&b" })?;
            let xml = stanza(&mut out);
            assert!(xml.contains(&format!("to='{jid}/focus'")));
            assert!(xml.contains(&format!("jid='{jid}/a&amp;b'>true</mute>")));
            assert!(xml.contains(if action == "video" {
                "jitmeet/video"
            } else {
                "jitmeet/audio"
            }));
            assert!(out.is_empty());
        }
        for (action, new_role) in [("promote", "moderator"), ("kick", "none")] {
            room.moderate(action, "peer:a&b")?;
            let xml = stanza(&mut out);
            assert!(xml.contains(&format!("to='{jid}'")));
            assert!(xml.contains(&format!("nick='a&amp;b' role='{new_role}'")));
            assert!(!xml.contains("affiliation"));
            let doc = Document::parse(&xml)?;
            let id = doc.root_element().attribute("id").unwrap();
            room.receive(&format!("<iq type='error' from='{jid}' id='{id}'/>"))?;
            assert!(room.stage == Stage::Room && !room.users["a&b"].moderator);
        }
        room.receive(&role("participant"))?;
        room.moderate("mute-all", "")?;
        assert!(!room.moderator && out.is_empty());
        let kicked = format!("<presence type='unavailable' from='{own}'><x xmlns='http://jabber.org/protocol/muc#user'><status code='307'/></x></presence>");
        assert!(room
            .receive(&kicked)
            .unwrap_err()
            .to_string()
            .contains("Модератор"));
        Ok(())
    }

    fn observe(
        kinds: &'static [&'static str],
    ) -> (
        impl Fn(&'static str, String),
        std::sync::mpsc::Receiver<String>,
    ) {
        let (tx, updates) = std::sync::mpsc::channel();
        let window = move |kind, data| {
            if kinds.contains(&kind) {
                tx.send(data).unwrap();
            }
        };
        (window, updates)
    }

    #[test]
    fn voice_tracks_the_current_unmuted_owner() -> Result<()> {
        let server = meeting_server()?;
        let (window, updates) = observe(&["voice"]);
        let (mut room, _out) = incoming_call(&server)?;
        room.window = &window;
        let jid = server.jid();
        let mute = |state| {
            format!("<presence from='{jid}/bob'><audiomuted>{state}</audiomuted></presence>")
        };
        let sources = |action| {
            format!("<jingle action='{action}' sid='one'><content name='audio'><description media='audio'>
            <source ssrc='21'><ssrc-info owner='{jid}/bob'/></source>
            <source ssrc='22' name='bob-a1'/></description></content></jingle>")
        };
        let voice = |id| Event {
            kind: "voice".into(),
            id,
            value: "68".into(),
        };
        room.jingle(
            Document::parse(&sources("source-add"))?.root_element(),
            "room/focus",
        )?;
        room.receive(&mute(true))?;
        room.media(voice(21))?;
        room.media(voice(0))?;
        assert!(updates.try_recv().is_err());
        room.receive(&mute(false))?;
        for id in [21, 22] {
            room.media(voice(id))?;
            assert_eq!(updates.try_recv()?, r#"["peer:bob",68]"#);
        }
        room.jingle(
            Document::parse(&sources("source-remove"))?.root_element(),
            "room/focus",
        )?;
        room.media(voice(21))?;
        assert!(updates.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn viewer_limit_ignores_bursts_and_expires() {
        let mut link = Download::default();
        let start = Instant::now();
        for (sec, loss, expected) in [
            (0, 4., 100),
            (0, 90., 100),
            (2, 0., 100),
            (4, 3., 100),
            (6, 3., 75),
            (8, 3., 55),
            (10, 9., 35),
            (12, 0., 55),
            (28, 4., 100),
        ] {
            let now = start + Duration::from_secs(sec);
            link.update(loss, now);
            assert_eq!(link.limit(now), expected, "at {sec}s");
        }
    }

    #[test]
    fn persistent_viewer_loss_backs_off_again() {
        let mut link = Download::default();
        let start = Instant::now();
        for (sec, loss, expected) in [(0, 28., 35), (10, 33., 20), (20, 26., 20), (30, 0., 35)] {
            let now = start + Duration::from_secs(sec);
            link.update(loss, now);
            assert_eq!(link.limit(now), expected, "at {sec}s");
        }
    }

    #[test]
    #[ignore = "requires H.264 and VP9 plugins, default codec selection"]
    fn automatic_h264_keeps_vp8_and_vp9_reception() -> Result<()> {
        ffi::init_gst();
        let server = meeting_server()?;
        let (mut room, mut out) = joined(&server);
        let offer = format!(
            "<jingle action='session-initiate' sid='video'>
            <content name='v'><description media='video'>
            <payload-type id='100' name='VP8'><rtcp-fb type='nack'/></payload-type>
            <payload-type id='101' name='VP9' clockrate='90000'>
                <rtcp-fb type='nack' subtype='pli'/></payload-type>
            <payload-type id='107' name='H264' clockrate='90000'>
                <parameter name='profile-level-id' value='42e01f;level-asymmetry-allowed=1;packetization-mode=1;'/>
                <rtcp-fb type='nack'/></payload-type>
            </description><transport ufrag='test' pwd='longEnoughPasswordForIce'>
            <fingerprint hash='sha-256' setup='actpass'>{}</fingerprint></transport>
            </content></jingle>",
            ["AA"; 32].join(":")
        );
        room.jingle(Document::parse(&offer)?.root_element(), "room/focus")?;
        assert!(stanza(&mut out).contains("session-accept"));
        let presence = stanza(&mut out);
        let call = room.call.unwrap();
        if call.offer.h264 == 0 {
            assert_eq!(call.offer.tracks[0].pt, 100);
            assert_eq!(call.offer.extra_h264, Some((107, 31)));
            assert!(presence.contains(
                "<jitsi_participant_codecList>vp8,h264,vp9</jitsi_participant_codecList>"
            ));
        } else {
            assert_eq!(call.offer.h264, 31);
            assert!(presence.contains(
                "<jitsi_participant_codecList>h264,vp8,vp9</jitsi_participant_codecList>"
            ));
        }
        let answer = call.trickle_answer.unwrap();
        for line in [
            "a=rtpmap:107 H264/90000",
            "a=rtcp-fb:100 nack",
            "a=rtcp-fb:101 nack pli",
            "a=rtcp-fb:107 nack",
        ] {
            assert!(answer.lines().any(|l| l == line), "missing {line}");
        }
        Ok(())
    }

    #[test]
    fn rtt_sharing_requires_permission_and_sends_only_latency() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, _out) = incoming_call(&server)?;
        let (tx, mut outgoing) = mpsc::channel(8);
        let call = room.call.as_mut().unwrap();
        call.marks = Some(tx);
        call.bridge_ready = true;
        let report = r#"{"rtt":76,"streams":[{"ssrc":31}],"send":{"loss":12}}"#;
        room.stats(report);
        assert!(outgoing.try_recv().is_err());
        room.share_rtt = true;
        room.stats(report);
        let msg: serde_json::Value = serde_json::from_str(&outgoing.try_recv()?)?;
        assert_eq!(msg, json!({"colibriClass":"EndpointStats","jvbRTT":76}));
        room.stats(r#"{"streams":[]}"#);
        room.stats(r#"{"streams":[],"rtt":60001}"#);
        room.call.as_mut().unwrap().bridge_ready = false;
        room.stats(report);
        room.call.as_mut().unwrap().bridge_ready = true;
        room.share_rtt = false;
        room.stats(report);
        assert!(outgoing.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn existing_desktop_and_camera_follow_sources_at_join() -> Result<()> {
        let server = meeting_server()?;
        let (window, updates) = observe(&["screens", "frame", "mark", "stats", "peer-rtt"]);
        let (mut room, mut out) = joining(&server, &window);
        room.presence(true)?;
        assert!(stanza(&mut out)
            .contains("<jitsi_participant_codecList>vp8</jitsi_participant_codecList>"));
        let jid = server.jid();
        let presence = |info: &str| {
            format!("<presence from='{jid}/bob'><c node='urn:jitsi-native'/><nick>Bob</nick><jitsi_participant_codecList>vp8,VP9</jitsi_participant_codecList><SourceInfo>{info}</SourceInfo></presence>")
        };
        room.receive(&presence(r#"{"bob-v0":{"muted":true},"bob-v1":{"videoType":"desktop","muted":false},"eve-v1":{"videoType":"desktop"}}"#))?;
        assert_eq!(updates.try_recv()?, r#"[["peer:bob/v1","Bob"]]"#);
        room.receive(&format!("<presence from='{jid}/{}'/>", room.endpoint))?;
        ffi::init_gst();
        let offer = format!("<jingle action='session-initiate' sid='video'>
            <content name='video'><description media='video'><payload-type id='100' name='VP8'>
            <rtcp-fb type='nack'/><rtcp-fb type='nack' subtype='pli'/></payload-type>
            <source ssrc='20' name='bob-v0'/><source ssrc='21' name='bob-v1'/>
            <source ssrc='22' videoType='desktop'><ssrc-info owner='{jid}/bob'/></source></description>
            <transport ufrag='test' pwd='longEnoughPasswordForIce'>
            <fingerprint hash='sha-256' setup='actpass'>{}</fingerprint></transport></content></jingle>", ["AA";32].join(":"));
        room.jingle(Document::parse(&offer)?.root_element(), "room/focus")?;
        let answer = room.call.as_ref().unwrap().trickle_answer.as_ref().unwrap();
        assert!(answer.lines().any(|line| line == "a=rtcp-fb:100 nack"));
        assert!(answer.lines().any(|line| line == "a=rtcp-fb:100 nack pli"));
        let (bridge, state) = tokio::sync::watch::channel(transport::VideoState::default());
        room.call.as_mut().unwrap().bridge = Some(bridge);
        room.sync_video();
        let constraints = state.borrow().constraints();
        assert_eq!(constraints["onStageSources"], json!(["bob-v1"]));
        assert_eq!(constraints["constraints"]["bob-v1"]["maxHeight"], 1080);
        room.quality(360);
        room.quality(9999);
        let low = state.borrow().constraints();
        assert_eq!(low["constraints"]["bob-v1"]["maxHeight"], 360);
        assert_eq!(low["defaultConstraints"]["maxHeight"], 720);
        room.receive_video("peer:bob/v1", 720, true);
        assert_eq!(
            state.borrow().constraints()["constraints"]["bob-v1"]["maxHeight"],
            720
        );
        room.receive_video("peer:bob/v1", -1, false);
        assert_eq!(updates.try_recv()?, r#"[["peer:bob/v1","Bob"]]"#);
        let (send_mark, mut marks) = mpsc::channel(2);
        room.call.as_mut().unwrap().marks = Some(send_mark);
        room.mark("peer:bob/v1", 1.1, 0.9, true);
        room.mark("peer:bob/v1", 0.3, 0.9, true);
        let mut msg: serde_json::Value = serde_json::from_str(&marks.try_recv()?)?;
        assert!(marks.try_recv().is_err());
        msg["from"] = json!("eve");
        room.bridge_event(&msg.to_string());
        msg["from"] = json!("bob");
        room.bridge_event(&msg.to_string());
        assert_eq!(
            updates.try_recv()?,
            r#"["peer:bob/v1","peer:bob",0.3,0.9,true]"#
        );
        room.bridge_event(r#"{"colibriClass":"EndpointStats","from":"bob","jvbRTT":76}"#);
        assert_eq!(updates.try_recv()?, r#"["peer:bob",76.0]"#);
        for (from, loss) in [("eve", 33), ("bob", -1), ("bob", 101)] {
            room.bridge_event(
                &json!({"colibriClass":"EndpointStats","from":from,"packetLoss":{"download":loss}})
                    .to_string(),
            );
        }
        room.bridge_event(
            r#"{"colibriClass":"EndpointStats","from":"bob","packetLoss":{"upload":50}}"#,
        );
        assert!(room.call.as_ref().unwrap().downloads.is_empty());
        room.bridge_event(
            r#"{"colibriClass":"EndpointStats","from":"bob","packetLoss":{"download":8}}"#,
        );
        let report = &room.call.as_ref().unwrap().downloads["bob"];
        assert_eq!(report.limit(Instant::now()), 35);
        assert_eq!(report.limit(after(16)), 100);
        room.stats(r#"{"streams":[{"ssrc":21},{"ssrc":42}]}"#);
        let stats: serde_json::Value = serde_json::from_str(&updates.try_recv()?)?;
        assert_eq!(
            stats["streams"],
            json!([{"ssrc":21,"kind":"screen","key":"peer:bob"}])
        );
        let frame = |id| Event {
            kind: "frame".into(),
            id,
            value: String::new(),
        };
        room.media(Event {
            kind: "connected".into(),
            id: 0,
            value: String::new(),
        })?;
        let joined = Instant::now();
        for seconds in 0..10 {
            room.check_setup(joined + Duration::from_secs(seconds))?;
            assert_eq!(state.borrow().constraints(), low, "waiting for Colibri");
        }
        let bridge_ready = |id| Event {
            kind: "bridge-ready".into(),
            id,
            value: String::new(),
        };
        room.media(bridge_ready(1))?;
        assert!(room.users["bob"].vp9 && !room.users["bob"].hevc);
        for id in [42, 20, 21] {
            room.media(Event {
                kind: "video-loss".into(),
                id,
                value: "9".into(),
            })?;
        }
        let mut feedback: serde_json::Value = serde_json::from_str(&marks.try_recv()?)?;
        assert!(marks.try_recv().is_err());
        assert_eq!(feedback["to"], "bob");
        assert_eq!(feedback["msgPayload"]["loss"], 9);
        feedback["from"] = json!("bob");
        room.call.as_mut().unwrap().downloads.clear();
        room.bridge_event(&feedback.to_string());
        assert_eq!(
            room.call.as_ref().unwrap().downloads["bob"].limit(Instant::now()),
            35
        );
        let now = joined + Duration::from_secs(10);
        room.check_setup(now)?;
        room.check_setup(now + Duration::from_secs(1))?;
        assert_eq!(state.borrow().constraints(), low);
        room.check_setup(now + Duration::from_secs(2))?;
        let paused = state.borrow().constraints();
        assert_eq!(paused["constraints"]["bob-v1"]["maxHeight"], 0);
        assert_eq!(paused["onStageSources"], json!([]));
        assert_eq!(paused["defaultConstraints"]["maxHeight"], 720);
        room.check_setup(now + Duration::from_secs(3))?;
        assert_eq!(state.borrow().constraints(), low);
        room.check_setup(now + Duration::from_secs(6))?;
        assert_eq!(state.borrow().constraints(), paused);
        room.check_setup(now + Duration::from_secs(7))?;
        assert_eq!(state.borrow().constraints(), low);
        room.media(frame(21))?;
        for seconds in [8, 15, 30] {
            room.check_setup(now + Duration::from_secs(seconds))?;
            assert_eq!(state.borrow().constraints(), low);
        }
        assert_eq!(updates.try_iter().last().unwrap(), r#"["peer:bob/v1",21]"#);
        room.receive_video("peer:bob/v1", 0, true);
        assert_eq!(state.borrow().constraints()["onStageSources"], json!([]));
        room.media(frame(21))?;
        assert!(updates.try_recv().is_err());
        room.receive_video("peer:bob/v1", -1, false);
        room.check_setup(now + Duration::from_secs(31))?;
        room.check_setup(now + Duration::from_secs(33))?;
        assert_eq!(state.borrow().constraints(), paused);
        room.check_setup(now + Duration::from_secs(34))?;
        room.media(frame(21))?;
        updates.try_recv()?;
        room.check_setup(now + Duration::from_secs(37))?;
        assert_eq!(state.borrow().constraints(), low);
        room.receive_video("peer:bob/v1", 0, true);
        room.receive_video("peer:bob/v1", -1, false);
        room.check_setup(now + Duration::from_secs(38))?;
        room.receive_video("peer:bob/v1", 900, true);
        room.media(Event {
            kind: "video-rtp".into(),
            id: 21,
            value: String::new(),
        })?;
        room.check_setup(now + Duration::from_secs(40))?;
        let starting = state.borrow().constraints();
        assert_eq!(starting["constraints"]["bob-v1"]["maxHeight"], 360);
        assert_eq!(starting["onStageSources"], json!(["bob-v1"]));
        room.sync_video();
        assert_eq!(state.borrow().constraints(), starting);
        assert!(updates.try_recv().is_err());
        room.check_setup(now + Duration::from_secs(44))?;
        assert_eq!(state.borrow().constraints(), starting);
        room.media(frame(21))?;
        room.check_setup(now + Duration::from_secs(45))?;
        assert_eq!(
            state.borrow().constraints()["constraints"]["bob-v1"]["maxHeight"],
            900
        );
        updates.try_iter().for_each(drop);
        room.receive_video("peer:bob/v1", -1, false);
        room.media(bridge_ready(0))?;
        assert_eq!(state.borrow().constraints(), low);
        room.check_setup(now + Duration::from_secs(45))?;
        room.receive_video("peer:bob/v1", 0, true);
        room.receive_video("peer:bob/v1", -1, false);
        room.media(Event {
            kind: "video-rtp".into(),
            id: 21,
            value: String::new(),
        })?;
        room.media(bridge_ready(1))?;
        room.check_setup(now + Duration::from_secs(55))?;
        assert_eq!(state.borrow().constraints(), low, "RTP before Colibri");
        room.check_setup(now + Duration::from_secs(57))?;
        assert_eq!(state.borrow().constraints(), low);
        room.receive_video("peer:bob/v1", 180, false);
        room.check_setup(now + Duration::from_secs(58))?;
        assert_eq!(
            state.borrow().constraints()["constraints"]["bob-v1"]["maxHeight"],
            180
        );
        room.receive_video("peer:bob/v1", 720, true);
        room.check_setup(now + Duration::from_secs(61))?;
        assert_eq!(state.borrow().constraints(), starting);
        room.check_setup(now + Duration::from_secs(65))?;
        assert_eq!(
            state.borrow().constraints()["constraints"]["bob-v1"]["maxHeight"],
            720
        );
        room.receive_video("peer:bob/v1", -1, false);
        let remove = |id| {
            format!("<jingle action='source-remove' sid='video'><content name='video'><description media='video'><source ssrc='{id}'/></description></content></jingle>")
        };
        for id in [22, 21] {
            room.jingle(Document::parse(&remove(id))?.root_element(), "room/focus")?;
            assert_eq!(state.borrow().screens.is_empty(), id == 21);
            updates.try_iter().for_each(drop);
            room.media(frame(id))?;
            assert!(updates.try_recv().is_err());
        }
        room.receive(&presence(r#"{"bob-v0":{"videoType":"desktop_high_fps"}}"#))?;
        room.media(frame(20))?;
        assert_eq!(updates.try_iter().last().unwrap(), r#"["peer:bob/v0",20]"#);
        room.receive(&presence(r#"{"bob-v0":{"videoType":"camera"}}"#))?;
        room.media(frame(20))?;
        assert_eq!(updates.try_iter().last().unwrap(), r#"["peer:bob",20]"#);
        room.receive_video("peer:bob", 180, true);
        let camera = state.borrow().constraints();
        assert_eq!(camera["onStageSources"], json!(["bob-v0"]));
        assert_eq!(camera["constraints"]["bob-v0"]["maxHeight"], 180);
        assert!(camera["constraints"].get("bob-v1").is_none());
        assert!(state.borrow().screens.is_empty());
        let legacy = "<jingle action='source-add' sid='video'><content name='video'><description media='video'><source name='alice-v1' ssrc='22'/></description></content></jingle>";
        room.receive(&format!("<presence from='{jid}/alice'/>"))?;
        room.mix("peer:bob", 0, false);
        assert_eq!(
            state.borrow().audio,
            Some((false, vec!["bob-a0".to_owned()]))
        );
        room.mix("peer:bob", 68, false);
        assert!(state.borrow().audio.is_none());
        room.mix("peer:alice", 250, true);
        assert_eq!(room.levels["alice"], 250);
        room.mix("peer:alice", 301, true);
        assert_eq!(room.levels["alice"], 300);
        assert_eq!(
            state.borrow().audio,
            Some((true, vec!["alice-a0".to_owned()]))
        );
        room.jingle(Document::parse(legacy)?.root_element(), "room/focus")?;
        room.media(frame(22))?;
        assert_eq!(
            updates.try_iter().last().unwrap(),
            r#"["peer:alice/v1",22]"#
        );
        room.receive(&format!(
            "<presence from='{jid}/alice' type='unavailable'/>"
        ))?;
        assert!(state.borrow().audio.is_none());
        assert!(room.solo.is_empty());
        assert_eq!(room.levels["bob"], 68);
        assert!(state.borrow().screens.is_empty());
        Ok(())
    }

    #[test]
    fn microphone_state_before_own_presence() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, _out) = joining(&server, &|_, _| {});
        let jid = server.jid();
        for (fields, enabled) in [
            ("", false),
            ("<SourceInfo>{}</SourceInfo>", false),
            (
                r#"<SourceInfo>{"bob-v0":{"muted":false},"alice-a0":{"muted":false}}</SourceInfo>"#,
                false,
            ),
            ("<audiomuted>true</audiomuted>", false),
            ("<audiomuted>false</audiomuted>", true),
            (
                r#"<SourceInfo>{"bob-a0":{"muted":true}}</SourceInfo><audiomuted>false</audiomuted>"#,
                false,
            ),
            (
                r#"<SourceInfo>{"bob-a1":{"muted":false}}</SourceInfo>"#,
                true,
            ),
            (
                r#"<SourceInfo>{"bob-a0":{"muted":true},"bob-a1":{"muted":false}}</SourceInfo>"#,
                true,
            ),
            ("<SourceInfo>{}</SourceInfo>", false),
        ] {
            room.receive(&format!("<presence from='{jid}/bob'>{fields}</presence>"))?;
            assert_eq!(room.users["bob"].mic, enabled, "presence: {fields}");
        }
        room.receive(&format!("<presence from='{jid}/{}'/>", room.endpoint))?;
        assert!(room.stage == Stage::Room && !room.users["bob"].mic);
        Ok(())
    }

    #[test]
    fn raised_hand_survives_device_updates() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, mut out) = joined(&server);
        room.raise_hand(true)?;
        assert!(room.hand > 0);
        let raised = room.hand.to_string();
        room.devices(true, false)?;
        room.raise_hand(false)?;
        for value in [raised.as_str(), raised.as_str(), "0"] {
            let xml = stanza(&mut out);
            let doc = Document::parse(&xml)?;
            assert_eq!(
                tag(doc.root_element(), "jitsi_participant_raisedHand"),
                Some(value)
            );
        }
        Ok(())
    }

    #[test]
    fn guest_to_room_and_leave() -> Result<()> {
        let server = Instance::from_config(
            "https://meet.example/".parse()?,
            "demo".into(),
            String::new(),
            false,
            "hosts: {domain:'meet.test',muc:'muc.meet.test'}",
        )?;
        let (tx, mut out) = mpsc::unbounded_channel();
        let join = Join {
            name: "A & B".into(),
            password: "<private>".into(),
            ..Join::default()
        };
        let (sound_tx, sounds) = std::sync::mpsc::channel();
        let window = move |kind, data| {
            if kind == "sound" {
                sound_tx.send(data).unwrap();
            }
        };
        let mut room = Room::new(&window, &server, join, tx);
        room.receive("<body xmlns='http://jabber.org/protocol/httpbind'><stream:features xmlns:stream='http://etherx.jabber.org/streams'><mechanisms><mechanism>ANONYMOUS</mechanism></mechanisms></stream:features></body>")?;
        assert!(stanza(&mut out).contains("mechanism='ANONYMOUS'"));
        room.receive("<success/>")?;
        assert!(matches!(out.try_recv()?, Packet::Open));
        let mut next = || stanza(&mut out);
        room.receive("<features/>")?;
        assert!(next().contains("id='bind'"));
        room.receive(
            "<iq id='bind' type='result'><bind><jid>a@meet.test/native</jid></bind></iq>",
        )?;
        assert!(next().contains("id='session'"));
        room.receive("<iq id='session' type='result'/>")?;
        assert!(next().contains("extdisco"));
        room.receive("<iq id='services-2' type='result' from='meet.test'><services xmlns='urn:xmpp:extdisco:2'/></iq>")?;
        assert!(next().contains("room='demo@muc.meet.test'"));
        room.receive("<iq id='focus' from='focus.meet.test' type='result'><conference ready='true' focusjid='focus@auth.meet.test'/></iq>")?;
        let presence = next();
        let doc = Document::parse(&presence)?;
        let own = doc.root_element().attribute("to").unwrap();
        assert_eq!(tag(doc.root_element(), "nick"), Some("A & B"));
        assert_eq!(tag(doc.root_element(), "password"), Some("<private>"));
        room.receive("<presence from='demo@muc.meet.test/stranger'><x><item jid='focus@auth.meet.test/bot'/></x></presence>")?;
        assert!(room.focus_muc.is_empty());
        room.receive("<presence from='demo@muc.meet.test/focus'><x xmlns='http://jabber.org/protocol/muc#user'><item jid='focus@auth.meet.test/bot'/></x></presence>")?;
        room.receive(&format!("<presence from='{own}'/>"))?;
        assert!(room.stage == Stage::Room);
        assert_eq!(room.focus_muc, "demo@muc.meet.test/focus");
        assert!(next().contains("id='room-info'"));
        assert_eq!(sounds.try_iter().collect::<Vec<_>>(), ["joined"]);
        for _ in 0..2 {
            room.receive("<presence from='demo@muc.meet.test/guest'/>")?;
            room.receive(&format!("<presence from='{own}'/>"))?;
        }
        for _ in 0..2 {
            room.receive("<presence from='demo@muc.meet.test/guest' type='unavailable'/>")?;
        }
        assert_eq!(sounds.try_iter().collect::<Vec<_>>(), ["joined", "left"]);
        room.receive("<iq type='set' from='demo@muc.meet.test/stranger' id='a'><jingle xmlns='urn:xmpp:jingle:1' action='session-initiate'/></iq>")?;
        assert!(next().contains("type='error'"));
        room.devices(false, true)?;
        let updated = next();
        assert!(!updated.contains("private"));
        assert!(updated.contains(">false</videomuted>"));
        room.leave()?;
        assert_eq!(sounds.try_iter().collect::<Vec<_>>(), ["left"]);
        assert!(next().contains("unavailable"));
        assert!(matches!(out.try_recv()?, Packet::Close));
        Ok(())
    }

    #[tokio::test]
    async fn private_server_login() -> Result<()> {
        let http = Client::builder().build()?;
        for link in ["http://meet.test/room", "https://meet.test/room?jwt=x"] {
            assert!(Instance::discover(&http, link, true)
                .await
                .err()
                .unwrap()
                .to_string()
                .contains("HTTPS без JWT"));
        }
        let server=Instance::from_config("https://meet.test/".parse()?,"demo".into(),String::new(),true,
            "hosts:{domain:'meet.test',anonymousdomain:'guest.meet.test',authdomain:'login.meet.test'}")?;
        assert_eq!(server.domain, "login.meet.test");
        let (tx, mut out) = mpsc::unbounded_channel();
        let join = Join {
            account: Some(("user@login.meet.test".into(), "<&>".into())),
            ..Join::default()
        };
        let mut room = Room::new(&|_, _| {}, &server, join, tx);
        room.receive(
            "<features><mechanism>ANONYMOUS</mechanism><mechanism>PLAIN</mechanism></features>",
        )?;
        let Packet::Stanza(xml) = out.try_recv()? else {
            bail!("expected auth")
        };
        let doc = Document::parse(&xml)?;
        assert_eq!(doc.root_element().attribute("mechanism"), Some("PLAIN"));
        assert_eq!(
            STANDARD.decode(doc.root_element().text().unwrap())?,
            b"\0user\0<&>"
        );
        assert!(room.join.account.is_none());
        Ok(())
    }

    #[test]
    fn focus_can_mute_but_never_turn_devices_on() -> Result<()> {
        let server = meeting_server()?;
        let (mut room, mut out) = joined(&server);
        room.join.mic = true;
        room.join.camera = true;
        let mute = |from: &str, media: &str, value: &str| {
            format!(
            "<iq type='set' from='{}/{from}' id='one'><mute xmlns='http://jitsi.org/jitmeet/{media}'>{value}</mute></iq>",server.jid()
        )
        };
        room.receive(&mute("guest", "audio", "true"))?;
        assert!(room.join.mic);
        room.receive(&mute("focus", "audio", "true"))?;
        assert!(!room.join.mic && room.join.camera);
        room.receive(&mute("focus", "audio", "false"))?;
        assert!(!room.join.mic);
        room.receive(&mute("focus", "video", "true"))?;
        assert!(!room.join.camera);
        assert!(matches!(out.try_recv()?, Packet::Stanza(xml) if xml.contains("type='error'")));
        Ok(())
    }

    #[test]
    fn never_send_password_over_http() -> Result<()> {
        let server = Instance::from_config(
            "http://meet.test/".parse()?,
            "demo".into(),
            String::new(),
            false,
            "hosts:{domain:'meet.test'}",
        )?;
        let (tx, mut out) = mpsc::unbounded_channel();
        let join = Join {
            password: "secret".into(),
            ..Join::default()
        };
        let room = Room::new(&|_, _| {}, &server, join, tx);
        assert!(room.presence(true).is_err());
        assert!(out.try_recv().is_err());
        Ok(())
    }
}
