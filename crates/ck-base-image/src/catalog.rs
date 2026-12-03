//! The base images Keeper provides. The list is part of the program, so an admin can only
//! download from addresses that were reviewed and released with it.

use serde::{Deserialize, Serialize};

use crate::Error;

const CATALOG: &str = include_str!("../data/catalog.json");

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub label: String,
    /// The official image to start from.
    pub url: String,
    /// What the download must hash to, so a changed or swapped file is refused.
    pub sha256: String,
    /// Size of the finished image. The stick must be at least this big.
    pub disk_gb: u32,
    /// Name of the script that makes the image a contest desktop.
    pub provision: String,
}

impl Entry {
    /// The provisioning script, which is compiled into the program like the catalog, with the
    /// packages of the chosen `apps` (ids from `apps()`) added.
    pub fn script(&self, apps: &[String]) -> Result<String, Error> {
        let script = match self.provision.as_str() {
            "ubuntu-24.04.sh" => include_str!("../data/ubuntu-24.04.sh"),
            other => return Err(Error::UnknownDistro(other.to_owned())),
        };
        let mut packages = Vec::new();
        for id in apps {
            // A curated id, or else any package name of Ubuntu (an admin's own build).
            match find_app(id) {
                Ok(app) => packages.push(app.packages),
                Err(_) if crate::valid_package(id) => packages.push(id.clone()),
                Err(e) => return Err(e),
            }
        }
        // The names come from the compiled-in list, never from the admin, so they are safe in a shell.
        Ok(script.replacen(
            "EXTRA_APPS=()",
            &format!("EXTRA_APPS=({})", packages.join(" ")),
            1,
        ))
    }
}

/// An optional app the admin may add. Only free software that the distribution ships as a package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub id: String,
    pub label: String,
    /// Space separated package names.
    pub packages: String,
    pub licence: String,
}

pub fn apps() -> Vec<App> {
    include_str!("../data/apps.tsv")
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let mut cells = l.split('\t');
            Some(App {
                id: cells.next()?.to_owned(),
                label: cells.next()?.to_owned(),
                packages: cells.next()?.replace(',', " "),
                licence: cells.next()?.to_owned(),
            })
        })
        .collect()
}

fn find_app(id: &str) -> Result<App, Error> {
    apps()
        .into_iter()
        .find(|a| a.id == id)
        .ok_or_else(|| Error::UnknownApp(id.to_owned()))
}

pub fn catalog() -> Result<Vec<Entry>, Error> {
    Ok(serde_json::from_str(CATALOG)?)
}

pub fn find(id: &str) -> Result<Entry, Error> {
    for entry in catalog()? {
        if entry.id == id {
            return Ok(entry);
        }
    }
    Err(Error::UnknownDistro(id.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entry_is_complete_and_has_a_script() {
        let entries = catalog().expect("the catalog parses");
        find("ubuntu-24.04").expect("the first catalog entry");
        for entry in entries {
            assert!(entry.url.starts_with("https://"), "{}", entry.id);
            assert_eq!(entry.sha256.len(), 64, "{}", entry.id);
            assert!(entry.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            let script = entry.script(&[]).expect("script");
            assert!(script.starts_with("#!/bin/bash"));
            // Contest sticks offer VSCodium and Code::Blocks only.
            assert!(script.contains("codeblocks") && script.contains("codium"));
            assert!(!script.contains("geany"));
        }
    }

    #[test]
    fn chosen_apps_are_added_to_the_script() {
        let entry = find("ubuntu-24.04").unwrap();
        assert!(apps().len() > 3);
        let plain = entry.script(&[]).unwrap();
        assert!(plain.contains("EXTRA_APPS=()"));
        let script = entry.script(&["emacs".into(), "thonny".into()]).unwrap();
        assert!(script.contains("EXTRA_APPS=(emacs-gtk thonny)"));
        assert!(script.contains("apt-cache pkgnames"));
        assert!(
            entry
                .script(&["htop".into()])
                .unwrap()
                .contains("EXTRA_APPS=(htop)")
        );
        assert!(matches!(
            entry.script(&["no pe;".into()]),
            Err(Error::UnknownApp(_))
        ));
    }

    #[test]
    fn unknown_id_is_refused() {
        assert!(matches!(find("nope"), Err(Error::UnknownDistro(_))));
    }
}
