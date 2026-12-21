//! The cards with the settings: `ContestForm`, `BrandingForm` and `NetworkForm` of the earlier
//! web window, and the limit of the stick key from `ContestPage`.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use ck_admin_core::{HostWifi, Profile};
use ck_protocol::{
    Bookmark, FallbackPolicy, IdentityRequired, RecordingMode, Settings, UploadMode, Wifi,
    WifiPassword,
};
use eframe::egui::{self, Align, Layout, Ui, vec2};

use crate::contest::lists::{self, ListInput, Spec};
use crate::i18n::{tr, trf};
use crate::kit::{self, Icon, ListRow};
use crate::theme::tokens;
use crate::widgets::{self, Btn, Input, Tone};

/// How wide a text box beside its label is.
/// Text inputs fill the value column of their row.
const FIELD: f32 = f32::INFINITY;

/// Text as it was typed, which is not always what the profile holds.
#[derive(Default)]
// Independent flags of the form, not states of one thing.
#[allow(clippy::struct_excessive_bools)]
pub struct Typed {
    /// What is typed beside the allowed sites and the bookmarks.
    pub(super) sites: ListInput,
    pub(super) marks: ListInput,
    ssid: String,
    /// Typed for the network above. It is held here only until the profile is sent to the Hub, which keeps
    /// it encrypted; it never goes into the saved file.
    wifi_password: String,
    /// The Hub already holds a password for this network and the profile keeps it. An empty field
    /// then means "keep it"; without it an empty field means the network is open.
    password_saved: bool,
    /// A saved password was there when the profile came in: "Change" can be taken back.
    was_saved: bool,
    /// The network has a password that this computer did not give out, so an empty field does not mean open.
    password_missing: bool,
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

    /// Whether the network needs a password that nobody has typed yet. Save waits for it: the stick could never join.
    pub fn needs_wifi_password(&self) -> bool {
        self.password_missing && !self.password_saved && self.wifi_password.is_empty()
    }

