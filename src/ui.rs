use crate::media::MAX_GAIN_PERCENT;
use crate::updates::{self, Action, Update};
use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QString, QStringList};
use std::pin::Pin;
use tokio::sync::mpsc;

pub const EMOJI_CATALOG: &str = include_str!("../emoji/catalog.tsv");

#[cxx_qt::bridge]
pub mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qimage.h");
        type QImage = cxx_qt_lib::QImage;
        include!("cxx-qt-lib/qbytearray.h");
        type QByteArray = cxx_qt_lib::QByteArray;
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        type QStringList = cxx_qt_lib::QStringList;
        include!("jitsi-native/src/native.h");
        fn run_desktop(check: bool) -> i32;
        fn copy_text(link: &QString);
        fn clipboard_image() -> QImage;
        fn screenshot_png(image: &QImage, preview: bool) -> QByteArray;
        fn random_room() -> QString;
        fn udp_hint_path() -> QString;
        fn save_frame(ssrc: u32) -> QString;
    }
    extern "RustQt" {
        #[qobject]
        #[qproperty(bool, inhibit_display)]
        type Conference = super::Controller;

        #[qinvokable]
        fn updates_supported(self: &Conference) -> bool;
        #[qinvokable]
        fn request_update(self: Pin<&mut Conference>, action: &QString) -> bool;
        #[qinvokable]
        fn join(
            self: Pin<&mut Conference>,
            link: &QString,
            name: &QString,
            password: &QString,
            credentials: &QStringList,
            mic: bool,
            camera: bool,
        );
        #[qinvokable]
        fn devices(self: &Conference, mic: bool, camera: bool);
        #[qinvokable]
        fn moderate(self: &Conference, action: &QString, key: &QString);
        #[qinvokable]
        fn raise_hand(self: &Conference, up: bool);
        #[qinvokable]
        fn room_link(self: &Conference, address: &QString, name: &QString) -> QString;
        #[qinvokable]
        fn generate_name(self: &Conference) -> QString;
        #[qinvokable]
        fn copy_link(self: &Conference, link: &QString, code: &QString);
        #[qinvokable]
        fn copy_diagnostics(self: &Conference, text: &QString);
        #[qinvokable]
        fn save_diagnostics(self: &Conference, location: &QString, text: &QString) -> bool;
        #[qinvokable]
        fn audio_devices(self: &Conference);
        #[qinvokable]
        fn restart_output(self: &Conference);
        #[qinvokable]
        fn input_lost(self: &Conference);
        #[qinvokable]
        fn save_audio(
            self: &Conference,
            devices: &QStringList,
            sounds: bool,
            chat_sounds: bool,
            bitrate: u32,
            features: &QStringList,
        ) -> QString;
        #[qinvokable]
        fn chat(
            self: &Conference,
            text: &QString,
            stanza: &QString,
            actor: &QString,
            quote: &QString,
        );
        #[qinvokable]
        fn paste_image(self: Pin<&mut Conference>, ready: bool) -> bool;
        #[qinvokable]
        fn finish_image(self: Pin<&mut Conference>, send: bool);
        #[qinvokable]
        fn chat_sound(self: &Conference);
        #[qinvokable]
        fn transfer_file(self: &Conference, id: &QString, location: &QString);
        #[qinvokable]
        fn react(self: &Conference, message: &QString, emoji: &QString);
        #[qinvokable]
        fn emoji_catalog(self: &Conference) -> QString;
        #[qinvokable]
        fn prepare_share(self: &Conference, selecting: bool);
        #[qinvokable]
        fn share(self: &Conference, enable: bool);
        #[qinvokable]
        fn pause_screen(self: &Conference, paused: bool);
        #[qinvokable]
        fn quality(self: &Conference, height: u32);
        #[qinvokable]
        fn mix(self: &Conference, key: &QString, volume: u32, solo: bool);
        #[qinvokable]
        fn receive_video(self: &Conference, key: &QString, height: i32, priority: bool);
        #[qinvokable]
        fn stats(self: &Conference);
        #[qinvokable]
        fn share_rtt(self: &Conference, enabled: bool);
        #[qinvokable]
        fn mark(self: &Conference, key: &QString, x: f64, y: f64, pin: bool);
        #[qinvokable]
        fn snapshot(self: &Conference, ssrc: u32);
        #[qinvokable]
        fn rejoin(self: &Conference);
        #[qinvokable]
        fn leave(self: &Conference);
        #[qsignal]
        fn update(self: Pin<&mut Conference>, kind: QString, data: QString);
    }

    impl cxx_qt::Threading for Conference {}
}

