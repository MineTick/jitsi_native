use anyhow::{ensure, Context, Result};
use percent_encoding::percent_decode_str;
use reqwest::Client;
use std::{collections::HashMap, time::Duration};
use url::Url;

pub struct Instance {
    pub room: String,
    pub muc: String,
    pub domain: String,
    pub services_domain: String,
    pub focus: String,
    pub token: String,
    pub origin: String,
    pub websocket: Url,
    pub bosh: Url,
    pub files: Option<FileService>,
}

pub struct FileService {
    pub api: Url,
    pub limit: usize,
}

// Read Debian and Docker templates without evaluating remote JavaScript
fn settings(js: &str, base: &Url) -> HashMap<String, String> {
    let lexer =
        regex::Regex::new(r#"(?s)//[^\n]*|/\*.*?\*/|'(?:\\.|[^'\\])*'|"(?:\\.|[^"\\])*"|\w+|\S"#)
            .unwrap();
    let tokens: Vec<_> = lexer
        .find_iter(js)
        .map(|t| t.as_str())
        .filter(|s| !s.starts_with("//") && !s.starts_with("/*"))
        .collect();
    let mut values = HashMap::new();
    let subdir = base.path().trim_start_matches('/');
    let tenant = subdir
        .trim_end_matches('/')
        .replace(['/', '.'], "_")
        .to_lowercase();
    let subdomain = if tenant.is_empty() {
        tenant
    } else {
        format!("{tenant}.")
    };
    let mut in_files = false;
    for (i, part) in tokens.windows(3).enumerate() {
        let key = part[0].trim_matches(['\'', '"']);
        if key == "fileSharing" && matches!(part[1], ":" | "=") && part[2] == "{" {
            in_files = true;
        } else if part[0] == "}" {
            in_files = false;
        }
        let file_option = in_files || (i >= 2 && tokens[i - 2..i] == ["fileSharing", "."]);
        if file_option && matches!(part[1], ":" | "=") {
            if key == "enabled" {
                values.insert("fileSharing.enabled".into(), part[2].to_owned());
                continue;
            }
            if key == "maxFileSize" {
                let mut last = i + 2;
                let mut limit = part[2].parse::<usize>().ok();
                if part[2] == "-" && tokens.get(last + 1) == Some(&"1") {
                    limit = Some(usize::MAX);
                }
                while tokens.get(last + 1) == Some(&"*") {
                    last += 2;
                    limit = limit.and_then(|n| n.checked_mul(tokens.get(last)?.parse().ok()?));
                }
                if let Some(size) = limit {
                    values.insert("fileSharing.maxFileSize".into(), size.to_string());
                }
                continue;
            }
        }
        if !matches!(part[1], ":" | "=")
            || !(file_option && key == "apiUrl"
                || matches!(
                    key,
                    "domain"
                        | "anonymousdomain"
                        | "authdomain"
                        | "focus"
                        | "muc"
                        | "websocket"
                        | "bosh"
                        | "subdir"
                        | "subdomain"
                ))
        {
            continue;
        }
        let mut value = String::new();
        let mut j = i + 2;
        while let Some(&v) = tokens.get(j) {
            if v.len() >= 2 && v.starts_with(['\'', '"']) {
                let literal = &v[1..v.len() - 1];
                if literal.contains("<!--") {
                    break;
                }
                value.push_str(&literal.replace(r"\/", "/"));
            } else if matches!(v, "location" | "window" | "document") {
                if v != "location" {
                    if tokens.get(j + 1) != Some(&".") {
                        break;
                    }
                    j += 2;
                }
                let Some(["location", ".", property]) = tokens.get(j..j + 3) else {
                    break;
                };
                match *property {
                    "hostname" => value.push_str(base.host_str().unwrap_or_default()),
                    "host" => {
                        value.push_str(&base[url::Position::BeforeHost..url::Position::AfterPort])
                    }
                    "origin" => value.push_str(&base.origin().ascii_serialization()),
                    "protocol" => {
                        value.push_str(base.scheme());
                        value.push(':');
                    }
                    _ => break,
                }
                j += 2;
            } else if matches!(v, "subdir" | "subdomain") && key != v {
                value.push_str(
                    values
                        .get(v)
                        .map(String::as_str)
                        .unwrap_or(if v == "subdir" { subdir } else { &subdomain }),
                );
            } else {
                break;
            }
            if tokens.get(j + 1) != Some(&"+") {
                if key == "subdomain" && !value.is_empty() {
                    value = format!(
                        "{}.",
                        value.trim_end_matches('.').replace('.', "_").to_lowercase()
                    );
                }
                values.insert(key.to_owned(), value);
                break;
            }
            j += 2;
        }
    }
    values
}

pub async fn read_body(response: reqwest::Response) -> Result<String> {
    Ok(String::from_utf8(read_bytes(response, 2_097_152).await?)?)
}

pub async fn read_bytes(response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    read_bytes_with_progress(response, limit, |_| {}).await
}

pub async fn read_bytes_with_progress(
    mut response: reqwest::Response,
    limit: usize,
    mut progress: impl FnMut(usize),
) -> Result<Vec<u8>> {
    ensure!(
        response.status() == reqwest::StatusCode::OK,
        "HTTP {}",
        response.status()
    );
    let length = response.content_length().unwrap_or(0);
    ensure!(length <= limit as u64, "Слишком большой ответ сервера");
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length as usize)?;
    while let Some(chunk) = response.chunk().await.map_err(|e| e.without_url())? {
        ensure!(
            chunk.len() <= limit - bytes.len(),
            "Слишком большой ответ сервера"
        );
        bytes.extend_from_slice(&chunk);
        progress(bytes.len());
    }
    Ok(bytes)
}

