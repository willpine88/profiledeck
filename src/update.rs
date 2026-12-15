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
        ffi::OsString,
        fs::{self, OpenOptions},
        io::{Read, Write},
        os::windows::ffi::OsStringExt,
        path::{Path, PathBuf},
        time::Duration,
    };
    use windows::{
        Win32::{
            Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS},
            Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW},
            System::Com::CoTaskMemFree,
            UI::Shell::{
                FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
                SHOpenFolderAndSelectItems, SHParseDisplayName,
            },
        },
        core::HSTRING,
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
        let folder = unsafe {
            let path = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None)
                .map_err(|err| format!("Cannot locate Downloads: {err}"))?;
            let folder = PathBuf::from(OsString::from_wide(path.as_wide()));
            CoTaskMemFree(Some(path.0.cast()));
            folder
        };
        let mut response = agent(Duration::from_secs(120))
            .get(&update.url)
            .header("User-Agent", format!("ProfileDeck/{VERSION}"))
            .call()
            .map_err(|err| err.to_string())?;
        save_download(&folder, &update, response.body_mut().as_reader())
    }

    fn save_download(folder: &Path, update: &Update, reader: impl Read) -> Result<PathBuf, String> {
        let name = format!("ProfileDeck-v{}-windows-x64", update.version);
        let staged = folder.join(format!("{name}.{}.download", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)
            .map_err(|err| format!("Cannot save the update in Downloads: {err}"))?;
        let result = (|| {
            let mut reader = reader.take(update.size + 1);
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
            file.sync_all().map_err(|err| err.to_string())?;
            drop(file);
            finish_download(&staged, folder, &name)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&staged);
        }
        result
    }

    fn finish_download(staged: &Path, folder: &Path, name: &str) -> Result<PathBuf, String> {
        let from = HSTRING::from(staged.as_os_str());
        for copy in 0..=u32::MAX {
            let filename = if copy == 0 {
                format!("{name}.exe")
            } else {
                format!("{name} ({copy}).exe")
            };
            let path = folder.join(filename);
            let to = HSTRING::from(path.as_os_str());
            match unsafe { MoveFileExW(&from, &to, MOVE_FILE_FLAGS(0)) } {
                Ok(()) => return Ok(path),
                Err(err)
                    if [ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS]
                        .iter()
                        .any(|code| err.code() == code.to_hresult()) => {}
                Err(err) => return Err(format!("Cannot save the verified update: {err}")),
            }
        }
        Err("Cannot find an unused filename in Downloads.".into())
    }

    pub fn reveal_download(file: &Path) -> windows::core::Result<()> {
        let path = HSTRING::from(file.as_os_str());
        unsafe {
            let mut item = std::ptr::null_mut();
            SHParseDisplayName(&path, None, &mut item, 0, None)?;
            let result = SHOpenFolderAndSelectItems(item, None, 0);
            CoTaskMemFree(Some(item.cast()));
            result
        }
    }

    #[cfg(test)]
    #[test]
    fn saves_only_verified_downloads_without_overwriting_existing_files() {
        let folder =
            std::env::temp_dir().join(format!("profiledeck-update-test-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let update = Update {
            version: Version::new(0, 2, 4),
            url: String::new(),
            digest: format!("{:x}", Sha256::digest(b"valid")),
            size: 5,
        };
        for bytes in [b"wrong".as_slice(), b"vali", b"valid!"] {
            assert!(save_download(&folder, &update, bytes).is_err());
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        }
        let original = folder.join("ProfileDeck-v0.2.4-windows-x64.exe");
        fs::write(&original, b"existing").unwrap();
        let path = save_download(&folder, &update, b"valid".as_slice()).unwrap();
        assert_eq!(path, folder.join("ProfileDeck-v0.2.4-windows-x64 (1).exe"));
        assert_eq!(fs::read(&original).unwrap(), b"existing");
        assert_eq!(fs::read(path).unwrap(), b"valid");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        fs::remove_dir_all(folder).unwrap();
    }
}

#[cfg(windows)]
pub use windows_update::{check, download, reveal_download};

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
