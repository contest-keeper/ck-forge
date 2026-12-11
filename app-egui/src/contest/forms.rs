//! The cards with the settings: `ContestForm`, `BrandingForm` and `NetworkForm` of the earlier
//! web window, and the limit of the stick key from `ContestPage`.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use ck_admin_core::{HostWifi, HubContest, Profile};
use ck_protocol::{
    Bookmark, Contest, FallbackPolicy, IdentityRequired, Platform, RecordingMode, Settings,
    UploadMode, Wifi, WifiPassword,
};
use eframe::egui::{self, Align, Layout, Ui, vec2};

use crate::theme::tokens;
use crate::widgets::{self, Btn, Input, field};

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
    /// The answer about this PC's Wi-Fi, while it is awaited.
    host: Option<Receiver<Result<HostWifi, String>>>,
    host_note: String,
    /// The answer with this Mac's saved and nearby networks, while it is awaited.
    listing: Option<Receiver<Result<Vec<ck_macos_wifi::Network>, String>>>,
    /// The networks the picker shows.
    choices: Vec<ck_macos_wifi::Network>,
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
    let button = Btn::new("Use the Wi-Fi this PC is on").small();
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

/// The password of the network above, unless that network is open. It is kept in `typed` only until the profile is
/// sent to the Hub.
fn wifi_password_ui(ui: &mut Ui, settings: &Settings, typed: &mut Typed) {
    if settings
        .wifi
        .as_ref()
        .is_some_and(|wifi| wifi.security != Some(ck_protocol::WifiSecurity::Open))
    {
        field(
            ui,
            "Wi-Fi password",
            Some(
                "Kept encrypted in the Hub when the profile is saved to it, never in the file. Leave empty to keep the one the Hub holds.",
            ),
            None,
            |ui, id| {
                // Locked while the lookup runs: its answer would overwrite a correction typed meanwhile.
                let waiting = typed.host.is_some();
                ui.add_enabled_ui(!waiting, |ui| {
                    Input::new(&mut typed.wifi_password)
                        .password()
                        .show(ui)
                        .labelled_by(id)
                })
                .inner
            },
        );
    }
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
        RecordingMode::Low => "Video (low quality)",
        RecordingMode::Standard => "Video (standard quality)",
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

/// As many columns of at least 240 points as fit and there are items for, filled row by row (the
/// CSS grid with `auto-fit`).
fn grid<T: Copy>(ui: &mut Ui, items: &[T], mut add: impl FnMut(&mut Ui, T)) {
    let gap = tokens(ui.ctx()).s.gap;
    let width = ui.available_width();
    let mut columns = 1_u8;
    while usize::from(columns) < items.len()
        && f32::from(columns + 1) * (240.0 + gap) - gap <= width
    {
        columns += 1;
    }
    let cell = (width - gap * f32::from(columns - 1)) / f32::from(columns);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        for row in items.chunks(usize::from(columns)) {
            ui.horizontal_top(|ui| {
                for item in row {
                    let top_down = Layout::top_down(Align::Min);
                    ui.allocate_ui_with_layout(vec2(cell, 0.0), top_down, |ui| {
                        ui.set_width(cell);
                        add(ui, *item);
                    });
                }
            });
        }
    });
}

/// A labelled line of text.
fn text_field(ui: &mut Ui, label: &str, hint: Option<&str>, text: &mut String) -> egui::Response {
    field(ui, label, hint, None, |ui, id| {
        Input::new(text).show(ui).labelled_by(id)
    })
}

