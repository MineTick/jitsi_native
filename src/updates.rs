use crate::config::{read_bytes, read_bytes_with_progress};
use anyhow::{bail, ensure, Context, Result};
use aws_lc_rs::{digest, signature};
use base64::{engine::general_purpose::STANDARD, Engine};
use reqwest::Client;
use semver::Version;
use serde_json::{json, Value};
use std::time::Duration;

mod install;

const PUBLIC_KEY: &str = include_str!("../packaging/update-key.b64");
const CURRENT: &str = env!("JITSI_VERSION");
const LATEST: &str = "https://api.github.com/repos/MineTick/jitsi_native/releases/latest";
const DOWNLOAD: &str = "https://github.com/MineTick/jitsi_native/releases/download";
const ASSET: &str = if cfg!(target_os = "macos") {
    "Jitsi-Native-Monterey-x86_64.dmg"
} else {
    "Jitsi-Native-Linux-x86_64.tar.gz"
};

pub fn supported() -> bool {
    cfg!(target_arch = "x86_64") && !PUBLIC_KEY.trim().is_empty() && install::location().is_ok()
}

#[derive(Clone, Copy, PartialEq)]
pub enum Action {
    Check,
    Download,
    Install,
    Restart,
}

impl Action {
    pub fn installing(self) -> bool {
        matches!(self, Self::Install | Self::Restart)
    }
}

pub struct Update {
    version: Version,
    size: usize,
    sha512: String,
    package: Vec<u8>,
}

impl Update {
    pub fn description(&self) -> Value {
        json!({"version":self.version.to_string(), "size":self.size, "ready":!self.package.is_empty()})
    }

    fn from_manifest(version: Version, key: &[u8], manifest: &[u8], sig: &[u8]) -> Result<Self> {
        signature::UnparsedPublicKey::new(&signature::ML_DSA_65, key)
            .verify(manifest, sig)
            .map_err(|_| anyhow::anyhow!("Неверная подпись ML-DSA-65"))?;
        let data: Value = serde_json::from_slice(manifest)?;
        ensure!(
            data["product"] == "jitsi-native" && data["tag"] == format!("v{version}"),
            "Подпись относится к другому выпуску"
        );
        let file = &data["files"][ASSET];
        let size = file["bytes"].as_u64().unwrap_or_default();
        let hash = file["sha512"].as_str().unwrap_or_default();
        ensure!(
            (1..=192 * 1024 * 1024).contains(&size)
                && hash.len() == 128
                && hash.bytes().all(|c| c.is_ascii_hexdigit()),
            "Некорректное описание обновления"
        );
        Ok(Self {
            version,
            size: size as usize,
            sha512: hash.to_owned(),
            package: Vec::new(),
        })
    }

    fn verify(&self, bytes: &[u8]) -> Result<()> {
        ensure!(
            bytes.len() == self.size && sha512(bytes) == self.sha512,
            "Файл не совпадает с подписанным описанием"
        );
        Ok(())
    }
}

