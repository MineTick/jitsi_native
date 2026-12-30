use crate::{media::ffi::AudioOptions, xmpp::escape};
use anyhow::{ensure, Context, Result};
use roxmltree::Node;
use std::net::IpAddr;

const ICE: &str = "urn:xmpp:jingle:transports:ice-udp:1";
const DTLS: &str = "urn:xmpp:jingle:apps:dtls:0";
const RTP: &str = "urn:xmpp:jingle:apps:rtp:1";
pub const OPUS_BITRATE: u32 = 96_000;

pub struct Track {
    pub kind: &'static str,
    pub name: String,
    pub pt: u8,
    pub ssrc: u32,
}

#[derive(Clone, Copy, PartialEq)]
pub enum H264 {
    Send,
    Receive,
    Disabled,
}

pub struct Offer {
    pub tracks: Vec<Track>,
    pub h264: u8,
    pub extra_vp8: u8,
    pub extra_h264: Option<(u8, u8)>,
    pub desktop: Option<Desktop>,
    pub opus_bitrate: u32,
    pub stereo: bool,
    pub red: u8,
    pub sdp: String,
    pub candidates: Vec<(u32, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Desktop {
    pub pt: u8,
    pub hevc: bool,
}

impl Desktop {
    pub fn codec(self) -> &'static str {
        if self.hevc {
            "H265"
        } else {
            "VP9"
        }
    }

    fn fmtp(self) -> &'static str {
        if self.hevc {
            "profile-id=1;tier-flag=0;level-id=120"
        } else {
            "profile-id=0"
        }
    }

    fn offered(jingle: Node, p: Node, hevc: bool) -> Option<Self> {
        let pt = p.attribute("id")?.parse().ok()?;
        let mode = Self { pt, hevc };
        if !p.has_tag_name("payload-type")
            || !(96..=127).contains(&pt)
            || !p.attribute("name")?.eq_ignore_ascii_case(mode.codec())
            || p.attribute("clockrate") != Some("90000")
            || !unique_payload(jingle, p, pt)
        {
            return None;
        }
        let mut level = false;
        for param in p.children().filter(|n| n.has_tag_name("parameter")) {
            let value = param.attribute("value")?;
            match (hevc, param.attribute("name")?, value) {
                (false, "profile-id", "0")
                | (true, "profile-id", "1")
                | (true, "tier-flag" | "profile-space" | "sprop-max-don-diff", "0")
                | (true, "tx-mode", "SRST") => {}
                (
                    true,
                    "level-id",
                    "120" | "123" | "150" | "153" | "156" | "180" | "183" | "186",
                ) => level = true,
                _ => return None,
            }
        }
        (!hevc || level).then_some(mode)
    }
}

fn field<'a>(node: Node<'a, '_>, key: &str) -> Result<&'a str> {
    let v = node.attribute(key).context("Неполное предложение Jingle")?;
    ensure!(
        !v.is_empty()
            && v.len() <= 256
            && v.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.:/+=".contains(&c)),
        "Некорректное поле Jingle {key}"
    );
    Ok(v)
}

pub fn candidate(node: Node) -> Result<String> {
    let ip: IpAddr = field(node, "ip")?.parse()?;
    let port: u16 = field(node, "port")?.parse()?;
    let protocol = field(node, "protocol")?;
    let mut line = format!(
        "candidate:{} {} {} {} {} {} typ {}",
        field(node, "foundation")?,
        field(node, "component")?,
        protocol,
        field(node, "priority")?,
        ip,
        port,
        field(node, "type")?
    );
    if let Some(tcp) = node
        .attribute("tcptype")
        .filter(|s| matches!(*s, "passive" | "active" | "so"))
    {
        line.push_str(&format!(" tcptype {tcp}"));
    }
    Ok(line)
}

pub fn local_candidate(line: &str) -> Result<String> {
    let parts: Vec<_> = line
        .trim_start_matches("candidate:")
        .split_ascii_whitespace()
        .collect();
    ensure!(
        parts.len() >= 8 && parts[6] == "typ",
        "Неверный ICE-кандидат"
    );
    let mut xml = format!("<candidate id='{:08x}' foundation='{}' component='{}' protocol='{}' priority='{}' ip='{}' port='{}' type='{}' generation='0' network='0'",
        fastrand::u32(..),escape(parts[0]),escape(parts[1]),escape(&parts[2].to_lowercase()),escape(parts[3]),escape(parts[4]),escape(parts[5]),escape(parts[7]));
    for pair in parts[8..].as_chunks::<2>().0 {
        let key = match pair[0] {
            "raddr" => "rel-addr",
            "rport" => "rel-port",
            "tcptype" => "tcptype",
            _ => continue,
        };
        xml.push_str(&format!(" {key}='{}'", escape(pair[1])));
    }
    xml.push_str("/>");
    Ok(xml)
}

