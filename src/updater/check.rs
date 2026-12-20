//! Release lookup and version comparison.
//!
//! The check runs in a background thread (the caller owns the threading) and
//! either returns `Ok(None)` (no newer release, or a release that should be
//! skipped) or `Ok(Some(release))`. Every failure — offline, rate limited,
//! GitHub down, malformed body — surfaces as an [`UpdateError`] so the caller
//! can decide to stay silent.

use semver::Version;

use super::{Asset, RawRelease, ReleaseInfo, USER_AGENT, UpdateConfig, UpdateError};

/// How long a single API request may take before it is abandoned, in seconds.
pub const REQUEST_TIMEOUT: u64 = 20;

/// The target triple used in release asset names for the current build.
pub fn target_triple() -> &'static str {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "x86_64-pc-windows-msvc"
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        "aarch64-pc-windows-msvc"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "x86_64-apple-darwin"
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "aarch64-apple-darwin"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "x86_64-unknown-linux-gnu"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "aarch64-unknown-linux-gnu"
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
    )))]
    {
        "unknown"
    }
}

/// The canonical asset name for this platform, e.g.
/// `zackssh-x86_64-pc-windows-msvc.exe`.
pub fn platform_asset_name() -> String {
    let suffix = if cfg!(target_os = "windows") { ".exe" } else { "" };
    format!("zackssh-{}{suffix}", target_triple())
}

/// Binary asset names to look for, in priority order.
///
/// The canonical per-platform name comes first; the legacy names used by older
/// ZackSSH releases are accepted so the updater also works for them.
pub fn binary_asset_candidates() -> Vec<String> {
    let mut names = vec![platform_asset_name()];
    if cfg!(target_os = "windows") {
        names.push("zack-app.exe".to_owned());
        names.push("zack.exe".to_owned());
    } else {
        names.push("zack-app".to_owned());
        names.push("zack".to_owned());
    }
    names
}

/// Parse a release tag into a [`Version`].
///
/// Accepts a leading `v`/`V`, ignores build metadata, and tolerates tags with
/// fewer than three numeric components (`v0.16` becomes `0.16.0`) so the older
/// ZackSSH tags still compare correctly.
pub fn parse_version(tag: &str) -> Result<Version, UpdateError> {
    let trimmed = tag.trim();
    let stripped =
        trimmed.strip_prefix('v').or_else(|| trimmed.strip_prefix('V')).unwrap_or(trimmed);
    // Build metadata (everything after `+`) is irrelevant for ordering.
    let stripped = stripped.split('+').next().unwrap_or(stripped);
    if let Ok(version) = Version::parse(stripped) {
        return Ok(version);
    }
    // Split off any pre-release / build suffix before padding the core.
    let (core, suffix) = match stripped.find(['-', '+']) {
        Some(index) => (&stripped[..index], &stripped[index..]),
        None => (stripped, ""),
    };
    let mut numbers: Vec<&str> = core.split('.').collect();
    if numbers.is_empty() || numbers.iter().any(|part| part.is_empty()) {
        return Err(UpdateError::Parse(format!("invalid version tag {tag:?}")));
    }
    while numbers.len() < 3 {
        numbers.push("0");
    }
    let padded = format!("{}{}", numbers.join("."), suffix);
    Version::parse(&padded)
        .map_err(|err| UpdateError::Parse(format!("invalid version tag {tag:?}: {err}")))
}

/// `true` when `latest` is strictly newer than `current` (pure semver).
pub fn is_newer(current: &Version, latest: &Version) -> bool {
    latest > current
}

/// Whether the release should be offered to the user.
///
/// Beyond [`is_newer`], pre-releases are only offered when the configuration
/// opted in, so stable users are not nagged about betas.
pub fn offers_update(config: &UpdateConfig, latest: &Version) -> bool {
    if !is_newer(&config.current_version, latest) {
        return false;
    }
    if !config.include_prereleases && !latest.pre.is_empty() {
        return false;
    }
    true
}