pub(crate) fn parse_url(link: &str) -> Result<Url> {
    let url = if link.contains("://") {
        Url::parse(link)?
    } else {
        Url::parse(&format!("https://{link}"))?
    };
    ensure!(
        matches!(url.scheme(), "https" | "http")
            && url.username().is_empty()
            && url.password().is_none(),
        "Нужна ссылка HTTP или HTTPS без логина и пароля"
    );
    Ok(url)
}

pub fn room_link(address: &str, name: &str) -> Result<String> {
    let mut url = parse_url(address.trim())?;
    if !name.is_empty() {
        let name = name.trim();
        ensure!(
            !matches!(name, "" | "." | "..")
                && !name.contains(['?', '#', '%'])
                && url.query().is_none()
                && url.fragment().is_none(),
            "Проверьте сервер и имя комнаты"
        );
        url.path_segments_mut().unwrap().pop_if_empty().push(name);
    }
    url.set_fragment(None);
    url.set_query(None);
    let (mut base, room, _) = parse_link(url.as_str())?;
    base.path_segments_mut().unwrap().pop_if_empty().push(&room);
    Ok(base.to_string())
}

pub fn invitation(link: &str, code: &str) -> Result<String> {
    let mut url = room_link(link, "")?;
    if code.len() == 10 && code.bytes().all(|c| c.is_ascii_hexdigit()) {
        url.push_str("#jn-meeting=");
        url.push_str(code);
    }
    Ok(url)
}

fn parse_link(link: &str) -> Result<(Url, String, String)> {
    let mut url = parse_url(link)?;
    let token = url
        .query_pairs()
        .find(|(k, _)| k == "jwt")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default();
    ensure!(
        token.is_empty() || url.scheme() == "https",
        "Для JWT нужен HTTPS"
    );
    let last = url
        .path()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    let room = percent_decode_str(last).decode_utf8()?.to_lowercase();
    ensure!(
        !room.is_empty()
            && room.len() <= 512
            && !room.contains(['@', '/', '\\', ':', '<', '>', '&', '"', '\''])
            && !room.chars().any(|c| c.is_control() || c.is_whitespace()),
        "Проверьте имя комнаты в ссылке"
    );
    url.set_fragment(None);
    url.set_query(None);
    url.path_segments_mut()
        .unwrap()
        .pop_if_empty()
        .pop()
        .push("");
    Ok((url, room, token))
}