fn unique_payload(jingle: Node, p: Node, pt: u8) -> bool {
    !jingle.descendants().any(|other| {
        other != p
            && other.has_tag_name("payload-type")
            && other.attribute("id").and_then(|v| v.parse::<u8>().ok()) == Some(pt)
    })
}

fn h264_level(p: Node) -> Option<u8> {
    if !p.has_tag_name("payload-type")
        || !p.attribute("name")?.eq_ignore_ascii_case("H264")
        || p.attribute("clockrate") != Some("90000")
        || !(96..=127).contains(&p.attribute("id")?.parse::<u8>().ok()?)
    {
        return None;
    }
    let mut profile = None;
    let mut packetized = false;
    for param in p.children().filter(|n| n.has_tag_name("parameter")) {
        match param.attribute("name") {
            Some("profile-level-id") if profile.is_none() => {
                // Jicofo packs the remaining fmtp parameters into this value
                let mut fields = param.attribute("value")?.split(';').map(str::trim);
                profile = fields.next();
                for field in fields {
                    match field {
                        "" | "level-asymmetry-allowed=0" | "level-asymmetry-allowed=1" => {}
                        "packetization-mode=1" if !packetized => packetized = true,
                        _ => return None,
                    }
                }
            }
            Some("packetization-mode") if !packetized && param.attribute("value") == Some("1") => {
                packetized = true;
            }
            Some("profile-level-id" | "packetization-mode") => return None,
            _ => {}
        }
    }
    if !packetized {
        return None;
    }
    match profile?.to_ascii_lowercase().as_str() {
        "42e028" | "42c028" | "42e029" | "42e02a" => Some(40),
        "42e01f" | "42c01f" => Some(31),
        _ => None,
    }
}

impl Offer {
    pub fn screen(&self, endpoint: &str) -> Result<String> {
        let track = self
            .tracks
            .iter()
            .find(|t| t.kind == "video")
            .context("Сервер не предложил совместимый видеокодек")?;
        let id = !track.ssrc;
        Ok(format!("<content creator='initiator' name='{}'><description xmlns='{RTP}' media='video'><source xmlns='urn:xmpp:jingle:apps:rtp:ssma:0' ssrc='{id}' name='{endpoint}-v1' videoType='desktop'><parameter name='cname' value='{endpoint}'/><parameter name='msid' value='{endpoint}-screen desktop-{id}'/></source></description></content>", track.name))
    }

    #[cfg(test)]
    pub fn parse(jingle: Node, options: AudioOptions) -> Result<Self> {
        Self::parse_video(jingle, options, H264::Send, "")
    }

