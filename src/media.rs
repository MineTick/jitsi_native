use tokio::sync::mpsc;

mod audio;
use audio::{new_audio, CallAudio};

pub const MAX_GAIN_PERCENT: u32 = 300;

#[cxx::bridge]
pub mod ffi {
    #[derive(Clone, Copy, Default)]
    struct AudioOptions {
        bitrate: u32,
        stereo: bool,
        red: bool,
        echo_cancel: bool,
        noise_suppression: bool,
        auto_mic: bool,
    }

    struct AudioChange {
        input: bool,
        output: bool,
    }

    unsafe extern "C++" {
        include!("jitsi-native/src/native.h");
        type Media;
        type GstElement;
        fn init_gst();
        fn audio_devices() -> String;
        fn audio_options() -> AudioOptions;
        fn save_audio_devices(
            input: &str,
            output: &str,
            sounds: bool,
            chat_sounds: bool,
            options: AudioOptions,
        ) -> Result<AudioChange>;
        fn volume(self: Pin<&mut Media>, ssrc: u32, percent: u32);
        fn remote_video(self: Pin<&mut Media>, ssrc: u32, active: bool);
        fn stats(self: Pin<&mut Media>);
        fn adapt(self: Pin<&mut Media>, viewer_limit: u8, try_udp: bool) -> bool;
        #[allow(dead_code)]
        fn test_feedback(self: Pin<&mut Media>) -> Result<()>;
        #[allow(dead_code)]
        fn test_video_recovery(events: &mut Events) -> Result<()>;
        fn play_sound(wav: &[u8], chat: bool);
        fn chime(self: Pin<&mut Media>, pcm: &[u8], chat: bool) -> Result<bool>;
        fn save_download(path: &str, data: &[u8]) -> bool;
        fn preview_image(data: &[u8]) -> String;
        fn update_audio(self: Pin<&mut Media>, change: AudioChange);
        fn filters(self: Pin<&mut Media>, echo: bool, noise: bool) -> Result<()>;
        fn recalculate_latency(self: Pin<&mut Media>);
        fn new_media(events: Box<Events>, options: AudioOptions) -> UniquePtr<Media>;
        fn enable_h264(self: Pin<&mut Media>, level: u8, extra_vp8: u8) -> bool;
        fn receive_h264(self: Pin<&mut Media>, pt: u8, level: u8) -> bool;
        fn enable_desktop(self: Pin<&mut Media>, pt: u8, hevc: bool, send: bool) -> bool;
        fn track(
            self: Pin<&mut Media>,
            video: bool,
            pt: u8,
            ssrc: u32,
            opus_bitrate: u32,
            stereo: bool,
            red: u8,
        ) -> Result<()>;
        fn negotiate(self: Pin<&mut Media>, offer: &str, loopback: bool) -> Result<String>;
        #[allow(dead_code)]
        fn test_offer(self: Pin<&mut Media>) -> Result<String>;
        #[allow(dead_code)]
        fn answer(self: Pin<&mut Media>, sdp: &str) -> Result<()>;
        fn candidate(self: Pin<&mut Media>, index: u32, value: &str);
        fn capture(self: Pin<&mut Media>, video: bool, enabled: bool) -> Result<()>;
        fn quality(self: Pin<&mut Media>, height: u32);
        type ScreenShare;
        fn new_screen_share() -> SharedPtr<ScreenShare>;
        fn screen_paused(share: &ScreenShare) -> bool;
        fn pause_screen(share: &SharedPtr<ScreenShare>, paused: bool);
        fn refresh_screen(self: Pin<&mut Media>);
        fn prepare_screen(self: Pin<&mut Media>, selecting: bool);
        #[allow(dead_code)]
        fn frame_height(id: u32, width: i32, height: i32) -> i32;
        #[allow(dead_code)]
        fn test_sources(
            self: Pin<&mut Media>,
            network: bool,
            audio_ssrc: u32,
            desktop_ssrc: u32,
            screen_fps: u32,
        ) -> Result<()>;
        #[allow(dead_code)]
        fn test_microphone(self: Pin<&mut Media>) -> Result<()>;
        #[allow(dead_code)]
        fn test_speakers(self: Pin<&mut Media>) -> Result<()>;
        #[allow(dead_code)]
        fn test_video_sources(self: Pin<&mut Media>, enabled: bool) -> Result<()>;
        #[allow(dead_code)]
        fn test_video_idle(self: &Media) -> bool;
        #[allow(dead_code)]
        fn test_echo(self: Pin<&mut Media>, stereo: bool, burst: bool) -> Result<()>;
        #[allow(dead_code)]
        fn test_red(self: Pin<&mut Media>, network: bool) -> Result<()>;
        fn ice_server(self: Pin<&mut Media>, uri: &str, relay_only: bool) -> Result<()>;
        fn screen(
            self: Pin<&mut Media>,
            fd: i32,
            node: u32,
            serial: u64,
            share: SharedPtr<ScreenShare>,
        ) -> Result<()>;
    }
    extern "Rust" {
        type CallAudio;
        fn new_audio() -> Box<CallAudio>;
        fn set_echo(self: &CallAudio, enabled: bool);
        fn echo_enabled(self: &CallAudio) -> bool;
        fn playback(self: &CallAudio, sink: &str) -> Result<*mut GstElement>;
        fn attach(self: &CallAudio, ssrc: u32) -> Result<*mut GstElement>;
        fn set_volume(self: &CallAudio, ssrc: u32, percent: u32);
        fn microphone(
            self: &CallAudio,
            input: &str,
            stereo: bool,
            noise: bool,
            trace: bool,
        ) -> Result<*mut GstElement>;
        fn play(self: &CallAudio, pcm: &[u8], chat: bool) -> Result<()>;
        fn reset_chimes(self: &CallAudio);
        type Events;
        fn notify(self: &Events, kind: &str, id: u32, value: &str);
    }
}

