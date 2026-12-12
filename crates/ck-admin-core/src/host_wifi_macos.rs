//! The Wi-Fi network this Mac is on. `system_profiler` names the connected network and its
//! security without special rights; the saved password comes from the login keychain through
//! `security`, which makes macOS ask the admin to allow it. Forge never stores that password.

use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ck_macos_wifi::{Access, Security};
use ck_protocol::WifiPassword;
use ck_protocol::wifi::{is_valid_password, is_valid_ssid};
use serde_json::Value;

use crate::host_wifi::HostWifi;

const DENIED: &str = "macOS shows Wi-Fi names only to apps allowed to use Location Services, and \
    Keeper Forge is not. Please turn it on under System Settings > Privacy & Security > Location \
    Services, then try again.";
const UNANSWERED: &str = "macOS is still waiting for your answer to its Location question. Please \
    answer it (Allow), then try again.";
const REDACTED_NOTE: &str = "macOS still hides the network name from Keeper Forge. Please allow it \
    under System Settings > Privacy & Security > Location Services, then try again, or type the \
    name.";

/// True for the notes that the admin fixes in the Location settings.
pub(crate) fn is_location_problem(note: &str) -> bool {
    [DENIED, UNANSWERED, REDACTED_NOTE].contains(&note)
}

/// Opens the page of System Settings (System Preferences before macOS 13) where Location is set.
pub(crate) fn open_location_settings() {
    let _ = Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_LocationServices")
        .status();
}

/// Makes macOS ask for Location. Call on the main thread, from the click that needs the name.
pub(crate) fn request_location() {
    ck_macos_wifi::request_access();
}

/// Bumped by [`cancel_location_wait`]; a wait that started under an older number gives up.
static WAIT_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Makes the waiting call stop at once with a "cancelled" note, so the admin is not stuck for the
/// full two minutes when the macOS prompt is never answered.
pub(crate) fn cancel_location_wait() {
    WAIT_GENERATION.fetch_add(1, Ordering::Relaxed);
}

const CANCELLED: &str = "Cancelled.";

/// Polls `access` every `pause` up to `tries` times; ends early when cancelled.
fn wait_for_answer(
    mut access: impl FnMut() -> Access,
    tries: u32,
    pause: Duration,
) -> Result<(), String> {
    let started = WAIT_GENERATION.load(Ordering::Relaxed);
    for _ in 0..tries {
        if WAIT_GENERATION.load(Ordering::Relaxed) != started {
            return Err(CANCELLED.to_owned());
        }
        match access() {
            Access::Allowed => return Ok(()),
            Access::Denied => return Err(DENIED.to_owned()),
            Access::Undecided => std::thread::sleep(pause),
        }
    }
    Err(UNANSWERED.to_owned())
}

/// Waits while the macOS prompt is on screen, so the click goes on once the admin has answered.
fn location_answer() -> Result<(), String> {
    wait_for_answer(ck_macos_wifi::access, 600, Duration::from_millis(200))
}

/// Saved and nearby networks for the picker. Either list may fail alone (no scan right, no saved
/// list); only when both fail is there nothing to show.
pub(crate) fn list() -> Result<Vec<ck_macos_wifi::Network>, String> {
    location_answer()?;
    let (known, nearby) = (ck_macos_wifi::known(), ck_macos_wifi::nearby());
    if let (Err(why), Err(_)) = (&known, &nearby) {
        return Err(why.clone());
    }
    Ok(ck_macos_wifi::merge(
        known.unwrap_or_default(),
        nearby.unwrap_or_default(),
    ))
}

/// The saved password of one network, wherever this Mac is connected.
pub(crate) fn password_of(ssid: &str) -> Result<HostWifi, String> {
    if !is_valid_ssid(ssid) {
        return Err("The name of this network cannot be stored on a stick.".to_owned());
    }
    Ok(HostWifi {
        ssid: ssid.to_owned(),
        hidden: false,
        password: keychain_password(ssid),
    })
}