/// A number field. While it has the keyboard it keeps what is typed; afterwards it shows what the
/// profile holds, so what is seen is what gets saved.
fn number_field(ui: &mut Ui, label: &str, hint: &str, held: String, apply: impl FnOnce(&str)) {
    let key = ui.make_persistent_id(("number", label));
    let mut text = ui.data(|data| data.get_temp(key)).unwrap_or(held);
    let response = text_field(ui, label, Some(hint), &mut text);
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

/// The card "Contest".
pub fn contest(
    ui: &mut Ui,
    profile: &mut Profile,
    revision: u64,
    hub: Option<&[HubContest]>,
    loading: bool,
) {
    let was = (
        profile.settings.contest.platform,
        profile.settings.contest.contest_id.clone(),
    );
    widgets::title(ui, "Contest");
    // Signed in with contests on the Hub: choose one, and its judge and number follow from it.
    // A local contest the Hub does not list stays editable by hand, also while its name passes a
    // Hub name on the way; clearing the name brings the list back. Kept until another profile is opened.
    let manual_key = ui.make_persistent_id(("contest-manual", revision));
    let mut manual = ui
        .data(|data| data.get_temp::<bool>(manual_key))
        .unwrap_or(false);
    if profile.settings.contest.name.is_empty() {
        manual = false;
    } else if hub.is_some_and(|contests| is_local_only(contests, &profile.settings.contest)) {
        manual = true;
    }
    ui.data_mut(|data| data.insert_temp(manual_key, manual));
    let listed = hub.filter(|contests| !contests.is_empty() && !manual);
    grid(ui, &[0, 1], |ui, at| match at {
        0 => {
            text_field(ui, "Profile name", None, &mut profile.name);
        }
        _ => {
            if let Some(contests) = listed {
                hub_contest_field(ui, &mut profile.settings, contests);
            } else if loading {
                widgets::skeleton(ui, &[(0.3, 12.0), (1.0, 30.0)]);
            } else {
                let hint = if hub.is_some() {
                    "There are no contests on the Hub yet. Please add one on the Contests page of the Hub."
                } else {
                    "Sign in to the Hub to select one of its contests."
                };
                text_field(
                    ui,
                    "Contest",
                    Some(hint),
                    &mut profile.settings.contest.name,
                );
            }
        }
    });
    if listed.is_none() && !loading {
        // Without the Hub the judge and the number are typed, as before.
        grid(ui, &[0, 1], |ui, at| match at {
            0 => platform_field(ui, &mut profile.settings.contest),
            _ => contest_id(ui, &mut profile.settings.contest),
        });
    }
    // The contest's page joins the bookmarks and becomes the home page, for the admin to change.
    ck_admin_core::follow_contest(profile, was.0, &was.1);
}

/// The contests of the Hub as a list to choose from. Choosing one sets the name, the judge and the
/// contest number of the profile from the contest's first round, and the stick's admin password
/// from the contest's password (as a hash).
fn hub_contest_field(ui: &mut Ui, settings: &mut Settings, contests: &[HubContest]) {
    let contest = &mut settings.contest;
    // The name alone is not enough: a profile with the same name but another judge or number is
    // not this contest until the admin chooses it, which sets the Hub's values.
    let current = contests
        .iter()
        .position(|c| c.name == contest.name && round_matches(c, contest));
    let mut chosen = current.unwrap_or(usize::MAX);
    let mut options: Vec<(usize, &str)> = contests
        .iter()
        .enumerate()
        .map(|(at, c)| (at, c.name.as_str()))
        .collect();
    if current.is_none() {
        options.insert(0, (usize::MAX, "Choose a contest"));
    }
    let mut hint = current
        .and_then(|at| contests[at].rounds.first())
        .map(|round| format!("{}, contest {}.", judge_name(&round.judge), round.round_id));
    if current.is_some_and(|at| contests[at].admin_password.is_some()) {
        // Without this the organiser would not know the sticks have a password, or where it is.
        let note = "Stick account: admin. Password: Hub contest page.";
        hint = Some(hint.map_or_else(|| note.to_owned(), |text| format!("{text} {note}")));
    }
    field(ui, "Contest", hint.as_deref(), None, |ui, id| {
        widgets::select(ui, "hub-contest", &mut chosen, &options).labelled_by(id);
    });
    if let Some(window) = current.and_then(|at| contests[at].window()) {
        // The Hub's UTC window follows the Hub, so an extension reaches the next build. A Hub
        // without times leaves the saved window alone.
        if settings.contest_window != Some(window) {
            settings.contest_window = Some(window);
        }
    }
    if let Some(at) = current {
        // Follows the Hub, also back to none: the stick then shows English first again.
        settings.notice_language = contests[at].notice_language();
    }
    if let Some(at) = current
        && settings.admin_password_hash.is_none()
    {
        // A profile saved before the contest had a password gets it once, without choosing again.
        // A failure is retried in the next frame and shown, so it is not mistaken for "no password".
        match hub_hash(&contests[at]) {
            Ok(hash) => settings.admin_password_hash = hash,
            Err(error) => {
                widgets::hint(ui, &error.to_string());
            }
        }
    }
    if current != Some(chosen).filter(|at| *at != usize::MAX) && chosen != usize::MAX {
        let picked = &contests[chosen];
        // Only the hash is kept; a contest without a password leaves the account as the image has it.
        // When hashing fails the choice is not taken, so the old settings stay together.
        match hub_hash(picked) {
            Ok(hash) => settings.admin_password_hash = hash,
            Err(error) => {
                widgets::hint(ui, &error.to_string());
                return;
            }
        }
        settings.contest_window = picked.window();
        settings.notice_language = picked.notice_language();
        let contest = &mut settings.contest;
        contest.name.clone_from(&picked.name);
        match picked.rounds.first() {
            Some(round) if round.judge == "vjudge" => {
                contest.platform = Platform::Vjudge;
                contest.contest_id = round.round_id.to_string();
            }
            Some(round) => {
                contest.platform = Platform::Codeforces;
                contest.contest_id = round.round_id.to_string();
            }
            None => {
                contest.platform = Platform::Other;
                contest.contest_id.clear();
            }
        }
    }
}

/// The hash of the contest's admin password, or `None` when the Hub sent none.
fn hub_hash(hub: &HubContest) -> Result<Option<String>, ck_admin_core::Error> {
    hub.admin_password
        .as_ref()
        .map(ck_admin_core::HubSecret::hash)
        .transpose()
}

/// Whether the profile names a contest that is not on the Hub.
fn is_local_only(contests: &[HubContest], contest: &Contest) -> bool {
    !contest.name.is_empty()
        && !contests
            .iter()
            .any(|c| c.name == contest.name && round_matches(c, contest))
}

/// Whether the profile already has the judge and number of the contest's first round.
fn round_matches(hub: &HubContest, contest: &Contest) -> bool {
    match hub.rounds.first() {
        Some(round) => {
            let platform = if round.judge == "vjudge" {
                Platform::Vjudge
            } else {
                Platform::Codeforces
            };
            contest.platform == platform && contest.contest_id == round.round_id.to_string()
        }
        None => contest.platform == Platform::Other && contest.contest_id.is_empty(),
    }
}

fn judge_name(judge: &str) -> &'static str {
    if judge == "vjudge" {
        "VJudge"
    } else {
        "Codeforces"
    }
}