pub struct Event {
    pub kind: String,
    pub id: u32,
    pub value: String,
}

pub struct Events(pub mpsc::UnboundedSender<Event>);

fn notification(name: &str) -> Option<(&'static [u8], bool)> {
    match name {
        "joined" => Some((include_bytes!("../sounds/joined.wav"), false)),
        "left" => Some((include_bytes!("../sounds/left.wav"), false)),
        "message" => Some((include_bytes!("../sounds/incomingMessage.wav"), true)),
        _ => None,
    }
}

pub fn notification_pcm(name: &str) -> Option<(&'static [u8], bool)> {
    let (wav, chat) = notification(name)?;
    // The embedded PCM WAVs have a fixed 44-byte header checked by notification_pcm_format.
    Some((wav.get(44..)?, chat))
}

pub fn sound_player(play: impl Fn(&'static [u8], bool) + Clone + Send + 'static) -> impl Fn(&str) {
    let channel = |chat| {
        // Bound the backlog without blocking XMPP on the audio device
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        let play = play.clone();
        std::thread::spawn(move || {
            for wav in rx {
                play(wav, chat);
            }
        });
        tx
    };
    let room = channel(false);
    let chat = channel(true);
    move |name| {
        let Some((wav, message)) = notification(name) else {
            return;
        };
        let queue = if message { &chat } else { &room };
        if let Err(error) = queue.try_send(wav) {
            eprintln!("Не удалось поставить уведомление {name} в очередь: {error}");
        }
    }
}

impl Events {
    fn notify(&self, kind: &str, id: u32, value: &str) {
        let _ = self.0.send(Event {
            kind: kind.into(),
            id,
            value: value.into(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jingle::{Desktop, Offer, Track, H264};
    use anyhow::Result;
    use std::time::Duration;

    #[test]
    fn notification_pcm_format() {
        // Only the three embedded clips are fed directly to the live mixer.
        for name in ["joined", "left", "message"] {
            let (wav, chat) = notification(name).unwrap();
            assert_eq!(&wav[..4], b"RIFF");
            assert_eq!(&wav[8..22], b"WAVEfmt \x10\0\0\0\x01\0");
            assert_eq!(&wav[22..24], &[if chat { 2 } else { 1 }, 0]);
            assert_eq!(&wav[24..28], &44100u32.to_le_bytes());
            assert_eq!(&wav[34..40], b"\x10\0data");
            assert_eq!(&wav[40..44], &((wav.len() - 44) as u32).to_le_bytes());
        }
    }

    #[test]
    fn notification_burst() {
        let (tx, rx) = std::sync::mpsc::sync_channel(0);
        let sound = sound_player(move |wav, chat| {
            let _ = tx.send((wav, chat));
        });
        for event in ["joined", "left", "joined", "message", "message"] {
            sound(event);
        }
        let mut room = Vec::new();
        let mut messages = 0;
        for _ in 0..5 {
            let (wav, chat) = rx
                .recv_timeout(Duration::from_secs(2))
                .expect("lost notification");
            if chat {
                assert!(wav == include_bytes!("../sounds/incomingMessage.wav"));
                messages += 1;
            } else {
                room.push(wav);
            }
        }
        assert_eq!(messages, 2);
        assert!(
            room == [
                include_bytes!("../sounds/joined.wav"),
                include_bytes!("../sounds/left.wav"),
                include_bytes!("../sounds/joined.wav")
            ]
        );
    }

    async fn wait_for_voice(rx: &mut mpsc::UnboundedReceiver<Event>, filtered: bool) -> Result<()> {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let event = rx.recv().await.unwrap();
                match event.kind.as_str() {
                    "voice" => return Ok::<_, anyhow::Error>(()),
                    "error" | "device" => anyhow::bail!("{}", event.value),
                    "audio-warning" => {
                        assert!(filtered);
                        eprintln!("{}", event.value);
                    }
                    _ => {}
                }
            }
        })
        .await?
    }

    #[tokio::test]
    async fn microphone_filters() -> Result<()> {
        ffi::init_gst();
        let mut calls = Vec::new();
        for (echo_cancel, noise_suppression) in
            [(false, false), (false, true), (true, false), (true, true)]
        {
            eprintln!("Microphone filters echo_cancel={echo_cancel} noise_suppression={noise_suppression}");
            let (tx, mut rx) = mpsc::unbounded_channel();
            let options = ffi::AudioOptions {
                echo_cancel,
                noise_suppression,
                ..Default::default()
            };
            let mut media = ffi::new_media(Box::new(Events(tx)), options);
            media.pin_mut().track(false, 111, 1234, 96000, false, 0)?;
            media.pin_mut().test_microphone()?;
            wait_for_voice(&mut rx, echo_cancel || noise_suppression).await?;
            // Keep both echo probes alive to catch name collisions
            calls.push(media);
        }
        Ok(())
    }

    #[tokio::test]
    async fn microphone_live_filters() -> Result<()> {
        ffi::init_gst();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut media = ffi::new_media(Box::new(Events(tx)), Default::default());
        media.pin_mut().track(false, 111, 1234, 96000, false, 0)?;
        media.pin_mut().test_microphone()?;
        for (echo, noise) in [(true, false), (true, true), (false, true), (false, false)] {
            media.pin_mut().filters(echo, noise)?;
            while rx.try_recv().is_ok() {}
            wait_for_voice(&mut rx, echo || noise).await?;
        }
        media.pin_mut().capture(false, false)?;
        while rx.try_recv().is_ok() {}
        media.pin_mut().filters(true, true)?;
        tokio::time::sleep(Duration::from_millis(250)).await;
        while let Ok(event) = rx.try_recv() {
            assert_ne!(event.kind, "voice");
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires webrtcdsp and webrtcechoprobe"]
    fn microphone_echo() -> Result<()> {
        ffi::init_gst();
        let mut failures = Vec::new();
        for (stereo, burst) in [(false, false), (true, false), (false, true), (true, true)] {
            let (tx, mut rx) = mpsc::unbounded_channel();
            let options = ffi::AudioOptions {
                echo_cancel: stereo,
                ..Default::default()
            };
            let mut media = ffi::new_media(Box::new(Events(tx)), options);
            let result = media.pin_mut().test_echo(stereo, burst);
            while let Ok(event) = rx.try_recv() {
                if matches!(event.kind.as_str(), "error" | "device" | "audio-warning") {
                    eprintln!("AEC {} id={} {}", event.kind, event.id, event.value);
                }
            }
            if let Err(error) = result {
                let message = format!("stereo={stereo} burst={burst} {error}");
                eprintln!("AEC failed {message}");
                failures.push(message);
            }
        }
        anyhow::ensure!(failures.is_empty(), "{}", failures.join("\n"));
        Ok(())
    }

    #[test]
    fn late_video_and_stalled_decoder() -> Result<()> {
        ffi::init_gst();
        let (tx, _) = mpsc::unbounded_channel();
        Ok(ffi::test_video_recovery(&mut Events(tx))?)
    }

    #[tokio::test]
    async fn jingle_and_local_capture() -> Result<()> {
        negotiate(false, false, 0).await?;
        negotiate(false, true, 0).await
    }

    #[tokio::test]
    #[ignore = "requires H.264 plugins"]
    async fn h264_capture() -> Result<()> {
        negotiate(false, false, 40).await
    }

    #[tokio::test]
    #[ignore = "requires H.264, VP9 and local UDP sockets"]
    async fn video_lifecycle() -> Result<()> {
        cycle_video(true, false).await
    }

    #[tokio::test]
    #[ignore = "requires H.264, VP9 and local UDP sockets"]
    async fn screen_picker() -> Result<()> {
        cycle_video(true, true).await
    }

    #[tokio::test]
    #[ignore = "requires local UDP sockets"]
    async fn vp8_lifecycle() -> Result<()> {
        cycle_video(false, false).await
    }

    fn sample(stage: &str) {
        if let Ok(status) = std::fs::read_to_string("/proc/self/smaps_rollup") {
            let sizes: Vec<_> = status
                .lines()
                .filter(|s| s.starts_with("Pss:") || s.starts_with("Pss_Anon:"))
                .collect();
            eprintln!("{stage} {sizes:?}");
        }
    }

    #[tokio::test]
    #[ignore = "requires H.264 plugins"]
    async fn cancel_screen_picker() -> Result<()> {
        ffi::init_gst();
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut sender = ffi::new_media(Box::new(Events(tx)), Default::default());
        assert!(sender.pin_mut().enable_h264(40, 0));
        sender.pin_mut().track(true, 107, 2001, 96000, false, 0)?;
        sample("before");
        sender.pin_mut().prepare_screen(true);
        assert!(!sender.test_video_idle());
        tokio::time::sleep(Duration::from_millis(700)).await;
        sample("select");
        sender.pin_mut().prepare_screen(false);
        assert!(sender.test_video_idle());
        sample("cancelled");
        Ok(())
    }

    async fn cycle_video(h264: bool, picker: bool) -> Result<()> {
        ffi::init_gst();
        let (a, mut viewer_rx) = mpsc::unbounded_channel();
        let (b, mut sender_rx) = mpsc::unbounded_channel();
        let mut viewer = ffi::new_media(Box::new(Events(a)), Default::default());
        let mut sender = ffi::new_media(Box::new(Events(b)), Default::default());
        for (peer, id) in [(&mut viewer, 1000), (&mut sender, 2000)] {
            if h264 {
                assert!(peer.pin_mut().enable_h264(40, 0));
                assert!(peer.pin_mut().enable_desktop(101, false, false));
            }
            peer.pin_mut().track(false, 111, id, 96000, false, 0)?;
            peer.pin_mut().track(true, 107, id + 1, 96000, false, 0)?;
        }
        let offer = viewer.pin_mut().test_offer()?;
        let answer = sender.pin_mut().negotiate(&offer, false)?;
        viewer.pin_mut().answer(&answer)?;
        sender.pin_mut().test_microphone()?;
        for stage in [
            "voice",
            "select",
            "video",
            "stopped",
            "reselect",
            "resumed",
            "voice-again",
        ] {
            let selecting = matches!(stage, "select" | "reselect");
            if selecting && !picker {
                continue;
            }
            let video = matches!(stage, "video" | "resumed");
            let start = std::time::Instant::now();
            if selecting {
                sender.pin_mut().prepare_screen(true);
            } else if stage != "voice" {
                for id in [2001, !2001] {
                    viewer.pin_mut().remote_video(id, video);
                }
                sender.pin_mut().test_video_sources(video)?;
            }
            let mut tones = 0;
            let mut camera = 0;
            let mut screen = 0;
            tokio::time::timeout(Duration::from_secs(8), async {
                while tones < 35 || (video && (camera < 5 || screen < 5)) {
                    let (event, receiving) = tokio::select! {
                        Some(e) = viewer_rx.recv() => (e, true),
                        Some(e) = sender_rx.recv() => (e, false),
                    };
                    let (peer, other) = if receiving {
                        (viewer.pin_mut(), sender.pin_mut())
                    } else {
                        (sender.pin_mut(), viewer.pin_mut())
                    };
                    match event.kind.as_str() {
                        "ice" => other.candidate(event.id, &event.value),
                        "latency" => peer.recalculate_latency(),
                        "tone" if receiving && event.id > 1000 => tones += 1,
                        "frame" if receiving && event.id == 2001 => camera += 1,
                        "frame" if receiving && event.id == !2001 => {
                            if video && screen == 0 {
                                eprintln!("{stage} first screen {:?}", start.elapsed());
                            }
                            screen += 1;
                        }
                        "error" | "device" | "ice-failed" | "peer-failed" => {
                            anyhow::bail!("{} {}", event.kind, event.value);
                        }
                        _ => {}
                    }
                }
                Ok::<_, anyhow::Error>(())
            })
            .await
            .map_err(|_| {
                anyhow::anyhow!("{stage}: {tones} tones, {camera} camera, {screen} screen")
            })??;
            sample(stage);
            if selecting {
                assert_eq!((camera, screen), (0, 0), "frames before selection");
                eprintln!("{stage} selection {:?}", start.elapsed());
            }
            if !video {
                for id in [2001, !2001, 0, u32::MAX] {
                    assert_eq!(ffi::frame_height(id, 0, 0), 0, "{stage} stale frame {id}");
                }
            }
            assert!(
                viewer.test_video_idle(),
                "{stage} viewer started an encoder"
            );
            assert_eq!(
                sender.test_video_idle(),
                !video && !selecting,
                "{stage} sender resources"
            );
        }
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires H.264 plugins and NVENC or VA-API"]
    async fn hardware_screen_capture() -> Result<()> {
        let codec = roundtrip(false, false, 40, None).await?;
        assert!(
            matches!(codec.as_str(), "H.264 / nvh264enc" | "H.264 / vah264enc"),
            "{codec}"
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires local UDP sockets"]
    async fn encrypted_video_roundtrip() -> Result<()> {
        negotiate(true, false, 0).await?;
        negotiate(true, true, 0).await
    }

    #[tokio::test]
    #[ignore = "requires H.264 plugins and local UDP sockets"]
    async fn encrypted_h264_roundtrip() -> Result<()> {
        negotiate(true, false, 31).await?;
        negotiate(true, true, 40).await
    }

    #[tokio::test]
    #[ignore = "requires VP9 plugins and local UDP sockets"]
    async fn encrypted_vp9_roundtrip() -> Result<()> {
        roundtrip(
            true,
            false,
            0,
            Some(Desktop {
                pt: 101,
                hevc: false,
            }),
        )
        .await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires HEVC NVENC, HEVC decoder and local UDP sockets"]
    async fn encrypted_hevc_roundtrip() -> Result<()> {
        roundtrip(
            true,
            false,
            0,
            Some(Desktop {
                pt: 101,
                hevc: true,
            }),
        )
        .await?;
        Ok(())
    }

    async fn negotiate(network: bool, enhanced: bool, h264: u8) -> Result<()> {
        roundtrip(network, enhanced, h264, None).await?;
        Ok(())
    }

    async fn roundtrip(
        network: bool,
        enhanced: bool,
        h264: u8,
        mode: Option<Desktop>,
    ) -> Result<String> {
        ffi::init_gst();
        let options = ffi::AudioOptions {
            bitrate: 96000,
            stereo: enhanced,
            red: enhanced,
            ..Default::default()
        };
        let (a, mut a_rx) = mpsc::unbounded_channel();
        let (b, mut b_rx) = mpsc::unbounded_channel();
        let mut caller = ffi::new_media(Box::new(Events(a)), options);
        let mut client = ffi::new_media(Box::new(Events(b)), options);
        // The level 3.1 viewer can decode H.264 but only sends VP8.
        let vp8_viewer = network && h264 == 31;
        let mut source = Offer {
            desktop: mode,
            h264: if vp8_viewer { 0 } else { h264 },
            extra_vp8: if h264 != 0 && !vp8_viewer { 101 } else { 0 },
            extra_h264: vp8_viewer.then_some((107, h264)),
            opus_bitrate: crate::jingle::OPUS_BITRATE,
            stereo: enhanced,
            red: if enhanced { 112 } else { 0 },
            sdp: String::new(),
            candidates: Vec::new(),
            tracks: Vec::new(),
        };
        if vp8_viewer {
            assert!(caller.pin_mut().receive_h264(107, h264));
        } else if h264 != 0 {
            assert!(caller.pin_mut().enable_h264(h264, source.extra_vp8));
        }
        if let Some(m) = mode {
            assert!(caller.pin_mut().enable_desktop(m.pt, m.hevc, false));
            assert!(client.pin_mut().enable_desktop(m.pt, m.hevc, true));
        }
        for (kind, pt, ssrc) in [("audio", 111, 1234), ("video", 100, 5678)] {
            caller.pin_mut().track(
                kind == "video",
                pt,
                ssrc,
                source.opus_bitrate,
                source.stereo,
                source.red,
            )?;
            source.tracks.push(Track {
                kind,
                name: format!("{kind}{}", source.tracks.len()),
                pt,
                ssrc,
            });
        }
        let sdp = caller.pin_mut().test_offer()?.replace(
            "a=rtpmap:101 VP8/90000\r\n",
            "a=rtpmap:101 VP8/90000\r\na=rtcp-fb:101 nack\r\n",
        );
        let data = source.accept(&sdp.replace("m=video 0 ", "m=video 9 "), "test")?;
        let xml = format!("<jingle>{data}</jingle>");
        let desktop_codec = match mode {
            Some(m) if m.hevc => "h265",
            Some(_) => "vp9",
            None => "",
        };
        let avc = if h264 != 0 {
            H264::Send
        } else {
            H264::Disabled
        };
        let offer = Offer::parse_video(
            roxmltree::Document::parse(&xml)?.root_element(),
            options,
            avc,
            desktop_codec,
        )?;
        let check_codecs = |side: &Offer| {
            assert_eq!(side.red, source.red);
            assert_eq!(side.h264, source.h264);
            assert_eq!(side.extra_vp8, source.extra_vp8);
            assert_eq!(side.extra_h264, source.extra_h264);
            assert_eq!(side.desktop, mode);
        };
        if vp8_viewer {
            assert_eq!(offer.tracks[1].pt, 107);
            assert_eq!(offer.extra_vp8, 100);
        } else {
            check_codecs(&offer);
        }
        if h264 != 0 {
            assert!(client.pin_mut().enable_h264(offer.h264, offer.extra_vp8));
        }
        for t in &offer.tracks {
            client.pin_mut().track(
                t.kind == "video",
                t.pt,
                t.ssrc,
                offer.opus_bitrate,
                offer.stereo,
                offer.red,
            )?;
        }
        let answer = client.pin_mut().negotiate(&offer.sdp, false)?;
        if offer.extra_vp8 == 101 {
            assert!(answer.lines().any(|l| l == "a=rtcp-fb:101 nack"));
            assert!(!answer.contains("a=rtcp-fb:101 nack pli"));
        }
        let accept = offer.accept(&answer, "client")?;
        let xml = format!("<jingle>{accept}</jingle>");
        let doc = roxmltree::Document::parse(&xml)?;
        let fingerprint = answer
            .lines()
            .find_map(|s| s.strip_prefix("a=fingerprint:sha-256 "))
            .unwrap();
        let fingerprints: Vec<_> = doc
            .descendants()
            .filter(|n| n.has_tag_name("fingerprint"))
            .filter_map(|n| n.text())
            .collect();
        assert_eq!(fingerprints.len(), 2);
        for value in fingerprints {
            assert_eq!(value.len(), 95, "unexpected bytes in DTLS fingerprint");
            assert_eq!(value, fingerprint);
        }
        assert!(accept.contains("client-a0") && accept.contains("client-v0"));
        let remote = Offer::parse_video(
            doc.root_element(),
            options,
            if vp8_viewer { H264::Receive } else { avc },
            desktop_codec,
        )?;
        check_codecs(&remote);
        if mode.is_some() {
            assert!(remote.candidates.is_empty());
        }
        assert_eq!(accept.contains("sprop-stereo"), enhanced);
        caller.pin_mut().answer(&remote.sdp)?;
        for (index, candidate) in &offer.candidates {
            client.pin_mut().candidate(*index, candidate);
        }
        for (index, candidate) in &remote.candidates {
            caller.pin_mut().candidate(*index, candidate);
        }
        let camera = offer.tracks[1].ssrc;
        let desktop = !camera;
        let speaker = offer.tracks[0].ssrc;
        client
            .pin_mut()
            .volume(speaker, if enhanced { 50 } else { 100 });
        client.pin_mut().volume(!speaker, 0);
        let screen_fps = if enhanced { 24 } else { 60 };
        let portrait = network && enhanced && h264 == 0;
        let constrained = network && h264 == 0 && !enhanced;
        let limit = if constrained { 35 } else { 100 };
        if network {
            client.pin_mut().quality(if portrait { 900 } else { 1080 });
            client.pin_mut().adapt(limit, false);
        }
        client
            .pin_mut()
            .test_sources(network, offer.tracks[0].ssrc, desktop, screen_fps)?;
        let screen = offer.screen("client")?;
        let doc = roxmltree::Document::parse(&screen)?;
        let stream = doc
            .descendants()
            .find(|c| c.has_tag_name("source"))
            .unwrap();
        assert_eq!(stream.attribute("ssrc").unwrap().parse::<u32>()?, desktop);
        assert_eq!(stream.attribute("name"), Some("client-v1"));
        let mut received = [false; 2];
        let mut first_screen = None;
        let mut timestamps = Vec::new();
        let mut opus_bytes = 0;
        let mut screen_stamps = Vec::new();
        let mut screen_layers = Vec::new();
        let mut final_frames = 0;
        let mut idle_refresh = None;
        const HEIGHTS: [i32; 6] = [720, 360, 900, 1080, 720, 1080];
        let mut heights = HEIGHTS.into_iter().peekable();
        let mut decoded = Vec::new();
        let mut played = 0;
        let mut output_peak = 0;
        let mut voices = Vec::new();
        let mut latency_updated = false;
        let mut peak = 0;
        let mut stopped = None::<tokio::time::Instant>;
        let mut outgoing = None;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut feedback = !network;
        let mut download_report = !constrained;
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                let (i, event) = tokio::select! {
                    Some(e)=a_rx.recv()=>(0,e),
                    Some(e)=b_rx.recv()=>(1,e),
                    _=tick.tick(), if network && (!feedback || !download_report) => {
                        feedback |= client.pin_mut().adapt(limit, false);
                        caller.pin_mut().adapt(100, false);
                        continue;
                    }
                };
                match event.kind.as_str() {
                    "video-loss" if i == 0 && event.id == desktop => {
                        assert!(event.value.parse::<u8>()? <= 100);
                        download_report = true;
                    }
                    "latency" if i == 0 => caller.pin_mut().recalculate_latency(),
                    "latency" => {
                        client.pin_mut().recalculate_latency();
                        latency_updated = true;
                    }
                    // JVB learns the client address from ICE checks
                    "ice" if i == 1 && mode.is_some() => continue,
                    "ice" => {
                        let xml =
                            offer.trickle(&answer, event.id as usize, [event.value.as_str()])?;
                        let doc = roxmltree::Document::parse(&xml)?;
                        assert_eq!(
                            doc.descendants()
                                .find(|c| c.has_tag_name("fingerprint"))
                                .and_then(|n| n.text()),
                            Some(fingerprint)
                        );
                        let candidate = crate::jingle::candidate(
                            doc.descendants()
                                .find(|c| c.has_tag_name("candidate"))
                                .unwrap(),
                        )?;
                        let peer = if i == 0 { &mut client } else { &mut caller };
                        peer.pin_mut().candidate(event.id, &candidate);
                    }
                    "ice-failed" => anyhow::bail!("ICE connection failed"),
                    "peer-failed" => anyhow::bail!("WebRTC connection failed"),
                    "stats" if i == 1 => {
                        let report: serde_json::Value = serde_json::from_str(&event.value)?;
                        outgoing = Some(report["send"].clone());
                    }
                    "played" => {
                        played += 1;
                        output_peak = output_peak.max(event.id);
                    }
                    "opus-bytes" => opus_bytes += event.id,
                    "screen-layer" => {
                        if event.id == 1 {
                            assert_eq!(event.value, "disposable");
                        }
                        screen_layers.push(event.id);
                    }
                    "voice" => {
                        assert!((1..=100).contains(&event.value.parse::<u8>()?));
                        voices.push(event.id);
                    }
                    "error" | "device" => anyhow::bail!("{}", event.value),
                    "rtp" if event.id == offer.tracks[0].ssrc => {
                        timestamps.push(event.value.parse::<u32>()?)
                    }
                    "rtp" if event.id == desktop => {
                        let stamp = event.value.parse::<u32>()?;
                        if screen_stamps.last() != Some(&stamp) {
                            screen_stamps.push(stamp);
                            if let Some(request) = idle_refresh.take() {
                                assert!(
                                    stamp.wrapping_sub(request) <= 11_251,
                                    "idle repeat filter delayed a screen refresh"
                                );
                            }
                            if !network && enhanced && screen_stamps.len() <= 3 {
                                client.pin_mut().refresh_screen();
                            }
                            if !network && screen_stamps.len() == 12 {
                                let step = 90_000 / screen_fps.min(30);
                                for pair in screen_stamps.windows(2) {
                                    let delta = pair[1].wrapping_sub(pair[0]);
                                    assert!(
                                        delta.abs_diff(step) <= 1,
                                        "screen RTP step {delta}, expected {step}"
                                    );
                                }
                                if !enhanced {
                                    client.pin_mut().refresh_screen();
                                }
                            }
                        }
                    }
                    "tone" if !network || i == 0 => {
                        peak = peak.max(event.id);
                        decoded.push(event.value.parse::<u64>()?);
                    }
                    "rtp" | "frame"
                        if (event.kind == "frame"
                            && (i == 0 || !network && event.id == desktop))
                            || (event.kind == "rtp" && !network && event.id == camera) =>
                    {
                        if event.id == camera {
                            if stopped.is_some_and(|t| t.elapsed() >= Duration::from_millis(400)) {
                                break;
                            }
                            received[0] = true;
                        } else if event.id == desktop {
                            if portrait {
                                assert_eq!(ffi::frame_height(u32::MAX, 300, 900), 517);
                                assert_eq!(ffi::frame_height(desktop, 0, 0), 900);
                            }
                            if !network && heights.len() == HEIGHTS.len() {
                                let earliest = if enhanced { 7 } else { 12 };
                                assert!(
                                    (earliest..25).contains(&screen_stamps.len()),
                                    "unexpected refresh at frame {}",
                                    screen_stamps.len()
                                );
                                let span =
                                    screen_stamps.last().unwrap().wrapping_sub(screen_stamps[0]);
                                assert!(
                                    span / ((screen_stamps.len() - 1) as u32) < 4000,
                                    "screen below 22.5 fps"
                                );
                            }
                            assert!(
                                network || heights.len() != HEIGHTS.len() || timestamps.len() < 105,
                                "late viewer missed two seconds of screen video"
                            );
                            assert!(
                                network
                                    || stopped
                                        .is_none_or(|t| t.elapsed() < Duration::from_millis(300)),
                                "desktop still sending"
                            );
                            if let Some(&height) = heights.peek().filter(|_| !network) {
                                if ffi::frame_height(desktop, 0, 0) != height {
                                    continue;
                                }
                                if heights.len() == 1 {
                                    final_frames += 1;
                                    let last = *screen_stamps.last().unwrap();
                                    let span = last.wrapping_sub(screen_stamps[0]);
                                    let end = if enhanced { 405_000 } else { 150_000 };
                                    if final_frames < 4 || span < end {
                                        continue;
                                    }
                                    let count = |range: std::ops::Range<u32>| {
                                        screen_stamps
                                            .iter()
                                            .map(|t| t.wrapping_sub(screen_stamps[0]))
                                            .filter(|t| range.contains(t))
                                            .count()
                                    };
                                    let recent = count(90_000..150_000);
                                    let expected = if enhanced { 4..=7 } else { 12..=15 };
                                    assert!(
                                        expected.contains(&recent),
                                        "motion cadence: {recent} frames in 2/3 s"
                                    );
                                    if enhanced {
                                        let idle = count(315_000..405_000);
                                        assert!(
                                            (3..=5).contains(&idle),
                                            "static screen sent {idle} copies per second"
                                        );
                                        idle_refresh = Some(last);
                                        client.pin_mut().refresh_screen();
                                    }
                                }
                                assert_eq!(ffi::frame_height(u32::MAX, 320, 240), 180);
                                assert_eq!(ffi::frame_height(u32::MAX, 480, 135), 135);
                                assert_eq!(ffi::frame_height(u32::MAX, 2560, 1440), height);
                                assert_eq!(ffi::frame_height(u32::MAX, 0, 0), height);
                                assert_eq!(ffi::frame_height(0, 160, 120), 90);
                                heights.next();
                                if let Some(&next) = heights.peek() {
                                    client.pin_mut().quality(next as u32);
                                    continue;
                                }
                            }
                            // Check VP9 reception past the first ICE keepalive
                            if mode.is_some_and(|m| !m.hevc)
                                && first_screen.get_or_insert_with(tokio::time::Instant::now).elapsed() < Duration::from_secs(7)
                            {
                                continue;
                            }
                            received[1] = true;
                        }
                        if stopped.is_none()
                            && feedback
                            && download_report
                            && idle_refresh.is_none()
                            && !timestamps.is_empty()
                            && received == [true, true]
                        {
                            if !network {
                                client.pin_mut().test_feedback()?;
                            }
                            client.pin_mut().stats();
                            client.pin_mut().screen(-1, 0, 0, cxx::SharedPtr::null())?;
                            stopped = Some(tokio::time::Instant::now());
                        }
                    }
                    _ => {}
                }
            }
            Ok::<_, anyhow::Error>(())
        })
        .await.map_err(|e| anyhow::anyhow!("{e}, camera/screen={received:?}, RTCP={feedback}, viewer={download_report}, sent={}, audio={}, stopped={}", screen_stamps.len(), timestamps.len(), stopped.is_some()))??;
        assert!(idle_refresh.is_none(), "no frame after idle refresh");
        assert!(peak > 16000, "decoded signal too weak: {peak}");
        let send = outgoing.expect("missing sender statistics");
        assert!(
            send["kbps"].as_u64().unwrap() > 0 && send["fps"].as_u64().unwrap() > 0,
            "{send}"
        );
        assert!(
            send["loss"].is_number()
                && send["lossAge"].is_number()
                && send["encodeMs"].is_number()
                && send["peakKB"].is_number()
                && send["uplink"].is_number()
                && send["viewers"].is_number(),
            "{send}"
        );
        assert_eq!(
            send["height"],
            if portrait {
                900
            } else if h264 == 31 {
                720
            } else {
                1080
            }
        );
        if constrained {
            assert_eq!(send["target"], 770, "{send}");
            assert!(send["fps"].as_u64().unwrap() <= 16, "{send}");
        }
        let codec = match mode {
            Some(m) if m.hevc => "HEVC / NVENC lossless",
            Some(_) => "VP9 lossless",
            None if h264 == 0 => "VP8",
            None => "H.264",
        };
        assert!(send["codec"].as_str().unwrap().starts_with(codec), "{send}");
        if enhanced {
            client.pin_mut().test_red(network)?;
        }
        caller.pin_mut().stats();
        let report = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let event = a_rx.recv().await.unwrap();
                if event.kind == "stats" {
                    break event.value;
                }
            }
        })
        .await?;
        let stats: serde_json::Value = serde_json::from_str(&report)?;
        let streams = stats["streams"].as_array().unwrap();
        if network {
            assert!(
                streams
                    .iter()
                    .any(|s| s["ssrc"] == speaker && s["bytes"].as_u64().unwrap_or(0) > 0),
                "missing audio counters: {report}"
            );
        }
        if !network {
            assert!(heights.next().is_none());
            assert!(
                h264 != 0 || screen_layers.starts_with(&[0, 1, 0, 1, 0, 1]),
                "VP8 layers: {screen_layers:?}"
            );
            for pair in screen_stamps.windows(2) {
                let delta = pair[1].wrapping_sub(pair[0]);
                assert!(delta < 45000, "screen clock jumped by {delta} ticks");
            }
            assert!(timestamps.len() >= 10);
            let kbps = opus_bytes * 8 / (20 * timestamps.len() as u32);
            assert!((80..=115).contains(&kbps), "Opus payload: {kbps} kbit/s");
            // The first Opus frame accounts for the encoder's lookahead
            for pair in timestamps[1..].windows(2) {
                assert_eq!(
                    pair[1].wrapping_sub(pair[0]),
                    960,
                    "irregular Opus RTP clock"
                );
            }
            assert!(peak < 32767, "decoded signal clips: {peak}");
            assert!(latency_updated, "missed pipeline latency change");
            assert!(decoded.len() >= 10);
            assert!(played >= 10, "no audio reached the output");
            let factor = if enhanced { 2 } else { 1 };
            assert!(
                (17000..=32768).contains(&(output_peak * factor)),
                "output peak {output_peak}"
            );
            assert!(voices.contains(&0), "microphone not detected");
            assert!(voices.contains(&offer.tracks[0].ssrc), "speaker SSRC lost");
            for pair in decoded[2..].windows(2) {
                assert_eq!(pair[1] - pair[0], 20_000_000, "irregular decoded audio");
            }

            client.pin_mut().volume(speaker, 0);
            tokio::time::sleep(Duration::from_millis(100)).await;
            while b_rx.try_recv().is_ok() {}
            tokio::time::sleep(Duration::from_millis(150)).await;
            let mut active = false;
            while let Ok(event) = b_rx.try_recv() {
                assert_ne!(event.kind, "played", "muted participant audible");
                active |= event.kind == "tone";
            }
            assert!(active);
            client.pin_mut().volume(speaker, 300);
            client.pin_mut().capture(false, false)?;
            client.pin_mut().update_audio(ffi::AudioChange {
                input: false,
                output: true,
            });
            tokio::time::sleep(Duration::from_millis(180)).await;
            while b_rx.try_recv().is_ok() {}
            client.pin_mut().test_microphone()?;
            let mut resumed = Vec::new();
            let mut resumed_peak = 0;
            tokio::time::timeout(Duration::from_secs(2), async {
                // Only gain above 200% can exceed twice full scale
                while resumed.len() < 6 || resumed_peak <= 2 * 32768 {
                    let event = b_rx.recv().await.unwrap();
                    match event.kind.as_str() {
                        "played" => resumed_peak = resumed_peak.max(event.id),
                        "rtp" if event.id == offer.tracks[0].ssrc => {
                            resumed.push(event.value.parse::<u32>()?)
                        }
                        "error" | "device" => anyhow::bail!("{}", event.value),
                        _ => {}
                    }
                }
                Ok::<_, anyhow::Error>(())
            })
            .await
            .map_err(|e| anyhow::anyhow!("{e}, boosted peak {resumed_peak}"))??;
            assert!(resumed[0].wrapping_sub(*timestamps.last().unwrap()) > 4800);
            for pair in resumed[1..].windows(2) {
                assert_eq!(pair[1].wrapping_sub(pair[0]), 960);
            }
        }
        Ok(send["codec"].as_str().unwrap().to_owned())
    }
}
