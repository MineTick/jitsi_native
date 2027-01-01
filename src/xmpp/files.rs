use super::{emit, escape, ffi, json, send, Client, Duration, Node, Room, Stage, DISCO_INFO};
use crate::config::{read_body, read_bytes};
use anyhow::{ensure, Context, Result};
use cxx_qt_lib::QImage;
use serde_json::Value;
use std::{io::Read, path::PathBuf, time::SystemTime};
use tokio::{sync::oneshot, task::JoinSet, time::timeout};
use url::Url;

const JITSI: &str = "http://jitsi.org/jitmeet";
const CREDENTIALS: &str = "urn:xmpp:extdisco:2";

#[derive(Default)]
pub(super) struct Sharing {
    pub component: String,
    meeting: String,
    token: Option<(String, oneshot::Sender<String>)>,
    pub jobs: JoinSet<Result<Finished>>,
}

pub(super) enum Finished {
    Upload(Value),
    Preview(String, String),
    Saved,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}

fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name.len() <= 255
        && !name.contains(['/', '\\'])
        && !name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

impl Room<'_> {
    pub(super) fn file_meeting(&mut self, id: &str) {
        if self.server.files.is_some() && valid_id(id) {
            self.files.meeting = id.into();
            if !self.files.component.is_empty() {
                emit(self.window, "files-ready", "");
            }
        }
    }

    pub(super) fn file_iq(&mut self, n: Node, id: &str, typ: &str) -> bool {
        if id == "file-service" {
            if typ == "result" {
                if let Some(host) = n
                    .descendants()
                    .find(|c| {
                        c.has_tag_name((DISCO_INFO, "identity"))
                            && c.attribute("type") == Some("file-sharing")
                    })
                    .and_then(|c| c.attribute("name"))
                    .filter(|host| {
                        !host.is_empty()
                            && host
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                    })
                {
                    self.files.component = host.into();
                    if !self.files.meeting.is_empty() {
                        emit(self.window, "files-ready", "");
                    }
                }
            }
            return true;
        }
        if self.files.token.as_ref().is_some_and(|(key, _)| id == key) {
            let (_, sender) = self.files.token.take().unwrap();
            if typ == "result" {
                if let Some(token) = n
                    .children()
                    .find(|c| c.has_tag_name((CREDENTIALS, "credentials")))
                    .and_then(|c| {
                        c.children()
                            .find(|s| s.has_tag_name((CREDENTIALS, "service")))
                    })
                    .and_then(|s| s.attribute("password"))
                    .filter(|s| !s.is_empty())
                {
                    let _ = sender.send(token.to_string());
                }
            }
            return true;
        }
        false
    }

    pub(super) fn file_event(&self, n: Node) {
        if !matches!(self.stage, Stage::Joining | Stage::Room) {
            return;
        }
        if n.attribute("type") == Some("error") {
            emit(self.window, "warning", "Сервер отклонил публикацию файла");
            return;
        }
        let Some(data) = n
            .children()
            .find(|c| c.has_tag_name((JITSI, "json-message")))
            .and_then(|c| c.text())
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
        else {
            return;
        };
        if data["type"] != "file-sharing" {
            return;
        }
        match data["event"].as_str() {
            Some("add") => self.show_file(&data["file"], false),
            Some("list") => {
                if let Some(items) = data["files"].as_object() {
                    let mut files: Vec<_> = items.values().collect();
                    files.sort_by_key(|file| file["timestamp"].as_u64());
                    for file in files.iter().skip(files.len().saturating_sub(500)) {
                        self.show_file(file, true);
                    }
                }
            }
            Some("remove") => {
                if let Some(id) = data["fileId"].as_str().filter(|s| valid_id(s)) {
                    emit(self.window, "file-removed", id);
                }
            }
            _ => {}
        }
    }

    fn show_file(&self, file: &Value, history: bool) {
        let (Some(id), Some(name), Some(size), Some(actor)) = (
            file["fileId"].as_str(),
            file["fileName"].as_str(),
            file["fileSize"].as_u64(),
            file["authorParticipantId"].as_str(),
        ) else {
            return;
        };
        if !valid_id(id) || !valid_name(name) {
            return;
        }
        emit(
            self.window,
            "message",
            json!({
                "fileId": id, "text": name, "fileSize": size, "actor": actor,
                "name": file["authorParticipantName"].as_str().unwrap_or(actor),
                "mine": actor == self.endpoint, "history": history
            })
            .to_string(),
        );
    }

    pub(super) fn transfer_file(
        &mut self,
        http: &Client,
        id: String,
        location: String,
        image: Option<QImage>,
    ) -> Result<()> {
        let service = self
            .server
            .files
            .as_ref()
            .context("Обмен файлами недоступен")?;
        ensure!(
            self.stage == Stage::Room
                && !self.files.component.is_empty()
                && !self.files.meeting.is_empty(),
            "Сервис файлов ещё не готов"
        );
        ensure!(self.files.jobs.is_empty(), "Дождитесь окончания передачи");
        let mut endpoint = service.api.clone();
        endpoint
            .path_segments_mut()
            .unwrap()
            .pop_if_empty()
            .extend(["sessions", &self.files.meeting, "files"]);
        let path = if image.is_some() {
            ensure!(
                id.is_empty() && location.is_empty(),
                "Некорректное вложение"
            );
            Some(PathBuf::from(format!(
                "Screenshot-{:08x}.png",
                fastrand::u32(..)
            )))
        } else if location.is_empty() {
            None
        } else {
            Some(
                Url::parse(&location)?
                    .to_file_path()
                    .ok()
                    .context("Выберите локальный файл")?,
            )
        };
        let upload = if id.is_empty() {
            let path = path.as_ref().context("Выберите файл")?;
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| valid_name(s))
                .context("Недопустимое имя файла")?;
            Some(json!({
                "fileId": crate::ui::ffi::random_room().to_string(), "fileName": name,
                "fileType": path.extension().and_then(|s|s.to_str()).unwrap_or_default().to_lowercase(),
                "authorParticipantId": self.endpoint, "authorParticipantName": self.join.name,
                "authorParticipantJid": self.jid, "conferenceFullName": self.server.jid(),
                "timestamp": SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?.as_millis()
            }))
        } else {
            ensure!(valid_id(&id), "Недопустимый идентификатор файла");
            endpoint.path_segments_mut().unwrap().push(&id);
            None
        };
        let key = format!("file-token-{:x}", fastrand::u64(..));
        send(&self.tx, format!("<iq xmlns='jabber:client' type='get' to='{}' id='{key}'><credentials xmlns='{CREDENTIALS}'><service host='file-sharing' type='short-lived-token'/></credentials></iq>", self.server.services_domain))?;
        let (sender, token) = oneshot::channel();
        self.files.token = Some((key, sender));
        let http = http.clone();
        let limit = service.limit;
        emit(self.window, "file-busy", "true");
        self.files.jobs.spawn(async move {
            let token = timeout(Duration::from_secs(12), token)
                .await
                .context("Сервис файлов не ответил")?
                .context("Нет доступа к файлам встречи")?;
            if let Some(metadata) = upload {
                let (metadata, content_type, body) = tokio::task::spawn_blocking(move || {
                    multipart(path.unwrap(), image, metadata, limit)
                })
                .await??;
                let response = http
                    .post(endpoint)
                    .bearer_auth(token)
                    .header("Content-Type", content_type)
                    .body(body)
                    .timeout(Duration::from_secs(180))
                    .send()
                    .await
                    .context("Не удалось отправить файл")?;
                ensure!(
                    response.status().is_success(),
                    "Загрузка отклонена · HTTP {}",
                    response.status()
                );
                return Ok(Finished::Upload(metadata));
            }
            let response = http
                .get(endpoint)
                .bearer_auth(token)
                .timeout(Duration::from_secs(15))
                .send()
                .await
                .context("Не удалось запросить файл")?;
            let info: Value = serde_json::from_str(&read_body(response).await?)?;
            let url = info["presignedUrl"]
                .as_str()
                .and_then(|s| Url::parse(s).ok())
                .filter(|url| {
                    url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
                })
                .context("Сервис не выдал ссылку на файл")?;
            let response = http
                .get(url)
                .header("Accept-Encoding", "identity")
                .timeout(Duration::from_secs(180))
                .send()
                .await
                .context("Не удалось скачать файл")?;
            let data = read_bytes(response, limit).await?;
            tokio::task::spawn_blocking(move || {
                if let Some(path) = path {
                    ensure!(
                        ffi::save_download(path.to_str().context("Некорректный путь")?, &data),
                        "Не удалось сохранить файл"
                    );
                    Ok(Finished::Saved)
                } else {
                    let image = ffi::preview_image(&data);
                    ensure!(
                        !image.is_empty(),
                        "Предпросмотр недоступен. Скачайте файл для просмотра."
                    );
                    Ok(Finished::Preview(id, image))
                }
            })
            .await?
        });
        Ok(())
    }

    pub(super) fn finish_transfer(&mut self, result: Result<Finished>) {
        self.files.token = None;
        emit(self.window, "file-busy", "false");
        match result {
            Ok(Finished::Upload(file)) => {
                let message = format!("<message xmlns='jabber:client' to='{}'><file-sharing xmlns='{JITSI}' type='add'>{}</file-sharing></message>",
                    self.files.component, escape(&file.to_string()));
                if send(&self.tx, message).is_ok() {
                    self.show_file(&file, false);
                } else {
                    emit(self.window, "warning", "Не удалось опубликовать файл");
                }
            }
            Ok(Finished::Preview(id, image)) => {
                emit(self.window, "preview", json!([id, image]).to_string())
            }
            Ok(Finished::Saved) => emit(self.window, "notice", "Файл сохранён"),
            Err(error) => emit(self.window, "warning", error.to_string()),
        }
    }
}

