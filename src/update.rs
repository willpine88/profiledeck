use semver::Version;
use serde::Deserialize;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const ASSET: &str = "ProfileDeck-windows-x64.exe";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
    size: u64,
}

#[derive(Debug)]
pub struct Update {
    pub version: Version,
    url: String,
    digest: String,
    size: u64,
}

const MAX_BYTES: u64 = 100 * 1024 * 1024;

fn select(release: Release, current: &Version) -> Option<Update> {
    if release.draft || release.prerelease {
        return None;
    }
    let tag = release.tag_name;
    let version = Version::parse(tag.strip_prefix('v').unwrap_or(&tag)).ok()?;
    if !version.pre.is_empty() || !version.cmp_precedence(current).is_gt() {
        return None;
    }
    let expected =
        format!("https://github.com/willpine88/profiledeck/releases/download/{tag}/{ASSET}");
    let asset = release.assets.into_iter().find(|asset| {
        asset.name == ASSET
            && asset.browser_download_url == expected
            && (1..=MAX_BYTES).contains(&asset.size)
    })?;
    let digest = asset.digest?.strip_prefix("sha256:")?.to_ascii_lowercase();
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(Update {
        version,
        url: expected,
        digest,
        size: asset.size,
    })
}

#[cfg(windows)]
mod windows_update {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{
        fs::{self, OpenOptions},
        io::{Read, Write},
        path::PathBuf,
        process::Command,
        time::Duration,
    };

    const LATEST: &str = "https://api.github.com/repos/willpine88/profiledeck/releases/latest";

    fn agent(timeout: Duration) -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .build()
            .into()
    }

    pub fn check() -> Result<Option<Update>, String> {
        let mut response = match agent(Duration::from_secs(15))
            .get(LATEST)
            .header("User-Agent", format!("ProfileDeck/{VERSION}"))
            .header("Accept", "application/vnd.github+json")
            .call()
        {
            Ok(response) => response,
            Err(ureq::Error::StatusCode(404)) => return Ok(None),
            Err(err) => return Err(err.to_string()),
        };
        let release = response
            .body_mut()
            .read_json()
            .map_err(|err| err.to_string())?;
        Ok(select(
            release,
            &Version::parse(VERSION).expect("Cargo version"),
        ))
    }

    pub fn download(update: Update) -> Result<PathBuf, String> {
        let exe = std::env::current_exe().map_err(|err| err.to_string())?;
        let staged = exe.with_extension(format!("{}.download", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)
            .map_err(|err| format!("Cannot stage the update next to ProfileDeck: {err}"))?;
        let result = (|| {
            let mut response = agent(Duration::from_secs(120))
                .get(&update.url)
                .header("User-Agent", format!("ProfileDeck/{VERSION}"))
                .call()
                .map_err(|err| err.to_string())?;
            let mut reader = response.body_mut().as_reader().take(update.size + 1);
            let mut hash = Sha256::new();
            let mut total = 0;
            let mut buffer = [0; 32 * 1024];
            loop {
                let count = reader.read(&mut buffer).map_err(|err| err.to_string())?;
                if count == 0 {
                    break;
                }
                total += count as u64;
                hash.update(&buffer[..count]);
                file.write_all(&buffer[..count])
                    .map_err(|err| err.to_string())?;
            }
            if total != update.size || format!("{:x}", hash.finalize()) != update.digest {
                return Err("Release file did not match GitHub’s size and SHA-256.".into());
            }
            file.sync_all().map_err(|err| err.to_string())
        })();
        drop(file);
        match result {
            Ok(()) => Ok(staged),
            Err(err) => {
                let _ = fs::remove_file(&staged);
                Err(err)
            }
        }
    }

    pub fn launch_replacement(staged: PathBuf) -> Result<(), String> {
        let result = (|| {
            let exe = std::env::current_exe()?;
            let backup = exe.with_extension("exe.old");
            fs::rename(&exe, &backup)?;
            if let Err(err) = fs::rename(&staged, &exe) {
                return restore(&backup, &exe, err);
            }
            if let Err(err) = Command::new(&exe).arg("--updated").spawn() {
                fs::remove_file(&exe)?;
                return restore(&backup, &exe, err);
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(staged);
        }
        result.map_err(|err| format!("Could not apply the update: {err}"))
    }

    fn restore(
        backup: &std::path::Path,
        exe: &std::path::Path,
        error: std::io::Error,
    ) -> std::io::Result<()> {
        fs::rename(backup, exe).map_err(|restore_err| {
            std::io::Error::other(format!(
                "{error}; rollback failed ({restore_err}); previous executable: {}",
                backup.display()
            ))
        })?;
        Err(error)
    }

    pub fn remove_backup() {
        if let Ok(exe) = std::env::current_exe() {
            let _ = fs::remove_file(exe.with_extension("exe.old"));
        }
    }
}

#[cfg(windows)]
pub use windows_update::{check, download, launch_replacement, remove_backup};

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, name: &str) -> Release {
        Release {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
            assets: vec![Asset {
                name: name.into(),
                browser_download_url: format!(
                    "https://github.com/willpine88/profiledeck/releases/download/{tag}/{name}"
                ),
                digest: Some(format!("sha256:{}", "a".repeat(64))),
                size: 123,
            }],
        }
    }

    #[test]
    fn compares_semver_precedence_not_strings_or_build_metadata() {
        let current = Version::parse("0.9.1").unwrap();
        assert_eq!(
            select(release("v0.10.0", ASSET), &current)
                .unwrap()
                .version
                .to_string(),
            "0.10.0"
        );
        for tag in ["v0.9.0", "0.9.1", "v0.9.1+build", "v0.10.0-rc.1", "latest"] {
            assert!(select(release(tag, ASSET), &current).is_none(), "{tag}");
        }
    }

    #[test]
    fn picks_only_the_expected_verified_x64_asset() {
        let current = Version::new(0, 1, 0);
        let mut candidate = release("v1.0.0", "ProfileDeck-setup.exe");
        assert!(select(release("1.0.0", "ProfileDeck-arm64.exe"), &current).is_none());
        candidate.assets.extend(release("v1.0.0", ASSET).assets);
        assert!(select(candidate, &current).is_some());
        let mut candidate = release("v1.0.0", ASSET);
        candidate.assets[0].digest = None;
        assert!(select(candidate, &current).is_none());
        let mut candidate = release("v1.0.0", ASSET);
        candidate.assets[0].browser_download_url = "https://example.com/payload.exe".into();
        assert!(select(candidate, &current).is_none());
    }
}
