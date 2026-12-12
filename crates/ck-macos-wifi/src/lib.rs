//! macOS reveals the name of the connected Wi-Fi network only to an app that may use Location
//! Services, so the permission is asked for here, then CoreWLAN is read in the same process.
//! On other systems every call answers "no access", so callers need no `cfg` of their own.

#[cfg(target_os = "macos")]
use objc2_core_location::{CLAuthorizationStatus, CLLocationManager};
#[cfg(target_os = "macos")]
use objc2_core_wlan::{CWSecurity, CWWiFiClient};

/// Whether this app may see Wi-Fi names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// The admin has not answered the macOS prompt yet.
    Undecided,
    /// The admin refused, or a profile or policy forbids it.
    Denied,
    Allowed,
}

/// What a stick can do with the connected network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    Open,
    /// WPA, WPA2 or WPA3 transition with a password.
    Personal,
    /// Enterprise, WEP, WPA3 only or something macOS did not name.
    Other,
    Unknown,
}

/// One network the picker can offer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    pub ssid: String,
    pub security: Security,
    /// Saved in this Mac's preferred networks list.
    pub known: bool,
    /// Seen in the last scan.
    pub nearby: bool,
}

/// Joins the saved and the scanned lists: one entry per name, saved first, a scan filling in
/// `nearby` (and the security of a saved entry macOS did not name).
#[must_use]
pub fn merge(known: Vec<(String, Security)>, nearby: Vec<(String, Security)>) -> Vec<Network> {
    let mut all: Vec<Network> = Vec::new();
    for (ssid, security) in known {
        if !ssid.is_empty() && !all.iter().any(|n| n.ssid == ssid) {
            all.push(Network {
                ssid,
                security,
                known: true,
                nearby: false,
            });
        }
    }
    for (ssid, security) in nearby {
        if ssid.is_empty() {
            continue;
        }
        match all.iter_mut().find(|n| n.ssid == ssid) {
            Some(n) => {
                n.nearby = true;
                if n.security == Security::Unknown {
                    n.security = security;
                }
            }
            None => all.push(Network {
                ssid,
                security,
                known: false,
                nearby: true,
            }),
        }
    }
    all
}

#[cfg(target_os = "macos")]
fn security(raw: CWSecurity) -> Security {
    match raw {
        CWSecurity::None => Security::Open,
        CWSecurity::WPAPersonal
        | CWSecurity::WPAPersonalMixed
        | CWSecurity::WPA2Personal
        | CWSecurity::Personal
        | CWSecurity::WPA3Transition => Security::Personal,
        CWSecurity::Unknown => Security::Unknown,
        _ => Security::Other,
    }
}

#[cfg(target_os = "macos")]
fn access_of(status: CLAuthorizationStatus) -> Access {
    match status {
        CLAuthorizationStatus::NotDetermined => Access::Undecided,
        CLAuthorizationStatus::AuthorizedAlways | CLAuthorizationStatus::AuthorizedWhenInUse => {
            Access::Allowed
        }
        // Restricted and denied look the same to the admin: Location is not available to Forge.
        _ => Access::Denied,
    }
}

/// The current answer. Readable from any thread.
#[must_use]
pub fn access() -> Access {
    #[cfg(not(target_os = "macos"))]
    return Access::Denied;
    #[cfg(target_os = "macos")]
    // SAFETY: plain property reads on a manager made here; nothing is retained or shared.
    unsafe {
        let manager = CLLocationManager::new();
        // Location Services switched off for the whole Mac: nothing to prompt for.
        if !CLLocationManager::locationServicesEnabled_class() {
            return Access::Denied;
        }
        access_of(manager.authorizationStatus())
    }
}

/// Makes macOS show its Location prompt (once; later calls do nothing). Call it on the main
/// thread, from a click, so the prompt has a window to belong to.
pub fn request_access() {
    // One request per run: the prompt shows once, and each request would leak one more manager.
    #[cfg(target_os = "macos")]
    {
        use std::sync::atomic::{AtomicBool, Ordering};
        static ASKED: AtomicBool = AtomicBool::new(false);
        if !ASKED.swap(true, Ordering::Relaxed) {
            // SAFETY: the manager is leaked on purpose: macOS needs it alive until the admin answers.
            unsafe {
                let manager = CLLocationManager::new();
                manager.requestWhenInUseAuthorization();
                std::mem::forget(manager);
            }
        }
    }
}

/// The connected network: its name and security, or None when CoreWLAN gives no name (not
/// connected, no permission, or macOS hides it).
#[must_use]
pub fn connected() -> Option<(String, Security)> {
    #[cfg(not(target_os = "macos"))]
    return None;
    #[cfg(target_os = "macos")]
    // SAFETY: read-only calls on the shared client; the returned objects are copied out.
    unsafe {
        let interface = CWWiFiClient::sharedWiFiClient().interface()?;
        let ssid = interface.ssid()?.to_string();
        (!ssid.is_empty()).then(|| (ssid, security(interface.security())))
    }
}