/// The judge the contest is on. A platform an older profile has is kept in the list.
fn platform_field(ui: &mut Ui, contest: &mut Contest) {
    let mut options = vec![
        (Platform::Codeforces, "Codeforces"),
        (Platform::Vjudge, "VJudge"),
    ];
    for (platform, name) in [(Platform::Kilonova, "Kilonova"), (Platform::Other, "Other")] {
        if contest.platform == platform {
            options.push((platform, name));
        }
    }
    let hint = "Adds bookmark as home page.";
    field(ui, "Platform", Some(hint), None, |ui, id| {
        widgets::select(ui, "contest-platform", &mut contest.platform, &options).labelled_by(id);
    });
}

fn contest_id(ui: &mut Ui, contest: &mut Contest) {
    let id = contest.contest_id.trim();
    // Codeforces and VJudge number their contests with digits only, and a wrong number gives a
    // stick that opens a page that is not there.
    let numbered = matches!(contest.platform, Platform::Codeforces | Platform::Vjudge);
    let wrong = numbered && !id.chars().all(|c| c.is_ascii_digit());
    let (site, name) = match contest.platform {
        Platform::Vjudge => ("vjudge.net/contest/", "VJudge contest ID"),
        _ => ("codeforces.com/contest/", "Codeforces contest ID"),
    };
    let error = wrong.then(|| {
        format!("Please enter digits only, for example 1985. This is the number in {site}1985.")
    });
    let hint = format!("The number in {site}\u{2026}");
    field(
        ui,
        name,
        Some(hint.as_str()),
        error.as_deref(),
        |ui, label| {
            Input::new(&mut contest.contest_id)
                .invalid(wrong)
                .show(ui)
                .labelled_by(label);
        },
    );
}

