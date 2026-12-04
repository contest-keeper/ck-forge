//! The Wi-Fi network this Mac is on. `system_profiler` names the connected network and its
//! security without special rights; the saved password comes from the login keychain through
//! `security`, which makes macOS ask the admin to allow it. Forge never stores that password.

use std::process::Command;

use ck_protocol::WifiPassword;
use ck_protocol::wifi::{is_valid_password, is_valid_ssid};
use serde_json::Value;

use crate::host_wifi::HostWifi;

/// `with_password` false skips the keychain, so no prompt appears when only the name is wanted.
pub(crate) fn host_wifi(with_password: bool) -> Result<HostWifi, String> {
    let output = Command::new("/usr/sbin/system_profiler")
        .args(["SPAirPortDataType", "-json"])
        .output()
        .map_err(|e| format!("macOS could not be asked about the Wi-Fi: {e}"))?;
    let (ssid, open) = connected(&String::from_utf8_lossy(&output.stdout))?;
    let password = if open {
        Ok(None)
    } else if !with_password {
        Err("The password was not asked for.")
    } else {
        keychain_password(&ssid)
    };
    Ok(HostWifi {
        ssid,
        // system_profiler does not say; a hidden network is joined like any other here.
        hidden: false,
        password,
    })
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
        return Err(
            "macOS hides the network name. Please turn on Location Services for \
                    Forge (System Settings, Privacy & Security), then try again."
                .to_owned(),
        );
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
    const REFUSED: &str = "macOS did not give the saved password. Please allow Forge to read it \
                           in the keychain prompt, or enter it.";
    let output = Command::new("/usr/bin/security")
        .args([
            "find-generic-password",
            "-D",
            "AirPort network password",
            "-wa",
        ])
        .arg(ssid)
        .output()
        .map_err(|_| REFUSED)?;
    if !output.status.success() {
        return Err(REFUSED);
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
}
