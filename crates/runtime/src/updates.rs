use crate::installer::{sources::state_file, stage_json, write_json_atomically, InstallerError};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

use crate::installer::sources::{DIFFU_REV, PRO_REV, SEED_REV};

struct Repo {
    name: &'static str,
    ids: &'static [&'static str],
    branch: &'static str,
    rev: &'static str,
}
const REPOS: &[Repo] = &[
    Repo {
        name: "treehog2/kukkiri",
        ids: &["mosaic-kukkiri-kiyo-v4", "mosaic-kukkiri-kiyo-ltx-v12"],
        branch: "main",
        rev: "8de1e03af4b005162c5c0f008a30e6b18962df8f",
    },
    Repo {
        name: "numz/ComfyUI-SeedVR2_VideoUpscaler",
        ids: &["upscale-seedvr2-3b", "upscale-seedvr2-7b"],
        branch: "HEAD",
        rev: SEED_REV,
    },
    Repo {
        name: "Zarxrax/ProPainterX",
        ids: &["watermark-propainterx"],
        branch: "HEAD",
        rev: PRO_REV,
    },
    Repo {
        name: "OpenImagingLab/FlashVSR_Plus",
        ids: &["upscale-flashvsr-plus"],
        branch: "main",
        rev: "b515ffc6dba57fdc9ad84c66cadd87d05f27590a",
    },
];
const MAC_REPOS: &[Repo] = &[
    Repo {
        name: "treehog2/kukkiri",
        ids: &["mosaic-kukkiri-kiyo-v4", "mosaic-kukkiri-kiyo-ltx-v12"],
        branch: "main",
        rev: "22c3928ffd0562c3400c0b6467c95f126c0d35a0",
    },
    Repo {
        name: "lixiaowen-xw/DiffuEraser",
        ids: &["watermark-diffueraser"],
        branch: "HEAD",
        rev: DIFFU_REV,
    },
];

fn platform_repos() -> &'static [Repo] {
    if cfg!(target_os = "macos") {
        MAC_REPOS
    } else {
        REPOS
    }
}

pub(crate) fn pinned(id: &str) -> Option<&'static str> {
    platform_repos()
        .iter()
        .chain(REPOS)
        .find(|repo| repo.ids.contains(&id))
        .map(|repo| repo.rev)
}

#[derive(Default)]
pub struct UpdatePrivacy(std::sync::Mutex<CancellationToken>);

impl UpdatePrivacy {
    pub fn set_private(&self, private: bool) {
        let mut token = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if private {
            token.cancel();
        } else if token.is_cancelled() {
            // Leaving private mode must never re-enable an earlier in-flight check.
            *token = CancellationToken::new();
        }
    }

