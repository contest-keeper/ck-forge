//! The list of desktop apps an admin can search, from Ubuntu's `AppStream` data (the data behind its
//! software centre), read from the same dated snapshot the images use. It only fills the search
//! window: the packages themselves are installed, and checked, by apt inside the image.

use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use flate2::read::GzDecoder;

use crate::Error;

const SNAPSHOT: &str = "https://snapshot.ubuntu.com/ubuntu/20261117T000000Z/dists/noble";
const COMPONENTS: [&str; 2] = ["main", "universe"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogApp {
    pub package: String,
    pub name: String,
    pub summary: String,
    /// File name of the icon in `icons_dir`, when the app has one.
    pub icon: Option<String>,
}

/// Where the extracted icons are.
pub fn icons_dir(cache: &Path) -> PathBuf {
    cache.join("appstream").join("icons")
}

/// Whether `name` is a Debian package name. Only such names reach the install script, quoted, so a
/// typed name cannot run anything in the build machine.
pub fn valid_package(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 100
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "+-.".contains(c))
        && name.len() >= 2
}

fn unquote(text: &str) -> String {
    let text = text.trim();
    for quote in ['\'', '"'] {
        if let Some(inner) = text.strip_prefix(quote).and_then(|t| t.strip_suffix(quote)) {
            return inner.replace("''", "'");
        }
    }
    text.to_owned()
}

/// Reads the desktop apps of one `Components-amd64.yml` file.
pub fn parse(yaml: &str) -> Vec<CatalogApp> {
    let mut apps = Vec::new();
    for document in yaml.split("\n---\n") {
        if !document.lines().any(|l| l == "Type: desktop-application") {
            continue;
        }
        let (mut package, mut name, mut summary, mut icon) =
            (String::new(), String::new(), String::new(), None);
        let mut key = "";
        let mut in_cached = false;
        for line in document.lines() {
            if !line.starts_with(' ') && !line.starts_with('-') {
                key = line.split(':').next().unwrap_or("");
                in_cached = false;
                if key == "Package" {
                    package = unquote(line.trim_start_matches("Package:"));
                }
                continue;
            }
            match key {
                "Name" if name.is_empty() => {
                    if let Some(v) = line.trim().strip_prefix("C:") {
                        name = unquote(v);
                    }
                }
                "Summary" if summary.is_empty() => {
                    if let Some(v) = line.trim().strip_prefix("C:") {
                        summary = unquote(v);
                    }
                }
                "Icon" => {
                    let t = line.trim();
                    if t == "cached:" {
                        in_cached = true;
                    } else if in_cached && icon.is_none() {
                        icon = t
                            .strip_prefix("- name:")
                            .map(unquote)
                            .filter(|n| safe_icon_name(n));
                    } else if !t.starts_with('-') && !t.starts_with("name") {
                        in_cached = false;
                    }
                }
                _ => {}
            }
        }
        if valid_package(&package) && !name.is_empty() {
            apps.push(CatalogApp {
                package,
                name,
                summary,
                icon,
            });
        }
    }
    apps
}

fn get(url: &str) -> Result<Vec<u8>, Error> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .build()
        .into();
    let fail = |detail: String| Error::Download {
        url: url.to_owned(),
        detail,
    };
    let mut body = Vec::new();
    agent
        .get(url)
        .call()
        .map_err(|e| fail(e.to_string()))?
        .into_body()
        .into_reader()
        .take(100 << 20)
        .read_to_end(&mut body)
        .map_err(|e| fail(e.to_string()))?;
    Ok(body)
}