/// `with_password` false skips the keychain, so no prompt appears when only the name is wanted.
pub(crate) fn host_wifi(with_password: bool) -> Result<HostWifi, String> {
    location_answer()?;
    let (ssid, open) = match ck_macos_wifi::connected() {
        Some((ssid, security)) if security != Security::Unknown => check(ssid, security)?,
        // CoreWLAN gave no name: `system_profiler` says why (not connected, no adapter, hidden name).
        _ => system_profiler()?,
    };
    let password = if open {
        Ok(None)
    } else if !with_password {
        Err("The password was not asked for.")
    } else {
        keychain_password(&ssid)
    };
    Ok(HostWifi {
        ssid,
        // macOS does not say; a hidden network is joined like any other here.
        hidden: false,
        password,
    })
}

fn system_profiler() -> Result<(String, bool), String> {
    let output = Command::new("/usr/sbin/system_profiler")
        .args(["SPAirPortDataType", "-json"])
        .output()
        .map_err(|e| format!("macOS could not be asked about the Wi-Fi: {e}"))?;
    connected(&String::from_utf8_lossy(&output.stdout))
}

/// The same acceptance rule as Windows: a stick gets a WPA password or nothing.
fn check(ssid: String, security: Security) -> Result<(String, bool), String> {
    if !is_valid_ssid(&ssid) || ssid.contains('\u{fffd}') {
        return Err("The name of this network cannot be stored on a stick.".to_owned());
    }
    match security {
        Security::Open => Ok((ssid, true)),
        Security::Personal => Ok((ssid, false)),
        _ => Err(format!(
            "Sticks can join only open and WPA2 password networks, and \u{201c}{ssid}\u{201d} \
             is neither."
        )),
    }
}

/// The name of the connected network and whether it is open, from the `system_profiler` JSON.
fn connected(json: &str) -> Result<(String, bool), String> {
    // The parse error is dropped on purpose: it could quote what was printed.
    let root: Value = serde_json::from_str(json)
        .map_err(|_| "macOS returned an unreadable response about the Wi-Fi.".to_owned())?;
    let mut interfaces = root["SPAirPortDataType"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|card| card["spairport_airport_interfaces"].as_array())
        .flatten()
        .peekable();
    if interfaces.peek().is_none() {
        return Err("This computer has no working Wi-Fi adapter.".to_owned());
    }
    let Some(network) = interfaces
        .map(|interface| &interface["spairport_current_network_information"])
        .find(|network| network.is_object())
    else {
        return Err("This computer is not connected to a Wi-Fi network.".to_owned());
    };
    let ssid = network["_name"].as_str().unwrap_or_default();
    // Since macOS 14 the name is hidden from programs that may not use Location.
    if ssid == "<redacted>" || ssid.is_empty() {
        return Err(REDACTED_NOTE.to_owned());
    }
    if !is_valid_ssid(ssid) || ssid.contains('\u{fffd}') {
        return Err("The name of this network cannot be stored on a stick.".to_owned());
    }
    let open = match network["spairport_security_mode"]
        .as_str()
        .unwrap_or_default()
    {
        "spairport_security_mode_none" => true,
        // Sticks get a WPA password or nothing: a company login, WEP or WPA3 only would never connect.
        "spairport_security_mode_wpa_personal"
        | "spairport_security_mode_wpa2_personal"
        | "spairport_security_mode_wpa_wpa2_personal"
        | "spairport_security_mode_wpa3_transition" => false,
        _ => {
            return Err(format!(
                "Sticks can join only open and WPA2 password networks, and \u{201c}{ssid}\u{201d} \
                 is neither."
            ));
        }
    };
    Ok((ssid.to_owned(), open))
}

