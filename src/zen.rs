//! Zen Browser (built on Firefox): its containers, and opening a link in one of them. Firefox has no
//! command line for that; the "Open external links in a container" add-on handles links of the form
//! `ext+container:name=Work&url=…`, and Zen starts it when given one.

use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use windows_sys::Win32::System::Registry::*;

use crate::win::wide;

const CLIENTS: &str = r"SOFTWARE\Clients\StartMenuInternet";
/// "Open external links in a container", by its id on addons.mozilla.org.
const ADDON_ID: &str = "{f069aec0-43c5-4bbf-b6b4-df95c4326b98}";
pub const ADDON_PAGE: &str = "https://addons.mozilla.org/firefox/addon/open-url-in-container/";

pub struct Container {
    pub name: String,
    /// 0xRRGGBB.
    pub color: u32,
}

pub struct Zen {
    pub exe: String,
    /// The profile this installation opens by default.
    profile: Option<PathBuf>,
}

/// A string value of HKEY_CURRENT_USER; `name` None is the key's default value.
fn read_string(key: &str, name: Option<&str>) -> Option<String> {
    let key = wide(key);
    let name = name.map(wide);
    let name = name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr());
    let mut size = 0u32;
    // SAFETY: first the size, then a buffer of that size.
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name, RRF_RT_REG_SZ, null_mut(), null_mut(), &mut size) != 0 {
            return None;
        }
        let mut buffer = vec![0u16; size as usize / 2 + 1];
        if RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name, RRF_RT_REG_SZ, null_mut(), buffer.as_mut_ptr().cast(), &mut size) != 0 {
            return None;
        }
        let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        Some(String::from_utf16_lossy(&buffer[..len]))
    }
}

/// Names of the subkeys of a key of HKEY_CURRENT_USER.
fn subkeys(path: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut key: HKEY = null_mut();
    // SAFETY: the key is closed; each name fits the buffer, whose length is passed in and out.
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, wide(path).as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return names;
        }
        for index in 0.. {
            let mut buffer = [0u16; 256];
            let mut len = buffer.len() as u32;
            let result = RegEnumKeyExW(key, index, buffer.as_mut_ptr(), &mut len, null_mut(), null_mut(), null_mut(), null_mut());
            if result != 0 {
                break;
            }
            names.push(String::from_utf16_lossy(&buffer[..len as usize]));
        }
        RegCloseKey(key);
    }
    names
}

/// Zen as registered for the current user, if it is.
pub fn find() -> Option<Zen> {
    for name in subkeys(CLIENTS) {
        let Some(command) = read_string(&format!(r"{CLIENTS}\{name}\shell\open\command"), None) else { continue };
        let exe = command.trim().trim_matches('"').to_owned();
        if !exe.to_ascii_lowercase().ends_with("zen.exe") || !Path::new(&exe).is_file() {
            continue;
        }
        // "Firefox-<hash>": the hash names this installation in profiles.ini.
        let hash = name.rsplit('-').next().unwrap_or_default();
        return Some(Zen { exe, profile: default_profile(hash) });
    }
    None
}

fn default_profile(hash: &str) -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os("APPDATA")?).join("zen");
    let ini = std::fs::read_to_string(root.join("profiles.ini")).ok()?;
    let mut in_section = false;
    for line in ini.lines().map(str::trim) {
        if line.starts_with('[') {
            in_section = line.eq_ignore_ascii_case(&format!("[Install{hash}]"));
        } else if in_section && let Some(path) = line.strip_prefix("Default=") {
            return Some(root.join(path));
        }
    }
    None
}

/// What Firefox calls its built-in containers, when they keep their original names.
fn builtin_name(id: &str) -> Option<&'static str> {
    Some(match id {
        "user-context-personal" | "userContextPersonal.label" => "Personal",
        "user-context-work" | "userContextWork.label" => "Work",
        "user-context-banking" | "userContextBanking.label" => "Banking",
        "user-context-shopping" | "userContextShopping.label" => "Shopping",
        _ => return None,
    })
}

fn color(name: &str) -> u32 {
    match name {
        "blue" => 0x37ADFF,
        "turquoise" => 0x00C79A,
        "green" => 0x51CD00,
        "yellow" => 0xFFCB00,
        "orange" => 0xFF9F00,
        "red" => 0xFF613D,
        "pink" => 0xFF4BDA,
        "purple" => 0xAF51F5,
        "cyan" => 0x00C8D7,
        _ => 0x8F8F9D,
    }
}

impl Zen {
    pub fn containers(&self) -> Vec<Container> {
        let Some(json) = self.read("containers.json") else { return Vec::new() };
        let Some(identities) = json["identities"].as_array() else { return Vec::new() };
        identities
            .iter()
            .filter(|c| c["public"].as_bool().unwrap_or(false))
            .filter_map(|c| {
                let name = c["name"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| c["l10nId"].as_str().or(c["l10nID"].as_str()).and_then(builtin_name).map(str::to_owned))?;
                Some(Container { name, color: color(c["color"].as_str().unwrap_or_default()) })
            })
            .collect()
    }

    /// Whether the add-on that opens links in a container is installed and on.
    pub fn has_addon(&self) -> bool {
        let Some(json) = self.read("extensions.json") else { return false };
        json["addons"].as_array().is_some_and(|addons| {
            addons.iter().any(|a| {
                let named = a["defaultLocale"]["name"].as_str().is_some_and(|n| n.to_lowercase().contains("links in a container"));
                (a["id"].as_str() == Some(ADDON_ID) || named) && a["active"].as_bool().unwrap_or(false)
            })
        })
    }

    fn read(&self, name: &str) -> Option<serde_json::Value> {
        let bytes = std::fs::read(self.profile.as_ref()?.join(name)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }
}

/// The link the add-on opens in container `name`.
pub fn container_link(name: &str, url: &str) -> String {
    format!("ext+container:name={}&url={}", encode(name), encode(url))
}

/// Percent-encoding of everything but letters, digits and `-_.~`.
fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_add_on_link() {
        assert_eq!(
            container_link("steam 1", "https://example.com/a?b=c&d"),
            "ext+container:name=steam%201&url=https%3A%2F%2Fexample.com%2Fa%3Fb%3Dc%26d"
        );
    }
}