pub enum Command {
    Moderate(String, String),
    Hand(bool),
    Devices(bool, bool),
    Audio(crate::media::ffi::AudioChange),
    InputLost,
    PrepareShare(bool),
    Share(bool),
    PauseScreen(bool),
    Quality(u32),
    Mix(String, u32, bool),
    Video(String, i32, bool),
    Stats,
    ShareRtt(bool),
    Mark(String, f64, f64, bool),
    Chat {
        text: String,
        stanza: String,
        actor: String,
        quote: String,
    },
    ChatSound,
    Transfer(String, String, Option<cxx_qt_lib::QImage>),
    React(String, String),
    Rejoin,
    Leave,
}

#[derive(Default)]
pub struct Join {
    pub link: String,
    pub name: String,
    pub password: String,
    pub account: Option<(String, String)>,
    pub mic: bool,
    pub camera: bool,
    pub relay_mode: String,
    pub udp_hint_path: String,
    pub audio: crate::media::ffi::AudioOptions,
}

#[derive(Default)]
pub struct Controller {
    updating: Option<Action>,
    pending_update: Option<Update>,
    screenshot: Option<cxx_qt_lib::QImage>,
    inhibit_display: bool,
    tx: Option<mpsc::UnboundedSender<Command>>,
}

pub type Window = dyn Fn(&'static str, String);

pub fn emit(window: &Window, kind: &'static str, data: impl Into<String>) {
    window(kind, data.into());
}

fn save_log(location: &str, text: &str) -> bool {
    let path = url::Url::parse(location)
        .ok()
        .filter(|url| url.scheme() == "file")
        .and_then(|url| url.to_file_path().ok());
    path.as_ref()
        .and_then(|p| p.to_str())
        .is_some_and(|p| crate::media::ffi::save_download(p, text.as_bytes()))
}

#[test]
fn log_file_is_local_and_utf8() -> std::io::Result<()> {
    let path = std::env::temp_dir().join(format!("Jitsi лог {}.txt", fastrand::u128(..)));
    let url = url::Url::from_file_path(&path).unwrap();
    let text = "Jitsi Native\nСоединение · 45 мс";
    assert!(!save_log(&format!("https://localhost{}", url.path()), text));
    assert!(save_log(url.as_str(), text));
    let saved = std::fs::read_to_string(&path)?;
    std::fs::remove_file(path)?;
    assert_eq!(saved, text);
    Ok(())
}

impl ffi::Conference {
    fn updates_supported(&self) -> bool {
        updates::supported()
    }

    fn request_update(mut self: Pin<&mut Self>, action: &QString) -> bool {
        let action = match action.to_string().as_str() {
            "check" => Action::Check,
            "download" => Action::Download,
            "install" => Action::Install,
            "restart" => Action::Restart,
            _ => return false,
        };
        if self.updating.is_some() || (action.installing() && self.tx.is_some()) {
            return false;
        }
        let mut state = self.as_mut().rust_mut();
        state.updating = Some(action);
        let pending = state.pending_update.take();
        let thread = self.qt_thread();
        std::thread::spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(anyhow::Error::from)
                .and_then(|rt| {
                    rt.block_on(updates::run(action, pending, |received| {
                        let _ = thread.queue(move |object| {
                            object.update(
                                "update-progress".into(),
                                QString::from(received.to_string().as_str()),
                            );
                        });
                    }))
                });
            let _ = thread.queue(move |mut object| {
                let mut state = object.as_mut().rust_mut();
                state.updating = None;
                let data = match result {
                    Ok(Some(update)) => {
                        let data = update.description();
                        state.pending_update = Some(update);
                        data
                    }
                    Ok(None) => serde_json::json!({"installed":action.installing()}),
                    Err(error) if error.is::<reqwest::Error>() => serde_json::json!({
                        "error":"Не удалось связаться с GitHub. Проверьте подключение к интернету."
                    }),
                    Err(error) => serde_json::json!({"error":error.to_string()}),
                };
                object.update("updates".into(), QString::from(data.to_string().as_str()));
            });
        });
        true
    }

    fn join(
        mut self: Pin<&mut Self>,
        link: &QString,
        name: &QString,
        password: &QString,
        credentials: &QStringList,
        mic: bool,
        camera: bool,
    ) {
        if self.tx.is_some() || self.updating.is_some_and(Action::installing) {
            return;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        self.as_mut().rust_mut().tx = Some(tx);
        let thread = self.qt_thread();
        let sound = crate::media::sound_player(crate::media::ffi::play_sound);
        let win = move |kind: &'static str, data: String| {
            if kind == "sound" {
                sound(&data);
                return;
            }
            let _ = thread.queue(move |mut object| {
                if matches!(kind, "end" | "reconnecting") {
                    object.as_mut().rust_mut().screenshot = None;
                }
                if kind == "end" {
                    object.as_mut().rust_mut().tx = None;
                }
                object.update(QString::from(kind), QString::from(data.as_str()));
            });
        };
        let join = Join {
            link: link.to_string(),
            name: name.to_string(),
            password: password.to_string(),
            account: credentials
                .get(0)
                .zip(credentials.get(1))
                .map(|(login, secret)| (login.to_string(), secret.to_string())),
            mic,
            camera,
            relay_mode: std::env::var("JITSI_NATIVE_RELAY").unwrap_or_default(),
            udp_hint_path: ffi::udp_hint_path().to_string(),
            audio: crate::media::ffi::audio_options(),
        };
        std::thread::spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(anyhow::Error::from)
                .and_then(|rt| rt.block_on(crate::xmpp::run(&win, join, rx)));
            emit(
                &win,
                "end",
                result.err().map(|e| format!("{e:#}")).unwrap_or_default(),
            );
        });
    }

    fn devices(&self, mic: bool, camera: bool) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Devices(mic, camera));
        }
    }

    fn quality(&self, height: u32) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Quality(height));
        }
    }

    fn mix(&self, key: &QString, volume: u32, solo: bool) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Mix(
                key.to_string(),
                volume.min(MAX_GAIN_PERCENT),
                solo,
            ));
        }
    }

    fn receive_video(&self, key: &QString, height: i32, priority: bool) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Video(key.to_string(), height, priority));
        }
    }

    fn stats(&self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Stats);
        }
    }

    fn share_rtt(&self, enabled: bool) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::ShareRtt(enabled));
        }
    }

    fn mark(&self, key: &QString, x: f64, y: f64, pin: bool) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Mark(key.to_string(), x, y, pin));
        }
    }

    fn snapshot(&self, ssrc: u32) {
        let thread = self.qt_thread();
        std::thread::spawn(move || {
            let path = ffi::save_frame(ssrc);
            let _ = thread.queue(move |object| {
                if path.is_empty() {
                    object.update("warning".into(), "Не удалось сохранить кадр".into());
                } else {
                    object.update("snapshot".into(), path);
                }
            });
        });
    }

    fn moderate(&self, action: &QString, key: &QString) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Moderate(action.to_string(), key.to_string()));
        }
    }

    fn raise_hand(&self, up: bool) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Hand(up));
        }
    }

    fn room_link(&self, address: &QString, name: &QString) -> QString {
        QString::from(
            crate::config::room_link(&address.to_string(), &name.to_string())
                .unwrap_or_default()
                .as_str(),
        )
    }

    fn generate_name(&self) -> QString {
        ffi::random_room()
    }

    fn copy_link(&self, link: &QString, code: &QString) {
        if let Ok(safe) = crate::config::invitation(&link.to_string(), &code.to_string()) {
            ffi::copy_text(&QString::from(safe.as_str()));
        }
    }

    fn copy_diagnostics(&self, text: &QString) {
        ffi::copy_text(text);
    }

    fn save_diagnostics(&self, location: &QString, text: &QString) -> bool {
        save_log(&location.to_string(), &text.to_string())
    }

    fn restart_output(&self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Audio(crate::media::ffi::AudioChange {
                input: false,
                output: true,
            }));
        }
    }

    fn input_lost(&self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::InputLost);
        }
    }

    fn audio_devices(&self) {
        let thread = self.qt_thread();
        std::thread::spawn(move || {
            let devices = crate::media::ffi::audio_devices();
            let _ = thread.queue(move |object| {
                object.update(QString::from("audio"), QString::from(devices.as_str()));
            });
        });
    }

    fn save_audio(
        &self,
        devices: &QStringList,
        sounds: bool,
        chat_sounds: bool,
        bitrate: u32,
        features: &QStringList,
    ) -> QString {
        let Some((input, output)) = devices.get(0).zip(devices.get(1)) else {
            return QString::from("Не удалось определить устройства звука");
        };
        let enabled = |name: &str| features.iter().any(|key| key == &QString::from(name));
        let options = crate::media::ffi::AudioOptions {
            bitrate,
            stereo: enabled("stereo"),
            red: enabled("red"),
            echo_cancel: enabled("echoCancel"),
            noise_suppression: enabled("noiseSuppression"),
            auto_mic: enabled("autoMic"),
        };
        match crate::media::ffi::save_audio_devices(
            &input.to_string(),
            &output.to_string(),
            sounds,
            chat_sounds,
            options,
        ) {
            Err(error) => QString::from(error.what()),
            Ok(change) => {
                if let Some(tx) = &self.tx {
                    let _ = tx.send(Command::Audio(change));
                }
                QString::default()
            }
        }
    }

    fn chat(&self, text: &QString, stanza: &QString, actor: &QString, quote: &QString) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Chat {
                text: text.to_string(),
                stanza: stanza.to_string(),
                actor: actor.to_string(),
                quote: quote.to_string(),
            });
        }
    }

    fn paste_image(mut self: Pin<&mut Self>, ready: bool) -> bool {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let image = ffi::clipboard_image();
        if image.is_null() {
            return false;
        }
        if !ready {
            self.update("warning".into(), "Обмен файлами сейчас недоступен".into());
            return true;
        }
        let preview = ffi::screenshot_png(&image, true);
        if preview.is_empty() {
            self.update(
                "warning".into(),
                "Не удалось вставить изображение. Максимум 32 мегапикселя.".into(),
            );
            return true;
        }
        self.as_mut().rust_mut().screenshot = Some(image);
        self.update(
            "image-draft".into(),
            STANDARD.encode(preview.as_slice()).as_str().into(),
        );
        true
    }

    fn finish_image(mut self: Pin<&mut Self>, send: bool) {
        let image = self.as_mut().rust_mut().screenshot.take();
        if let (true, Some(tx), Some(image)) = (send, &self.tx, image) {
            let _ = tx.send(Command::Transfer(String::new(), String::new(), Some(image)));
        }
    }

    fn transfer_file(&self, id: &QString, location: &QString) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Transfer(
                id.to_string(),
                location.to_string(),
                None,
            ));
        }
    }

    fn chat_sound(&self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::ChatSound);
        }
    }

    fn react(&self, message: &QString, emoji: &QString) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::React(message.to_string(), emoji.to_string()));
        }
    }

    fn emoji_catalog(&self) -> QString {
        QString::from(EMOJI_CATALOG)
    }

    fn prepare_share(&self, selecting: bool) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::PrepareShare(selecting));
        }
    }

    fn share(&self, enable: bool) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Share(enable));
        }
    }

    fn pause_screen(&self, paused: bool) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::PauseScreen(paused));
        }
    }

    fn rejoin(&self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Rejoin);
        }
    }

    fn leave(&self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Leave);
        }
    }
}
