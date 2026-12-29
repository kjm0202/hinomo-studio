use super::*;
use reqwest::{header::LOCATION, Url};

fn allowed(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "objects.githubusercontent.com"
                    | "release-assets.githubusercontent.com"
            )
        )
}

async fn asset(client: &reqwest::Client, tag: &str, name: &str, max: u64) -> Result<Vec<u8>> {
    release(tag)?;
    require(
        matches!(name, MANIFEST | SIG)
            || name == format!("HinomoStudio-{tag}-windows-x64-portable.zip"),
    )?;
    let mut url = Url::parse(&format!(
        "https://github.com/{}/releases/download/{tag}/{name}",
        crate::updates::APP_REPO
    ))
    .map_err(|_| Security)?;
    for _ in 0..=4 {
        require(allowed(&url))?;
        let mut response = client.get(url.clone()).send().await.map_err(|_| Network)?;
        match response.status().as_u16() {
            301 | 302 | 303 | 307 | 308 => {
                let location = response
                    .headers()
                    .get(LOCATION)
                    .ok_or(Security)?
                    .to_str()
                    .map_err(|_| Security)?;
                require(!location.contains('@') && !location.contains('\\'))?;
                url = url.join(location).map_err(|_| Security)?;
            }
            200 => {
                require(response.content_length().is_none_or(|len| len <= max))?;
                let mut body = Vec::new();
                while let Some(chunk) = response.chunk().await.map_err(|_| Network)? {
                    require((body.len() + chunk.len()) as u64 <= max)?;
                    body.extend_from_slice(&chunk);
                }
                return Ok(body);
            }
            500..=599 | 429 => return Err(Network),
            _ => return Err(Security),
        }
    }
    Err(Security)
}

pub(super) async fn stage(tx: &mut Transaction, progress: &impl Fn(&str)) -> Result<()> {
    let client = reqwest::Client::builder()
        .user_agent("HinomoStudio")
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|_| Network)?;
    tx.transition(Phase::Downloading)?;
    progress("downloading");
    let bytes = asset(&client, &tx.tag, MANIFEST, 1 << 20).await?;
    let sig = asset(&client, &tx.tag, SIG, 64).await?;
    progress("verifying");
    let m = verify(&bytes, &sig, &tx.tag, &tx.highest, &keys())?;
    tx.highest = m.version.clone();
    tx.save()?;
    create(&tx.dir().join(MANIFEST), &bytes)?;
    create(&tx.dir().join(SIG), &sig)?;
    ownership(&tx.root, &tx.old, &m.files)?;
    progress("downloading");
    let archive = asset(&client, &tx.tag, &m.zip_filename, m.zip_size).await?;
    progress("verifying");
    require(archive.len() as u64 == m.zip_size && hash(&archive) == m.zip_sha256)?;
    tx.transition(Phase::Verified)?;
    extract(&archive, &m, &tx.dir().join("stage"))?;
    tx.transition(Phase::Staged)?;
    progress("preparing");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_every_release_redirect() {
        for url in [
            "http://github.com/a",
            "https://github.com.evil.com",
            "https://github.com:444",
            "https://a@github.com",
            "https://github.com@evil.com",
            "file:///x",
        ] {
            assert!(!allowed(&Url::parse(url).unwrap()));
        }
        assert!(allowed(
            &Url::parse("https://release-assets.githubusercontent.com/a").unwrap()
        ));
    }
}
