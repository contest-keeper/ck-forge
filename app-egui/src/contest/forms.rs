//! The cards with the settings: `ContestForm`, `BrandingForm` and `NetworkForm` of the earlier
//! web window, and the limit of the stick key from `ContestPage`.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use ck_admin_core::{HostWifi, Profile};
use ck_protocol::{
    Bookmark, FallbackPolicy, IdentityRequired, RecordingMode, Settings, UploadMode, Wifi,
    WifiPassword,
};
use eframe::egui::{self, Align, Layout, Ui, vec2};

use crate::kit;
use crate::theme::tokens;
use crate::widgets::{self, Btn, Input};

/// How wide a text box beside its label is.
/// Text inputs fill the value column of their row.
const FIELD: f32 = f32::INFINITY;

/// Text as it was typed, which is not always what the profile holds.
#[derive(Default)]
pub struct Typed {
    /// One site name per line.
    domains: String,
    /// An address typed to be added to the sites, before it is normalized.
    new_site: String,
    ssid: String,
    /// Typed for the network above. It is held here only until the profile is sent to the Hub, which keeps
    /// it encrypted; it never goes into the saved file.
    wifi_password: String,
    /// The Hub already holds a password for this network and the profile keeps it. An empty field
    /// then means "keep it"; without it an empty field means the network is open.
    password_saved: bool,
    /// A saved password was there when the profile came in: "Change" can be taken back.
    was_saved: bool,
    show_password: bool,
    /// The answer about this PC's Wi-Fi, while it is awaited.
    host: Option<Receiver<Result<HostWifi, String>>>,
    host_note: String,
    /// The answer with this Mac's saved and nearby networks, while it is awaited.
    listing: Option<Receiver<Result<Vec<ck_macos_wifi::Network>, String>>>,
    /// The networks the picker shows.
    choices: Vec<ck_macos_wifi::Network>,
}

/// A network that is not open has a password on the Hub, as far as the profile says.
fn has_saved_password(settings: &Settings) -> bool {
    settings.wifi.as_ref().is_some_and(|wifi| {
        !wifi.ssid.is_empty() && wifi.security != Some(ck_protocol::WifiSecurity::Open)
    })
}

impl Typed {
    /// The password typed for the Wi-Fi network. It stays until the Hub has taken it (`forget_wifi_password`), so
    /// a save that fails can be tried again.
    pub fn wifi_password(&self) -> Option<WifiPassword> {
        (!self.wifi_password.is_empty()).then(|| WifiPassword::new(self.wifi_password.clone()))
    }

    /// Whether a typed password would be lost with the profile on screen.
    pub fn has_wifi_password(&self) -> bool {
        !self.wifi_password.is_empty()
    }

    /// Whether this PC's Wi-Fi name or password is still being read. Save waits for it, so the answer is not
    /// lost when the typed values are replaced by the saved profile.
    pub fn is_reading_wifi(&self) -> bool {
        self.host.is_some()
    }

    /// The saved password is for another network, or gone.
    fn forget_saved(&mut self) {
        self.password_saved = false;
        self.was_saved = false;
    }

    pub fn forget_wifi_password(&mut self) {
        self.wifi_password.clear();
    }

    /// Takes the texts from a profile that was just taken in.
    pub fn read(profile: &Profile) -> Self {
        let settings = &profile.settings;
        Self {
            domains: settings.network.allowed_domains.join(
                "
",
            ),
            new_site: String::new(),
            ssid: settings
                .wifi
                .as_ref()
                .map_or_default(|wifi| wifi.ssid.clone()),
            wifi_password: String::new(),
            password_saved: has_saved_password(settings),
            was_saved: has_saved_password(settings),
            show_password: false,
            host: None,
            host_note: String::new(),
            listing: None,
            choices: Vec::new(),
        }
    }
}