/// The welcome text and the bookmarks. The house beside a bookmark makes it the home page.
pub fn welcome_and_bookmarks(ui: &mut Ui, settings: &mut Settings) {
    let branding = &mut settings.branding;
    field(
        ui,
        "Welcome text",
        Some("Shown at login."),
        None,
        |ui, id| {
            Input::new(&mut branding.welcome_text)
                .multiline(3)
                .show(ui)
                .labelled_by(id);
        },
    );
    ui.add_space(4.0);
    let mut add = false;
    ui.horizontal(|ui| {
        widgets::subtitle(ui, "Bookmarks");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            add = icon_button(ui, Glyph::Plus, "Add a bookmark").clicked();
        });
    });
    widgets::hint(ui, "Select the home button to set the start page.");
    let mut remove = None;
    for at in 0..branding.bookmarks.len() {
        let was_home = is_home(branding.home_page.as_deref(), &branding.bookmarks[at].url);
        let before = branding.bookmarks[at].url.clone();
        ui.push_id(("bookmark", at), |ui| {
            let row = bookmark_row(ui, &mut branding.bookmarks[at], was_home);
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
    Plus,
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
        Glyph::Plus => {
            painter.line_segment([c + vec2(-5.0, 0.0), c + vec2(5.0, 0.0)], stroke);
            painter.line_segment([c + vec2(0.0, -5.0), c + vec2(0.0, 5.0)], stroke);
        }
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

/// House, title and address in the proportion 1 to 2, then the button.
fn bookmark_row(ui: &mut Ui, bookmark: &mut Bookmark, home: bool) -> Row {
    let t = tokens(ui.ctx());
    let button = t.s.button_small;
    let third = (ui.available_width() - button - t.s.button_small - 3.0 * t.s.gap) / 3.0;
    ui.horizontal(|ui| {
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
        let remove = icon_button(ui, Glyph::Trash, "Remove bookmark").clicked();
        Row {
            remove,
            toggle_home,
        }
    })
    .inner
}

/// The name of a field that has no label on the screen.
fn name_for_readers(ui: &Ui, response: &egui::Response, name: &str) {
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(name));
}

/// The page "Connectivity": the sites, Wi-Fi, Bluetooth and USB storage.
pub fn connectivity(ui: &mut Ui, settings: &mut Settings, typed: &mut Typed) {
    widgets::card(ui, |ui| {
        ui.horizontal(|ui| {
            // The title draws its rule to the edge; leave room for the (i) or it spills out.
            ui.scope(|ui| {
                ui.set_max_width(ui.available_width() - 28.0);
                widgets::title(ui, "Allowed sites");
            });
            widgets::info(
                ui,
                "One site per line, e.g. .kilonova.ro. The leading dot lets its subdomains through.",
            );
        });
        field(ui, "Sites", None, None, |ui, id| {
            let sites = Input::new(&mut typed.domains)
                .multiline(4)
                .show(ui)
                .labelled_by(id);
            if sites.changed() {
                settings.network.allowed_domains = parse_domains(&typed.domains);
            }
        });
        // The box comes first, so Tab goes from it to the button; it is sized to leave the
        // button's room.
        ui.horizontal(|ui| {
            let button = Btn::new("Add a site").small();
            let room =
                ui.available_width() - button.natural_width(ui) - ui.spacing().item_spacing.x;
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
                    typed.domains = settings.network.allowed_domains.join(
                        "
",
                    );
                }
                typed.new_site.clear();
            }
        });
        // What a stick gets on top of the list: the sites of the bookmarks, and the ones judges
        // need for their anti-bot check. Shown so the admin sees the whole list.
        let added = ck_admin_core::added_sites(settings);
        if !added.is_empty() {
            widgets::hint(
                ui,
                "Also allowed, from the bookmarks and for judges' anti-bot checks:",
            );
            widgets::hint(ui, &added.join("   "));
        }
    });
    widgets::card(ui, |ui| {
        widgets::title(ui, "Wi-Fi and Bluetooth");
        let hint = "WPA2 or open only. Use a name no other network at the venue has.";
        if text_field(ui, "Network name (SSID)", Some(hint), &mut typed.ssid).changed() {
            limit(&mut typed.ssid, 32);
            settings.wifi = wifi_for(&typed.ssid);
            // The password was typed for the earlier name.
            typed.wifi_password.clear();
            typed.host_note.clear();
            // An answer still on its way would replace what was just typed.
            typed.host = None;
        }
        wifi_password_ui(ui, settings, typed);
        if cfg!(any(windows, target_os = "macos")) {
            host_wifi_ui(ui, settings, typed);
        }
        widgets::check(ui, &mut settings.block_bluetooth, "Block Bluetooth");
        ui.horizontal(|ui| {
            widgets::check(
                ui,
                &mut settings.allow_other_wifi,
                "Allow contestants to add other Wi-Fi networks",
            );
            widgets::info(
                ui,
                "Lets them add and edit networks, DNS included. Needs a Keeper OS image that supports it.",
            );
        });
    });
    widgets::card(ui, |ui| {
        widgets::title(ui, "USB storage");
        widgets::check(
            ui,
            &mut settings.block_usb_storage,
            "Block contestant USB storage",
        );
    });
    widgets::card(ui, |ui| network_fallback(ui, settings));
}