fn keychain_password(ssid: &str) -> Result<Option<WifiPassword>, &'static str> {
    let output = Command::new("/usr/bin/security")
        .args([
            "find-generic-password",
            "-D",
            "AirPort network password",
            "-wa",
        ])
        .arg(ssid)
        .output()
        .map_err(|_| "macOS could not be asked for the saved password. Please enter it.")?;
    if !output.status.success() {
        // `security` exit code 44 is "no such item"; anything else is a refusal at the prompt
        // (macOS wants the Mac's administrator name and password to release a Wi-Fi password).
        return Err(if output.status.code() == Some(44) {
            "This Mac has no saved password for this network. Please enter it."
        } else {
            "macOS did not give the saved password. Please allow it in the keychain prompt (it \
             asks for this Mac's administrator name and password), or enter the password."
        });
    }
    let printed = String::from_utf8_lossy(&output.stdout);
    let key = printed.strip_suffix('\n').unwrap_or(&printed);
    if is_valid_password(key) {
        Ok(Some(WifiPassword::new(key.to_owned())))
    } else {
        Err("macOS has no saved password that a stick can use. Please enter it.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str, security: &str) -> String {
        format!(
            r#"{{"SPAirPortDataType":[{{"spairport_airport_interfaces":[
                {{"_name":"awdl0"}},
                {{"_name":"en0","spairport_current_network_information":
                    {{"_name":"{name}","spairport_security_mode":"{security}"}}}}]}}]}}"#
        )
    }

    #[test]
    fn a_cancelled_wait_ends_at_once_and_an_answer_ends_it_too() {
        let mut calls = 0;
        let cancelled = wait_for_answer(
            || {
                calls += 1;
                cancel_location_wait();
                Access::Undecided
            },
            600,
            Duration::ZERO,
        );
        assert_eq!(cancelled, Err(CANCELLED.to_owned()));
        assert_eq!(calls, 1);
        assert_eq!(
            wait_for_answer(|| Access::Allowed, 5, Duration::ZERO),
            Ok(())
        );
        assert_eq!(
            wait_for_answer(|| Access::Undecided, 2, Duration::ZERO),
            Err(UNANSWERED.to_owned())
        );
    }

    #[test]
    fn the_connected_network_is_found_among_the_interfaces() {
        let found = connected(&profile("venue", "spairport_security_mode_wpa2_personal"));
        assert_eq!(found, Ok(("venue".to_owned(), false)));
        let open = connected(&profile("cafe", "spairport_security_mode_none"));
        assert_eq!(open, Ok(("cafe".to_owned(), true)));
    }

    #[test]
    fn what_a_stick_cannot_join_or_macos_hides_is_refused() {
        for refused in [
            profile("venue", "spairport_security_mode_wpa2_enterprise"),
            profile("venue", "spairport_security_mode_wep"),
            profile("<redacted>", "spairport_security_mode_wpa2_personal"),
            r#"{"SPAirPortDataType":[{"spairport_airport_interfaces":[{"_name":"en0"}]}]}"#
                .to_owned(),
            r#"{"SPAirPortDataType":[{}]}"#.to_owned(),
            "not json".to_owned(),
        ] {
            assert!(connected(&refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_hidden_name_sends_the_admin_to_the_location_settings() {
        let hidden = connected(&profile("<redacted>", "spairport_security_mode_none"));
        assert!(is_location_problem(&hidden.expect_err("hidden")));
        assert!(is_location_problem(DENIED) && is_location_problem(UNANSWERED));
        assert!(!is_location_problem(
            "This computer is not connected to a Wi-Fi network."
        ));
    }

    #[test]
    fn corewlan_security_is_judged_like_the_profiler_security() {
        assert_eq!(
            check("venue".into(), Security::Personal),
            Ok(("venue".into(), false))
        );
        assert_eq!(
            check("cafe".into(), Security::Open),
            Ok(("cafe".into(), true))
        );
        assert!(check("corp".into(), Security::Other).is_err());
        assert!(check("bad\u{fffd}".into(), Security::Open).is_err());
    }
}