    fn persist_automatic(
        &self,
        cancel: &CancellationToken,
        path: &Path,
        staging: tempfile::NamedTempFile,
    ) -> Result<(), InstallerError> {
        // Keep the final rename ordered with set_private, including a private-on/off cycle.
        let current = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if current.is_cancelled() || cancel.is_cancelled() {
            drop(current);
            return Ok(());
        }
        staging.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    pub fn is_private(&self) -> bool {
        self.token(false, false).is_cancelled()
    }
    pub(crate) fn authorize(
        &self,
        cancel: &CancellationToken,
        f: impl FnOnce() -> Result<(), crate::portable::Error>,
    ) -> Result<(), crate::portable::Error> {
        let token = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if cancel.is_cancelled() || token.is_cancelled() {
            return Err(crate::portable::Error::Private);
        }
        f()
    }
    pub(crate) fn token(&self, private: bool, manual: bool) -> CancellationToken {
        if manual {
            return CancellationToken::new();
        }
        let token = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .child_token();
        if private {
            token.cancel()
        }
        token
    }
}

static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const APP_REPO: &str = "Cayde-20/hinomo-studio";
const TTL: u64 = 86400;
const CACHE: &str = "update-cache.json";

fn enabled() -> bool {
    true
}
#[derive(Serialize, Deserialize)]
struct Cache {
    #[serde(default = "enabled")]
    auto_check_updates: bool,
    #[serde(default)]
    repos: BTreeMap<String, Entry>,
    #[serde(default)]
    dismissed: BTreeMap<String, String>,
    #[serde(default)]
    app: AppEntry,
    #[serde(default)]
    dismissed_app_tag: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct AppEntry {
    etag: Option<String>,
    checked_at_unix_secs: u64,
    latest_tag: String,
    summary: String,
    failed: bool,
}

#[derive(Serialize)]
pub struct AppUpdate {
    pub status: &'static str,
    pub current_version: String,
    pub latest_version: String,
    pub latest_tag: String,
    pub summary: String,
    pub release_url: String,
    pub auto_check_updates: bool,
}

pub(crate) fn parse_semver(tag: &str) -> Option<(u64, u64, u64)> {
    let mut parts = tag.strip_prefix('v').unwrap_or(tag).split('.');
    let mut number = || {
        let part = parts.next()?;
        if (part.len() > 1 && part.starts_with('0'))
            || !part.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        part.parse::<u64>().ok()
    };
    let version = (number()?, number()?, number()?);
    parts.next().is_none().then_some(version)
}

pub fn app_release_url(latest_tag: &str) -> Option<String> {
    parse_semver(latest_tag)?;
    Some(format!(
        "https://github.com/{APP_REPO}/releases/tag/{latest_tag}"
    ))
}

fn first_line(summary: &str) -> String {
    summary
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(240)
        .collect()
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Entry {
    etag: Option<String>,
    checked_at_unix_secs: u64,
    latest_rev: String,
    latest_label: String,
    release_url: String,
    summary: String,
    failed: bool,
}

#[derive(Serialize)]
pub struct Report {
    pub auto_check_updates: bool,
    pub engines: BTreeMap<String, Update>,
}
#[derive(Serialize)]
pub struct Update {
    status: &'static str,
    pinned_rev: &'static str,
    latest_rev: String,
    latest_label: String,
    summary: String,
    release_url: String,
}

fn valid_rev(rev: &str) -> bool {
    rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit())
}
fn changes(repo: &Repo, latest: &str) -> String {
    format!(
        "https://github.com/{}/compare/{}...{}",
        repo.name, repo.rev, latest
    )
}
fn offline() -> bool {
    std::env::var("HINOMO_OFFLINE").as_deref() == Ok("1")
}
impl Cache {
    fn load(data: &Path) -> Result<Self, InstallerError> {
        match fs::read(state_file(data, CACHE)?) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self {
                auto_check_updates: true,
                repos: BTreeMap::new(),
                dismissed: BTreeMap::new(),
                app: AppEntry::default(),
                dismissed_app_tag: None,
            }),
            Err(e) => Err(e.into()),
        }
    }
    fn destination(data: &Path) -> Result<std::path::PathBuf, InstallerError> {
        let file = state_file(data, CACHE)?;
        fs::create_dir_all(file.parent().unwrap())?;
        Ok(file)
    }
    fn save(&self, data: &Path) -> Result<(), InstallerError> {
        write_json_atomically(&Self::destination(data)?, self)
    }
    fn save_automatic(
        &self,
        data: &Path,
        privacy: &UpdatePrivacy,
        cancel: &CancellationToken,
        #[cfg(test)] before_persist: impl FnOnce(),
    ) -> Result<(), InstallerError> {
        let path = Self::destination(data)?;
        let staging = stage_json(&path, self)?;
        #[cfg(test)]
        before_persist();
        privacy.persist_automatic(cancel, &path, staging)
    }
    fn app_report(&self, current_version: &str, unavailable: bool) -> AppUpdate {
        let mut report = AppUpdate {
            status: "unavailable",
            current_version: current_version.into(),
            latest_version: String::new(),
            latest_tag: String::new(),
            summary: String::new(),
            release_url: String::new(),
            auto_check_updates: self.auto_check_updates,
        };
        if unavailable || self.app.failed {
            return report;
        }
        let (Some(current), Some(latest)) = (
            parse_semver(current_version),
            parse_semver(&self.app.latest_tag),
        ) else {
            return report;
        };
        report.latest_tag = self.app.latest_tag.clone();
        report.latest_version = report
            .latest_tag
            .strip_prefix('v')
            .unwrap_or(&report.latest_tag)
            .to_owned();
        report.release_url = app_release_url(&report.latest_tag).unwrap_or_default();
        report.summary = first_line(&self.app.summary);
        report.status = if latest <= current {
            "up_to_date"
        } else if self.dismissed_app_tag.as_ref() == Some(&report.latest_tag) {
            "dismissed"
        } else {
            "update_available"
        };
        report
    }