// A stalled connection should not block a second attempt or discard a late success.
pub async fn retry_slow<T, F: std::future::Future<Output = Result<T>>>(
    request: impl Fn() -> F,
) -> Result<T> {
    let first = request();
    tokio::pin!(first);
    if let Ok(result) = tokio::time::timeout(Duration::from_millis(800), &mut first).await {
        return result;
    }
    let second = request();
    tokio::pin!(second);
    tokio::select! {
        result = &mut first => if result.is_ok() { result } else { second.await },
        result = &mut second => if result.is_ok() { result } else { first.await },
    }
}

impl Instance {
    pub async fn discover(http: &Client, link: &str, account: bool) -> Result<Self> {
        let (base, room, token) = parse_link(link.trim())?;
        ensure!(
            !account || (base.scheme() == "https" && token.is_empty()),
            "Для входа по XMPP нужна ссылка HTTPS без JWT"
        );
        let mut config = base.join("config.js")?;
        config.query_pairs_mut().append_pair("room", &room);
        let download = || async {
            let response = http
                .get(config.clone())
                .timeout(Duration::from_secs(9))
                .send()
                .await
                .map_err(|e| e.without_url())?;
            read_body(response).await
        };
        let js = retry_slow(download)
            .await
            .context("Не удалось загрузить config.js")?;
        Self::from_config(base, room, token, account, &js)
    }