fn multipart(
    path: PathBuf,
    image: Option<QImage>,
    metadata: Value,
    limit: usize,
) -> Result<(Value, String, Vec<u8>)> {
    if let Some(image) = image {
        let png = crate::ui::ffi::screenshot_png(&image, false);
        ensure!(!png.is_empty(), "Не удалось подготовить изображение");
        return pack_file(png.as_slice(), png.as_slice().len() as u64, metadata, limit);
    }
    let file = std::fs::File::open(path).context("Не удалось открыть файл")?;
    let info = file.metadata()?;
    ensure!(info.is_file(), "Выберите обычный файл");
    pack_file(file, info.len(), metadata, limit)
}

fn pack_file(
    reader: impl Read,
    len: u64,
    mut metadata: Value,
    limit: usize,
) -> Result<(Value, String, Vec<u8>)> {
    ensure!(len <= limit as u64, "Файл превышает лимит в {} байт", limit);
    metadata["fileSize"] = json!(len);
    let boundary = format!("JitsiNative{:032x}", fastrand::u128(..));
    let name = metadata["fileName"].as_str().unwrap().replace('"', "%22");
    let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"metadata\"\r\n\r\n{metadata}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").into_bytes();
    let end = format!("\r\n--{boundary}--\r\n");
    body.try_reserve_exact(len as usize + end.len())?;
    let n = reader.take(len + 1).read_to_end(&mut body)?;
    ensure!(n as u64 == len, "Размер файла изменился");
    body.extend_from_slice(end.as_bytes());
    Ok((
        metadata,
        format!("multipart/form-data; boundary={boundary}"),
        body,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

    #[test]
    fn pasted_image_uses_full_size_and_limit() -> Result<()> {
        let image = QImage::from_data(&STANDARD.decode(PNG)?, Some("PNG"))
            .unwrap()
            .scaled_to_width(640, cxx_qt_lib::TransformationMode::FastTransformation);
        let preview = crate::ui::ffi::screenshot_png(&image, true);
        assert_eq!(
            QImage::from_data(preview.as_slice(), Some("PNG"))
                .unwrap()
                .width(),
            512
        );
        let file = json!({"fileName":"Screenshot.png"});
        assert!(multipart(PathBuf::new(), Some(image.clone()), file.clone(), 10).is_err());
        let (meta, _, data) = multipart(PathBuf::new(), Some(image), file, 128 * 1024)?;
        let start = data
            .windows(4)
            .position(|bytes| bytes == b"\x89PNG")
            .unwrap();
        let png = &data[start..start + meta["fileSize"].as_u64().unwrap() as usize];
        assert_eq!(QImage::from_data(png, Some("PNG")).unwrap().width(), 640);
        Ok(())
    }

    #[test]
    fn file_bytes_and_preview() -> Result<()> {
        let png = STANDARD.decode(PNG)?;
        assert!(ffi::preview_image(&png).starts_with("iVBOR"));
        assert!(ffi::preview_image(b"not an image").is_empty());
        let path = std::env::temp_dir().join(format!("jitsi-test-{:x}.png", fastrand::u128(..)));
        assert!(ffi::save_download(path.to_str().unwrap(), &png));
        let file = json!({"fileName":"пример.png"});
        assert!(multipart(path.clone(), None, file.clone(), 10).is_err());
        let (meta, ty, data) = multipart(path.clone(), None, file, 256)?;
        std::fs::remove_file(path)?;
        assert_eq!(meta["fileSize"], png.len());
        assert!(ty.starts_with("multipart/form-data; boundary="));
        assert!(data.windows(png.len()).any(|bytes| bytes == png));
        assert!(String::from_utf8_lossy(&data).contains("filename=\"пример.png\""));
        Ok(())
    }
}