    pub fn parse_video(
        jingle: Node,
        options: AudioOptions,
        avc_mode: H264,
        desktop_codec: &str,
    ) -> Result<Self> {
        let mut tracks = Vec::new();
        let mut h264 = 0;
        let mut extra_vp8 = 0;
        let mut extra_h264 = None;
        let mut desktop = None;
        let mut opus_bitrate = match options.bitrate {
            n @ (64_000 | 128_000 | 192_000) => n,
            _ => OPUS_BITRATE,
        };
        let mut red = 0;
        let mut stereo = options.stereo;
        let mut candidates = Vec::new();
        let mut media = String::new();
        for content in jingle.children().filter(|n| n.has_tag_name("content")) {
            let Some(desc) = content.children().find(|n| n.has_tag_name("description")) else {
                continue;
            };
            let (kind, codec, rtpmap) = match desc.attribute("media") {
                Some("audio") => ("audio", "opus", "opus/48000/2"),
                Some("video") => ("video", "VP8", "VP8/90000"),
                _ => continue,
            };
            let standard = desc.children().find(|n| {
                n.has_tag_name("payload-type")
                    && n.attribute("name")
                        .is_some_and(|s| s.eq_ignore_ascii_case(codec))
            });
            let secondary =
                if kind == "video" && standard.is_some() && matches!(desktop_codec, "h265" | "vp9")
                {
                    desc.children().find_map(|p| {
                        let mode = Desktop::offered(jingle, p, desktop_codec == "h265")?;
                        desktop = Some(mode);
                        Some(p)
                    })
                } else {
                    None
                };
            let avc = if kind == "video" && avc_mode != H264::Disabled {
                desc.children()
                    .filter_map(|p| {
                        let level = h264_level(p)?;
                        let pt = p.attribute("id")?.parse().ok()?;
                        unique_payload(jingle, p, pt).then_some((level, pt, p))
                    })
                    .max_by_key(|(level, ..)| *level)
            } else {
                None
            };
            let (payload, rtpmap) =
                if let Some((level, _, p)) = avc.filter(|_| avc_mode == H264::Send) {
                    h264 = level;
                    extra_vp8 = standard
                        .and_then(|v| v.attribute("id")?.parse().ok())
                        .filter(|id| (96..=127).contains(id))
                        .unwrap_or(0);
                    (p, "H264/90000")
                } else if let Some(p) = standard {
                    if let Some((level, pt, _)) = avc {
                        extra_h264 = Some((pt, level));
                    }
                    (p, rtpmap)
                } else {
                    continue;
                };
            let pt: u8 = field(payload, "id")?.parse()?;
            let name = field(content, "name")?.to_owned();
            ensure!(
                pt < 128
                    && !tracks
                        .iter()
                        .any(|t: &Track| t.kind == kind || t.name == name || t.pt == pt),
                "Повторяющийся поток Jingle"
            );
            ensure!(
                extra_vp8 == 0 || (extra_vp8 != pt && tracks.iter().all(|t| t.pt != extra_vp8)),
                "Повторяющийся тип RTP"
            );
            let ice = content
                .children()
                .find(|n| n.has_tag_name("transport"))
                .context("Нет ICE-транспорта")?;
            let fp = ice
                .children()
                .find(|n| n.has_tag_name("fingerprint") && n.attribute("hash") == Some("sha-256"))
                .context("Нет отпечатка DTLS SHA-256")?;
            let fingerprint = fp.text().unwrap_or("").trim();
            ensure!(
                fingerprint.len() == 95
                    && fingerprint
                        .split(':')
                        .all(|v| v.len() == 2 && v.bytes().all(|b| b.is_ascii_hexdigit())),
                "Некорректный отпечаток DTLS"
            );
            let setup = match fp.attribute("setup") {
                Some("active") => "active",
                Some("passive") => "passive",
                _ => "actpass",
            };
            media.push_str(&format!("m={kind} 9 UDP/TLS/RTP/SAVPF {pt}"));
            if kind == "video" && extra_vp8 != 0 {
                media.push_str(&format!(" {extra_vp8}"));
            }
            if let Some((id, _)) = extra_h264.filter(|_| kind == "video") {
                media.push_str(&format!(" {id}"));
            }
            if let Some(mode) = desktop.filter(|_| kind == "video") {
                media.push_str(&format!(" {}", mode.pt));
            }
            if kind == "audio" && options.red {
                let pair = format!("{pt}/{pt}");
                red = desc
                    .children()
                    .find(|p| {
                        p.has_tag_name("payload-type")
                            && p.attribute("name")
                                .is_some_and(|s| s.eq_ignore_ascii_case("red"))
                            && p.attribute("clockrate") == Some("48000")
                            && p.attribute("channels").is_none_or(|v| v == "2")
                            && p.children().any(|n| {
                                n.has_tag_name("parameter") && n.attribute("value") == Some(&pair)
                            })
                    })
                    .and_then(|p| p.attribute("id")?.parse().ok())
                    .filter(|id| {
                        (96..=127).contains(id)
                            && *id != pt
                            && !jingle.descendants().any(|n| {
                                n.has_tag_name("payload-type")
                                    && n.attribute("id").and_then(|x| x.parse::<u8>().ok())
                                        == Some(*id)
                                    && !n
                                        .attribute("name")
                                        .unwrap_or("")
                                        .eq_ignore_ascii_case("red")
                            })
                    })
                    .unwrap_or(0);
                if red != 0 {
                    media.push_str(&format!(" {red}"));
                }
            }
            media.push_str(&format!("\r\nc=IN IP4 0.0.0.0\r\na=mid:{name}\r\na=sendrecv\r\na=rtcp-mux\r\na=ice-ufrag:{}\r\na=ice-pwd:{}\r\na=fingerprint:sha-256 {fingerprint}\r\na=setup:{setup}\r\na=rtpmap:{pt} {rtpmap}\r\n",field(ice,"ufrag")?,field(ice,"pwd")?));
            if let Some(mode) = desktop.filter(|_| kind == "video") {
                media.push_str(&format!(
                    "a=rtpmap:{0} {1}/90000\r\na=fmtp:{0} {2}\r\n",
                    mode.pt,
                    mode.codec(),
                    mode.fmtp()
                ));
            }
            if let Some((level, id, _)) = avc {
                if extra_vp8 != 0 {
                    media.push_str(&format!("a=rtpmap:{extra_vp8} VP8/90000\r\n"));
                }
                if extra_h264.is_some() {
                    media.push_str(&format!("a=rtpmap:{id} H264/90000\r\n"));
                }
                media.push_str(&format!(
                    "a=fmtp:{id} packetization-mode=1;profile-level-id=42e0{level:02x}\r\n"
                ));
            }
            if kind == "audio" {
                if red != 0 {
                    media.push_str(&format!(
                        "a=rtpmap:{red} red/48000/2\r\na=fmtp:{red} {pt}/{pt}\r\n"
                    ));
                }
                let mut fec = false;
                for param in payload.children().filter(|n| n.has_tag_name("parameter")) {
                    match (param.attribute("name"), param.attribute("value")) {
                        (Some("useinbandfec"), Some("1")) => fec = true,
                        (Some("stereo"), Some("0")) => stereo = false,
                        (Some("maxaveragebitrate"), Some(value)) => {
                            if let Ok(limit @ 6000..=510000) = value.parse::<u32>() {
                                opus_bitrate = opus_bitrate.min(limit);
                            }
                        }
                        _ => {}
                    }
                }
                if fec {
                    media.push_str(&format!("a=fmtp:{pt} useinbandfec=1\r\n"));
                }
            }
            let vp8 = standard.filter(|_| kind == "video" && extra_vp8 != 0);
            let receive_avc = avc.filter(|_| extra_h264.is_some()).map(|(_, _, p)| p);
            for codec in std::iter::once(payload)
                .chain(vp8)
                .chain(receive_avc)
                .chain(secondary)
            {
                let id = field(codec, "id")?.parse::<u8>()?;
                for fb in codec.children().filter(|n| n.has_tag_name("rtcp-fb")) {
                    let feedback = match (field(fb, "type")?, fb.attribute("subtype").unwrap_or(""))
                    {
                        ("nack", "") => "nack",
                        ("nack", "pli") => "nack pli",
                        ("ccm", "fir") => "ccm fir",
                        _ => continue,
                    };
                    media.push_str(&format!("a=rtcp-fb:{id} {feedback}\r\n"));
                }
            }
            for source in desc.children().filter(|n| n.has_tag_name("source")) {
                let id: u32 = field(source, "ssrc")?.parse()?;
                media.push_str(&format!("a=ssrc:{id} cname:remote{id}\r\n"));
            }
            for c in ice.children().filter(|n| n.has_tag_name("candidate")) {
                candidates.push((tracks.len() as u32, candidate(c)?));
            }
            tracks.push(Track {
                kind,
                name,
                pt,
                ssrc: fastrand::u32(1..u32::MAX),
            });
        }
        ensure!(
            !tracks.is_empty(),
            "Сервер не предложил Opus, VP8 или совместимый H.264"
        );
        let mids = tracks
            .iter()
            .map(|t| t.name.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let sdp = format!("v=0\r\no=- {} 2 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\na=group:BUNDLE {mids}\r\na=ice-options:trickle\r\n{media}",fastrand::u32(..));
        Ok(Self {
            tracks,
            h264,
            extra_vp8,
            extra_h264,
            desktop,
            opus_bitrate,
            stereo,
            red,
            sdp,
            candidates,
        })
    }

    pub fn accept(&self, answer: &str, endpoint: &str) -> Result<String> {
        let mut contents = String::new();
        let mut bundle =
            String::from("<group xmlns='urn:xmpp:jingle:apps:grouping:0' semantics='BUNDLE'>");
        for (i, t) in self.tracks.iter().enumerate() {
            let section = section(answer, i)?;
            let Track {
                kind,
                pt,
                ssrc,
                name,
            } = t;
            ensure!(
                section.split_whitespace().nth(1) != Some("0")
                    && section.lines().any(|l| l == "a=sendrecv"),
                "WebRTC отклонил поток {kind}"
            );
            let (codec, rate, channels, letter) = if *kind == "video" {
                (if self.h264 == 0 { "VP8" } else { "H264" }, 90000, 1, "v")
            } else {
                ("opus", 48000, 2, "a")
            };
            bundle.push_str(&format!("<content name='{name}'/>"));
            contents.push_str(&format!("<content creator='responder' name='{name}' senders='both'><description xmlns='{RTP}' media='{kind}' ssrc='{ssrc}'>"));
            if *kind == "audio" && self.red != 0 {
                let mapping = format!("a=rtpmap:{} red/48000/2", self.red);
                if section.lines().any(|l| l == mapping) {
                    contents.push_str(&format!("<payload-type id='{}' name='red' clockrate='48000' channels='2'><parameter value='{pt}/{pt}'/></payload-type>", self.red));
                }
            }
            contents.push_str(&format!(
                "<payload-type id='{pt}' name='{codec}' clockrate='{rate}' channels='{channels}'>"
            ));
            if *kind == "audio" {
                if self.stereo {
                    contents.push_str("<parameter name='sprop-stereo' value='1'/>");
                }
                contents.push_str("<parameter name='stereo' value='1'/>");
                if section
                    .lines()
                    .filter_map(|line| line.strip_prefix(&format!("a=fmtp:{pt} ")))
                    .any(|params| params.split(';').any(|p| p.trim() == "useinbandfec=1"))
                {
                    contents.push_str("<parameter name='useinbandfec' value='1'/>");
                }
            }
            if *kind == "video" && self.h264 != 0 {
                finish_h264(&mut contents, section, *pt, self.h264)?;
            } else {
                finish_payload(&mut contents, section, *pt);
            }
            if let Some((id, level)) = self.extra_h264.filter(|_| *kind == "video") {
                contents.push_str(&format!(
                    "<payload-type id='{id}' name='H264' clockrate='90000' channels='1'>"
                ));
                finish_h264(&mut contents, section, id, level)?;
            }
            if let Some(mode) = self.desktop.filter(|_| *kind == "video") {
                let id = mode.pt;
                let codec = mode.codec();
                ensure!(
                    section.lines().next().is_some_and(|line| line
                        .split_whitespace()
                        .skip(3)
                        .any(|s| s == id.to_string()))
                        && section
                            .lines()
                            .any(|line| line == format!("a=rtpmap:{id} {codec}/90000")),
                    "WebRTC отклонил {codec}"
                );
                contents.push_str(&format!(
                    "<payload-type id='{id}' name='{codec}' clockrate='90000' channels='1'>"
                ));
                for param in mode.fmtp().split(';') {
                    let (key, value) = param.split_once('=').unwrap();
                    contents.push_str(&format!("<parameter name='{key}' value='{value}'/>"));
                }
                finish_payload(&mut contents, section, id);
            }
            if *kind == "video" && self.extra_vp8 != 0 {
                let mapping = format!("a=rtpmap:{} VP8/90000", self.extra_vp8);
                if section.lines().any(|l| l == mapping) {
                    contents.push_str(&format!(
                        "<payload-type id='{}' name='VP8' clockrate='90000' channels='1'>",
                        self.extra_vp8
                    ));
                    finish_payload(&mut contents, section, self.extra_vp8);
                }
            }
            let mut candidates = String::new();
            for candidate in section
                .lines()
                .filter_map(|line| line.strip_prefix("a=candidate:"))
            {
                candidates.push_str(&local_candidate(candidate)?);
            }
            contents.push_str(&format!("<rtcp-mux/><source xmlns='urn:xmpp:jingle:apps:rtp:ssma:0' ssrc='{ssrc}' name='{endpoint}-{letter}0'><parameter name='cname' value='{endpoint}'/><parameter name='msid' value='{endpoint} {kind}-{ssrc}'/></source></description>{}</content>", transport(section,&candidates, true)?));
        }
        Ok(format!("{bundle}</group>{contents}"))
    }

    pub fn trickle<'a>(
        &self,
        answer: &str,
        index: usize,
        lines: impl IntoIterator<Item = &'a str>,
    ) -> Result<String> {
        let t = self.tracks.get(index).context("Неизвестный поток ICE")?;
        let mut candidates = String::new();
        for line in lines {
            candidates.push_str(&local_candidate(line)?);
        }
        Ok(format!(
            "<content creator='responder' name='{}'>{}</content>",
            t.name,
            transport(section(answer, index)?, &candidates, false)?
        ))
    }
}