/// The sites as the profile keeps them: one per non-empty line.
fn parse_domains(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// A typed site as the list stores it: lower case, no scheme, `www.`, port or path, with a leading
/// dot so the site and its subdomains match. Empty when blank.
fn normalize_site(text: &str) -> String {
    let text = text.trim().to_lowercase();
    // A scheme counts only at the very start, never inside a query string.
    let host = text
        .split_once("://")
        .map_or(text.as_str(), |(scheme, rest)| {
            if scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
            {
                rest
            } else {
                text.as_str()
            }
        });
    let host = host.split(['/', '?', '#']).next().unwrap_or_default();
    // Drop `user@` so pasted credentials never reach the list.
    let host = host.rsplit_once('@').map_or(host, |(_, rest)| rest);
    let host = host.rsplit_once(':').map_or(host, |(name, port)| {
        if port.bytes().all(|b| b.is_ascii_digit()) {
            name
        } else {
            host
        }
    });
    let host = host.trim_start_matches('.');
    let host = host.strip_prefix("www.").unwrap_or(host);
    if host.is_empty() {
        String::new()
    } else {
        format!(".{host}")
    }
}

fn optional_text(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The Wi-Fi settings for a typed name: none when it is empty. The password is never set here.
fn wifi_for(ssid: &str) -> Option<Wifi> {
    optional_text(ssid).map(|ssid| Wifi {
        ssid,
        password: None,
        security: None,
        hidden: false,
    })
}

/// Whether the profile already holds this network. Not the typed text: that may carry spaces the profile drops.
fn same_network(settings: &Settings, ssid: &str) -> bool {
    settings.wifi.as_ref().is_some_and(|wifi| wifi.ssid == ssid)
}

/// Puts this PC's network in the profile, never its password.
fn take_host_wifi(settings: &mut Settings, typed: &mut Typed, found: Result<HostWifi, String>) {
    typed.host_note = match found {
        Ok(wifi) => {
            // The password was typed for the earlier network; the same network keeps it.
            if !same_network(settings, &wifi.ssid) {
                typed.wifi_password.clear();
                typed.forget_saved();
            }
            typed.ssid.clone_from(&wifi.ssid);
            let password = match wifi.password {
                Ok(Some(password)) => {
                    password.expose().clone_into(&mut typed.wifi_password);
                    "Name and password taken.".to_owned()
                }
                Ok(None) => "Name taken. This network is open: it has no password.".to_owned(),
                Err(why) => format!("Name taken. {why}"),
            };
            settings.wifi = Some(Wifi {
                ssid: wifi.ssid,
                password: None,
                security: None,
                hidden: wifi.hidden,
            });
            if wifi.hidden {
                format!("{password} This network is hidden: the sticks will look for it by name.")
            } else {
                password
            }
        }
        Err(why) => why,
    };
}

/// Asks this PC on another thread; the answer comes back through `typed.host`.
fn ask_host(
    ui: &Ui,
    typed: &mut Typed,
    ask: impl FnOnce() -> Result<HostWifi, String> + Send + 'static,
) {
    let (sender, receiver) = channel();
    let ctx = ui.ctx().clone();
    std::thread::spawn(move || {
        // The page may be gone by now; then nobody needs the answer.
        let _ = sender.send(ask());
        ctx.request_repaint();
    });
    typed.host = Some(receiver);
}

/// The button that takes the network this PC is on, and what came of it.
fn host_wifi_ui(ui: &mut Ui, settings: &mut Settings, typed: &mut Typed) {
    if let Some(answer) = &typed.host {
        match answer.try_recv() {
            Ok(found) => {
                typed.host = None;
                take_host_wifi(settings, typed, found);
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => typed.host = None,
        }
    }
    let button = Btn::new("Use this PC's Wi-Fi").small();
    if button.enabled(typed.host.is_none()).show(ui).clicked() {
        // On the window's thread: macOS shows its Location question only from there.
        ck_admin_core::request_location_access();
        ask_host(ui, typed, ck_admin_core::host_wifi);
        typed.host_note.clear();
    }
    if typed.host.is_some() && Btn::new("Cancel").small().show(ui).clicked() {
        cancel_wait(typed);
    }
    if cfg!(target_os = "macos") {
        wifi_picker_ui(ui, settings, typed);
    }
}

/// What the lookup of this PC's Wi-Fi said, under the rows.
fn host_wifi_note(ui: &mut Ui, typed: &Typed) {
    if !typed.host_note.is_empty() {
        widgets::hint(ui, &typed.host_note);
    }
    if ck_admin_core::is_location_problem(&typed.host_note)
        && Btn::new("Open Location settings")
            .small()
            .show(ui)
            .clicked()
    {
        ck_admin_core::open_location_settings();
    }
}

/// Stops a pending macOS Location wait; the answer, if it still comes, is dropped.
fn cancel_wait(typed: &mut Typed) {
    ck_admin_core::cancel_location_wait();
    typed.host = None;
    typed.listing = None;
    "Cancelled.".clone_into(&mut typed.host_note);
}

/// What the picker says about one network's security.
fn security_label(security: ck_macos_wifi::Security) -> &'static str {
    match security {
        ck_macos_wifi::Security::Open => "open",
        ck_macos_wifi::Security::Personal => "WPA password",
        ck_macos_wifi::Security::Other => "not supported (enterprise, WEP or WPA3 only)",
        ck_macos_wifi::Security::Unknown => "security unknown",
    }
}

/// What the password field means, applied to the profile: a typed password is a WPA network, a
/// saved one is kept as the profile has it, and an empty field is an open network. Without this
/// rule an empty field meant "keep the Hub's password", which an open network cannot say.
fn sync_wifi_security(settings: &mut Settings, typed: &Typed) {
    let Some(wifi) = settings.wifi.as_mut() else {
        return;
    };
    match (typed.password_saved, typed.wifi_password.is_empty()) {
        (true, _) => {}
        (false, true) => wifi.security = Some(ck_protocol::WifiSecurity::Open),
        (false, false) => {
            if wifi.security == Some(ck_protocol::WifiSecurity::Open) {
                wifi.security = None;
            }
        }
    }
}

/// The password row of the network above. It is kept in `typed` only until the profile is sent to
/// the Hub, which keeps it encrypted.
fn wifi_password_ui(ui: &mut Ui, settings: &mut Settings, typed: &mut Typed) {
    if settings.wifi.is_none() {
        return;
    }
    kit::separator(ui);
    // Locked while the lookup runs: its answer would overwrite a correction typed meanwhile.
    let waiting = typed.host.is_some();
    if typed.password_saved {
        let hint = "Saved on the Hub. It is not shown here.";
        kit::form_row(ui, "Password", hint, |ui, _| {
            ui.add_enabled_ui(!waiting, |ui| {
                ui.horizontal(|ui| {
                    widgets::text(
                        ui,
                        "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}",
                    );
                    if Btn::new("Change").small().show(ui).clicked() {
                        typed.password_saved = false;
                    }
                    if Btn::new("Remove").small().show(ui).clicked() {
                        // The network has no password from now on.
                        typed.password_saved = false;
                        typed.wifi_password.clear();
                    }
                });
            });
        });
    } else {
        let hint = "Leave empty if the network has no password";
        kit::form_row(ui, "Password", hint, |ui, id| {
            ui.add_enabled_ui(!waiting, |ui| {
                ui.horizontal(|ui| {
                    let shown = typed.show_password;
                    let room = (ui.available_width() - 130.0).clamp(80.0, FIELD);
                    let mut input = Input::new(&mut typed.wifi_password).width(room);
                    if !shown {
                        input = input.password();
                    }
                    input.show(ui).labelled_by(id);
                    if Btn::new(if shown { "Hide" } else { "Show" })
                        .small()
                        .show(ui)
                        .clicked()
                    {
                        typed.show_password = !shown;
                    }
                    // Taking back "Change" or "Remove": an empty field would mean open.
                    if typed.was_saved
                        && typed.wifi_password.is_empty()
                        && Btn::new("Keep saved").small().show(ui).clicked()
                    {
                        typed.password_saved = true;
                    }
                });
            });
        });
    }
    sync_wifi_security(settings, typed);
}

/// The Wi-Fi settings for a picked network. The password is never set here, and a password network
/// keeps `security` unset (the stick's default is WPA-PSK): the password goes to the Hub only, and a
/// profile with a secured type and no password fails validation (`WifiPasswordMissing`).
fn wifi_from_choice(network: &ck_macos_wifi::Network) -> Wifi {
    Wifi {
        ssid: network.ssid.clone(),
        password: None,
        security: (network.security == ck_macos_wifi::Security::Open)
            .then_some(ck_protocol::WifiSecurity::Open),
        // macOS does not say whether a saved network is hidden.
        hidden: false,
    }
}

fn apply_choice(settings: &mut Settings, typed: &mut Typed, network: &ck_macos_wifi::Network) {
    // The password was typed for the earlier network; the same network keeps it.
    if !same_network(settings, &network.ssid) {
        typed.wifi_password.clear();
        typed.forget_saved();
    }
    typed.ssid.clone_from(&network.ssid);
    settings.wifi = Some(wifi_from_choice(network));
    // A pending "current network" answer would replace the chosen network when it arrives.
    typed.host = None;
    "Network chosen.".clone_into(&mut typed.host_note);
}

/// Lists this Mac's saved and nearby networks and lets the admin pick the one for the sticks
/// (a profile holds one network), then reads the picked network's password from the keychain.
fn wifi_picker_ui(ui: &mut Ui, settings: &mut Settings, typed: &mut Typed) {
    if let Some(answer) = &typed.listing {
        match answer.try_recv() {
            Ok(found) => {
                typed.listing = None;
                match found {
                    Ok(list) => {
                        typed.host_note = if list.is_empty() {
                            "No Wi-Fi networks were found.".to_owned()
                        } else {
                            String::new()
                        };
                        typed.choices = list;
                    }
                    Err(why) => typed.host_note = why,
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => typed.listing = None,
        }
    }
    let button = Btn::new("Choose from this Mac's networks").small();
    if button.enabled(typed.listing.is_none()).show(ui).clicked() {
        ck_admin_core::request_location_access();
        let (sender, receiver) = channel();
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let _ = sender.send(ck_admin_core::list_host_wifi());
            ctx.request_repaint();
        });
        typed.listing = Some(receiver);
        typed.host_note.clear();
    }
    if typed.listing.is_some() {
        widgets::hint(
            ui,
            "Looking for networks. macOS may ask for Location first.",
        );
        widgets::skeleton(ui, &[(1.0, 24.0), (1.0, 24.0), (0.8, 24.0)]);
        if Btn::new("Cancel").small().show(ui).clicked() {
            cancel_wait(typed);
        }
    }
    let mut picked = None;
    for network in &typed.choices {
        let usable = network.security != ck_macos_wifi::Security::Other;
        let place = match (network.known, network.nearby) {
            (true, true) => "saved, in range",
            (true, false) => "saved, not seen (out of range or hidden)",
            _ => "nearby",
        };
        let label = format!(
            "{} ({}, {place})",
            network.ssid,
            security_label(network.security)
        );
        if Btn::new(&label).small().enabled(usable).show(ui).clicked() {
            picked = Some(network.clone());
        }
    }
    if let Some(network) = picked {
        apply_choice(settings, typed, &network);
        if network.security != ck_macos_wifi::Security::Open {
            let ssid = network.ssid;
            ask_host(ui, typed, move || {
                ck_admin_core::host_wifi_password_of(&ssid)
            });
            "Network chosen. Reading its password; macOS may ask to allow it."
                .clone_into(&mut typed.host_note);
        }
    }
}

/// A required number: a whole number of at least `min`, otherwise `min`.
fn whole_number(text: &str, min: u64) -> u64 {
    text.parse().ok().filter(|n| *n >= min).unwrap_or(min)
}

/// An optional number: none when blank or too large. A typed zero is kept, so the profile's check
/// can say "at least 1" instead of the field emptying itself.
fn optional_count<N: std::str::FromStr>(text: &str) -> Option<N> {
    text.parse().ok()
}

/// Cuts typed text to `characters` (the `maxlength` of the earlier window).
fn limit(text: &mut String, characters: usize) {
    if let Some((at, _)) = text.char_indices().nth(characters) {
        text.truncate(at);
    }
}

/// Which recording settings matter for a mode, so only those are shown. Hidden settings keep their
/// values: switching the mode back brings them back as they were.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RecordingField {
    StartDelay,
    SnapshotInterval,
    Upload,
}

fn recording_fields(mode: RecordingMode) -> Vec<RecordingField> {
    use RecordingField as F;
    match mode {
        RecordingMode::Off => vec![],
        RecordingMode::Snapshots => {
            vec![F::StartDelay, F::SnapshotInterval, F::Upload]
        }
        _ => vec![F::StartDelay, F::Upload],
    }
}

fn mode_name(mode: RecordingMode) -> &'static str {
    match mode {
        RecordingMode::Off => "Off",
        RecordingMode::Snapshots => "Screenshots",
        RecordingMode::Low => "Video, low",
        RecordingMode::Standard => "Video, standard",
    }
}