fn sha512(bytes: &[u8]) -> String {
    digest::digest(&digest::SHA512, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn stable_release(data: &Value, current: &Version) -> Result<Option<Version>> {
    // GitHub's flag decides eligibility even for tags ending in -dev.N.
    if data["draft"] != false || data["prerelease"] != false {
        return Ok(None);
    }
    let tag = data["tag_name"]
        .as_str()
        .and_then(|s| s.strip_prefix('v'))
        .context("Нет версии выпуска")?;
    let version = Version::parse(tag)?;
    Ok(version.cmp_precedence(current).is_gt().then_some(version))
}

async fn latest(client: &Client) -> Result<Option<Version>> {
    let response = client
        .get(LATEST)
        .header("Cache-Control", "no-cache")
        .send()
        .await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let data = read_bytes(response, 1024 * 1024).await?;
    stable_release(&serde_json::from_slice(&data)?, &CURRENT.parse()?)
}

async fn asset(
    client: &Client,
    version: &Version,
    name: &str,
    limit: usize,
    progress: impl FnMut(usize),
) -> Result<Vec<u8>> {
    let mut request = client.get(format!("{DOWNLOAD}/v{version}/{name}"));
    if name == ASSET {
        request = request.timeout(Duration::from_secs(300));
    }
    read_bytes_with_progress(
        request.send().await.map_err(|e| e.without_url())?,
        limit,
        progress,
    )
    .await
}

pub async fn run(
    action: Action,
    pending: Option<Update>,
    progress: impl Fn(usize),
) -> Result<Option<Update>> {
    ensure!(supported(), "Обновление этой установки недоступно");
    let client = Client::builder()
        .user_agent(concat!("Jitsi-Native/", env!("JITSI_VERSION")))
        .https_only(true)
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(15))
        .build()?;
    if action == Action::Check {
        let Some(version) = latest(&client).await? else {
            return Ok(None);
        };
        let (manifest, sig) = tokio::try_join!(
            asset(&client, &version, "update-v1.json", 16 * 1024, |_| {}),
            asset(&client, &version, "update-v1.sig", 4096, |_| {})
        )?;
        let key = STANDARD.decode(PUBLIC_KEY.trim())?;
        return Ok(Some(Update::from_manifest(version, &key, &manifest, &sig)?));
    }
    let mut update = pending.context("Сначала проверьте обновления")?;
    if latest(&client).await?.as_ref() != Some(&update.version) {
        bail!("Выпуск изменился или отозван. Проверьте обновления ещё раз");
    }
    if action == Action::Download {
        let mut last = 0;
        let package = asset(&client, &update.version, ASSET, update.size, |received| {
            let percent = received * 100 / update.size;
            if percent > last {
                last = percent;
                progress(received);
            }
        })
        .await?;
        update.verify(&package)?;
        update.package = package;
        return Ok(Some(update));
    }
    update.verify(&update.package)?;
    install::apply(
        &update.package,
        &update.version.to_string(),
        action == Action::Restart,
    )?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use signature::{KeyPair, PqdsaKeyPair, ML_DSA_65_SIGNING};

    #[test]
    fn only_explicitly_stable_newer_releases() {
        let current = Version::parse("0.3.2-dev.9").unwrap();
        let mut data = json!({"tag_name":"v0.3.2-dev.10","draft":false,"prerelease":false});
        assert_eq!(
            stable_release(&data, &current)
                .unwrap()
                .unwrap()
                .to_string(),
            "0.3.2-dev.10"
        );
        for field in ["draft", "prerelease"] {
            for flag in [json!(true), json!("false"), Value::Null] {
                data[field] = flag;
                assert_eq!(stable_release(&data, &current).unwrap(), None);
            }
            data[field] = json!(false);
        }
        for tag in ["v0.3.1", "v0.3.2-dev.9", "v0.3.2-dev.9+other"] {
            data["tag_name"] = json!(tag);
            assert_eq!(stable_release(&data, &current).unwrap(), None);
        }
        data["tag_name"] = json!("v0.3.3/../../other");
        assert!(stable_release(&data, &current).is_err());
    }

    #[test]
    fn binds_signature_to_release_platform_and_bytes() {
        let key = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).unwrap();
        let mut sig = vec![0; key.algorithm().signature_len()];
        let mut manifest = json!({"product":"jitsi-native", "tag":"v1.0.0",
            "files":{(ASSET): {"bytes":4, "sha512":sha512(b"test")}}});
        let signed = manifest.to_string();
        key.sign(signed.as_bytes(), &mut sig).unwrap();
        let verify = |version: &str, data: &str, sig: &[u8]| {
            Update::from_manifest(
                version.parse().unwrap(),
                key.public_key().as_ref(),
                data.as_bytes(),
                sig,
            )
        };
        let update = verify("1.0.0", &signed, &sig).unwrap();
        update.verify(b"test").unwrap();
        assert!(update.verify(b"Test").is_err());
        assert!(update.verify(b"tes").is_err());
        assert!(verify("1.1.0", &signed, &sig).is_err());
        assert!(verify("1.0.0", &signed, &sig[..100]).is_err());
        manifest["files"][ASSET]["bytes"] = json!(3);
        assert!(verify("1.0.0", &manifest.to_string(), &sig).is_err());
        for files in [
            json!({"other":{"bytes":4,"sha512":sha512(b"test")}}),
            json!({(ASSET):{"bytes":999999999,"sha512":sha512(b"test")}}),
        ] {
            manifest["files"] = files;
            let data = manifest.to_string();
            key.sign(data.as_bytes(), &mut sig).unwrap();
            assert!(verify("1.0.0", &data, &sig).is_err());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn openssl_release_script_interoperates_with_client() -> Result<()> {
        use std::{fs, process::Command};
        let work = tempfile::tempdir()?;
        let dir = work.path();
        let status = Command::new("bash")
            .arg("tests/test-updates.sh")
            .arg(dir)
            .status()?;
        ensure!(status.success(), "Signing test failed");
        let key =
            STANDARD.decode(fs::read_to_string(dir.join("packaging/update-key.b64"))?.trim())?;
        let manifest = fs::read(dir.join("update-v1.json"))?;
        let sig = fs::read(dir.join("update-v1.sig"))?;
        let update = Update::from_manifest("1.2.3-dev.42".parse()?, &key, &manifest, &sig)?;
        update.verify(b"linux")
    }
}