fn finish_h264(contents: &mut String, section: &str, pt: u8, level: u8) -> Result<()> {
    let mapping = format!("a=rtpmap:{pt} H264/90000");
    ensure!(
        section.lines().any(|l| l == mapping),
        "WebRTC отклонил H.264"
    );
    contents.push_str(&format!("<parameter name='packetization-mode' value='1'/><parameter name='profile-level-id' value='42e0{level:02x}'/>"));
    finish_payload(contents, section, pt);
    Ok(())
}

fn finish_payload(contents: &mut String, section: &str, pt: u8) {
    let prefix = format!("a=rtcp-fb:{pt} ");
    for line in section.lines().filter_map(|l| l.strip_prefix(&prefix)) {
        let attr = match line {
            "nack" => "type='nack'",
            "nack pli" => "type='nack' subtype='pli'",
            "ccm fir" => "type='ccm' subtype='fir'",
            _ => continue,
        };
        contents.push_str(&format!(
            "<rtcp-fb xmlns='urn:xmpp:jingle:apps:rtp:rtcp-fb:0' {attr}/>"
        ));
    }
    contents.push_str("</payload-type>");
}

fn section(sdp: &str, index: usize) -> Result<&str> {
    // Splitting at LF leaves a CR on the preceding fingerprint
    sdp.split("\nm=")
        .nth(index + 1)
        .map(|s| s.trim_end_matches('\r'))
        .context("Нет описания медиапотока")
}