/// Whether the update popup should be shown for `release`.
///
/// Combines the version/pre-release policy with the "skip this version" choice:
/// a skipped version never appears again, but any *newer* release still does.
pub fn should_offer(
    config: &UpdateConfig,
    release: &ReleaseInfo,
    skipped: Option<&Version>,
) -> bool {
    if let Some(skipped) = skipped
        && skipped == &release.version
    {
        return false;
    }
    if release.prerelease && !config.include_prereleases {
        return false;
    }
    is_newer(&config.current_version, &release.version)
}

/// Parse a GitHub `releases/latest` response body.
pub fn parse_release(body: &str) -> Result<ReleaseInfo, UpdateError> {
    let raw: RawRelease = serde_json::from_str(body)
        .map_err(|err| UpdateError::Parse(format!("invalid release JSON: {err}")))?;
    if raw.tag_name.trim().is_empty() {
        return Err(UpdateError::Parse("release has no tag_name".to_owned()));
    }
    let version = parse_version(&raw.tag_name)?;
    let title =
        raw.name.filter(|name| !name.trim().is_empty()).unwrap_or_else(|| raw.tag_name.clone());
    let assets = raw
        .assets
        .into_iter()
        .filter(|asset| !asset.name.is_empty())
        .map(|asset| Asset { name: asset.name, url: asset.browser_download_url, size: asset.size })
        .collect();
    Ok(ReleaseInfo {
        version,
        tag: raw.tag_name,
        title,
        notes: raw.body.unwrap_or_default(),
        url: raw.html_url.unwrap_or_default(),
        prerelease: raw.prerelease,
        assets,
    })
}