    fn report(&self, offline: bool) -> Report {
        let mut engines = BTreeMap::new();
        for repo in platform_repos() {
            let empty = Entry::default();
            let entry = self.repos.get(repo.name).unwrap_or(&empty);
            for &id in repo.ids {
                let status = if offline || entry.failed || !valid_rev(&entry.latest_rev) {
                    "unavailable"
                } else if entry.latest_rev == repo.rev {
                    "up_to_date"
                } else if self.dismissed.get(id) == Some(&entry.latest_rev) {
                    "dismissed"
                } else {
                    "update_available_unverified"
                };
                engines.insert(
                    id.into(),
                    Update {
                        status,
                        pinned_rev: repo.rev,
                        latest_rev: entry.latest_rev.clone(),
                        latest_label: entry.latest_label.clone(),
                        summary: entry.summary.clone(),
                        release_url: changes(repo, &entry.latest_rev),
                    },
                );
            }
        }
        Report {
            auto_check_updates: self.auto_check_updates,
            engines,
        }
    }
    async fn refresh(
        &mut self,
        provider: &impl Provider,
        now: u64,
        cancel: &CancellationToken,
        manual: bool,
        offline: bool,
    ) -> bool {
        if offline || cancel.is_cancelled() || (!manual && !self.auto_check_updates) {
            return false;
        }
        let mut changed = false;
        for repo in platform_repos() {
            let entry = self.repos.entry(repo.name.into()).or_default();
            if !manual
                && entry.checked_at_unix_secs > 0
                && now
                    .checked_sub(entry.checked_at_unix_secs)
                    .is_some_and(|age| age < TTL)
            {
                continue;
            }
            changed = true;
            let etag = entry
                .etag
                .as_deref()
                .filter(|_| valid_rev(&entry.latest_rev));
            let result = tokio::select! {
                biased;
                _=cancel.cancelled()=>return false,
                response=provider.latest(repo,etag,cancel)=>response,
            };
            if cancel.is_cancelled() {
                return false;
            }
            match result {
                Ok(Some((rev, summary, tag))) if valid_rev(&rev) => {
                    entry.etag = tag;
                    entry.latest_label = rev[..10].to_owned();
                    entry.release_url = changes(repo, &rev);
                    entry.latest_rev = rev;
                    entry.summary = first_line(&summary);
                    entry.failed = false;
                }
                Ok(None) if etag.is_some() => entry.failed = false,
                _ => entry.failed = true,
            }
            entry.checked_at_unix_secs = now;
        }
        changed
    }
}

type Response = Result<Option<(String, String, Option<String>)>, ()>;
#[async_trait::async_trait]
trait Provider: Sync {
    async fn latest(&self, repo: &Repo, etag: Option<&str>, cancel: &CancellationToken)
        -> Response;
}
struct Github;

fn parse_release(value: &serde_json::Value, etag: Option<String>) -> Response {
    if value["draft"].as_bool() == Some(true) || value["prerelease"].as_bool() == Some(true) {
        return Err(());
    }
    let tag = value["tag_name"].as_str().ok_or(())?;
    parse_semver(tag).ok_or(())?;
    let summary = value["name"]
        .as_str()
        .filter(|name| !name.is_empty())
        .unwrap_or(tag);
    Ok(Some((tag.to_owned(), first_line(summary), etag)))
}