fn mode_text(mode: RecordingMode) -> &'static str {
    match mode {
        RecordingMode::Off => "Nothing is recorded.",
        RecordingMode::Snapshots => "A picture every few seconds.",
        RecordingMode::Low => "Video, 1 frame a second, half size.",
        RecordingMode::Standard => "Video, 2 frames a second, full size.",
    }
}

/// A titled group of rows, as the boards have them.
fn titled<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    kit::section_label(ui, title);
    kit::group(ui, add)
}

/// The width of a text box or list beside its label.
fn narrow<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let width = ui.available_width().min(FIELD);
    ui.scope(|ui| {
        ui.set_max_width(width);
        add(ui)
    })
    .inner
}

/// A row with a line of text to edit.
fn text_row(ui: &mut Ui, label: &str, hint: &str, text: &mut String) -> egui::Response {
    kit::form_row(ui, label, hint, |ui, id| {
        Input::new(text)
            .width(ui.available_width().min(FIELD))
            .show(ui)
            .labelled_by(id)
    })
}

/// A row with an on/off switch at the right.
fn switch_row(ui: &mut Ui, label: &str, hint: &str, on: &mut bool) {
    kit::form_row(ui, label, hint, |ui, _| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            kit::switch(ui, on, label);
        });
    });
}

/// A row that only shows a value.
fn value_row(ui: &mut Ui, label: &str, hint: &str, value: &str, dim: bool) {
    kit::form_row(ui, label, hint, |ui, _| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let t = tokens(ui.ctx());
            let color = if dim { t.c.muted } else { t.c.text };
            ui.label(
                egui::RichText::new(value)
                    .font(crate::theme::font(crate::theme::Weight::Regular, t.s.rem))
                    .color(color),
            );
        });
    });
}