/// Fetches (once, then from the cache) the app list and the icons. `step` gets a short text.
pub fn load(cache: &Path, mut step: impl FnMut(&str)) -> Result<Vec<CatalogApp>, Error> {
    let dir = cache.join("appstream");
    let icons = icons_dir(cache);
    fs::create_dir_all(&icons).map_err(|e| Error::io("creating the app cache", e))?;
    let mut apps = Vec::new();
    for component in COMPONENTS {
        let list = dir.join(format!("{component}.yml"));
        if !list.exists() {
            step(&format!("Downloading the {component} app list"));
            let gz = get(&format!(
                "{SNAPSHOT}/{component}/dep11/Components-amd64.yml.gz"
            ))?;
            let mut text = String::new();
            GzDecoder::new(&gz[..])
                .take(300 << 20)
                .read_to_string(&mut text)
                .map_err(|e| Error::io("unpacking the app list", e))?;
            // Written to a file of its own and renamed, so a failed write, or a second loader using the same
            // cache, never leaves a half list that is taken for a whole one.
            let save = |e| Error::io("saving the app list", e);
            let mut part = tempfile::NamedTempFile::new_in(&dir).map_err(save)?;
            part.write_all(text.as_bytes()).map_err(save)?;
            part.persist(&list).map_err(|e| save(e.error))?;
        }
        let done = dir.join(format!("{component}.icons-done"));
        if !done.exists() {
            step(&format!("Downloading the {component} icons"));
            let gz = get(&format!("{SNAPSHOT}/{component}/dep11/icons-64x64.tar.gz"))?;
            extract_icons(&gz, &icons)?;
            fs::write(&done, "").map_err(|e| Error::io("saving the icon marker", e))?;
        }
        let text = fs::read_to_string(&list).map_err(|e| Error::io("reading the app list", e))?;
        apps.extend(parse(&text));
    }
    let mut seen = HashSet::new();
    apps.retain(|a| seen.insert(a.package.clone()));
    apps.sort_by_key(|a| a.name.to_lowercase());
    Ok(apps)
}

/// Icon names become file names on the admin's PC, so only plain ones are used.
pub fn safe_icon_name(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
}

/// Unpacks the PNG files of an icon archive into `dir`. Names with a path are skipped.
fn extract_icons(gz: &[u8], dir: &Path) -> Result<(), Error> {
    let mut archive = tar::Archive::new(GzDecoder::new(gz));
    let entries = archive
        .entries()
        .map_err(|e| Error::io("reading the icon archive", e))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| Error::io("reading the icon archive", e))?;
        let Some(name) = entry
            .path()
            .ok()
            .and_then(|p| p.to_str().map(str::to_owned))
        else {
            continue;
        };
        if !safe_icon_name(&name) || entry.size() > (1 << 20) {
            continue;
        }
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|e| Error::io("reading an icon", e))?;
        fs::write(dir.join(&name), bytes).map_err(|e| Error::io("saving an icon", e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "---\nFile: DEP-11\nVersion: '0.14'\n---\nType: desktop-application\nID: veroroute.desktop\nPackage: veroroute\nName:\n  C: VeroRoute\nSummary:\n  C: Qt based layout application\nDescription:\n  C: >-\n    <p>x</p>\nIcon:\n  cached:\n  - name: veroroute_veroroute.png\n  - name: other.png\n  stock: veroroute\n---\nType: console-application\nPackage: htop\nName:\n  C: htop\n---\nType: desktop-application\nPackage: Bad_Name\nName:\n  C: Bad\n";

    #[test]
    fn reads_desktop_apps_with_their_icon() {
        let apps = parse(SAMPLE);
        assert_eq!(apps.len(), 1, "{apps:?}");
        assert_eq!(apps[0].package, "veroroute");
        assert_eq!(apps[0].name, "VeroRoute");
        assert_eq!(apps[0].icon.as_deref(), Some("veroroute_veroroute.png"));
    }

    #[test]
    fn only_package_names_pass() {
        assert!(valid_package("emacs-gtk"));
        assert!(valid_package("g++"));
        for bad in ["", "a", "Emacs", "x y", "a;rm", "$(id)", "-x", "a\nb"] {
            assert!(!valid_package(bad), "{bad:?}");
        }
    }
}
