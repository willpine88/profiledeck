use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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

    fn user_data(self) -> &'static str {
        match self {
            Self::Edge => r"Microsoft\Edge\User Data",
            Self::Chrome => r"Google\Chrome\User Data",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Profile {
    pub browser: Browser,
    pub directory: String,
    pub name: String,
}

#[derive(Deserialize)]
struct LocalState {
    profile: ProfileState,
}

#[derive(Deserialize)]
struct ProfileState {
    info_cache: BTreeMap<String, ProfileInfo>,
}

#[derive(Deserialize)]
struct ProfileInfo {
    name: Option<String>,
    #[serde(default)]
    is_omitted: bool,
}

fn parse(browser: Browser, bytes: &[u8]) -> serde_json::Result<Vec<Profile>> {
    let state: LocalState = serde_json::from_slice(bytes)?;
    Ok(state
        .profile
        .info_cache
        .into_iter()
        .filter_map(|(directory, info)| {
            if info.is_omitted
                || directory.is_empty()
                || directory == "."
                || directory == ".."
                || directory.ends_with(['.', ' '])
                || directory.contains(['/', '\\', ':', '\0'])
                || matches!(directory.as_str(), "Guest Profile" | "System Profile")
            {
                return None;
            }
            let name = info
                .name
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| directory.clone());
            Some(Profile {
                browser,
                directory,
                name,
            })
        })
        .collect())
}

#[cfg(windows)]
pub fn discover() -> (Vec<Profile>, Vec<String>) {
    let Some(root) = std::env::var_os("LOCALAPPDATA") else {
        return (vec![], vec!["LOCALAPPDATA is not set.".into()]);
    };
    let mut profiles = Vec::new();
    let mut errors = Vec::new();
    for browser in Browser::ALL {
        let root = std::path::Path::new(&root).join(browser.user_data());
        match std::fs::read(root.join("Local State")) {
            Ok(bytes) => match parse(browser, &bytes) {
                Ok(found) => profiles.extend(
                    found
                        .into_iter()
                        .filter(|p| root.join(&p.directory).is_dir()),
                ),
                Err(err) => errors.push(format!("{}: {err}", browser.name())),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
            Err(err) => errors.push(format!("{}: {err}", browser.name())),
        }
    }
    (profiles, errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_names_without_requiring_account_data() {
        let data = br#"{"profile":{"info_cache":{"Profile 4":{"name":"Work"},"Default":{}}}}"#;
        for browser in Browser::ALL {
            assert_eq!(
                parse(browser, data).unwrap(),
                [
                    Profile {
                        browser,
                        directory: "Default".into(),
                        name: "Default".into()
                    },
                    Profile {
                        browser,
                        directory: "Profile 4".into(),
                        name: "Work".into()
                    },
                ]
            );
        }
    }

    #[test]
    fn skips_special_omitted_and_non_local_directories() {
        let data = br#"{"profile":{"info_cache":{"../other":{},"Guest Profile":{},"System Profile":{},"Profile 1":{"is_omitted":true}}}}"#;
        assert!(parse(Browser::Edge, data).unwrap().is_empty());
        assert!(parse(Browser::Chrome, b"not JSON").is_err());
    }
}
