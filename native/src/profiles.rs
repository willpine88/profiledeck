use serde_json::Value;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Browser {
    Edge,
    Chrome,
}

impl Browser {
    pub const ALL: [Self; 2] = [Self::Edge, Self::Chrome];

    pub fn name(self) -> &'static str {
        match self {
            Self::Edge => "Edge",
            Self::Chrome => "Chrome",
        }
    }

    fn install_parts(self) -> [&'static str; 2] {
        match self {
            Self::Edge => ["Microsoft", "Edge"],
            Self::Chrome => ["Google", "Chrome"],
        }
    }

    pub fn exe_name(self) -> &'static str {
        match self {
            Self::Edge => "msedge.exe",
            Self::Chrome => "chrome.exe",
        }
    }

    pub fn exe_path(self, root: &Path) -> PathBuf {
        root.join(self.install_parts()[0])
            .join(self.install_parts()[1])
            .join("Application")
            .join(self.exe_name())
    }

    pub fn profile_root(self, local_app_data: &Path) -> PathBuf {
        local_app_data
            .join(self.install_parts()[0])
            .join(self.install_parts()[1])
            .join("User Data")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub browser: Browser,
    pub directory: String,
    pub name: String,
}

impl Profile {
    pub fn launch_args(&self) -> [OsString; 3] {
        [
            format!("--profile-directory={}", self.directory).into(),
            "--new-window".into(),
            "about:blank".into(),
        ]
    }

    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        self.browser.name().to_lowercase().contains(&query)
            || self.name.to_lowercase().contains(&query)
            || self.directory.to_lowercase().contains(&query)
    }
}

pub fn parse_local_state(browser: Browser, data: &[u8]) -> serde_json::Result<Vec<Profile>> {
    let state: Value = serde_json::from_slice(data)?;
    let mut profiles = Vec::new();
    if let Some(cache) = state
        .pointer("/profile/info_cache")
        .and_then(Value::as_object)
    {
        for (directory, info) in cache {
            if directory.is_empty()
                || matches!(directory.as_str(), "." | "..")
                || directory.ends_with(['.', ' '])
                || directory.to_ascii_lowercase() == "guest profile"
                || directory.to_ascii_lowercase() == "system profile"
                || directory
                    .chars()
                    .any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
                || !info.is_object()
                || info.get("is_omitted").and_then(Value::as_bool) == Some(true)
            {
                continue;
            }
            let name = info
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or(directory);
            profiles.push(Profile {
                browser,
                directory: directory.clone(),
                name: name.to_owned(),
            });
        }
    }
    profiles.sort_by_cached_key(|p| (p.name.to_lowercase(), p.directory.clone()));
    Ok(profiles)
}

pub fn scan(browser: Browser, local_app_data: &Path) -> io::Result<Vec<Profile>> {
    let root = browser.profile_root(local_app_data);
    let data = match fs::read(root.join("Local State")) {
        Ok(data) => data,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut profiles = parse_local_state(browser, &data)?;
    profiles.retain(|profile| root.join(&profile.directory).is_dir());
    Ok(profiles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_display_names_and_keeps_the_directory_for_launch() {
        let rows = parse_local_state(
            Browser::Chrome,
            r#"{"profile":{"info_cache":{
            "Default":{"name":"Work 日本語"}, "Profile 5":{}, "Profile 7":{"name":"alpha"}
        }}}"#
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(
            rows.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["alpha", "Profile 5", "Work 日本語"]
        );
        assert_eq!(
            rows[1].launch_args(),
            [
                "--profile-directory=Profile 5",
                "--new-window",
                "about:blank"
            ]
        );
        assert!(rows[2].matches("  日本語 "));
        assert!(rows[0].matches("chrome"));
        assert!(!rows[0].matches("edge"));
    }

    #[test]
    fn skips_non_user_and_invalid_profile_entries() {
        let rows = parse_local_state(
            Browser::Edge,
            br#"{"profile":{"info_cache":{
            "../Other":{"name":"Unsafe"}, "C:Other":{}, "Guest Profile":{},
            "System Profile":{}, "Profile 1":{"is_omitted":true}, "Profile 2":null,
            "Default":{"name":""}
        }}}"#,
        )
        .unwrap();
        assert_eq!(
            rows,
            [Profile {
                browser: Browser::Edge,
                directory: "Default".into(),
                name: "Default".into()
            }]
        );
        assert!(parse_local_state(Browser::Edge, b"not json").is_err());
        assert!(parse_local_state(Browser::Edge, b"{}").unwrap().is_empty());
    }

    #[test]
    fn uses_separate_stock_profile_roots() {
        let base = Path::new("Local");
        assert_eq!(
            Browser::Edge.profile_root(base),
            base.join("Microsoft").join("Edge").join("User Data")
        );
        assert_eq!(
            Browser::Chrome.profile_root(base),
            base.join("Google").join("Chrome").join("User Data")
        );
    }
}