/// A number row. While it has the keyboard it keeps what is typed; afterwards it shows what the
/// profile holds, so what is seen is what gets saved.
fn number_row(ui: &mut Ui, label: &str, hint: &str, held: String, apply: impl FnOnce(&str)) {
    let key = ui.make_persistent_id(("number", label));
    let mut text = ui.data(|data| data.get_temp(key)).unwrap_or(held);
    let response = kit::form_row(ui, label, hint, |ui, id| {
        Input::new(&mut text)
            .width(ui.available_width().min(FIELD))
            .show(ui)
            .labelled_by(id)
    });
    if response.changed() {
        text.retain(|c| c.is_ascii_digit());
        apply(&text);
    }
    // Asked first: the context cannot be read while its data is being written.
    let focused = response.has_focus();
    ui.data_mut(|data| {
        if focused {
            data.insert_temp(key, text);
        } else {
            data.remove::<String>(key);
        }
    });
}

/// The page "General": the profile and the contestant login. The contest, team and site are not
/// here: they are chosen on the page "Sticks to write". `stored` says where the profile is kept.
pub fn general(ui: &mut Ui, profile: &mut Profile, stored: Option<&str>) {
    titled(ui, "Profile", |ui| {
        text_row(
            ui,
            "Name",
            "Only for you. Saved with the profile.",
            &mut profile.name,
        );
        kit::separator(ui);
        language_row(ui, &mut profile.settings);
        if let Some(stored) = stored {
            kit::separator(ui);
            value_row(ui, "Stored", "", stored, true);
        }
    });
    computer_name(ui, &mut profile.settings);
    identity_card(ui, &mut profile.settings);
}

/// The programming language, C++ first. It decides which bookmarks come with the profile.
fn language_row(ui: &mut Ui, settings: &mut Settings) {
    let mut options: Vec<(Option<usize>, &str)> = (ck_admin_core::LANGUAGES.iter().enumerate())
        .map(|(at, language)| (Some(at), language.name))
        .collect();
    options.push((None, "None"));
    let mut chosen = ck_admin_core::LANGUAGES
        .iter()
        .position(|language| Some(language.code) == settings.language.as_deref());
    kit::form_row(
        ui,
        "Language",
        "Adds its bookmarks. Chosen documents are set in Base image.",
        |ui, id| {
            narrow(ui, |ui| {
                let before = chosen;
                widgets::select(ui, "language", &mut chosen, &options).labelled_by(id);
                if chosen != before {
                    let code = chosen.map(|at| ck_admin_core::LANGUAGES[at].code);
                    ck_admin_core::set_language(settings, code);
                }
            });
        },
    );
}

/// The pattern of the computer name, with a preview made from the default team and site.
fn computer_name(ui: &mut Ui, settings: &mut Settings) {
    let defaults = Settings::default();
    titled(ui, "Stick naming", |ui| {
        let preview = ck_protocol::render_computer_name(
            &settings.branding.computer_name_pattern,
            &defaults.team,
            &defaults.site,
            1,
        );
        let hint = format!("{{team}} and {{site}} come from the sticks page. Preview: {preview}");
        kit::form_row(ui, "Computer name", &hint, |ui, id| {
            Input::new(&mut settings.branding.computer_name_pattern)
                .mono()
                .width(ui.available_width().min(FIELD))
                .show(ui)
                .labelled_by(id)
        });
    });
}

/// The welcome text row of the desktop group.
pub fn welcome_text(ui: &mut Ui, settings: &mut Settings) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        widgets::strong(ui, "Welcome text");
        kit::info_icon(ui, "Shown at login");
    });
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        let text = Input::new(&mut settings.branding.welcome_text)
            .multiline(2)
            .width(ui.available_width() - 12.0)
            .show(ui);
        name_for_readers(ui, &text, "Welcome text");
    });
    ui.add_space(8.0);
}

/// The bookmarks group. The house beside a bookmark makes it the home page.
pub fn bookmarks(ui: &mut Ui, settings: &mut Settings) {
    let language = settings.language.as_deref();
    let branding = &mut settings.branding;
    kit::section_label_note(ui, "Bookmarks", "House icon: start page");
    kit::group(ui, |ui| bookmark_rows(ui, branding, language));
}

fn bookmark_rows(ui: &mut Ui, branding: &mut ck_protocol::Branding, language: Option<&str>) {
    let mut add = false;
    let mut remove = None;
    for at in 0..branding.bookmarks.len() {
        let was_home = is_home(branding.home_page.as_deref(), &branding.bookmarks[at].url);
        let before = branding.bookmarks[at].url.clone();
        ui.push_id(("bookmark", at), |ui| {
            let tag = ck_admin_core::bookmark_tag(language, &branding.bookmarks[at].url);
            let row = bookmark_row(ui, &mut branding.bookmarks[at], was_home, tag);
            remove = remove.or(row.remove.then_some(at));
            if row.toggle_home {
                let url = &branding.bookmarks[at].url;
                branding.home_page = if was_home { None } else { optional_text(url) };
            }
        });
        // Typing in the home bookmark moves the home page with it.
        let url = &branding.bookmarks[at].url;
        if was_home && *url != before {
            branding.home_page = optional_text(url);
        }
    }
    if let Some(at) = remove {
        if is_home(branding.home_page.as_deref(), &branding.bookmarks[at].url) {
            branding.home_page = None;
        }
        branding.bookmarks.remove(at);
    }
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        add = Btn::new("+ Add a bookmark").small().show(ui).clicked();
    });
    ui.add_space(6.0);
    if add {
        // Empty, for the admin to fill in; the check reports it until it has a title and a link.
        branding.bookmarks.push(Bookmark {
            title: String::new(),
            url: String::new(),
        });
    }
}

/// Whether a bookmark's address is the home page. An empty address never is.
fn is_home(home: Option<&str>, url: &str) -> bool {
    !url.trim().is_empty() && home == Some(url.trim())
}

/// What a click in a bookmark row asked for.
struct Row {
    remove: bool,
    toggle_home: bool,
}

#[derive(Clone, Copy)]
enum Glyph {
    Trash,
}