/// Query the GitHub *latest release* endpoint and return the release when it is
/// newer than the running build.
pub fn fetch_latest(config: &UpdateConfig) -> Result<Option<ReleaseInfo>, UpdateError> {
    let response = minreq::get(config.api_url())
        .with_header("User-Agent", USER_AGENT)
        .with_header("Accept", "application/vnd.github+json")
        .with_timeout(REQUEST_TIMEOUT)
        .send()
        .map_err(|err| UpdateError::Network(err.to_string()))?;

    match response.status_code {
        // A repository with no releases yet is not an error.
        404 => Ok(None),
        403 | 429 => Err(UpdateError::RateLimited { status: response.status_code }),
        200 => {
            let body = response.as_str().map_err(|err| UpdateError::Network(err.to_string()))?;
            let release = parse_release(body)?;
            if should_offer(config, &release, None) { Ok(Some(release)) } else { Ok(None) }
        }
        status => Err(UpdateError::Http { status }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|err| panic!("bad test version {text}: {err}"))
    }

    #[test]
    fn parse_version_accepts_common_tag_shapes() {
        assert_eq!(parse_version("v0.17.0").unwrap(), version("0.17.0"));
        assert_eq!(parse_version("0.17.0").unwrap(), version("0.17.0"));
        assert_eq!(parse_version("V1.2.3").unwrap(), version("1.2.3"));
        // Two-component tags are padded with a zero patch.
        assert_eq!(parse_version("v0.16").unwrap(), version("0.16.0"));
        // Build metadata is dropped, pre-releases are preserved.
        assert_eq!(parse_version("v1.2.3+build.5").unwrap(), version("1.2.3"));
        assert_eq!(parse_version("v1.2.3-rc.1").unwrap(), version("1.2.3-rc.1"));
        assert!(parse_version("not-a-version").is_err());
        assert!(parse_version("").is_err());
    }

    #[test]
    fn version_comparison_edge_cases() {
        assert!(is_newer(&version("0.16.0"), &version("0.17.0")));
        assert!(!is_newer(&version("0.17.0"), &version("0.17.0")));
        assert!(!is_newer(&version("0.18.0"), &version("0.17.0")));
        // Pre-release ordering: 1.0.0-rc.1 < 1.0.0, and rc.1 < rc.2.
        assert!(is_newer(&version("1.0.0-rc.1"), &version("1.0.0")));
        assert!(is_newer(&version("1.0.0-rc.1"), &version("1.0.0-rc.2")));
        assert!(!is_newer(&version("1.0.0"), &version("1.0.0-rc.1")));
    }

    #[test]
    fn offers_update_respects_prerelease_policy() {
        let stable = UpdateConfig {
            current_version: version("0.16.0"),
            include_prereleases: false,
            ..UpdateConfig::new(version("0.16.0"))
        };
        assert!(offers_update(&stable, &version("0.17.0")));
        assert!(!offers_update(&stable, &version("0.17.0-beta.1")));
        assert!(!offers_update(&stable, &version("0.16.0")));

        let beta = UpdateConfig { include_prereleases: true, ..stable.clone() };
        assert!(offers_update(&beta, &version("0.17.0-beta.1")));
    }

    #[test]
    fn should_offer_honours_skipped_version() {
        let config = UpdateConfig::new(version("0.16.0"));
        let release = ReleaseInfo {
            version: version("0.17.0"),
            tag: "v0.17.0".into(),
            title: "t".into(),
            notes: String::new(),
            url: String::new(),
            prerelease: false,
            assets: Vec::new(),
        };
        // Offered normally...
        assert!(should_offer(&config, &release, None));
        // ...suppressed when the exact version was skipped...
        assert!(!should_offer(&config, &release, Some(&version("0.17.0"))));
        // ...but a *different* (older) skip does not suppress it.
        assert!(should_offer(&config, &release, Some(&version("0.16.0"))));

        // A newer release after a skipped one is offered again.
        let newer = ReleaseInfo { version: version("0.18.0"), ..release.clone() };
        assert!(should_offer(&config, &newer, Some(&version("0.17.0"))));

        // A GitHub-marked pre-release is suppressed unless opted in.
        let pre = ReleaseInfo { version: version("0.18.0"), prerelease: true, ..release };
        assert!(!should_offer(&config, &pre, None));
        let opted_in = UpdateConfig { include_prereleases: true, ..config };
        assert!(should_offer(&opted_in, &pre, None));
    }

    #[test]
    fn parse_release_reads_notes_and_assets() {
        let body = r##"{
            "tag_name": "v0.17.0",
            "name": "ZackSSH 0.17",
            "body": "What's new: faster",
            "html_url": "https://github.com/x/y/releases/tag/v0.17.0",
            "prerelease": false,
            "assets": [
                {"name": "zackssh-x86_64-pc-windows-msvc.exe", "browser_download_url": "https://example/a.exe", "size": 42},
                {"name": "zackssh-x86_64-pc-windows-msvc.exe.sig", "browser_download_url": "https://example/a.sig", "size": 128}
            ]
        }"##;
        let release = parse_release(body).unwrap();
        assert_eq!(release.version, version("0.17.0"));
        assert_eq!(release.title, "ZackSSH 0.17");
        assert!(release.notes.contains("faster"));
        assert_eq!(release.assets.len(), 2);
        let binary = release.asset_named("zackssh-x86_64-pc-windows-msvc.exe").unwrap();
        assert_eq!(binary.size, 42);
        let signature = release.signature_asset(binary).unwrap();
        assert_eq!(signature.url, "https://example/a.sig");
    }

    #[test]
    fn parse_release_rejects_garbage_and_rate_limit_body() {
        assert!(parse_release("not json").is_err());
        // A rate-limit body has no tag_name; it must not be treated as a release.
        let body = r#"{"message":"API rate limit exceeded","documentation_url":"x"}"#;
        assert!(parse_release(body).is_err());
    }

    #[test]
    fn select_binary_prefers_canonical_then_legacy() {
        let release = ReleaseInfo {
            version: version("0.17.0"),
            tag: "v0.17.0".into(),
            title: "t".into(),
            notes: String::new(),
            url: String::new(),
            prerelease: false,
            assets: vec![
                Asset { name: "zack-app.exe".into(), url: "u1".into(), size: 1 },
                Asset { name: "zack-app.exe.sig".into(), url: "u2".into(), size: 2 },
            ],
        };
        // Canonical name absent -> falls back to the legacy `zack-app.exe`.
        let chosen = release.select_binary(&binary_asset_candidates()).unwrap();
        assert_eq!(chosen.name, "zack-app.exe");
        // With no candidate match and no `.exe` asset, nothing is selected.
        let sig_only = ReleaseInfo {
            assets: vec![Asset { name: "thing.sig".into(), url: "u".into(), size: 1 }],
            ..release
        };
        assert!(sig_only.select_binary(&[]).is_none());
    }
}