impl Github {
    async fn fetch(
        path: &str,
        etag: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<Option<(serde_json::Value, Option<String>)>, ()> {
        use reqwest::header::{ETAG, IF_NONE_MATCH};
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(8))
            .user_agent("HinomoStudio")
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| ())?;
        let mut request = client.get(format!("https://api.github.com/repos/{path}"));
        if let Some(value) = etag {
            request = request.header(IF_NONE_MATCH, value)
        }
        if cancel.is_cancelled() {
            return Err(());
        }
        let mut response = request.send().await.map_err(|_| ())?;
        match response.status().as_u16() {
            304 => return Ok(None),
            200 => {}
            _ => return Err(()),
        }
        let tag = response
            .headers()
            .get(ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
            if body.len() + chunk.len() > 8 * 1024 * 1024 {
                return Err(());
            }
            body.extend_from_slice(&chunk);
        }
        let value: serde_json::Value = serde_json::from_slice(&body).map_err(|_| ())?;
        Ok(Some((value, tag)))
    }

    async fn latest_release(&self, etag: Option<&str>, cancel: &CancellationToken) -> Response {
        match Self::fetch(&format!("{APP_REPO}/releases/latest"), etag, cancel).await? {
            Some((value, tag)) => parse_release(&value, tag),
            None => Ok(None),
        }
    }
}