    /// The saved password is for another network, or gone.
    fn forget_saved(&mut self) {
        self.password_missing = false;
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
            sites: ListInput::default(),
            marks: ListInput::default(),
            ssid: settings
                .wifi
                .as_ref()
                .map_or_default(|wifi| wifi.ssid.clone()),
            wifi_password: String::new(),
            password_saved: has_saved_password(settings),
            was_saved: has_saved_password(settings),
            password_missing: false,
            show_password: false,
            host: None,
            host_note: String::new(),
            listing: None,
            choices: Vec::new(),
        }
    }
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
            typed.password_missing = wifi.password.is_err();
            let password = match wifi.password {
                Ok(Some(password)) => {
                    password.expose().clone_into(&mut typed.wifi_password);
                    tr("forms.wifi_name_password_taken").to_owned()
                }
                Ok(None) => tr("forms.wifi_name_taken_open").to_owned(),
                Err(why) => trf("forms.wifi_name_taken_why", &[("why", &why)]),
            };
            settings.wifi = Some(Wifi {
                ssid: wifi.ssid,
                password: None,
                security: None,
                hidden: wifi.hidden,
            });
            if wifi.hidden {
                trf("forms.wifi_hidden", &[("before", &password)])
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
    let label = if cfg!(target_os = "macos") {
        tr("forms.copy_mac_wifi")
    } else {
        tr("forms.copy_pc_wifi")
    };
    let button = Btn::new(label).small();
    if button.enabled(typed.host.is_none()).show(ui).clicked() {
        // On the window's thread: macOS shows its Location question only from there.
        ck_admin_core::request_location_access();
        ask_host(ui, typed, ck_admin_core::host_wifi);
        typed.host_note.clear();
    }
    if typed.host.is_some() && Btn::new(tr("common.cancel")).small().show(ui).clicked() {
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
        && Btn::new(tr("forms.open_location_settings"))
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
    tr("forms.cancelled").clone_into(&mut typed.host_note);
}

/// What the picker says about one network's security.
fn security_label(security: ck_macos_wifi::Security) -> &'static str {
    match security {
        ck_macos_wifi::Security::Open => tr("forms.security_open"),
        ck_macos_wifi::Security::Personal => tr("forms.security_wpa"),
        ck_macos_wifi::Security::Other => tr("forms.security_other"),
        ck_macos_wifi::Security::Unknown => tr("forms.security_unknown"),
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
        (false, true) if typed.password_missing => wifi.security = None,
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
        let hint = tr("forms.password_saved_hint");
        kit::form_row(ui, tr("forms.password"), hint, |ui, _| {
            ui.add_enabled_ui(!waiting, |ui| {
                ui.horizontal(|ui| {
                    widgets::text(
                        ui,
                        "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}",
                    );
                    if Btn::new(tr("forms.change")).small().show(ui).clicked() {
                        typed.password_saved = false;
                    }
                    if Btn::new(tr("common.remove")).small().show(ui).clicked() {
                        // The network has no password from now on.
                        typed.password_saved = false;
                        typed.wifi_password.clear();
                    }
                });
            });
        });
    } else {
        let hint = if typed.needs_wifi_password() {
            tr("forms.password_needed_hint")
        } else {
            tr("forms.password_empty_hint")
        };
        kit::form_row(ui, tr("forms.password"), hint, |ui, id| {
            ui.add_enabled_ui(!waiting, |ui| {
                ui.horizontal(|ui| {
                    let shown = typed.show_password;
                    let room = (ui.available_width() - 130.0).clamp(80.0, FIELD);
                    let mut input = Input::new(&mut typed.wifi_password).width(room);
                    if !shown {
                        input = input.password();
                    }
                    input.show(ui).labelled_by(id);
                    if Btn::new(if shown {
                        tr("forms.hide")
                    } else {
                        tr("forms.show")
                    })
                    .small()
                    .show(ui)
                    .clicked()
                    {
                        typed.show_password = !shown;
                    }
                    // Taking back "Change" or "Remove": an empty field would mean open.
                    if typed.was_saved
                        && typed.wifi_password.is_empty()
                        && Btn::new(tr("forms.keep_saved")).small().show(ui).clicked()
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
    typed.password_missing = network.security == ck_macos_wifi::Security::Personal;
    settings.wifi = Some(wifi_from_choice(network));
    // A pending "current network" answer would replace the chosen network when it arrives.
    typed.host = None;
    tr("forms.network_chosen").clone_into(&mut typed.host_note);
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
                            tr("forms.no_networks").to_owned()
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
    let button = Btn::new(tr("forms.choose_mac_network")).small();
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
        widgets::hint(ui, tr("forms.looking_for_networks"));
        widgets::skeleton(ui, &[(1.0, 24.0), (1.0, 24.0), (0.8, 24.0)]);
        if Btn::new(tr("common.cancel")).small().show(ui).clicked() {
            cancel_wait(typed);
        }
    }
    let mut picked = None;
    for network in &typed.choices {
        let usable = network.security != ck_macos_wifi::Security::Other;
        let place = match (network.known, network.nearby) {
            (true, true) => tr("forms.place_saved_in_range"),
            (true, false) => tr("forms.place_saved_not_seen"),
            _ => tr("forms.place_nearby"),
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
            tr("forms.network_chosen_reading").clone_into(&mut typed.host_note);
        }
    }
}

/// Cuts typed text to `characters` (the `maxlength` of the earlier window).
fn limit(text: &mut String, characters: usize) {
    if let Some((at, _)) = text.char_indices().nth(characters) {
        text.truncate(at);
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
    titled(ui, tr("forms.profile"), |ui| {
        text_row(
            ui,
            tr("forms.name"),
            tr("forms.name_hint"),
            &mut profile.name,
        );
        if let Some(stored) = stored {
            kit::separator(ui);
            value_row(ui, tr("forms.stored"), "", stored, true);
        }
    });
    computer_name(ui, &mut profile.settings);
    identity_card(ui, &mut profile.settings);
}

/// The programming language, C++ first. It decides which bookmarks come with the profile.
fn language_select(ui: &mut Ui, settings: &mut Settings, note: &mut String) {
    let mut options: Vec<(Option<usize>, &str)> = (ck_admin_core::LANGUAGES.iter().enumerate())
        .map(|(at, language)| (Some(at), language.name))
        .collect();
    options.push((None, tr("forms.language_none")));
    let mut chosen = ck_admin_core::LANGUAGES
        .iter()
        .position(|language| Some(language.code) == settings.language.as_deref());
    let before = chosen;
    ui.allocate_ui(vec2(170.0, tokens(ui.ctx()).s.control), |ui| {
        widgets::select(ui, "language", &mut chosen, &options);
    });
    if chosen != before {
        let code = chosen.map(|at| ck_admin_core::LANGUAGES[at].code);
        let mut draft = settings.clone();
        ck_admin_core::set_language(&mut draft, code);
        let after = draft.branding.bookmarks.len();
        if after > MAX_BOOKMARKS && after > settings.branding.bookmarks.len() {
            *note = trf(
                "forms.language_too_many_bookmarks",
                &[("max", &MAX_BOOKMARKS)],
            );
        } else {
            *settings = draft;
            note.clear();
        }
    }
}

/// The pattern of the computer name, with a preview made from the default team and site.
fn computer_name(ui: &mut Ui, settings: &mut Settings) {
    let defaults = Settings::default();
    titled(ui, tr("forms.stick_naming"), |ui| {
        let preview = ck_protocol::render_computer_name(
            &settings.branding.computer_name_pattern,
            &defaults.team,
            &defaults.site,
            1,
        );
        let hint = trf("forms.computer_name_hint", &[("preview", &preview)]);
        kit::form_row(ui, tr("forms.computer_name"), &hint, |ui, id| {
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
        widgets::strong(ui, tr("forms.welcome_text"));
        kit::info_icon(ui, tr("forms.welcome_hint"));
    });
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        let text = Input::new(&mut settings.branding.welcome_text)
            .multiline(2)
            .width(ui.available_width() - 12.0)
            .show(ui);
        name_for_readers(ui, &text, tr("forms.welcome_text"));
    });
    ui.add_space(8.0);
}

/// Whether a bookmark's address is the home page. An empty address never is.
fn is_home(home: Option<&str>, url: &str) -> bool {
    !url.trim().is_empty() && home == Some(url.trim())
}

/// The house button: filled when the bookmark is the home page.
fn house(ui: &mut Ui, on: bool) -> egui::Response {
    let t = tokens(ui.ctx());
    let size = t.s.control;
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
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, tr("forms.home_page"))
    });
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tr("forms.home_page"))
}

/// Most bookmarks a profile takes in this editor; the protocol sets no limit, a list this long is
/// already more than a browser bar can show.
pub const MAX_BOOKMARKS: usize = 50;

/// A typed "name and address" as a bookmark: the address is the last word, the name what comes
/// before it, or the site when there is none.
fn parse_bookmark(text: &str) -> Option<Bookmark> {
    let text = text.trim();
    let (title, url) = text.rsplit_once(char::is_whitespace).unwrap_or(("", text));
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    let title = title.trim();
    let title = if title.is_empty() {
        ck_admin_core::site_of(url).map_or_else(
            || url.to_owned(),
            |site| site.trim_start_matches('.').to_owned(),
        )
    } else {
        title.to_owned()
    };
    Some(Bookmark {
        title,
        url: url.to_owned(),
    })
}

/// The tag of a bookmark: where it came from, and whether the stick shows it from its own disk.
fn bookmark_tag_text(language: Option<&str>, url: &str) -> String {
    match ck_admin_core::bookmark_tag(language, url) {
        "Added" => tr("forms.tag_added").to_owned(),
        name if url.starts_with("file:") => trf("forms.tag_offline", &[("name", &name)]),
        name => trf("forms.tag_online", &[("name", &name)]),
    }
}

/// The page "Bookmarks": the language, and the bookmarks every stick's browser shows.
pub fn bookmarks_page(ui: &mut Ui, settings: &mut Settings, typed: &mut Typed) {
    section_head(
        ui,
        tr("forms.bookmarks"),
        tr("forms.bookmarks_hint"),
        |ui| language_select(ui, settings, &mut typed.marks.note),
    );
    let language = settings.language.clone();
    // The contest's round: first in the list (follow_contest keeps it there), so marked as pinned.
    let round = ck_admin_core::contest_url(settings.contest.platform, &settings.contest.contest_id);
    let branding = &mut settings.branding;
    let spec = Spec {
        id: "all-bookmarks",
        title: tr("forms.bookmarks"),
        noun: "forms.bookmarks_count",
        cap: MAX_BOOKMARKS,
        add_hint: tr("forms.bookmark_add_hint"),
        add_label: tr("forms.bookmark_add"),
        add_name: tr("forms.bookmark_add_name"),
        search_hint: tr("forms.bookmark_search"),
        full: tr("forms.bookmarks_full"),
        first: 3,
    };
    let total = branding.bookmarks.len();
    let visible: Vec<usize> = (0..total)
        .filter(|at| {
            let b = &branding.bookmarks[*at];
            lists::matches(&typed.marks.search, &[&b.title, &b.url])
        })
        .collect();
    let mut remove = None;
    let mut toggle = None;
    let add = {
        let home = branding.home_page.clone();
        let bookmarks = &branding.bookmarks;
        lists::list_card(
            ui,
            &mut typed.marks,
            &spec,
            total,
            total,
            &visible,
            |ui, at| {
                let b = &bookmarks[at];
                let pinned = round.as_ref() == Some(&b.url);
                let tag = if pinned {
                    tr("forms.tag_pinned").to_owned()
                } else {
                    bookmark_tag_text(language.as_deref(), &b.url)
                };
                let on = is_home(home.as_deref(), &b.url);
                let sub = if b.url.is_empty() {
                    tr("forms.no_address")
                } else {
                    b.url.as_str()
                };
                ui.push_id(("bookmark", at), |ui| {
                    let (_, ()) = ListRow::new(&b.title, sub)
                        .icon(Icon::Document)
                        .show(ui, |ui| {
                            if kit::icon_button(
                                ui,
                                Icon::Close,
                                &trf("forms.bookmark_remove", &[("title", &b.title)]),
                            )
                            .clicked()
                            {
                                remove = Some(at);
                            }
                            widgets::pill(ui, if pinned { Tone::Ok } else { Tone::Off }, &tag);
                            if house(ui, on).clicked() {
                                toggle = Some(at);
                            }
                        });
                });
            },
        )
    };
    if let Some(at) = toggle {
        let url = branding.bookmarks[at].url.clone();
        let was_home = is_home(branding.home_page.as_deref(), &url);
        branding.home_page = if was_home { None } else { optional_text(&url) };
    }
    if let Some(at) = remove {
        if is_home(branding.home_page.as_deref(), &branding.bookmarks[at].url) {
            branding.home_page = None;
        }
        branding.bookmarks.remove(at);
    }
    if add {
        match parse_bookmark(&typed.marks.add) {
            Some(bookmark) if branding.bookmarks.iter().any(|b| b.url == bookmark.url) => {
                tr("forms.bookmark_duplicate").clone_into(&mut typed.marks.note);
            }
            Some(bookmark) => {
                branding.bookmarks.push(bookmark);
                typed.marks.add.clear();
            }
            None => {}
        }
    }
}

/// The name of a field that has no label on the screen.
fn name_for_readers(ui: &Ui, response: &egui::Response, name: &str) {
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(name));
}

/// A section heading with a line under it, and an action at the right edge of the heading line.
pub(super) fn section_head(ui: &mut Ui, title: &str, desc: &str, action: impl FnOnce(&mut Ui)) {
    // The same heading as the groups that have no action, so every section starts alike.
    widgets::row(
        ui,
        |ui| {
            // Rows as high as their text: the title and its line read as one block.
            ui.spacing_mut().interact_size.y = 0.0;
            kit::section_label(ui, title);
            if !desc.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(2.0);
                    widgets::hint(ui, desc);
                });
            }
        },
        action,
    );
}