    pub fn from_config(
        base: Url,
        room: String,
        token: String,
        account: bool,
        js: &str,
    ) -> Result<Self> {
        let values = settings(js, &base);
        let host = values
            .get("domain")
            .context("В config.js нет hosts.domain")?;
        let domain = values
            .get(if account {
                "authdomain"
            } else {
                "anonymousdomain"
            })
            .filter(|s| !s.is_empty() && token.is_empty())
            .unwrap_or(host)
            .clone();
        let focus = values
            .get("focus")
            .cloned()
            .unwrap_or_else(|| format!("focus.{host}"));
        let muc = values
            .get("muc")
            .cloned()
            .unwrap_or_else(|| format!("conference.{host}"));
        for name in [host, &domain, &focus, &muc] {
            ensure!(
                !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_alphanumeric() || ".-_".contains(c)),
                "Некорректный адрес XMPP в config.js"
            );
        }
        let endpoint = |key: &str, default: &str| -> Result<Url> {
            let mut url = base.join(values.get(key).map(String::as_str).unwrap_or(default))?;
            ensure!(
                matches!(url.scheme(), "https" | "http" | "wss" | "ws")
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.host_str() == base.host_str(),
                "Недопустимый адрес {key} в config.js"
            );
            let secure = base.scheme() == "https" || matches!(url.scheme(), "https" | "wss");
            let scheme = match (key, secure) {
                ("websocket", true) => "wss",
                ("websocket", false) => "ws",
                (_, true) => "https",
                (_, false) => "http",
            };
            url.set_scheme(scheme)
                .map_err(|_| anyhow::anyhow!("Неверная схема {key}"))?;
            url.query_pairs_mut().append_pair("room", &room);
            if !token.is_empty() {
                url.query_pairs_mut().append_pair("token", &token);
            }
            Ok(url)
        };
        let files = values
            .get("apiUrl")
            .filter(|value| {
                !value.is_empty()
                    && base.scheme() == "https"
                    && values
                        .get("fileSharing.enabled")
                        .is_some_and(|v| v == "true")
            })
            .and_then(|value| base.join(value).ok())
            .filter(|url| {
                url.scheme() == "https"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
            })
            .map(|api| FileService {
                api,
                limit: values
                    .get("fileSharing.maxFileSize")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(50 * 1024 * 1024)
                    .min(128 * 1024 * 1024),
            });
        Ok(Self {
            files,
            websocket: endpoint("websocket", "xmpp-websocket")?,
            bosh: endpoint("bosh", "http-bind")?,
            origin: base.origin().ascii_serialization(),
            room,
            muc,
            domain,
            services_domain: host.clone(),
            focus,
            token,
        })
    }

    pub fn jid(&self) -> String {
        format!("{}@{}", self.room, self.muc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn slow_success_survives_a_failed_retry() -> Result<()> {
        let attempts = std::cell::Cell::new(0);
        retry_slow(|| async {
            attempts.set(attempts.get() + 1);
            ensure!(attempts.get() == 1, "retry failed");
            tokio::time::sleep(Duration::from_secs(1)).await;
            Ok(())
        })
        .await?;
        assert_eq!(attempts.get(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn stalled_config_is_retried_without_extra_query_parameters() -> Result<()> {
        use tokio::{
            io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let link = format!("http://{}/Demo?private=secret", listener.local_addr()?);
        let http = Client::builder().no_proxy().build()?;
        let serve = async {
            let (_stalled, _) = listener.accept().await?;
            let (mut second, _) = listener.accept().await?;
            let mut lines = BufReader::new(&mut second).lines();
            assert_eq!(
                lines.next_line().await?.as_deref(),
                Some("GET /config.js?room=demo HTTP/1.1")
            );
            while lines.next_line().await?.is_some_and(|s| !s.is_empty()) {}
            second
                .write_all(
                    b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nhosts:{domain:'meet.test'}",
                )
                .await?;
            Ok::<_, anyhow::Error>(())
        };
        let (server, ()) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::try_join!(Instance::discover(&http, &link, false), serve)
        })
        .await??;
        assert_eq!(server.jid(), "demo@conference.meet.test");
        Ok(())
    }

    #[tokio::test]
    async fn download_preserves_bytes_and_rejects_partial_responses() -> Result<()> {
        use tokio_tungstenite::tungstenite::http::Response;
        let payload = vec![0, 255, 0, 1];
        let response = |status| {
            Response::builder()
                .status(status)
                .body(payload.clone())
                .unwrap()
                .into()
        };
        let mut received = Vec::new();
        let mut report = |size| received.push(size);
        assert_eq!(
            read_bytes_with_progress(response(200), 4, &mut report).await?,
            payload
        );
        assert!(read_bytes_with_progress(response(200), 3, &mut report)
            .await
            .is_err());
        assert_eq!(received, [4]);
        assert!(read_bytes(response(206), 4).await.is_err());
        Ok(())
    }

    #[test]
    fn file_service_is_opt_in_and_scoped() -> Result<()> {
        let config = |extra: &str| {
            Instance::from_config(
                "https://meet.test/".parse()?,
                "demo".into(),
                String::new(),
                false,
                &format!("hosts:{{domain:'meet.test'}}, {extra}"),
            )
        };
        let service = config("fileSharing:{enabled:true, apiUrl:'/api', maxFileSize:8 * 1024}, other:{apiUrl:'https://other.test'}")?.files.unwrap();
        assert_eq!(service.api.as_str(), "https://meet.test/api");
        assert_eq!(service.limit, 8192);
        assert!(
            config("fileSharing:{enabled:false, apiUrl:'/api'}, other:{enabled:true}")?
                .files
                .is_none()
        );
        assert!(
            config("fileSharing:{enabled:true, apiUrl:'http://other.test'}")?
                .files
                .is_none()
        );
        assert!(config(
            "config.fileSharing.enabled=true; config.fileSharing.apiUrl=location.origin+'/files';"
        )?
        .files
        .is_some());
        Ok(())
    }
    #[test]
    fn stored_links_are_safe_to_share() -> Result<()> {
        let link = "https://meet.example/demo?jwt=private#password=secret";
        let active = invitation(link, "0123abcdef")?;
        assert_eq!(active, "https://meet.example/demo#jn-meeting=0123abcdef");
        assert_eq!(room_link(&active, "")?, "https://meet.example/demo");
        assert_eq!(invitation(link, "1234#token")?, "https://meet.example/demo");
        let (base, room, jwt) = parse_link(&active)?;
        assert!(base.fragment().is_none() && jwt.is_empty() && room == "demo");
        let created = room_link("meet.example:8443/Acme/", "Мир")?;
        assert_eq!(parse_link(&created)?.1, "мир");
        assert_eq!(
            created,
            room_link("meet.example:8443/Acme/Мир/?jwt=secret#pwd=123", "")?
        );
        assert_eq!(
            room_link("https://meet.example/test/?password=a", "")?,
            "https://meet.example/test"
        );
        for bad in ["..", "bad/name", "two words", "a?jwt=private"] {
            assert!(room_link("meet.example/sub", bad).is_err());
        }
        assert!(room_link("https://user:pass@meet.example/room", "").is_err());
        assert!(room_link("meet.example", "").is_err());
        Ok(())
    }
    #[test]
    fn tenant_and_jwt() {
        let (url, room, token) =
            parse_link("example.org:8443/Acme/%D0%9C%D0%B8%D1%80/?jwt=a.b.c#x").unwrap();
        let cfg = Instance::from_config(
            url,
            room,
            token,
            false,
            r#"
          // domain: 'bad',
          hosts: {domain:'meet.jitsi', anonymousdomain:'guest.meet.jitsi', muc: 'conference.' + subdomain + 'meet.jitsi'},
          /* focus: "bad" */ websocket: 'wss://example.org:8443/' + subdir + 'socket'
        "#,
        )
        .unwrap();
        assert_eq!(cfg.jid(), "мир@conference.acme.meet.jitsi");
        assert_eq!(cfg.domain, "meet.jitsi");
        assert_eq!(cfg.websocket.path(), "/Acme/socket");
        assert_eq!(cfg.bosh.path(), "/Acme/http-bind");
        assert_eq!(cfg.websocket.query_pairs().last().unwrap().1, "a.b.c");
    }
    #[test]
    fn location_and_external_endpoints() -> Result<()> {
        let (url, room, token) = parse_link("meet.example:8443/test?jwt=private")?;
        let cfg=Instance::from_config(url.clone(),room.clone(),token.clone(),false,
            "hosts:{domain:window.location.hostname}, websocket:'wss://' + location.host + '/ws', bosh:document.location.origin + '/bind'")?;
        assert_eq!(cfg.domain, "meet.example");
        assert_eq!(
            cfg.websocket.as_str(),
            "wss://meet.example:8443/ws?room=test&token=private"
        );
        assert_eq!(cfg.bosh.path(), "/bind");
        assert!(Instance::from_config(
            url,
            room,
            token,
            false,
            "hosts:{domain:'meet.example'},bosh:'https://other.example/bind'"
        )
        .is_err());
        Ok(())
    }

    #[test]
    fn docker_guest() {
        let (url, room, token) = parse_link("https://meet.example/test").unwrap();
        let cfg = Instance::from_config(
            url,
            room,
            token,
            false,
            "
        config.hosts.domain = 'meet.jitsi';
        config.hosts.anonymousdomain = 'guest.meet.jitsi';
        config.hosts.muc = 'muc.meet.jitsi'; config.bosh='/bosh';",
        )
        .unwrap();
        assert_eq!(cfg.domain, "guest.meet.jitsi");
        assert_eq!(cfg.focus, "focus.meet.jitsi");
        assert_eq!(cfg.bosh.as_str(), "https://meet.example/bosh?room=test");
        assert!(parse_link("https://example.com/").is_err());
        assert!(parse_link("https://example.com/x%2fy").is_err());
        assert!(parse_link("http://insecure/x?jwt=secret").is_err());
    }
}