/// A square button with only an icon, named for screen readers and in a tooltip.
fn icon_button(ui: &mut Ui, glyph: Glyph, label: &str) -> egui::Response {
    let t = tokens(ui.ctx());
    let size = t.s.button_small;
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), egui::Sense::click());
    let radius = if t.classic() { 0 } else { t.s.radius };
    let fill = if response.hovered() {
        t.c.soft
    } else {
        egui::Color32::TRANSPARENT
    };
    let painter = ui.painter();
    painter.rect_filled(rect, radius, fill);
    painter.rect_stroke(
        rect,
        radius,
        egui::Stroke::new(1.0, t.c.line_strong),
        egui::StrokeKind::Inside,
    );
    let c = rect.center();
    let stroke = egui::Stroke::new(1.5, t.c.text);
    match glyph {
        Glyph::Trash => {
            painter.line_segment([c + vec2(-6.0, -4.0), c + vec2(6.0, -4.0)], stroke);
            painter.add(egui::Shape::line(
                vec![
                    c + vec2(-2.0, -4.0),
                    c + vec2(-2.0, -6.5),
                    c + vec2(2.0, -6.5),
                    c + vec2(2.0, -4.0),
                ],
                stroke,
            ));
            painter.rect_stroke(
                egui::Rect::from_min_max(c + vec2(-4.5, -3.0), c + vec2(4.5, 6.5)),
                1.0,
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.line_segment([c + vec2(-1.5, -0.5), c + vec2(-1.5, 4.0)], stroke);
            painter.line_segment([c + vec2(1.5, -0.5), c + vec2(1.5, 4.0)], stroke);
        }
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}

/// The house button: filled when the bookmark is the home page.
fn house(ui: &mut Ui, on: bool) -> egui::Response {
    let t = tokens(ui.ctx());
    let size = t.s.button_small;
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), egui::Sense::click());
    let radius = if t.classic() { 0 } else { t.s.radius };
    let fill = if on {
        t.c.accent_soft
    } else if response.hovered() {
        t.c.soft
    } else {
        egui::Color32::TRANSPARENT
    };
    let edge = if on { t.c.accent } else { t.c.line };
    let painter = ui.painter();
    painter.rect_filled(rect, radius, fill);
    painter.rect_stroke(
        rect,
        radius,
        egui::Stroke::new(1.0, edge),
        egui::StrokeKind::Inside,
    );
    let color = if on { t.c.accent } else { t.c.muted };
    let c = rect.center();
    let stroke = egui::Stroke::new(1.5, color);
    let roof = vec![
        c + vec2(-6.5, -0.5),
        c + vec2(0.0, -6.5),
        c + vec2(6.5, -0.5),
    ];
    let body = egui::Rect::from_min_max(c + vec2(-4.5, -0.5), c + vec2(4.5, 6.0));
    if on {
        painter.rect_filled(body, 1.0, color);
    } else {
        painter.rect_stroke(body, 1.0, stroke, egui::StrokeKind::Inside);
    }
    painter.line(roof, stroke);
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, "Home page"));
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Home page")
}

/// The room of the tag after the address: the language's name, or "Added".
const TAG_WIDTH: f32 = 56.0;

/// House, title and address in the proportion 1 to 2, then the button.
fn bookmark_row(ui: &mut Ui, bookmark: &mut Bookmark, home: bool, tag: &str) -> Row {
    let t = tokens(ui.ctx());
    let button = t.s.button_small;
    let third =
        (ui.available_width() - 24.0 - button - t.s.button_small - TAG_WIDTH - 4.0 * t.s.gap) / 3.0;
    ui.add_space(4.0);
    let row = ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.spacing_mut().item_spacing.x = t.s.gap;
        let toggle_home = house(ui, home).clicked();
        let title = Input::new(&mut bookmark.title)
            .placeholder("Title")
            .width(third)
            .show(ui);
        name_for_readers(ui, &title, "Bookmark title");
        let url = Input::new(&mut bookmark.url)
            .placeholder("https://\u{2026}")
            .width(2.0 * third)
            .show(ui);
        name_for_readers(ui, &url, "Bookmark address");
        ui.allocate_ui(vec2(TAG_WIDTH, button), |ui| {
            ui.centered_and_justified(|ui| widgets::hint(ui, tag));
        });
        let remove = icon_button(ui, Glyph::Trash, "Remove bookmark").clicked();
        Row {
            remove,
            toggle_home,
        }
    });
    ui.add_space(4.0);
    kit::separator(ui);
    row.inner
}

/// The name of a field that has no label on the screen.
fn name_for_readers(ui: &Ui, response: &egui::Response, name: &str) {
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(name));
}

/// The page "Network": Wi-Fi, the sites a stick may open, the bookmarks and the fallback.
pub fn connectivity(ui: &mut Ui, settings: &mut Settings, typed: &mut Typed) {
    titled(ui, "Wi-Fi", |ui| {
        let hint = if cfg!(any(windows, target_os = "macos")) {
            "Or fill everything from the network this computer is on."
        } else {
            "Use a name no other network at the venue has."
        };
        kit::form_row(ui, "Network name (SSID)", hint, |ui, id| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if cfg!(any(windows, target_os = "macos")) {
                    host_wifi_ui(ui, settings, typed);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let width = ui.available_width().min(FIELD);
                    let name = Input::new(&mut typed.ssid)
                        .width(width)
                        .show(ui)
                        .labelled_by(id);
                    if name.changed() {
                        limit(&mut typed.ssid, 32);
                        settings.wifi = wifi_for(&typed.ssid);
                        // The password was typed, or saved, for the earlier name.
                        typed.wifi_password.clear();
                        typed.forget_saved();
                        typed.host_note.clear();
                        // An answer still on its way would replace what was just typed.
                        typed.host = None;
                    }
                });
            });
        });
        wifi_password_ui(ui, settings, typed);
        kit::separator(ui);
        switch_row(
            ui,
            "Let contestants add other Wi-Fi networks",
            "Off: they cannot add or edit networks, including DNS. Needs a Keeper OS image that supports it.",
            &mut settings.allow_other_wifi,
        );
    });
    host_wifi_note(ui, typed);
    allowed_sites(ui, settings, typed);
    bookmarks(ui, settings);
    titled(ui, "Fallback", |ui| network_fallback(ui, settings));
}

