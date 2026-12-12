//! The Wi-Fi network this PC is on, so the admin can give the sticks the same one. On macOS see
//! `host_wifi_macos`. On Windows it asks the
//! Windows WLAN service through PowerShell: the unsafe calls stay out of our crates, no answer
//! depends on the system language, and the password never goes to a file.

use ck_protocol::WifiPassword;
use ck_protocol::wifi::{is_valid_password, is_valid_ssid};
use serde::Deserialize;

/// The connected network, as far as a stick can use it.
#[derive(Debug)]
pub struct HostWifi {
    pub ssid: String,
    /// The network does not announce its name.
    pub hidden: bool,
    /// None for an open network; the reason when there is no password a stick can use.
    pub password: Result<Option<WifiPassword>, &'static str>,
}

/// Asks which network this PC is connected to. The connection's own saved profile is read, so two
/// saved networks with the same name cannot be mixed up.
///
/// # Errors
/// A sentence for the admin: no Wi-Fi, not connected, or a network a stick cannot join.
pub fn host_wifi() -> Result<HostWifi, String> {
    if cfg!(target_os = "macos") {
        return crate::host_wifi_macos::host_wifi(true);
    }
    host_wifi_any()
}

/// Like [`host_wifi`], but on macOS it does not read the password, so the admin gets no keychain
/// prompt just to take the network's name.
///
/// # Errors
/// As [`host_wifi`].
pub fn host_wifi_name() -> Result<HostWifi, String> {
    if cfg!(target_os = "macos") {
        return crate::host_wifi_macos::host_wifi(false);
    }
    host_wifi_any()
}

/// Makes macOS ask whether Forge may use Location, which it requires before it shows Wi-Fi names.
/// Call it on the main thread, from the click that asks for the network, before [`host_wifi`] or
/// [`host_wifi_name`] run on another thread. Does nothing on other systems.
pub fn request_location_access() {
    if cfg!(target_os = "macos") {
        crate::host_wifi_macos::request_location();
    }
}

/// Stops a pending [`host_wifi`], [`host_wifi_name`] or [`list_host_wifi`] that waits for the macOS
/// Location answer; it then returns "Cancelled.". Does nothing on other systems.
pub fn cancel_location_wait() {
    if cfg!(target_os = "macos") {
        crate::host_wifi_macos::cancel_location_wait();
    }
}

/// The saved and nearby networks of this Mac for the picker. Scans, so call it off the window's
/// thread. Only macOS offers it: Windows has no language-independent list without extra code.
///
/// # Errors
/// A sentence for the admin: Location refused or unanswered, no Wi-Fi interface, or not macOS.
pub fn list_host_wifi() -> Result<Vec<ck_macos_wifi::Network>, String> {
    if cfg!(target_os = "macos") {
        return crate::host_wifi_macos::list();
    }
    Err("Listing Wi-Fi networks is available on macOS only.".to_owned())
}

/// The saved password of the named network. On macOS it need not be the connected one; elsewhere
/// the PC must be connected to it, as with [`host_wifi`].
///
/// # Errors
/// As [`host_wifi`].
pub fn host_wifi_password_of(ssid: &str) -> Result<HostWifi, String> {
    if cfg!(target_os = "macos") {
        return crate::host_wifi_macos::password_of(ssid);
    }
    host_wifi()
}

/// Whether an error from [`host_wifi`] is fixed in the macOS Location settings; the window then
/// offers [`open_location_settings`].
#[must_use]
pub fn is_location_problem(note: &str) -> bool {
    cfg!(target_os = "macos") && crate::host_wifi_macos::is_location_problem(note)
}

/// Opens System Settings at Privacy > Location Services. Does nothing on other systems.
pub fn open_location_settings() {
    if cfg!(target_os = "macos") {
        crate::host_wifi_macos::open_location_settings();
    }
}

fn host_wifi_any() -> Result<HostWifi, String> {
    if !cfg!(windows) {
        return Err(
            "Forge can read the Wi-Fi settings of this computer only on Windows and macOS."
                .to_owned(),
        );
    }
    parse(&powershell(&format!("{DESCRIBE}\n{CONNECTED}"))?)
}

/// What the script prints.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Answer {
    status: String,
    ssid: String,
    authentication: String,
    encryption: String,
    one_x: String,
    transition: String,
    hidden: String,
    key_type: String,
    protected: String,
    key: Option<String>,
}

