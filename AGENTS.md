# Jitsi Native · карта проекта

`src/main.rs` запускает GStreamer и Qt. Интерфейс отправляет `Command` через `src/ui.rs` в `src/xmpp.rs`. События возвращаются через сигнал `update(kind, data)` в `qml/Session.qml`.

| Область | Файлы |
| --- | --- |
| Окна и состояние встречи | `qml/main.qml`, `qml/JoinView.qml`, `qml/Meeting.qml`, `qml/Session.qml` |
| Элементы интерфейса и ресурсы Qt | `qml/components/`, `qml/icons/`, `app.qrc` |
| Приглашения, настройки сервера и сохранённые комнаты | `src/config.rs`, `qml/components/RoomBook.qml` |
| XMPP, участники, чат и переподключение | `src/xmpp.rs`, вложения в `src/xmpp/files.rs` |
| WebSocket, BOSH и Colibri | `src/transport.rs` |
| Согласование Jingle и SDP | `src/jingle.rs` |
| Связь Rust с C++ и Qt | `src/ui.rs`, `src/media.rs`, `src/native.h`, `src/desktop.cpp` |
| WebRTC, кодеки и устройства | `src/media.cpp`, `src/audio.cpp`, очередь TCP в `src/media_socket.h` |
| Захват экрана | `src/portal.rs` на Linux и `src/macos.rs` на macOS, оба под именем `portal` |
| Картинка в картинке | `qml/components/ScreenPip.qml`, поддержка Wayland в `src/pip.cpp` |
| Сборка и упаковка | `Cargo.toml`, `build.rs`, `install.sh`, `packaging/`, `.github/workflows/macos.yml` |
| Тесты | Внутри модулей Rust, `tests/tst_*.qml`, `tests/tcp-queue.cpp`, `tests/test_diagnostics.py` |
| Диагностика | `jitsi-dev`, `diagnose*.sh`, `benchmark-video.py` |

[Сборка и проверки](.agents/skills/jitsi-checks/SKILL.md) · [Диагностика звонков](.agents/skills/jitsi-diagnostics/SKILL.md) · [Установка и использование](README.md)

Все сообщения коммитов пиши на английском в формате Conventional Commits, например `docs: simplify the README`.