/// The page "Devices": what a stick blocks.
pub fn devices(ui: &mut Ui, settings: &mut Settings) {
    titled(ui, "Devices", |ui| {
        switch_row(ui, "Block Bluetooth", "", &mut settings.block_bluetooth);
        kit::separator(ui);
        switch_row(
            ui,
            "Block contestant USB storage",
            "",
            &mut settings.block_usb_storage,
        );
    });
}

/// The group "Allowed sites": one per line, and a box to add one from a pasted address.
fn allowed_sites(ui: &mut Ui, settings: &mut Settings, typed: &mut Typed) {
    // A stick also gets the sites of the bookmarks and the ones judges need for their anti-bot check.
    let added = ck_admin_core::added_sites(settings);
    let mut note = ".example.org also lets subdomains through.".to_owned();
    if !added.is_empty() {
        note = format!("{note} Also allowed: {}", added.join(", "));
    }
    kit::section_label_note(ui, "Allowed sites", &note);
    kit::group(ui, |ui| {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            let sites = Input::new(&mut typed.domains)
                .multiline(4)
                .width(ui.available_width() - 12.0)
                .show(ui);
            name_for_readers(ui, &sites, "Allowed sites, one per line");
            if sites.changed() {
                settings.network.allowed_domains = parse_domains(&typed.domains);
            }
        });
        ui.add_space(4.0);
        kit::separator(ui);
        ui.add_space(4.0);
        // The box comes first, so Tab goes from it to the button; it is sized to leave the
        // button's room.
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            let button = Btn::new("Add a site").small();
            let room = ui.available_width()
                - button.natural_width(ui)
                - ui.spacing().item_spacing.x
                - 12.0;
            let site = Input::new(&mut typed.new_site)
                .placeholder("Paste an address, e.g. https://www.kilonova.ro/problems")
                .width(room)
                .show(ui);
            name_for_readers(ui, &site, "Site to add");
            let site_name = normalize_site(&typed.new_site);
            let add = ui.add_enabled_ui(!site_name.is_empty(), |ui| button.show(ui).clicked());
            if add.inner {
                if !settings.network.allowed_domains.contains(&site_name) {
                    settings.network.allowed_domains.push(site_name);
                    typed.domains = settings.network.allowed_domains.join("\n");
                }
                typed.new_site.clear();
            }
        });
        ui.add_space(4.0);
    });
}

/// Whether a stick may open the venue network's rules to reach the judges when the Hub and every
/// judge stay unreachable. A profile without the setting shows off.
fn network_fallback(ui: &mut Ui, settings: &mut Settings) {
    let mut on = settings.fallback.as_ref().is_some_and(|f| f.enabled);
    switch_row(
        ui,
        "Open a fallback when the judges cannot be reached",
        "Only when the venue network is up, or gone without the contestant switching it off, and the Hub and every judge are unreachable. DNS is pinned and plain http is refused while it is open.",
        &mut on,
    );
    set_fallback_enabled(settings, on);
    if on {
        kit::separator(ui);
        let held = settings
            .fallback
            .as_ref()
            .map_or(DEFAULT_FALLBACK_AFTER_S, |f| f.after_s);
        number_row(
            ui,
            "Wait before opening (seconds)",
            "Seconds both must stay unreachable first: 60 to 600.",
            held.to_string(),
            |text| {
                set_fallback_delay(settings, text);
            },
        );
    }
}

// The range a stick accepts (ck-protocol validation); it exports no constants for it.
const MIN_FALLBACK_AFTER_S: u16 = 60;
const MAX_FALLBACK_AFTER_S: u16 = 600;
const DEFAULT_FALLBACK_AFTER_S: u16 = 120;

/// Switches the fallback on or off and keeps what else the policy holds (delay, resolvers).
fn set_fallback_enabled(settings: &mut Settings, on: bool) {
    match &mut settings.fallback {
        Some(policy) => policy.enabled = on,
        None if on => {
            settings.fallback = Some(FallbackPolicy {
                enabled: true,
                after_s: DEFAULT_FALLBACK_AFTER_S,
                resolvers: Vec::new(),
            });
        }
        None => {}
    }
}

/// Sets the typed delay, held inside the range a stick accepts. A blank field keeps the old value.
fn set_fallback_delay(settings: &mut Settings, text: &str) {
    if let (Some(policy), Ok(seconds)) = (&mut settings.fallback, text.parse::<u16>()) {
        policy.after_s = seconds.clamp(MIN_FALLBACK_AFTER_S, MAX_FALLBACK_AFTER_S);
    }
}

/// What a stick asks for before the desktop appears.
fn identity_card(ui: &mut Ui, settings: &mut Settings) {
    titled(ui, "Contestant login", |ui| {
        let options = [
            (IdentityRequired::None, "Nothing"),
            (IdentityRequired::Name, "Contestant name"),
            (IdentityRequired::Team, "Team name"),
        ];
        // One select, so a stick can never ask for both.
        kit::form_row(
            ui,
            "Ask contestants for",
            "Name or team, typed before the desktop appears.",
            |ui, id| {
                narrow(ui, |ui| {
                    widgets::select(
                        ui,
                        "identity-required",
                        &mut settings.identity_required,
                        &options,
                    )
                    .labelled_by(id);
                });
            },
        );
    });
}

/// The group "Stick identity": the name and the USB label.
pub fn stick_identity(ui: &mut Ui, settings: &mut Settings) {
    titled(ui, "Stick identity", |ui| {
        text_row(ui, "Display name", "", &mut settings.branding.display_name);
        kit::separator(ui);
        kit::form_row(
            ui,
            "USB label",
            "At most 11 characters, FAT rules.",
            |ui, id| {
                Input::new(&mut settings.branding.usb_label)
                    .mono()
                    .width(ui.available_width().min(FIELD))
                    .show(ui)
                    .labelled_by(id)
            },
        );
    });
}