fn parse(text: &str) -> Result<HostWifi, String> {
    // The parse error is dropped on purpose: it could quote the password.
    let answer: Answer = serde_json::from_str(text.trim())
        .map_err(|_| "Windows returned an unreadable response about the Wi-Fi.".to_owned())?;
    match answer.status.as_str() {
        "ok" => {}
        "none" => return Err("This computer has no working Wi-Fi adapter.".to_owned()),
        "disconnected" => {
            return Err("This computer is not connected to a Wi-Fi network.".to_owned());
        }
        "denied" => {
            return Err(
                "Windows refused the request. Please turn on Location in Windows settings \
                        (it controls access to Wi-Fi names), then try again."
                    .to_owned(),
            );
        }
        _ => return Err("Windows could not be queried about the Wi-Fi.".to_owned()),
    }
    // A name that is not UTF-8 arrives with replacement characters and would never match.
    if !is_valid_ssid(&answer.ssid) || answer.ssid.contains('\u{fffd}') {
        return Err("The name of this network cannot be stored on a stick.".to_owned());
    }
    let one_x = answer.one_x == "true";
    // Sticks get a WPA password or nothing: a company login, WEP or WPA3 only would never connect.
    let open = match answer.authentication.as_str() {
        "open" if answer.encryption == "none" && !one_x => true,
        "WPAPSK" | "WPA2PSK" if !one_x => false,
        "WPA3SAE" if answer.transition == "true" && !one_x => false,
        _ => {
            return Err(format!(
                "Sticks can join only open and WPA2 password networks, and \u{201c}{}\u{201d} is \
                 neither.",
                answer.ssid
            ));
        }
    };
    let password = if open {
        Ok(None)
    } else {
        match answer.key {
            // Without the right to read it, Windows hands back the encrypted key.
            _ if answer.protected != "false" => Err(
                "Windows provides the saved password only to an administrator. Please enter it, \
                 or run Forge as administrator.",
            ),
            Some(key) if answer.key_type == "passPhrase" && is_valid_password(&key) => {
                Ok(Some(WifiPassword::new(key)))
            }
            _ => Err("Windows has no saved password that a stick can use. Please enter it."),
        }
    };
    Ok(HostWifi {
        ssid: answer.ssid,
        hidden: answer.hidden == "true",
        password,
    })
}

/// Turns a saved Windows profile (XML) into the answer.
const DESCRIBE: &str = r"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false
function ConvertTo-CkAnswer([string]$ssid, [string]$xml) {
    $saved = ([xml]$xml).WLANProfile
    $security = $saved.MSM.security
    ConvertTo-Json -Compress -InputObject @{
        status = 'ok'; ssid = $ssid
        authentication = [string]$security.authEncryption.authentication
        encryption = [string]$security.authEncryption.encryption
        one_x = [string]$security.authEncryption.useOneX
        transition = [string]$security.authEncryption.transitionMode
        hidden = [string]$saved.SSIDConfig.nonBroadcast
        key_type = [string]$security.sharedKey.keyType
        protected = [string]$security.sharedKey.protected
        key = $security.sharedKey.keyMaterial
    }
}
";

/// Finds the connected interface and reads the profile it uses. The offsets are those of
/// `WLAN_INTERFACE_INFO_LIST` and `WLAN_CONNECTION_ATTRIBUTES`.
const CONNECTED: &str = r#"
try {
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class CkWlan {
    [DllImport("wlanapi.dll")] static extern uint WlanOpenHandle(uint version, IntPtr reserved, out uint used, out IntPtr handle);
    [DllImport("wlanapi.dll")] static extern uint WlanCloseHandle(IntPtr handle, IntPtr reserved);
    [DllImport("wlanapi.dll")] static extern uint WlanEnumInterfaces(IntPtr handle, IntPtr reserved, out IntPtr list);
    [DllImport("wlanapi.dll")] static extern uint WlanQueryInterface(IntPtr handle, ref Guid id, int code, IntPtr reserved, out uint size, out IntPtr data, IntPtr type);
    [DllImport("wlanapi.dll", CharSet = CharSet.Unicode)] static extern uint WlanGetProfile(IntPtr handle, ref Guid id, string name, IntPtr reserved, out IntPtr xml, ref uint flags, out uint access);
    [DllImport("wlanapi.dll")] static extern void WlanFreeMemory(IntPtr memory);

    // { status } or { "ok", name of the network, profile XML }.
    public static string[] Connected() {
        IntPtr handle; uint used;
        if (WlanOpenHandle(2, IntPtr.Zero, out used, out handle) != 0) return new[] { "none" };
        try {
            IntPtr list;
            if (WlanEnumInterfaces(handle, IntPtr.Zero, out list) != 0) return new[] { "none" };
            try {
                int count = Marshal.ReadInt32(list);
                for (int i = 0; i < count; i++) {
                    IntPtr entry = IntPtr.Add(list, 8 + i * 532);
                    byte[] raw = new byte[16];
                    Marshal.Copy(entry, raw, 0, 16);
                    // 1 is "connected".
                    if (Marshal.ReadInt32(entry, 528) != 1) continue;
                    Guid id = new Guid(raw);
                    uint size; IntPtr data;
                    // 7 asks for the current connection; 5 is "access denied".
                    uint asked = WlanQueryInterface(handle, ref id, 7, IntPtr.Zero, out size, out data, IntPtr.Zero);
                    if (asked == 5) return new[] { "denied" };
                    if (asked != 0) return new[] { "failed" };
                    try {
                        string name = Marshal.PtrToStringUni(IntPtr.Add(data, 8));
                        int length = Math.Min(Marshal.ReadInt32(data, 520), 32);
                        byte[] ssid = new byte[length];
                        Marshal.Copy(IntPtr.Add(data, 524), ssid, 0, length);
                        // 4 asks for the password in clear text.
                        uint flags = 4; uint access; IntPtr xml;
                        uint got = WlanGetProfile(handle, ref id, name, IntPtr.Zero, out xml, ref flags, out access);
                        if (got == 5) return new[] { "denied" };
                        if (got != 0) return new[] { "failed" };
                        try { return new[] { "ok", Encoding.UTF8.GetString(ssid), Marshal.PtrToStringUni(xml) }; }
                        finally { WlanFreeMemory(xml); }
                    } finally { WlanFreeMemory(data); }
                }
                return new[] { count == 0 ? "none" : "disconnected" };
            } finally { WlanFreeMemory(list); }
        } finally { WlanCloseHandle(handle, IntPtr.Zero); }
    }
}
'@
    try { $found = [CkWlan]::Connected() }
    catch {
        # Windows Server has no wlanapi.dll without its wireless feature.
        if ($_.Exception.GetBaseException() -isnot [System.DllNotFoundException]) { throw }
        $found = @('none')
    }
    if ($found[0] -eq 'ok') { ConvertTo-CkAnswer $found[1] $found[2] }
    else { ConvertTo-Json -Compress -InputObject @{ status = $found[0] } }
} catch {
    # No details: an error text could quote the profile and its password.
    ConvertTo-Json -Compress -InputObject @{ status = 'failed' }
}
"#;

