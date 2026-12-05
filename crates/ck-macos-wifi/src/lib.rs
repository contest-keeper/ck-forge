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
    static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ASKED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    #[cfg(target_os = "macos")]
    // SAFETY: the manager is asked once and leaked on purpose: macOS needs it alive until the admin
    // answers, and the prompt happens at most once per install.
    unsafe {
        let manager = CLLocationManager::new();
        manager.requestWhenInUseAuthorization();
        std::mem::forget(manager);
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