/// The group "More": what the profile fixes without a choice, folded away.
pub fn more(ui: &mut Ui, settings: &Settings, hub: &str, body: impl FnOnce(&mut Ui)) {
    titled(ui, "More", |ui| {
        let password = if settings.admin_password_hash.is_some() {
            "hash only"
        } else {
            "image default"
        };
        kit::disclosure_row(ui, "more-admin", "Admin account password", password, |ui| {
            widgets::hint(
                ui,
                "Comes from the contest on the Hub. Kept as a hash, never shown.",
            );
        });
        kit::separator(ui);
        kit::disclosure_row(ui, "more-fixed", "Fixed by Forge", "4", |ui| {
            let heartbeat = format!("Every {} seconds", settings.api.heartbeat_s);
            for (label, value) in [
                ("Heartbeat to the Hub", heartbeat.as_str()),
                ("Hub address", hub),
                ("Stick key window", "None"),
                ("Recordings", "Stay on the stick"),
            ] {
                ui.horizontal(|ui| {
                    ui.add_space(0.0);
                    widgets::hint(ui, label);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        widgets::text(ui, value);
                    });
                });
            }
        });
        kit::separator(ui);
        kit::disclosure_row(ui, "more-file", "Profile file", "", body);
    });
}

/// The page "Screen recording".
pub fn recording_page(ui: &mut Ui, settings: &mut Settings) {
    titled(ui, "Screen recording", |ui| {
        mode_cards(ui, &mut settings.recording.mode);
        // Recordings always stay on the stick: drop any retention an older profile saved.
        settings.recording.retention_days = None;
    });
    if !recording_fields(settings.recording.mode).is_empty() {
        titled(ui, "Recording settings", |ui| recording(ui, settings));
    }
}

/// The four modes in one segmented control, with one line under it about the one that is chosen.
fn mode_cards(ui: &mut Ui, mode: &mut RecordingMode) {
    let options = RecordingMode::ALL.map(|candidate| (candidate, mode_name(candidate)));
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        kit::segmented(ui, mode, &options);
        kit::info_icon(ui, mode_text(*mode));
    });
    ui.add_space(8.0);
}