fn powershell(script: &str) -> Result<String, String> {
    let mut command = ck_writer::powershell_command();
    command.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    let output = ck_writer::without_console_window(&mut command)
        .output()
        .map_err(|e| format!("PowerShell could not be started: {e}"))?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(authentication: &str, extra: &str) -> String {
        format!(
            r#"{{"status":"ok","ssid":"venue","authentication":"{authentication}","key_type":"passPhrase","protected":"false","key":"correct horse"{extra}}}"#
        )
    }

    #[test]
    fn only_networks_a_stick_can_join_are_taken() {
        let wifi = parse(&answer("WPA2PSK", "")).expect("WPA2");
        assert_eq!(wifi.ssid, "venue");
        let password = wifi.password.expect("usable").expect("a password");
        assert_eq!(password.expose(), "correct horse");

        let open = parse(&answer("open", r#","encryption":"none""#)).expect("open");
        assert_eq!(open.password, Ok(None));

        assert!(parse(&answer("WPA3SAE", r#","transition":"true""#)).is_ok());
        for refused in [
            answer("WPA3SAE", ""),
            answer("WPA2PSK", r#","one_x":"true""#),
            answer("WPA2", ""),
            answer("open", r#","encryption":"WEP""#),
            r#"{"status":"disconnected"}"#.to_owned(),
            "not json".to_owned(),
        ] {
            assert!(parse(&refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn an_encrypted_or_raw_key_is_never_used_as_the_password() {
        let protected = answer("WPA2PSK", "").replace(r#""false""#, r#""true""#);
        assert!(parse(&protected).expect("name").password.is_err());
        let raw = answer("WPA2PSK", "").replace("passPhrase", "networkKey");
        assert!(parse(&raw).expect("name").password.is_err());
    }

    #[cfg(windows)]
    #[test]
    fn the_script_reads_a_windows_profile() {
        let call = r#"ConvertTo-CkAnswer 'venue' '<WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1"><name>venue 2</name><SSIDConfig><nonBroadcast>true</nonBroadcast></SSIDConfig><MSM><security><authEncryption><authentication>WPA2PSK</authentication><encryption>AES</encryption><useOneX>false</useOneX></authEncryption><sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>correct horse</keyMaterial></sharedKey></security></MSM></WLANProfile>'"#;
        let printed = powershell(&format!("{DESCRIBE}\n{call}")).expect("PowerShell");
        let wifi = parse(&printed).expect("a network");
        assert!(wifi.hidden);
        assert!(wifi.password.expect("usable").is_some());
    }

    /// Whatever this machine's Wi-Fi is, the script must compile and give a known answer.
    #[cfg(windows)]
    #[test]
    fn the_script_runs_on_this_machine() {
        let printed = powershell(&format!("{DESCRIBE}\n{CONNECTED}")).expect("PowerShell");
        let answer: Answer = serde_json::from_str(printed.trim()).expect("JSON");
        assert!(
            ["ok", "none", "disconnected", "denied"].contains(&answer.status.as_str()),
            "{}",
            answer.status
        );
    }
}
