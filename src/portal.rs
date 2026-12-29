use anyhow::{ensure, Context, Result};
use futures_util::StreamExt;
use std::{collections::HashMap, os::fd::AsRawFd};
use zbus::{
    proxy::SignalStream, Connection, OwnedFd, OwnedObjectPath, OwnedVariant, Proxy, Variant,
};

const DEST: &str = "org.freedesktop.portal.Desktop";
type Properties = HashMap<String, OwnedVariant>;

pub struct Screen {
    fd: OwnedFd,
    node: u32,
    serial: u64,
    portal: Proxy<'static>,
    session: Proxy<'static>,
    closed: SignalStream<'static>,
}

impl Screen {
    pub fn target(&self) -> (i32, u32, u64) {
        (self.fd.as_raw_fd(), self.node, self.serial)
    }

    // A new PipeWire client needs its own socket for the same portal grant
    pub async fn reopen(mut self) -> Result<Option<Self>> {
        self.fd = tokio::select! {
            biased;
            _ = self.closed.next() => return Ok(None),
            fd = remote(&self.portal, &self.session) => fd?,
        };
        Ok(Some(self))
    }

    pub async fn closed(&mut self) {
        self.closed.next().await;
    }
    pub async fn close(self) -> Option<()> {
        self.session.call_noreply("Close", &()).await.ok()
    }
}

async fn remote(portal: &Proxy<'_>, session: &Proxy<'_>) -> Result<OwnedFd> {
    Ok(portal
        .call(
            "OpenPipeWireRemote",
            &(session.path(), HashMap::<&str, Variant<'_>>::new()),
        )
        .await?)
}

async fn request(
    portal: &Proxy<'_>,
    method: &str,
    session: Option<&OwnedObjectPath>,
    mut options: HashMap<&str, Variant<'_>>,
) -> Result<Option<Properties>> {
    let conn = portal.connection();
    let sender = conn
        .unique_name()
        .context("Нет адреса D-Bus")?
        .as_str()
        .trim_start_matches(':')
        .replace('.', "_");
    let token = format!("jitsi_{:x}", fastrand::u64(..));
    let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let proxy = Proxy::new(conn, DEST, path.as_str(), "org.freedesktop.portal.Request").await?;
    let mut replies = proxy.receive_signal("Response").await?;
    options.insert("handle_token", Variant::from(token));
    let handle: OwnedObjectPath = match session {
        None => portal.call(method, &options).await?,
        Some(path) if method == "SelectSources" => portal.call(method, &(path, options)).await?,
        Some(path) => portal.call(method, &(path, "", options)).await?,
    };
    ensure!(
        handle.as_str() == path,
        "Неожиданный идентификатор запроса портала"
    );
    let msg = replies.next().await.context("Портал отключён")?;
    let (code, values): (u32, Properties) = msg.body().deserialize()?;
    ensure!(code <= 1, "Портал отклонил запрос {method}");
    Ok((code == 0).then_some(values))
}

pub async fn open() -> Result<Option<Screen>> {
    let conn = Connection::session().await?;
    let portal = Proxy::new(
        &conn,
        DEST,
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.ScreenCast",
    )
    .await?;
    let token = format!("screen_{:x}", fastrand::u64(..));
    let options = HashMap::from([("session_handle_token", Variant::from(token))]);
    let Some(mut response) = request(&portal, "CreateSession", None, options).await? else {
        return Ok(None);
    };
    let handle = String::try_from(
        response
            .remove("session_handle")
            .context("Нет сеанса ScreenCast")?,
    )?;
    let path = OwnedObjectPath::try_from(handle)?;
    let session = Proxy::new(&conn, DEST, path.clone(), "org.freedesktop.portal.Session").await?;
    let mut closed = session.receive_signal("Closed").await?;
    let types = portal.get_property::<u32>("AvailableSourceTypes").await? & 3;
    ensure!(types != 0, "Нет доступных окон или мониторов");
    let mut options = HashMap::from([
        ("types", Variant::from(types)),
        ("multiple", Variant::from(false)),
    ]);
    if portal
        .get_property::<u32>("AvailableCursorModes")
        .await
        .unwrap_or_default()
        & 2
        != 0
    {
        options.insert("cursor_mode", Variant::from(2u32));
    }
    let streams = tokio::select! {
        result=async {
            if request(&portal,"SelectSources",Some(&path),options).await?.is_none(){return Ok(None);}
            request(&portal,"Start",Some(&path),HashMap::new()).await
        }=>result?,
        _=closed.next()=>return Ok(None),
    };
    let Some(response) = streams else {
        session.call_noreply("Close", &()).await?;
        return Ok(None);
    };
    let (node, serial) = stream_target(response)?;
    let fd = remote(&portal, &session).await?;
    Ok(Some(Screen {
        fd,
        node,
        serial,
        portal,
        session,
        closed,
    }))
}

fn stream_target(mut response: Properties) -> Result<(u32, u64)> {
    let streams = Vec::<(u32, Properties)>::try_from(
        response
            .remove("streams")
            .context("Нет списка потоков PipeWire")?,
    )?;
    let (node, mut meta) = streams.into_iter().next().context("Экран не выбран")?;
    let serial = meta
        .remove("pipewire-serial")
        .map(u64::try_from)
        .transpose()?
        .unwrap_or_default();
    Ok((node, serial))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screencast_response() -> Result<()> {
        for serial in [None, Some(1u64 << 36)] {
            let mut props = Properties::new();
            if let Some(value) = serial {
                props.insert("pipewire-serial".into(), value.into());
            }
            let fields = HashMap::from([("streams", Variant::from(vec![(42u32, props)]))]);
            let response = zbus::message::Message::signal(
                "/request",
                "org.freedesktop.portal.Request",
                "Response",
            )
            .build(&(0u32, fields))?;
            let (_, body): (u32, Properties) = response.body().deserialize()?;
            assert_eq!(stream_target(body)?, (42, serial.unwrap_or_default()));
        }
        assert!(stream_target(Properties::new()).is_err());
        Ok(())
    }
}