fn transport(section: &str, candidates: &str, initial: bool) -> Result<String> {
    let attr = |key: &str| {
        section
            .lines()
            .find_map(|s| s.strip_prefix(key))
            .with_context(|| format!("В SDP нет {key}"))
    };
    // Repeating setup on trickled candidates can restart DTLS on older bridges
    let setup = if initial {
        format!("setup='{}'", escape(attr("a=setup:")?))
    } else {
        "required='true'".into()
    };
    Ok(format!("<transport xmlns='{ICE}' ufrag='{}' pwd='{}'>{candidates}<fingerprint xmlns='{DTLS}' hash='sha-256' {setup}>{}</fingerprint></transport>",
        escape(attr("a=ice-ufrag:")?), escape(attr("a=ice-pwd:")?),escape(attr("a=fingerprint:sha-256 ")?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lossless_screen_preserves_camera_and_feedback() -> Result<()> {
        let fingerprint = ["AA"; 32].join(":");
        let xml = format!(
            "<jingle><content name='v'><description media='video'>
             <payload-type name='VP8' id='100'/>
             <payload-type name='VP9' clockrate='90000' id='101'>
             <parameter name='profile-id' value='0'/><rtcp-fb type='nack'/>
             </payload-type>
             <payload-type name='H265' clockrate='90000' id='105'>
             <parameter name='profile-id' value='1'/>
             <parameter name='level-id' value='120'/>
             <rtcp-fb type='nack' subtype='pli'/></payload-type>
             </description><transport ufrag='test' pwd='secret'><fingerprint hash='sha-256'>
             {fingerprint}</fingerprint></transport></content></jingle>"
        );
        let parse = |xml: &str, mode| {
            Offer::parse_video(
                Document::parse(xml)?.root_element(),
                AudioOptions::default(),
                H264::Disabled,
                mode,
            )
        };
        for (mode, id, codec, fb) in [
            ("h265", 105, "H265", "nack pli"),
            ("vp9", 101, "VP9", "nack"),
        ] {
            let offer = parse(&xml, mode)?;
            assert_eq!(offer.tracks[0].pt, 100);
            assert!(offer.sdp.contains(&format!("a=rtpmap:{id} {codec}/90000")));
            let reply = offer.accept(&offer.sdp, "test")?;
            let back = parse(&format!("<jingle>{reply}</jingle>"), mode)?;
            assert!(back.sdp.contains(&format!("a=rtcp-fb:{id} {fb}\r\n")));
            assert!(offer
                .accept(&offer.sdp.replace(codec, "unknown"), "test")
                .is_err());
        }
        assert!(!parse(&xml, "vp8")?.sdp.contains("VP9"));
        assert!(!parse(&xml.replace("value='0'", "value='2'"), "vp9")?
            .sdp
            .contains("VP9"));
        assert!(!parse(&xml.replace("value='120'", "value='93'"), "h265")?
            .sdp
            .contains("H265"));
        assert!(!parse(&xml.replace("id='101'", "id='100'"), "vp9")?
            .sdp
            .contains("VP9"));
        Ok(())
    }

    #[test]
    fn secondary_vp8_keeps_its_own_feedback() -> Result<()> {
        let fingerprint = ["AA"; 32].join(":");
        let xml = format!(
            "<jingle><content name='v'><description media='video'>
             <payload-type name='VP8' id='100'><rtcp-fb type='nack'/>
             <rtcp-fb type='nack' subtype='pli'/></payload-type>
             <payload-type name='H264' id='107' clockrate='90000'>
             <parameter name='packetization-mode' value='1'/>
             <parameter name='profile-level-id' value='42e028'/>
             <rtcp-fb type='ccm' subtype='fir'/></payload-type>
             </description><transport ufrag='test' pwd='secret'><fingerprint hash='sha-256'>
             {fingerprint}</fingerprint></transport></content></jingle>"
        );
        let parse = |xml: &str| {
            Offer::parse(
                Document::parse(xml)?.root_element(),
                AudioOptions::default(),
            )
        };
        let offer = parse(&xml)?;
        assert_eq!(offer.extra_vp8, 100);
        let reply = offer.accept(&offer.sdp, "test")?;
        let round_trip = parse(&format!("<jingle>{reply}</jingle>"))?;
        for sdp in [offer.sdp, round_trip.sdp] {
            assert!(sdp.lines().any(|l| l == "a=rtcp-fb:100 nack"));
            assert!(sdp.lines().any(|l| l == "a=rtcp-fb:100 nack pli"));
            assert!(sdp.lines().any(|l| l == "a=rtcp-fb:107 ccm fir"));
            assert!(!sdp.contains("a=rtcp-fb:100 ccm") && !sdp.contains("a=rtcp-fb:107 nack"));
        }
        Ok(())
    }

    #[test]
    fn vp8_sender_keeps_h264_screen_reception() -> Result<()> {
        let xml = format!(
            "<jingle><content name='v'><description media='video'>
             <payload-type name='VP8' id='100'><rtcp-fb type='nack'/></payload-type>
             <payload-type name='H264' id='107' clockrate='90000'>
             <parameter name='profile-level-id' value='42e01f;packetization-mode=1;'/>
             <rtcp-fb type='nack' subtype='pli'/></payload-type>
             <payload-type name='VP9' id='101' clockrate='90000'/>
             </description><transport ufrag='test' pwd='secret'><fingerprint hash='sha-256'>
             {}</fingerprint></transport></content></jingle>",
            ["AA"; 32].join(":")
        );
        let parse = |xml: &str| {
            Offer::parse_video(
                Document::parse(xml)?.root_element(),
                AudioOptions::default(),
                H264::Receive,
                "vp9",
            )
        };
        let offer = parse(&xml)?;
        assert_eq!(offer.tracks[0].pt, 100);
        assert!(offer.sdp.contains("a=rtpmap:107 H264/90000"));
        let reply = offer.accept(&offer.sdp, "test")?;
        let parsed = parse(&format!("<jingle>{reply}</jingle>"))?;
        assert!(parsed
            .sdp
            .contains("a=fmtp:107 packetization-mode=1;profile-level-id=42e01f"));
        assert!(parsed.sdp.contains("a=rtcp-fb:107 nack pli"));
        assert!(!parsed.sdp.contains("a=rtcp-fb:100 nack pli"));
        assert!(parsed.sdp.contains("a=rtpmap:101 VP9/90000"));
        assert!(parse(&xml.replace("id='107'", "id='100'"))?
            .extra_h264
            .is_none());
        assert!(parse(&xml.replace("42e01f", "64001f"))?
            .extra_h264
            .is_none());
        assert!(parse(&xml.replace("id='107'", "id='119'"))?
            .sdp
            .contains("a=rtpmap:119 H264/90000"));
        Ok(())
    }

    #[test]
    fn h264_jicofo_parameters_require_unambiguous_packetization() -> Result<()> {
        for (profile, mode, expected) in [
            (
                "42e01f;level-asymmetry-allowed=1;packetization-mode=1;",
                "",
                Some(31),
            ),
            ("42C028;packetization-mode=1", "", Some(40)),
            ("42e01f;level-asymmetry-allowed=1;", "", None),
            ("42e01f;packetization-mode=0", "", None),
            ("42e01f;packetization-mode=1;packetization-mode=0", "", None),
            ("42e01f;packetization-mode=1", "0", None),
            ("640028;packetization-mode=1", "", None),
        ] {
            let extra = if mode.is_empty() {
                String::new()
            } else {
                format!("<parameter name='packetization-mode' value='{mode}'/>")
            };
            let xml = format!(
                "<payload-type id='107' name='H264' clockrate='90000'>
                <parameter name='profile-level-id' value='{profile}'/>{extra}</payload-type>"
            );
            assert_eq!(
                h264_level(Document::parse(&xml)?.root_element()),
                expected,
                "{profile}"
            );
        }
        Ok(())
    }

    #[test]
    fn h264_requires_compatible_profile_and_packetization() -> Result<()> {
        let fingerprint = ["AA"; 32].join(":");
        for (profile, mode, pt) in [
            ("42e028", 1, 107),
            ("42e028", 0, 100),
            ("640028", 1, 100),
            ("42e01f", 1, 107),
        ] {
            let xml = format!(
                "<jingle><content name='v'><description media='video'>
                <payload-type name='VP8' id='100'/>
                <payload-type name='H264' id='107' clockrate='90000'>
                <parameter name='packetization-mode' value='{mode}'/>
                <parameter name='profile-level-id' value='{profile}'/></payload-type>
                </description><transport ufrag='test' pwd='secret'><fingerprint hash='sha-256'>
                {fingerprint}</fingerprint></transport></content></jingle>"
            );
            let doc = Document::parse(&xml)?;
            let offer = Offer::parse(doc.root_element(), AudioOptions::default())?;
            assert_eq!(offer.tracks[0].pt, pt);
            if profile == "42e01f" {
                assert_eq!(offer.h264, 31);
            }
            let fallback = Offer::parse_video(
                doc.root_element(),
                AudioOptions::default(),
                H264::Disabled,
                "",
            )?;
            assert_eq!(fallback.tracks[0].pt, 100);
        }
        Ok(())
    }

    #[test]
    fn audio_options_respect_advertised_payloads() -> Result<()> {
        let fingerprint = ["AA"; 32].join(":");
        let xml=format!("<jingle><content name='microphone'><description media='audio'>
            <payload-type name='opus' id='109'><parameter name='stereo' value='0'/></payload-type>
            <payload-type name='red' clockrate='48000' id='113'><parameter value='109/109'/></payload-type>
            </description><transport ufrag='test' pwd='secret'><fingerprint hash='sha-256'>
            {fingerprint}</fingerprint></transport></content></jingle>");
        let options = AudioOptions {
            bitrate: 192000,
            stereo: true,
            red: true,
            ..Default::default()
        };
        for (pair, settings, expected, bitrate) in [
            ("109/109", options, 113, 192000),
            ("111/111", options, 0, 192000),
            ("109/109", AudioOptions::default(), 0, 96000),
        ] {
            let offer = Offer::parse(
                Document::parse(&xml.replace("109/109", pair))?.root_element(),
                settings,
            )?;
            assert_eq!(offer.red, expected);
            assert_eq!(offer.opus_bitrate, bitrate);
            assert!(!offer.stereo);
        }
        Ok(())
    }

    #[test]
    fn opus_receive_limit_caps_only_the_sender() -> Result<()> {
        let fingerprint = ["AA"; 32].join(":");
        for (limit, expected) in [
            ("48000", 48_000),
            ("6000", 6_000),
            ("128000", 96_000),
            ("5999", 96_000),
            ("invalid", 96_000),
        ] {
            let xml = format!(
                "<jingle><content name='audio'><description media='audio'>
                 <payload-type name='opus' id='111'>
                 <parameter name='maxaveragebitrate' value='{limit}'/>
                 <parameter name='useinbandfec' value='1'/></payload-type></description>
                 <transport ufrag='test' pwd='secret'><fingerprint hash='sha-256'>
                 {fingerprint}</fingerprint></transport></content></jingle>"
            );
            let offer = Offer::parse(
                Document::parse(&xml)?.root_element(),
                AudioOptions::default(),
            )?;
            assert_eq!(offer.opus_bitrate, expected);
            assert!(offer.sdp.contains("a=fmtp:111 useinbandfec=1\r\n"));
        }
        Ok(())
    }

    #[test]
    fn answer_and_trickle_identify_responder() -> Result<()> {
        let offer = Offer {
            desktop: None,
            h264: 0,
            extra_vp8: 0,
            extra_h264: None,
            opus_bitrate: OPUS_BITRATE,
            stereo: false,
            red: 0,
            sdp: String::new(),
            candidates: Vec::new(),
            tracks: vec![Track {
                kind: "audio",
                name: "audio".into(),
                pt: 111,
                ssrc: 1111,
            }],
        };
        let ice = "candidate:1 1 UDP 2122260223 192.0.2.1 40404 typ host";
        let fingerprint = ["AA"; 32].join(":");
        let answer = format!(
            "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=sendrecv\r\na=fmtp:111 minptime=10;useinbandfec=1\r\n\
             a=ice-ufrag:demo\r\na=ice-pwd:pwd\r\na=setup:active\r\na={ice}\r\n\
             a=fingerprint:sha-256 {fingerprint}\r\nm=video 9 UDP/TLS/RTP/SAVPF 100\r\n"
        );
        for (data, setup) in [
            (offer.accept(&answer, "client")?, Some("active")),
            (offer.trickle(&answer, 0, [ice])?, None),
        ] {
            assert!(!data.contains('\r'), "SDP line ending leaked into Jingle");
            let xml = format!("<jingle>{data}</jingle>");
            let doc = Document::parse(&xml)?;
            if setup.is_some() {
                assert!(data.contains("<parameter name='stereo' value='1'/>"));
                assert!(Offer::parse(doc.root_element(), AudioOptions::default())?
                    .sdp
                    .contains("a=fmtp:111 useinbandfec=1\r\n"));
            }
            let content = doc
                .root_element()
                .children()
                .find(|n| n.has_tag_name("content"))
                .unwrap();
            assert_eq!(content.attribute("creator"), Some("responder"));
            let fp = content
                .descendants()
                .find(|c| c.has_tag_name((DTLS, "fingerprint")))
                .unwrap();
            assert_eq!(fp.text(), Some(fingerprint.as_str()));
            assert_eq!(
                fp.attribute("setup"),
                setup,
                "DTLS role must only be sent in session-accept"
            );
            let c = content
                .descendants()
                .find(|c| c.has_tag_name("candidate"))
                .context("local candidate missing")?;
            assert_eq!(candidate(c)?, ice.replace("UDP", "udp"));
        }
        Ok(())
    }

    #[test]
    fn ice_round_trip() {
        let s = "candidate:1 1 udp 2015363327 127.0.0.1 5555 typ host";
        let xml = local_candidate(s).unwrap();
        assert_eq!(
            candidate(Document::parse(&xml).unwrap().root_element()).unwrap(),
            s
        );
        assert!(local_candidate("candidate:bad").is_err());
    }
    use roxmltree::Document;
}