#[async_trait::async_trait]
impl Provider for Github {
    async fn latest(
        &self,
        repo: &Repo,
        etag: Option<&str>,
        cancel: &CancellationToken,
    ) -> Response {
        let path = format!("{}/commits/{}", repo.name, repo.branch);
        let Some((value, tag)) = Self::fetch(&path, etag, cancel).await? else {
            return Ok(None);
        };
        Ok(Some((
            value["sha"].as_str().ok_or(())?.into(),
            value["commit"]["message"].as_str().ok_or(())?.into(),
            tag,
        )))
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub async fn check_app(
    data: &Path,
    current_version: &str,
    privacy: &UpdatePrivacy,
    private_mode: bool,
    force_manual: bool,
) -> Result<AppUpdate, InstallerError> {
    check_app_with(
        data,
        current_version,
        privacy,
        private_mode,
        force_manual,
        offline(),
        async |etag, cancel| Github.latest_release(etag.as_deref(), &cancel).await,
    )
    .await
}

async fn check_app_with(
    data: &Path,
    current_version: &str,
    privacy: &UpdatePrivacy,
    private_mode: bool,
    force_manual: bool,
    offline: bool,
    fetch: impl AsyncFnOnce(Option<String>, CancellationToken) -> Response,
) -> Result<AppUpdate, InstallerError> {
    let persist = privacy.token(private_mode, false);
    let cancel = if force_manual {
        CancellationToken::new()
    } else {
        persist.clone()
    };
    let _guard = LOCK.lock().await;
    let mut cache = Cache::load(data)?;
    if offline || cancel.is_cancelled() {
        return Ok(cache.app_report(current_version, true));
    }
    let now = now_secs();
    let entry = &mut cache.app;
    if !force_manual
        && (!cache.auto_check_updates
            || (entry.checked_at_unix_secs > 0
                && now
                    .checked_sub(entry.checked_at_unix_secs)
                    .is_some_and(|age| age < TTL)))
    {
        return Ok(cache.app_report(current_version, false));
    }
    let etag = entry
        .etag
        .clone()
        .filter(|_| parse_semver(&entry.latest_tag).is_some());
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Ok(cache.app_report(current_version, true)),
        response = fetch(etag.clone(), cancel.clone()) => response,
    };
    match result {
        Ok(Some((tag, summary, etag))) => {
            entry.latest_tag = tag;
            entry.summary = summary;
            entry.etag = etag;
            entry.failed = false;
        }
        Ok(None) if etag.is_some() => entry.failed = false,
        _ => entry.failed = true,
    }
    entry.checked_at_unix_secs = now;
    if !persist.is_cancelled() {
        cache.save_automatic(
            data,
            privacy,
            &persist,
            #[cfg(test)]
            || {},
        )?;
    }
    Ok(cache.app_report(current_version, cancel.is_cancelled()))
}

pub async fn dismiss_app(
    data: &Path,
    current_version: &str,
    latest_tag: &str,
    privacy: &UpdatePrivacy,
) -> Result<AppUpdate, InstallerError> {
    let cancel = privacy.token(false, false);
    let _guard = LOCK.lock().await;
    let mut cache = Cache::load(data)?;
    let report = cache.app_report(current_version, false);
    if report.status != "update_available" || report.latest_tag != latest_tag {
        return Err(
            io::Error::new(io::ErrorKind::InvalidInput, "invalid or stale release tag").into(),
        );
    }
    if cancel.is_cancelled() {
        return Ok(cache.app_report(current_version, true));
    }
    cache.dismissed_app_tag = Some(report.latest_tag);
    cache.save_automatic(
        data,
        privacy,
        &cancel,
        #[cfg(test)]
        || {},
    )?;
    Ok(cache.app_report(current_version, offline() || cancel.is_cancelled()))
}

pub async fn check(
    data: &Path,
    privacy: &UpdatePrivacy,
    private: bool,
    manual: bool,
) -> Result<Report, InstallerError> {
    let cancel = privacy.token(private, manual);
    let _guard = LOCK.lock().await;
    let mut cache = Cache::load(data)?;
    let now = now_secs();
    if cache
        .refresh(&Github, now, &cancel, manual, offline())
        .await
        && !cancel.is_cancelled()
    {
        if manual {
            cache.save(data)?;
        } else {
            cache.save_automatic(
                data,
                privacy,
                &cancel,
                #[cfg(test)]
                || {},
            )?;
        }
    }
    Ok(cache.report(offline() || cancel.is_cancelled()))
}

pub async fn set_auto(data: &Path, enabled: bool) -> Result<Report, InstallerError> {
    let _guard = LOCK.lock().await;
    let mut cache = Cache::load(data)?;
    cache.auto_check_updates = enabled;
    cache.save(data)?;
    Ok(cache.report(offline()))
}

pub async fn dismiss(data: &Path, id: &str, rev: &str) -> Result<Report, InstallerError> {
    let _guard = LOCK.lock().await;
    let mut cache = Cache::load(data)?;
    let report = cache.report(false);
    if !report
        .engines
        .get(id)
        .is_some_and(|u| u.status == "update_available_unverified" && u.latest_rev == rev)
    {
        return Err(InstallerError::UnknownEngine(id.into()));
    }
    cache.dismissed.insert(id.into(), rev.into());
    cache.save(data)?;
    Ok(cache.report(offline()))
}

pub fn change_url(id: &str, rev: &str) -> Option<String> {
    platform_repos()
        .iter()
        .find(|r| r.ids.contains(&id) && valid_rev(rev))
        .map(|r| changes(r, rev))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[test]
    fn mac_revision_matches_both_frozen_installation_files() {
        for id in MAC_REPOS[0].ids {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../engines")
                .join(id)
                .join("macos-arm64");
            let manifest = fs::read_to_string(root.join("pyproject.toml")).unwrap();
            let lock = fs::read_to_string(root.join("uv.lock")).unwrap();
            for text in [&manifest, &lock] {
                assert!(text.contains(MAC_REPOS[0].rev));
                assert!(!text.contains("cu130"));
            }
            // Upstream lists an optional nvidia-ml-py GUI extra in its metadata.
            // Check the resolved packages that uv actually installs for the CLI.
            let resolved: toml::Value = toml::from_str(&lock).unwrap();
            let packages = resolved["package"].as_array().unwrap();
            assert!(packages
                .iter()
                .all(|package| !package["name"].as_str().unwrap().starts_with("nvidia-")));
        }
    }

    struct Mock {
        calls: AtomicUsize,
        fail: bool,
    }
    #[async_trait::async_trait]
    impl Provider for Mock {
        async fn latest(&self, repo: &Repo, etag: Option<&str>, _: &CancellationToken) -> Response {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                return Err(());
            }
            if let Some(tag) = etag {
                assert_eq!(tag, "test");
                return Ok(None);
            }
            let rev = if repo.rev == PRO_REV {
                repo.rev.into()
            } else {
                "a".repeat(40)
            };
            Ok(Some((rev, "message\nbody".into(), Some("test".into()))))
        }
    }
    #[test]
    fn app_semver_order_and_safe_release_urls() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cache = Cache::load(tmp.path()).unwrap();
        cache.app.latest_tag = "v1.10.0".into();
        for (current, status) in [
            ("1.2.2", "update_available"),
            ("v1.10.0", "up_to_date"),
            ("1.10.1", "up_to_date"),
            ("1.2.2-alpha", "unavailable"),
        ] {
            assert_eq!(cache.app_report(current, false).status, status);
        }
        for tag in ["v1.2.3", "1.10.0", "0.0.0"] {
            assert_eq!(
                app_release_url(tag).unwrap(),
                format!("https://github.com/Cayde-20/hinomo-studio/releases/tag/{tag}")
            );
        }
        for tag in [
            "",
            "v01.02.003",
            "01.2.3",
            "1.02.3",
            "1.2.003",
            "vv1.2.3",
            "v1.2",
            "v1.2.3.4",
            "v1.2.3-alpha",
            "1.2.3-rc.1",
            "v1.2.3+build",
            "https://example.org/v1.2.3",
            "../v1.2.3",
            "v1.2.3/..",
            "v1.2.3?x",
            "v1.2.3#x",
            "--help",
            "v+1.2.3",
            " 1.2.3",
            "v1.2.3
",
            "1..3",
            "１.2.3",
            "18446744073709551616.0.0",
        ] {
            assert!(app_release_url(tag).is_none(), "{tag}");
            assert!(parse_release(&serde_json::json!({"tag_name": tag}), None).is_err());
        }
    }

    #[test]
    fn app_release_filters_and_summary() {
        let mut value = serde_json::json!({"tag_name":"1.2.3","html_url":"https://example.org/"});
        let (tag, summary, _) = parse_release(&value, None).unwrap().unwrap();
        assert_eq!(tag, "1.2.3");
        assert_eq!(summary, "1.2.3");
        value["tag_name"] = "1.10.0".into();
        let mut cache = Cache::load(tempfile::tempdir().unwrap().path()).unwrap();
        cache.app.latest_tag = parse_release(&value, None).unwrap().unwrap().0;
        let report = cache.app_report("1.2.2", false);
        assert_eq!(report.status, "update_available");
        assert_eq!(report.latest_tag, "1.10.0");
        assert_eq!(report.latest_version, "1.10.0");
        assert_eq!(
            report.release_url,
            "https://github.com/Cayde-20/hinomo-studio/releases/tag/1.10.0"
        );
        value["name"] = format!(
            "{}
body",
            "한".repeat(241)
        )
        .into();
        assert_eq!(
            parse_release(&value, None).unwrap().unwrap().1,
            "한".repeat(240)
        );
        for field in ["draft", "prerelease"] {
            value[field] = true.into();
            assert!(parse_release(&value, None).is_err());
            value[field] = false.into();
        }
    }

    #[tokio::test]
    async fn app_ttl_etag_offline_and_dismissal() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let privacy = UpdatePrivacy::default();
        let check = |manual, offline, response: Response, expected_etag: Option<&'static str>| {
            check_app_with(
                data,
                "1.2.2",
                &privacy,
                false,
                manual,
                offline,
                async move |etag: Option<String>, _| {
                    assert_eq!(etag.as_deref(), expected_etag);
                    response
                },
            )
        };
        let fresh = check(
            false,
            false,
            Ok(Some((
                "v1.2.3".into(),
                "release".into(),
                Some("test".into()),
            ))),
            None,
        )
        .await
        .unwrap();
        assert_eq!(fresh.status, "update_available");
        assert_eq!(fresh.latest_version, "1.2.3");
        assert_eq!(
            check(false, false, Err(()), None).await.unwrap().status,
            "update_available"
        );
        assert_eq!(
            check(true, true, Err(()), None).await.unwrap().status,
            "unavailable"
        );
        let mut cache = Cache::load(data).unwrap();
        cache.app.checked_at_unix_secs = now_secs() - TTL;
        cache.save(data).unwrap();
        let reused = check(false, false, Ok(None), Some("test")).await.unwrap();
        assert_eq!(reused.summary, "release");
        assert!(dismiss_app(data, "1.2.2", "v1.2.4", &privacy)
            .await
            .is_err());
        dismiss_app(data, "1.2.2", "v1.2.3", &privacy)
            .await
            .unwrap();
        assert_eq!(
            check(false, false, Err(()), None).await.unwrap().status,
            "dismissed"
        );
        set_auto(data, false).await.unwrap();
        let disabled = check(false, false, Err(()), None).await.unwrap();
        assert!(!disabled.auto_check_updates);
        assert_eq!(disabled.status, "dismissed");
        let next = check(
            true,
            false,
            Ok(Some(("v1.2.4".into(), String::new(), None))),
            Some("test"),
        )
        .await
        .unwrap();
        assert_eq!(next.status, "update_available");
    }

    #[tokio::test]
    async fn app_private_checks_never_persist() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let file = state_file(data, CACHE).unwrap();
        let privacy = UpdatePrivacy::default();
        for (private, manual) in [(true, false), (false, false), (true, true), (false, true)] {
            let report = check_app_with(
                data,
                "1.2.2",
                &privacy,
                private,
                manual,
                false,
                async |_, _| {
                    assert!(!private || manual);
                    privacy.set_private(true);
                    privacy.set_private(false);
                    Ok(Some(("v1.2.3".into(), String::new(), None)))
                },
            )
            .await
            .unwrap();
            assert_eq!(
                report.status,
                if manual {
                    "update_available"
                } else {
                    "unavailable"
                }
            );
            assert!(!file.exists());
        }
        set_auto(data, false).await.unwrap();
        let original = fs::read(&file).unwrap();
        privacy.set_private(true);
        let report = check_app_with(data, "1.2.2", &privacy, false, true, false, async |_, _| {
            Ok(Some(("v1.2.3".into(), String::new(), None)))
        })
        .await
        .unwrap();
        assert_eq!(report.status, "update_available");
        assert_eq!(fs::read(file).unwrap(), original);
    }

    #[test]
    fn app_cache_reads_legacy_engine_state() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let file = Cache::destination(data).unwrap();
        fs::write(file, r#"{"auto_check_updates":false,"repos":{"repo":{"latest_rev":"old"}},"dismissed":{"engine":"old"}}"#).unwrap();
        let cache = Cache::load(data).unwrap();
        assert!(!cache.auto_check_updates);
        assert_eq!(cache.repos["repo"].latest_rev, "old");
        assert_eq!(cache.dismissed["engine"], "old");
        assert!(cache.dismissed_app_tag.is_none());
        assert_eq!(cache.app_report("1.2.2", false).status, "unavailable");
    }

    #[tokio::test]
    async fn app_pending_dismiss_cannot_persist_across_private_transition() {
        for reopen in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let data = tmp.path();
            let privacy = UpdatePrivacy::default();
            let guard = LOCK.lock().await;
            let mut cache = Cache::load(data).unwrap();
            cache.app.latest_tag = "v1.2.3".into();
            cache.save(data).unwrap();
            let path = state_file(data, CACHE).unwrap();
            let original = fs::read(&path).unwrap();
            let pending = dismiss_app(data, "1.2.2", "v1.2.3", &privacy);
            tokio::pin!(pending);
            tokio::select! {
                biased;
                _ = &mut pending => panic!("dismiss completed while the lock was held"),
                _ = std::future::ready(()) => {}
            }
            privacy.set_private(true);
            if reopen {
                privacy.set_private(false);
            }
            drop(guard);
            assert_eq!(pending.await.unwrap().status, "unavailable");
            assert_eq!(fs::read(&path).unwrap(), original);
            assert!(Cache::load(data).unwrap().dismissed_app_tag.is_none());
        }
    }

    #[test]
    fn private_transition_after_sync_prevents_cache_persist() {
        for reopen in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let data = tmp.path();
            let file = state_file(data, CACHE).unwrap();
            let privacy = UpdatePrivacy::default();
            let auto = privacy.token(false, false);
            let cache = Cache::load(data).unwrap();
            cache
                .save_automatic(data, &privacy, &auto, || {
                    let dir = file.parent().unwrap();
                    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
                    assert!(!file.exists());
                    std::thread::scope(|scope| {
                        scope.spawn(|| privacy.set_private(true)).join().unwrap();
                    });
                    assert!(!file.exists());
                    if reopen {
                        privacy.set_private(false);
                    }
                })
                .unwrap();
            assert!(!file.exists());
            assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 0);
            cache.save(data).unwrap();
            let original = fs::read(&file).unwrap();
            let mut changed = Cache::load(data).unwrap();
            changed.auto_check_updates = false;
            changed
                .save_automatic(data, &privacy, &auto, || {})
                .unwrap();
            assert_eq!(fs::read(&file).unwrap(), original);
            privacy.set_private(false);
            changed
                .save_automatic(data, &privacy, &privacy.token(false, false), || {})
                .unwrap();
            assert!(!Cache::load(data).unwrap().auto_check_updates);
        }
    }

    #[tokio::test]
    async fn private_transition_cancels_before_second_repository() {
        #[derive(Default)]
        struct SwitchOnFirst {
            privacy: UpdatePrivacy,
            calls: AtomicUsize,
        }
        #[async_trait::async_trait]
        impl Provider for SwitchOnFirst {
            async fn latest(
                &self,
                repo: &Repo,
                _: Option<&str>,
                _: &CancellationToken,
            ) -> Response {
                if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    self.privacy.set_private(true);
                }
                Ok(Some((repo.rev.to_owned(), "test".into(), None)))
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let mut cache = Cache::load(tmp.path()).unwrap();
        let provider = SwitchOnFirst::default();
        let auto = provider.privacy.token(false, false);
        assert!(!cache.refresh(&provider, 1, &auto, false, false).await);
        assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
        assert!(cache
            .repos
            .values()
            .all(|entry| entry.checked_at_unix_secs == 0));
        assert!(provider.privacy.token(false, false).is_cancelled());
        let manual = provider.privacy.token(true, true);
        assert!(cache.refresh(&provider, 2, &manual, true, false).await);
        assert_eq!(
            provider.calls.load(Ordering::SeqCst),
            1 + platform_repos().len()
        );
        provider.privacy.set_private(false);
        assert!(auto.is_cancelled());
        assert!(!provider.privacy.token(false, false).is_cancelled());
    }

    #[tokio::test]
    async fn privacy_ttl_etag_dismiss_and_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let mut cache = Cache::load(data).unwrap();
        let mut mock = Mock {
            calls: AtomicUsize::new(0),
            fail: false,
        };
        let privacy = UpdatePrivacy::default();
        let auto = privacy.token(false, false);
        let manual = privacy.token(true, true);
        assert!(cache.auto_check_updates);
        assert!(
            !cache
                .refresh(&mock, 1, &privacy.token(true, false), false, false)
                .await
        );
        assert!(!cache.refresh(&mock, 1, &manual, true, true).await);
        assert_eq!(mock.calls.load(Ordering::SeqCst), 0);
        assert!(cache.refresh(&mock, 1, &manual, true, false).await);
        assert_eq!(mock.calls.load(Ordering::SeqCst), platform_repos().len());
        assert_eq!(
            cache.report(false).engines.len(),
            if cfg!(target_os = "macos") { 3 } else { 6 }
        );
        assert!(!cache.refresh(&mock, TTL, &auto, false, false).await);
        assert!(cache.refresh(&mock, TTL + 1, &auto, false, false).await);
        assert_eq!(
            mock.calls.load(Ordering::SeqCst),
            2 * platform_repos().len()
        );
        let id = if cfg!(target_os = "macos") {
            "mosaic-kukkiri-kiyo-v4"
        } else {
            "upscale-seedvr2-3b"
        };
        assert_eq!(cache.report(false).engines[id].summary, "message");
        #[cfg(not(target_os = "macos"))]
        assert_eq!(
            cache.report(false).engines["watermark-propainterx"].status,
            "up_to_date"
        );
        assert!(cache
            .report(true)
            .engines
            .values()
            .all(|u| u.status == "unavailable"));
        cache.save(data).unwrap();
        dismiss(data, id, &"a".repeat(40)).await.unwrap();
        set_auto(data, false).await.unwrap();
        cache = Cache::load(data).unwrap();
        assert_eq!(cache.report(false).engines[id].status, "dismissed");
        #[cfg(not(target_os = "macos"))]
        assert_eq!(
            cache.report(false).engines["upscale-seedvr2-7b"].status,
            "update_available_unverified"
        );
        assert!(!cache.refresh(&mock, TTL * 4, &auto, false, false).await);
        mock.fail = true;
        assert!(cache.refresh(&mock, TTL * 4, &manual, true, false).await);
        assert!(cache
            .report(false)
            .engines
            .values()
            .all(|u| u.status == "unavailable"));
        assert!(change_url(id, "../../other").is_none());
    }
}