/// The card "Network fallback": whether a stick may open the venue network's rules to reach the
/// judges when the Hub and every judge stay unreachable. A profile without the setting shows off.
fn network_fallback(ui: &mut Ui, settings: &mut Settings) {
    widgets::title(ui, "Network fallback");
    let mut on = settings.fallback.as_ref().is_some_and(|f| f.enabled);
    ui.horizontal(|ui| {
        widgets::check(ui, &mut on, "Open a fallback when the judges cannot be reached");
        widgets::info(
            ui,
            "Only when the venue network is up, or gone without the contestant switching it off, and the Hub and every judge are unreachable. DNS is pinned and plain http is refused while it is open.",
        );
    });
    set_fallback_enabled(settings, on);
    if on {
        let held = settings
            .fallback
            .as_ref()
            .map_or(DEFAULT_FALLBACK_AFTER_S, |f| f.after_s);
        let hint = "Seconds both must stay unreachable first: 60 to 600.";
        number_field(
            ui,
            "Wait before opening (seconds)",
            hint,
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
pub fn identity_card(ui: &mut Ui, settings: &mut Settings) {
    widgets::card(ui, |ui| {
        widgets::title(ui, "Contestant sign-in");
        let options = [
            (IdentityRequired::None, "Nothing"),
            (IdentityRequired::Name, "Contestant name"),
            (IdentityRequired::Team, "Team name"),
        ];
        // One select, so a stick can never ask for both.
        field(
            ui,
            "Ask before the desktop appears",
            Some("Typed on the stick at startup."),
            None,
            |ui, id| {
                widgets::select(
                    ui,
                    "identity-required",
                    &mut settings.identity_required,
                    &options,
                )
                .labelled_by(id);
            },
        );
    });
}

/// The page "Screen recording".
pub fn recording_page(ui: &mut Ui, settings: &mut Settings) {
    widgets::card(ui, |ui| {
        widgets::title(ui, "Screen recording");
        mode_cards(ui, &mut settings.recording.mode);
        // Recordings always stay on the stick: drop any retention an older profile saved.
        settings.recording.retention_days = None;
    });
    // The mode cards never move: what a mode adds appears in its own card below them.
    if !recording_fields(settings.recording.mode).is_empty() {
        widgets::card(ui, |ui| {
            widgets::title(ui, "Recording settings");
            recording(ui, settings);
        });
    }
}

/// The four modes as equal cards in a row, two rows or one column, the same whatever is chosen.
fn mode_cards(ui: &mut Ui, mode: &mut RecordingMode) {
    let gap = 10.0;
    let across = ui.available_width() + gap;
    let columns: u8 = if across >= 760.0 {
        4
    } else if across >= 400.0 {
        2
    } else {
        1
    };
    let width = (across / f32::from(columns) - gap).floor();
    for row in RecordingMode::ALL.chunks(usize::from(columns)) {
        let height = row
            .iter()
            .map(|&m| widgets::choice_height(ui, mode_name(m), mode_text(m), width))
            .fold(0.0, f32::max);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &candidate in row {
                let chosen = *mode == candidate;
                let name = mode_name(candidate);
                if widgets::choice_sized(ui, chosen, name, mode_text(candidate), width, height)
                    .clicked()
                {
                    *mode = candidate;
                }
            }
        });
    }
}

fn recording(ui: &mut Ui, settings: &mut Settings) {
    let recording = &mut settings.recording;
    let fields = recording_fields(recording.mode);
    grid(ui, &fields, |ui, shown| match shown {
        RecordingField::StartDelay => {
            let held = recording.start_delay_s.to_string();
            let hint = "Keeps boot and login fast.";
            number_field(ui, "Start after (seconds)", hint, held, |text| {
                recording.start_delay_s = whole_number(text, 0);
            });
        }
        RecordingField::SnapshotInterval => {
            let held = recording.snapshot_interval_s.unwrap_or(10).to_string();
            let hint = "Seconds between pictures.";
            number_field(ui, "Snapshot every (seconds)", hint, held, |text| {
                recording.snapshot_interval_s = optional_count(text);
            });
        }
        RecordingField::Upload => {
            let options = [
                (UploadMode::Keep, "Keep on the stick"),
                (UploadMode::AfterContest, "Upload after the contest"),
                (UploadMode::DuringContest, "Upload during the contest"),
            ];
            field(ui, "Recording upload", None, None, |ui, id| {
                widgets::select(ui, "recording-upload", &mut recording.upload, &options)
                    .labelled_by(id);
            });
        }
    });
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
    fn a_contest_missing_from_the_hub_list_is_edited_by_hand() {
        let hub = HubContest {
            name: "Cup".to_owned(),
            rounds: Vec::new(),
            admin_password: None,
            starts_at: None,
            ends_at: None,
            notice_language: None,
        };
        let mut contest = Contest::default();
        assert!(!is_local_only(std::slice::from_ref(&hub), &contest));
        contest.name = "Cup".to_owned();
        contest.platform = Platform::Other;
        assert!(!is_local_only(std::slice::from_ref(&hub), &contest));
        // Same name, other number: not the Hub's contest, so the fields stay.
        contest.contest_id = "5".to_owned();
        assert!(is_local_only(std::slice::from_ref(&hub), &contest));
        contest.name = "Local".to_owned();
        assert!(is_local_only(&[hub], &contest));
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

    #[test]
    fn a_contest_with_the_same_name_but_another_judge_is_not_the_chosen_one() {
        let hub = HubContest {
            name: "Finals".to_owned(),
            rounds: vec![ck_admin_core::HubRound {
                judge: "vjudge".to_owned(),
                round_id: 200,
            }],
            admin_password: None,
            starts_at: None,
            ends_at: None,
            notice_language: None,
        };
        let mut contest = Contest {
            name: "Finals".to_owned(),
            platform: Platform::Codeforces,
            contest_id: "100".to_owned(),
            ..Contest::default()
        };
        assert!(!round_matches(&hub, &contest));
        contest.platform = Platform::Vjudge;
        contest.contest_id = "200".to_owned();
        assert!(round_matches(&hub, &contest));
    }
}