/// The saved networks (CWConfiguration.networkProfiles), in the Mac's preferred order.
///
/// # Errors
/// A sentence for the admin when there is no Wi-Fi interface or macOS gives no list.
pub fn known() -> Result<Vec<(String, Security)>, String> {
    #[cfg(not(target_os = "macos"))]
    return Err("Saved Wi-Fi networks can be listed only on macOS.".to_owned());
    #[cfg(target_os = "macos")]
    // SAFETY: read-only calls on the shared client; the returned objects are copied out.
    unsafe {
        let interface = CWWiFiClient::sharedWiFiClient()
            .interface()
            .ok_or("This Mac has no Wi-Fi interface.")?;
        let profiles = interface
            .configuration()
            .ok_or("macOS did not give the list of saved Wi-Fi networks.")?
            .networkProfiles();
        // A profile whose name is not valid text has no ssid; it cannot be shared anyway.
        Ok(profiles
            .array()
            .iter()
            .filter_map(|p| Some((p.ssid()?.to_string(), security(p.security()))))
            .collect())
    }
}

/// Networks in range. Blocks for a few seconds while the radio scans, so call it off the window's
/// thread. Hidden networks show no name and are left out.
///
/// # Errors
/// A sentence for the admin when there is no Wi-Fi interface or the scan fails.
pub fn nearby() -> Result<Vec<(String, Security)>, String> {
    #[cfg(not(target_os = "macos"))]
    return Err("Nearby Wi-Fi networks can be listed only on macOS.".to_owned());
    #[cfg(target_os = "macos")]
    // SAFETY: read-only calls on the shared client; the returned objects are copied out.
    unsafe {
        let interface = CWWiFiClient::sharedWiFiClient()
            .interface()
            .ok_or("This Mac has no Wi-Fi interface.")?;
        let found = interface.scanForNetworksWithName_error(None).map_err(|e| {
            format!(
                "macOS could not scan for Wi-Fi networks: {}",
                e.localizedDescription()
            )
        })?;
        Ok(found
            .iter()
            .filter_map(|n| {
                let ssid = n.ssid()?.to_string();
                let kind = if n.supportsSecurity(CWSecurity::None) {
                    Security::Open
                } else if [
                    CWSecurity::WPA2Personal,
                    CWSecurity::WPAPersonal,
                    CWSecurity::Personal,
                    CWSecurity::WPA3Transition,
                ]
                .into_iter()
                .any(|s| n.supportsSecurity(s))
                {
                    Security::Personal
                } else {
                    Security::Other
                };
                Some((ssid, kind))
            })
            .collect())
    }
}

#[cfg(test)]
mod merge_tests {
    use super::*;

    #[test]
    fn a_name_appears_once_with_both_flags_and_empty_names_are_dropped() {
        let all = merge(
            vec![
                ("home".into(), Security::Unknown),
                (String::new(), Security::Open),
                ("home".into(), Security::Open),
            ],
            vec![
                ("home".into(), Security::Personal),
                ("cafe".into(), Security::Open),
            ],
        );
        assert_eq!(all.len(), 2);
        assert_eq!(
            all[0],
            Network {
                ssid: "home".into(),
                security: Security::Personal,
                known: true,
                nearby: true
            }
        );
        assert_eq!(
            all[1],
            Network {
                ssid: "cafe".into(),
                security: Security::Open,
                known: false,
                nearby: true
            }
        );
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn only_networks_a_stick_can_join_are_personal_or_open() {
        assert_eq!(security(CWSecurity::None), Security::Open);
        assert_eq!(security(CWSecurity::WPA2Personal), Security::Personal);
        assert_eq!(security(CWSecurity::WPA3Transition), Security::Personal);
        assert_eq!(security(CWSecurity::WPA3Personal), Security::Other);
        assert_eq!(security(CWSecurity::WPA2Enterprise), Security::Other);
        assert_eq!(security(CWSecurity::WEP), Security::Other);
        assert_eq!(security(CWSecurity::Unknown), Security::Unknown);
    }

    #[test]
    fn location_answers_map_to_access() {
        assert_eq!(
            access_of(CLAuthorizationStatus::NotDetermined),
            Access::Undecided
        );
        assert_eq!(access_of(CLAuthorizationStatus::Restricted), Access::Denied);
        assert_eq!(access_of(CLAuthorizationStatus::Denied), Access::Denied);
        assert_eq!(
            access_of(CLAuthorizationStatus::AuthorizedAlways),
            Access::Allowed
        );
    }
}