fn recording(ui: &mut Ui, settings: &mut Settings) {
    let recording = &mut settings.recording;
    let fields = recording_fields(recording.mode);
    for (at, shown) in fields.iter().enumerate() {
        if at > 0 {
            kit::separator(ui);
        }
        match shown {
            RecordingField::StartDelay => {
                let held = recording.start_delay_s.to_string();
                number_row(
                    ui,
                    "Start after (seconds)",
                    "Keeps boot and login fast.",
                    held,
                    |text| {
                        recording.start_delay_s = whole_number(text, 0);
                    },
                );
            }
            RecordingField::SnapshotInterval => {
                let held = recording.snapshot_interval_s.unwrap_or(10).to_string();
                number_row(
                    ui,
                    "Snapshot every (seconds)",
                    "Seconds between pictures.",
                    held,
                    |text| {
                        recording.snapshot_interval_s = optional_count(text);
                    },
                );
            }
            RecordingField::Upload => {
                let options = [
                    (UploadMode::Keep, "Keep on the stick"),
                    (UploadMode::AfterContest, "Upload after the contest"),
                    (UploadMode::DuringContest, "Upload during the contest"),
                ];
                kit::form_row(ui, "Recording upload", "", |ui, id| {
                    narrow(ui, |ui| {
                        widgets::select(ui, "recording-upload", &mut recording.upload, &options)
                            .labelled_by(id);
                    });
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fallback_switch_keeps_the_delay_and_the_delay_stays_in_range() {
        let mut settings = Settings::default();
        assert_eq!(settings.fallback, None);
        set_fallback_enabled(&mut settings, false);
        assert_eq!(settings.fallback, None, "off must not write a policy");
        set_fallback_enabled(&mut settings, true);
        set_fallback_delay(&mut settings, "300");
        set_fallback_enabled(&mut settings, false);
        let policy = settings.fallback.clone().unwrap();
        assert!(!policy.enabled);
        assert_eq!(policy.after_s, 300);
        set_fallback_delay(&mut settings, "5");
        assert_eq!(settings.fallback.as_ref().unwrap().after_s, 60);
        set_fallback_delay(&mut settings, "9999");
        assert_eq!(settings.fallback.as_ref().unwrap().after_s, 600);
        set_fallback_delay(&mut settings, "");
        assert_eq!(settings.fallback.as_ref().unwrap().after_s, 600);
    }

    #[test]
    fn the_sites_are_one_per_line_without_blanks() {
        assert_eq!(
            parse_domains(" codeforces.com \n\n  example.org\n"),
            ["codeforces.com", "example.org"]
        );
    }

    #[test]
    fn a_typed_site_is_stored_with_a_leading_dot_and_nothing_else() {
        assert_eq!(
            normalize_site(" https://WWW.Kilonova.ro:443/problems?x=1 "),
            ".kilonova.ro"
        );
        assert_eq!(normalize_site(".codeforces.com"), ".codeforces.com");
        assert_eq!(normalize_site("https://user@example.org/p"), ".example.org");
        assert_eq!(normalize_site("  "), "");
        assert_eq!(
            normalize_site("example.org/path?next=https://other.example"),
            ".example.org"
        );
    }

    #[test]
    fn only_the_recording_settings_of_the_mode_are_shown() {
        assert!(recording_fields(RecordingMode::Off).is_empty());
        let snapshot = RecordingField::SnapshotInterval;
        assert!(recording_fields(RecordingMode::Snapshots).contains(&snapshot));
        let low = recording_fields(RecordingMode::Low);
        assert!(low.len() == 2 && !low.contains(&snapshot));
    }

    #[test]
    fn an_empty_wifi_password_means_open_a_typed_one_wpa_and_a_saved_one_is_kept() {
        use ck_protocol::WifiSecurity::{Open, WpaPsk};
        let security = |settings: &Settings| settings.wifi.as_ref().and_then(|w| w.security);
        let mut profile = Profile::template();
        profile.settings.wifi = wifi_for("venue");

        // Nothing typed, nothing saved: open, and that is a valid profile without a password.
        let mut typed = Typed::default();
        sync_wifi_security(&mut profile.settings, &typed);
        assert_eq!(security(&profile.settings), Some(Open));
        assert!(
            !profile
                .problems()
                .iter()
                .any(|problem| matches!(problem, ck_protocol::Problem::WifiPasswordMissing))
        );

        // Typed: a WPA network, which the stick's default security is.
        typed.wifi_password = "correct horse battery".to_owned();
        sync_wifi_security(&mut profile.settings, &typed);
        assert_eq!(security(&profile.settings), None);

        // Saved on the Hub and untouched: the profile stays as it is, even with an empty field.
        let mut kept = Typed {
            password_saved: true,
            ..Typed::default()
        };
        profile.settings.wifi.as_mut().expect("wifi").security = Some(WpaPsk);
        sync_wifi_security(&mut profile.settings, &kept);
        assert_eq!(security(&profile.settings), Some(WpaPsk));
        // Removing it makes the network open.
        kept.password_saved = false;
        sync_wifi_security(&mut profile.settings, &kept);
        assert_eq!(security(&profile.settings), Some(Open));
    }

    #[test]
    fn a_profile_that_comes_in_knows_whether_a_password_is_saved() {
        let mut profile = Profile::template();
        assert!(!Typed::read(&profile).password_saved, "wired: no network");
        profile.settings.wifi = wifi_for("venue");
        assert!(Typed::read(&profile).password_saved);
        profile.settings.wifi.as_mut().expect("wifi").security =
            Some(ck_protocol::WifiSecurity::Open);
        assert!(!Typed::read(&profile).password_saved);
    }

    #[test]
    fn a_picked_network_keeps_the_profile_valid_until_the_password_is_typed() {
        let pick = |security| ck_macos_wifi::Network {
            ssid: "venue".to_owned(),
            security,
            known: true,
            nearby: true,
        };
        let secured = wifi_from_choice(&pick(ck_macos_wifi::Security::Personal));
        assert_eq!(secured.security, None);
        let open = wifi_from_choice(&pick(ck_macos_wifi::Security::Open));
        assert_eq!(open.security, Some(ck_protocol::WifiSecurity::Open));
        for wifi in [secured, open] {
            let mut settings = Profile::template().settings;
            settings.wifi = Some(wifi);
            assert!(
                !settings
                    .validate()
                    .contains(&ck_protocol::Problem::WifiPasswordMissing)
            );
        }
    }

    #[test]
    fn choosing_a_network_drops_a_pending_current_network_answer() {
        let mut settings = Profile::template().settings;
        let mut typed = Typed::read(&Profile::template());
        let (sender, receiver) = channel();
        typed.host = Some(receiver);
        let _ = sender.send(Err("late".to_owned()));
        let network = ck_macos_wifi::Network {
            ssid: "B".to_owned(),
            security: ck_macos_wifi::Security::Personal,
            known: true,
            nearby: true,
        };
        "password of the earlier network".clone_into(&mut typed.wifi_password);
        apply_choice(&mut settings, &mut typed, &network);
        assert!(typed.host.is_none());
        assert!(
            !typed.has_wifi_password(),
            "A's password must not be sent for B"
        );
        "typed for B".clone_into(&mut typed.wifi_password);
        // Typed with spaces, the profile holds the trimmed name: it is still the same network.
        " B ".clone_into(&mut typed.ssid);
        apply_choice(&mut settings, &mut typed, &network);
        assert!(
            typed.has_wifi_password(),
            "choosing the same network again keeps its password"
        );
        assert_eq!(settings.wifi.expect("chosen").ssid, "B");
    }

    #[test]
    fn a_pending_lookup_holds_back_saving_until_it_is_answered_or_cancelled() {
        let mut typed = Typed::read(&Profile::template());
        assert!(!typed.is_reading_wifi());
        let (_sender, receiver) = channel();
        typed.host = Some(receiver);
        assert!(typed.is_reading_wifi());
        cancel_wait(&mut typed);
        assert!(!typed.is_reading_wifi());
    }

    #[test]
    fn this_pcs_password_fills_the_field_and_never_the_profile() {
        let mut settings = Profile::template().settings;
        let mut typed = Typed::read(&Profile::template());
        let found = |ssid: &str, password| {
            Ok(HostWifi {
                ssid: ssid.to_owned(),
                hidden: false,
                password,
            })
        };
        take_host_wifi(
            &mut settings,
            &mut typed,
            found("A", Ok(Some(WifiPassword::new("correct horse")))),
        );
        assert_eq!(typed.wifi_password, "correct horse");
        assert_eq!(settings.wifi.as_ref().expect("taken").password, None);
        take_host_wifi(&mut settings, &mut typed, found("B", Err("refused")));
        assert!(
            !typed.has_wifi_password(),
            "A's password must not be sent for B"
        );
        assert_eq!(settings.wifi.expect("taken").ssid, "B");
    }

    #[test]
    fn the_typed_wifi_password_stays_until_it_is_forgotten() {
        let mut typed = Typed::read(&Profile::template());
        assert!(
            typed.wifi_password().is_none(),
            "nothing typed, nothing sent"
        );
        "correct horse".clone_into(&mut typed.wifi_password);
        assert!(typed.has_wifi_password());
        assert!(typed.wifi_password().is_some());
        assert!(
            typed.wifi_password().is_some(),
            "kept, so a failed save can be tried again"
        );
        typed.forget_wifi_password();
        assert!(typed.wifi_password().is_none());
    }

    #[test]
    fn an_empty_wifi_name_means_no_wifi_and_the_password_is_never_set() {
        assert_eq!(wifi_for("  "), None);
        let wifi = wifi_for(" venue ").expect("a network");
        assert_eq!(wifi.ssid, "venue");
        assert!(wifi.password.is_none());
    }

    #[test]
    fn numbers_fall_back_and_text_is_cut_at_its_length() {
        assert_eq!(whole_number("", 1), 1);
        assert_eq!(whole_number("0", 1), 1);
        assert_eq!(whole_number("90", 1), 90);
        assert_eq!(optional_count::<u32>("0"), Some(0));
        assert_eq!(optional_count::<u32>("7"), Some(7));
        let mut label = "\u{103}".repeat(12);
        limit(&mut label, 11);
        assert_eq!(label.chars().count(), 11);
    }

    #[test]
    fn only_a_filled_in_bookmark_address_can_be_the_home_page() {
        assert!(is_home(Some("https://a.example"), " https://a.example "));
        assert!(!is_home(Some("https://a.example"), "https://b.example"));
        assert!(!is_home(Some(""), ""));
        assert!(!is_home(None, "https://a.example"));
    }
}