/// The page "Network": Wi-Fi, the sites a stick may open, and the fallback. It fits one page.
pub fn network(ui: &mut Ui, settings: &mut Settings, typed: &mut Typed) {
    section_head(ui, "Wi-Fi", "", |ui| {
        if cfg!(any(windows, target_os = "macos")) {
            host_wifi_ui(ui, settings, typed);
        }
    });
    kit::group(ui, |ui| {
        kit::form_row(ui, tr("forms.network_name"), "", |ui, id| {
            let name = Input::new(&mut typed.ssid)
                .width(ui.available_width().min(FIELD))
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
        wifi_password_ui(ui, settings, typed);
        kit::separator(ui);
        switch_row(
            ui,
            tr("forms.allow_other_wifi"),
            "",
            &mut settings.allow_other_wifi,
        );
    });
    host_wifi_note(ui, typed);
    section_head(
        ui,
        tr("forms.allowed_sites"),
        tr("forms.allowed_sites_hint"),
        |_| {},
    );
    allowed_sites(ui, settings, typed);
    kit::group(ui, |ui| network_fallback(ui, settings));
}

/// A row with a title, one line of explanation and a switch.
fn hinted_switch(ui: &mut Ui, label: &str, hint: &str, on: &mut bool) {
    let (response, ()) = ListRow::new(label, hint).show(ui, |ui| {
        kit::switch(ui, on, label);
    });
    if response.clicked() {
        *on = !*on;
    }
}

/// The page "Devices": what a stick blocks.
pub fn devices(ui: &mut Ui, settings: &mut Settings) {
    section_head(ui, tr("forms.devices"), "", |_| {});
    kit::group(ui, |ui| {
        hinted_switch(
            ui,
            tr("forms.block_bluetooth"),
            tr("forms.block_bluetooth_hint"),
            &mut settings.block_bluetooth,
        );
        kit::separator(ui);
        hinted_switch(
            ui,
            tr("forms.block_usb"),
            tr("forms.block_usb_hint"),
            &mut settings.block_usb_storage,
        );
    });
}

/// Where an allowed site comes from, in words: the contest's judge, the language's references, a
/// bookmark, or the admin.
fn site_source(settings: &Settings, site: &str) -> String {
    let covers = |other: &str| {
        let (a, b) = (site.trim_start_matches('.'), other.trim_start_matches('.'));
        a == b || a.ends_with(&format!(".{b}"))
    };
    let judge = ck_admin_core::contest_url(settings.contest.platform, "1")
        .and_then(|u| ck_admin_core::site_of(&u));
    if judge.as_deref().is_some_and(covers) {
        return tr("forms.source_contest").to_owned();
    }
    let language = ck_admin_core::LANGUAGES
        .iter()
        .find(|l| Some(l.code) == settings.language.as_deref());
    if let Some(language) = language
        && language
            .bookmarks
            .iter()
            .filter_map(|(_, url)| ck_admin_core::site_of(url))
            .any(|s| covers(&s))
    {
        return trf("forms.source_language", &[("language", &language.name)]);
    }
    if settings
        .branding
        .bookmarks
        .iter()
        .filter_map(|b| ck_admin_core::site_of(&b.url))
        .any(|s| covers(&s))
    {
        return tr("forms.source_bookmark").to_owned();
    }
    if ck_admin_core::ALWAYS_ALLOWED_DOMAINS
        .iter()
        .any(|d| covers(d))
    {
        return tr("forms.source_built_in").to_owned();
    }
    tr("forms.source_admin").to_owned()
}

/// Why a typed site cannot be added, or the site as the list stores it.
fn site_to_add(settings: &Settings, text: &str) -> Result<String, String> {
    let site = normalize_site(text);
    if site.is_empty() {
        return Err(tr("forms.site_empty").to_owned());
    }
    if settings.network.allowed_domains.contains(&site)
        || ck_admin_core::added_sites(settings).contains(&site)
    {
        return Err(tr("forms.site_duplicate").to_owned());
    }
    ck_protocol::validate_allowed_site(&site).map_err(|error| error.to_string())?;
    Ok(site)
}

/// The group "Allowed websites": the sites the admin added, then the ones the stick gets anyway
/// (from the bookmarks and the judges' anti-bot check), which cannot be removed here.
fn allowed_sites(ui: &mut Ui, settings: &mut Settings, typed: &mut Typed) {
    let added = ck_admin_core::added_sites(settings);
    let own = settings.network.allowed_domains.len();
    let total = own + added.len();
    let rows: Vec<(String, bool)> = settings
        .network
        .allowed_domains
        .iter()
        .map(|site| (site.clone(), true))
        .chain(added.into_iter().map(|site| (site, false)))
        .collect();
    let visible: Vec<usize> = (0..total)
        .filter(|at| lists::matches(&typed.sites.search, &[&rows[*at].0]))
        .collect();
    let spec = Spec {
        id: "all-sites",
        title: tr("forms.allowed_sites"),
        noun: "forms.sites_count",
        cap: ck_protocol::MAX_ALLOWED_SITES,
        add_hint: tr("forms.site_add_hint"),
        add_label: tr("forms.site_add"),
        add_name: tr("forms.site_add_name"),
        search_hint: tr("forms.site_search"),
        full: tr("forms.sites_full"),
        first: 3,
    };
    let mut remove = None;
    let add = {
        let view = &*settings;
        lists::list_card(
            ui,
            &mut typed.sites,
            &spec,
            total,
            rows.len(),
            &visible,
            |ui, at| {
                let (site, removable) = &rows[at];
                let source = site_source(view, site);
                let shown = site.trim_start_matches('.');
                let sub = if *removable {
                    trf(
                        "forms.site_saved_as",
                        &[("source", &source), ("site", site)],
                    )
                } else {
                    trf("forms.site_added_for_you", &[("source", &source)])
                };
                let (_, ()) = ListRow::new(shown, &sub).icon(Icon::Globe).show(ui, |ui| {
                    let name = trf("forms.site_remove", &[("site", &shown)]);
                    if *removable && kit::icon_button(ui, Icon::Close, &name).clicked() {
                        remove = Some(at);
                    }
                });
            },
        )
    };
    if let Some(at) = remove {
        settings.network.allowed_domains.remove(at);
    }
    if add {
        match site_to_add(settings, &typed.sites.add) {
            Ok(site) => {
                settings.network.allowed_domains.push(site);
                typed.sites.add.clear();
            }
            Err(why) => typed.sites.note = why,
        }
    }
}

/// Whether a stick may open the venue network's rules to reach the judges when the Hub and every
/// judge stay unreachable. A profile without the setting shows off.
fn network_fallback(ui: &mut Ui, settings: &mut Settings) {
    let mut on = settings.fallback.as_ref().is_some_and(|f| f.enabled);
    switch_row(ui, tr("forms.fallback"), "", &mut on);
    set_fallback_enabled(settings, on);
    if on {
        kit::separator(ui);
        let held = settings
            .fallback
            .as_ref()
            .map_or(DEFAULT_FALLBACK_AFTER_S, |f| f.after_s);
        number_row(
            ui,
            tr("forms.fallback_wait"),
            tr("forms.fallback_wait_hint"),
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
    titled(ui, tr("forms.contestant_login"), |ui| {
        let options = [
            (IdentityRequired::None, tr("forms.ask_nothing")),
            (IdentityRequired::Name, tr("forms.ask_name")),
            (IdentityRequired::Team, tr("forms.ask_team")),
        ];
        // One select, so a stick can never ask for both.
        kit::form_row(
            ui,
            tr("forms.ask_for"),
            tr("forms.ask_for_hint"),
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
    titled(ui, tr("forms.stick_identity"), |ui| {
        text_row(
            ui,
            tr("forms.display_name"),
            "",
            &mut settings.branding.display_name,
        );
        kit::separator(ui);
        kit::form_row(
            ui,
            tr("forms.usb_label"),
            tr("forms.usb_label_hint"),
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

/// "Team and site", a row under "More": folded away because most contests need neither. They belong
/// to the write, not the profile, and an empty one becomes the default when the sticks are written.
pub fn team_and_site(ui: &mut Ui, pick: &mut crate::state::WritePick) {
    let key = ui.make_persistent_id("team-and-site-open");
    let open = ui.data(|data| data.get_temp::<bool>(key)).unwrap_or(false);
    let value = match (pick.team.trim(), pick.site.trim()) {
        ("", "") => tr("forms.not_set").to_owned(),
        (team, "") => team.to_owned(),
        ("", site) => site.to_owned(),
        (team, site) => format!("{team} \u{b7} {site}"),
    };
    kit::section_label(ui, tr("forms.more"));
    kit::group(ui, |ui| {
        let (response, ()) = ListRow::new(tr("forms.team_and_site"), "").show(ui, |ui| {
            let t = tokens(ui.ctx());
            let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
            let icon = if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            kit::paint_icon(ui.painter(), icon, rect.center(), t.c.muted);
            widgets::hint(ui, &value);
        });
        if response.clicked() {
            ui.data_mut(|data| data.insert_temp(key, !open));
        }
        if open {
            kit::separator(ui);
            text_row(ui, tr("forms.team"), tr("forms.team_hint"), &mut pick.team);
            kit::separator(ui);
            text_row(ui, tr("forms.site"), tr("forms.site_hint"), &mut pick.site);
        }
    });
}

/// The three kinds of recording the page offers; the quality of a video is chosen apart.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Capture {
    Off,
    Screenshots,
    Video,
}

fn capture_of(mode: RecordingMode) -> Capture {
    match mode {
        RecordingMode::Off => Capture::Off,
        RecordingMode::Snapshots => Capture::Screenshots,
        _ => Capture::Video,
    }
}

/// What the profile summary says a recording mode is: the same words as the recording choice.
pub fn recording_label(mode: RecordingMode) -> &'static str {
    match capture_of(mode) {
        Capture::Off => tr("common.off"),
        Capture::Screenshots => tr("forms.screenshots"),
        Capture::Video => tr("forms.video"),
    }
}

/// The mode a chosen kind means: a video keeps the quality it had, or starts low.
fn mode_for(capture: Capture, was: RecordingMode) -> RecordingMode {
    match capture {
        Capture::Off => RecordingMode::Off,
        Capture::Screenshots => RecordingMode::Snapshots,
        Capture::Video if capture_of(was) == Capture::Video => was,
        Capture::Video => RecordingMode::Low,
    }
}

/// The small line icon of a kind of recording.
fn paint_capture(painter: &egui::Painter, capture: Capture, c: egui::Pos2, color: egui::Color32) {
    let stroke = egui::Stroke::new(1.4, color);
    match capture {
        Capture::Off => {
            painter.circle_stroke(c, 6.5, stroke);
            painter.line_segment([c + vec2(-4.5, 4.5), c + vec2(4.5, -4.5)], stroke);
        }
        Capture::Screenshots => {
            let body = egui::Rect::from_center_size(c, vec2(14.0, 10.0));
            painter.rect_stroke(body, 2.0, stroke, egui::StrokeKind::Inside);
            painter.circle_stroke(c, 2.6, stroke);
        }
        Capture::Video => {
            let body = egui::Rect::from_center_size(c + vec2(-1.5, 0.0), vec2(10.0, 9.0));
            painter.rect_stroke(body, 2.0, stroke, egui::StrokeKind::Inside);
            painter.add(egui::Shape::line(
                vec![
                    c + vec2(4.0, -1.5),
                    c + vec2(7.5, -3.5),
                    c + vec2(7.5, 3.5),
                    c + vec2(4.0, 1.5),
                ],
                stroke,
            ));
        }
    }
}

/// A row of pills on a grey track; the chosen one is raised and white. True when it changed.
fn pill_bar<T: Copy + PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str, Option<Capture>)],
    height: f32,
) -> bool {
    let t = tokens(ui.ctx());
    let mut changed = false;
    egui::Frame::new()
        .fill(t.c.pushed)
        .corner_radius(height / 2.0 + 3.0)
        .inner_margin(3)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                for (option, label, icon) in options {
                    let on = *value == *option;
                    let ink = if on { t.c.selected_text } else { t.c.muted };
                    let galley = ui.painter().layout_no_wrap(
                        (*label).to_owned(),
                        crate::theme::font(crate::theme::Weight::Semibold, t.s.rem),
                        ink,
                    );
                    let lead = if icon.is_some() { 24.0 } else { 0.0 };
                    let size = vec2(galley.size().x + 36.0 + lead, height);
                    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(egui::Role::Button, true, on, *label)
                    });
                    if on {
                        ui.painter().rect_filled(rect, height / 2.0, t.c.panel);
                        ui.painter().rect_stroke(
                            rect,
                            height / 2.0,
                            egui::Stroke::new(1.0, t.c.line),
                            egui::StrokeKind::Inside,
                        );
                    }
                    let mut left = rect.left() + 18.0;
                    if let Some(icon) = icon {
                        paint_capture(
                            ui.painter(),
                            *icon,
                            egui::pos2(left + 8.0, rect.center().y),
                            ink,
                        );
                        left += lead;
                    }
                    ui.painter().galley(
                        egui::pos2(left, rect.center().y - galley.size().y / 2.0),
                        galley,
                        ink,
                    );
                    if response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                        && !on
                    {
                        *value = *option;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// The page "Screen recording": what is recorded, and how it is uploaded.
pub fn recording_page(ui: &mut Ui, settings: &mut Settings) {
    let t = tokens(ui.ctx());
    section_head(ui, tr("forms.screen_recording"), "", |_| {});
    let recording = &mut settings.recording;
    let mut capture = capture_of(recording.mode);
    let mut mode = recording.mode;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        let kinds = [
            (Capture::Off, tr("common.off"), Some(Capture::Off)),
            (
                Capture::Screenshots,
                tr("forms.screenshots"),
                Some(Capture::Screenshots),
            ),
            (Capture::Video, tr("forms.video"), Some(Capture::Video)),
        ];
        if pill_bar(ui, &mut capture, &kinds, 34.0) {
            mode = mode_for(capture, mode);
        }
        if capture == Capture::Video {
            let (rect, _) = ui.allocate_exact_size(vec2(1.0, 22.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 0.0, t.c.line_strong);
            let qualities = [
                (RecordingMode::Low, tr("forms.quality_low"), None),
                (RecordingMode::Standard, tr("forms.quality_standard"), None),
            ];
            pill_bar(ui, &mut mode, &qualities, 28.0);
        }
    });
    recording.mode = mode;
    if mode == RecordingMode::Off {
        return;
    }
    kit::group(ui, |ui| {
        kit::form_row(ui, tr("forms.upload"), "", |ui, _| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let options = [
                    (UploadMode::Keep, tr("forms.upload_keep")),
                    (UploadMode::DuringContest, tr("forms.upload_during")),
                    (UploadMode::AfterContest, tr("forms.upload_after")),
                ];
                kit::segmented(ui, &mut recording.upload, &options);
            });
        });
        kit::separator(ui);
        // A stick keeps its recordings unless the profile says when to delete them.
        let mut keep = recording.retention_days.is_none();
        switch_row(ui, tr("forms.keep_copy"), "", &mut keep);
        recording.retention_days = if keep {
            None
        } else {
            Some(recording.retention_days.unwrap_or(1))
        };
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
    fn the_recording_page_keeps_the_video_quality_and_maps_the_kinds() {
        assert_eq!(
            mode_for(Capture::Video, RecordingMode::Standard),
            RecordingMode::Standard
        );
        assert_eq!(
            mode_for(Capture::Video, RecordingMode::Off),
            RecordingMode::Low
        );
        assert_eq!(
            mode_for(Capture::Screenshots, RecordingMode::Low),
            RecordingMode::Snapshots
        );
        assert_eq!(capture_of(RecordingMode::Standard), Capture::Video);
        assert_eq!(capture_of(RecordingMode::Snapshots), Capture::Screenshots);
    }

    #[test]
    fn a_typed_bookmark_is_a_name_and_an_address() {
        let b = parse_bookmark(" Contest rules  https://example.org/rules ").expect("bookmark");
        assert_eq!(
            (b.title.as_str(), b.url.as_str()),
            ("Contest rules", "https://example.org/rules")
        );
        let b = parse_bookmark("https://www.kilonova.ro/x").expect("bookmark");
        assert_eq!(b.title, "kilonova.ro");
        assert!(parse_bookmark("  ").is_none());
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
        assert_eq!(settings.wifi.as_ref().expect("taken").ssid, "B");

        // The password exists but was refused: the network must not become an open one, and Save waits.
        sync_wifi_security(&mut settings, &typed);
        assert_eq!(settings.wifi.as_ref().expect("taken").security, None);
        assert!(typed.needs_wifi_password());
        typed.wifi_password = "typed by hand".to_owned();
        assert!(!typed.needs_wifi_password());

        take_host_wifi(&mut settings, &mut typed, found("C", Ok(None)));
        sync_wifi_security(&mut settings, &typed);
        assert!(!typed.needs_wifi_password(), "C is really open");
        assert_eq!(
            settings.wifi.expect("taken").security,
            Some(ck_protocol::WifiSecurity::Open)
        );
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
    fn typed_text_is_cut_at_its_length() {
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
    fn built_in_sites_are_labelled_built_in_and_cannot_be_readded() {
        let settings = Settings::default();
        assert_eq!(site_source(&settings, ".hcaptcha.com"), "Built-in");
        assert_eq!(
            site_source(&settings, "challenges.cloudflare.com"),
            "Built-in"
        );
        assert!(site_to_add(&settings, "https://hcaptcha.com/check").is_err());
    }
}
