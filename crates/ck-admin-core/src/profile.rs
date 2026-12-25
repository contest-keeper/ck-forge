use std::path::Path;

use ck_protocol::{
    Bookmark, Contest, FallbackPolicy, Platform, RecordingMode, Settings, UploadMode, WifiPassword,
    WifiSecurity,
};
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};

use crate::error::Error;
use crate::file::{read_json, write_json_atomically};
use crate::language::{LANGUAGES, set_language};
use crate::registry::CredentialScope;
use crate::stick_files::ProfileFile;

/// The sites of the default bookmarks. The judge is added when the admin picks the platform.
const DEFAULT_ALLOWED_DOMAINS: [&str; 1] = [".cppreference.com"];

/// Sites every stick reaches, because judges put their anti-bot check there and without it the
/// judge does not load. They only serve that check: no search, no code, no answers.
pub const ALWAYS_ALLOWED_DOMAINS: [&str; 2] = ["challenges.cloudflare.com", ".hcaptcha.com"];

/// What a blank team or site becomes on a stick, so the computer name is never empty. The team one
/// is the protocol's default, which an image with the first-start question reads as "ask".
const DEFAULT_TEAM: &str = "default team";
const DEFAULT_SITE: &str = "default site";

/// How the platform is called on a bookmark. Only judges with a contest page get one.
fn platform_name(platform: Platform) -> &'static str {
    match platform {
        Platform::Vjudge => "VJudge",
        _ => "Codeforces",
    }
}

/// The allowed-sites entry for a link: its host with a leading dot, which lets in the host and its
/// subdomains. A leading "www." is dropped because a site answers on both. It is never wider than
/// the link's own host, so no list of public suffixes is needed (`user.github.io` stays itself).
#[must_use]
pub fn site_of(link: &str) -> Option<String> {
    let link = link.trim().to_ascii_lowercase();
    let rest = link
        .strip_prefix("https://")
        .or_else(|| link.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    let host = host.strip_prefix("www.").unwrap_or(host);
    ck_protocol::network::is_valid_domain(host).then(|| format!(".{host}"))
}

/// Whether an allowed-sites entry already lets in `site` (a dotted entry from [`site_of`]).
fn covers(entry: &str, site: &str) -> bool {
    let host = site.trim_start_matches('.');
    entry.strip_prefix('.').is_some_and(|wide| {
        host == wide
            || host
                .strip_suffix(wide)
                .is_some_and(|rest| rest.ends_with('.'))
    })
}

/// The sites that are allowed without being typed: those of every bookmark and of the home page,
/// and the ones judges need for their anti-bot check. Entries the typed list already covers are
/// left out. This is what a stick gets on top of the typed list.
#[must_use]
pub fn added_sites(settings: &Settings) -> Vec<String> {
    let branding = &settings.branding;
    let links = branding
        .bookmarks
        .iter()
        .map(|b| b.url.as_str())
        .chain(branding.home_page.as_deref());
    let mut added: Vec<String> = Vec::new();
    let wanted = links
        .filter_map(site_of)
        .chain(ALWAYS_ALLOWED_DOMAINS.iter().map(|d| (*d).to_owned()));
    for site in wanted {
        let seen = settings
            .network
            .allowed_domains
            .iter()
            .chain(&added)
            .any(|entry| *entry == site || covers(entry, &site));
        if !seen {
            added.push(site);
        }
    }
    added
}

/// Codeforces and `VJudge` number their contests with digits only.
fn is_contest_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_digit())
}

/// Where a contest of a judge is opened, or `None` for a platform with no such page or an id that
/// is not a number.
#[must_use]
pub fn contest_url(platform: Platform, id: &str) -> Option<String> {
    let id = id.trim();
    if !is_contest_id(id) {
        return None;
    }
    match platform {
        Platform::Codeforces => Some(format!("https://codeforces.com/contest/{id}")),
        Platform::Vjudge => Some(format!("https://vjudge.net/contest/{id}")),
        Platform::Kilonova | Platform::Other => None,
    }
}

/// Whether `link` is the page of some contest of `platform`, whatever its number.
fn is_page_of_other_contest(platform: Platform, link: &str) -> bool {
    let Some(example) = contest_url(platform, "1") else {
        return false;
    };
    let prefix = example.trim_end_matches('1');
    link.strip_prefix(prefix).is_some_and(is_contest_id)
}

/// The site contestants must reach to open a contest of the platform.
fn platform_domain(platform: Platform) -> Option<&'static str> {
    match platform {
        Platform::Codeforces => Some(".codeforces.com"),
        Platform::Vjudge => Some(".vjudge.net"),
        Platform::Kilonova | Platform::Other => None,
    }
}

/// Whether the bookmark the form added has been removed or changed by the admin since.
fn taken_over(state: &ContestBookmark, settings: &Settings) -> bool {
    state.admin_owned
        || state
            .managed
            .as_ref()
            .is_some_and(|url| !settings.branding.bookmarks.iter().any(|b| &b.url == url))
}

/// Keeps the contest's bookmark, the home page and the allowed site in step with the platform and
/// contest id the admin chose; `was_platform` and `was_id` are what they were before the change.
///
/// - A valid id adds a "Contest" bookmark first, and makes it the home page when there is none.
/// - A new id or platform moves that bookmark (and the home page, if it was the contest) with it,
///   and an id that is no longer valid takes it away.
/// - Once the admin removes or changes that bookmark it is theirs: the form never adds, moves or
///   brings one back, whatever ids follow, and a home page the admin chose stays.
/// - The platform's site is added to the allowed sites when the contest has one.
pub fn follow_contest(profile: &mut Profile, was_platform: Platform, was_id: &str) {
    let settings = &mut profile.settings;
    let state = &mut profile.contest_bookmark;
    if taken_over(state, settings) {
        state.managed = None;
        state.admin_owned = true;
    }
    let before = contest_url(was_platform, was_id);
    let now = contest_url(settings.contest.platform, &settings.contest.contest_id);
    if before == now {
        // A saved profile that already holds the round still gets it, and its judge, first.
        put_contest_first(settings, state.managed.as_deref(), now.as_deref());
        return;
    }
    let branding = &mut settings.branding;
    if let Some(old) = &before {
        // The bookmark the form added follows; one the admin took over is left alone.
        if state.managed.as_ref() == Some(old)
            && let Some(at) = branding.bookmarks.iter().position(|b| &b.url == old)
        {
            if let Some(url) = &now {
                branding.bookmarks[at].url.clone_from(url);
                state.managed.clone_from(&now);
            } else {
                branding.bookmarks.remove(at);
                state.managed = None;
            }
        }
        if branding.home_page.as_ref() == Some(old) {
            branding.home_page.clone_from(&now);
        }
    } else if let Some(url) = &now {
        let platform = settings.contest.platform;
        // The chosen contest wins over a contest page of the same judge that the profile holds
        // from an older contest: it is replaced, so a stick never lists two contests of one judge.
        let older = |link: &str| link != url && is_page_of_other_contest(platform, link);
        if !state.admin_owned && !branding.bookmarks.iter().any(|b| &b.url == url) {
            if let Some(old) = branding.bookmarks.iter_mut().find(|b| older(&b.url)) {
                old.url.clone_from(url);
            } else {
                branding.bookmarks.insert(
                    0,
                    Bookmark {
                        title: platform_name(platform).to_owned(),
                        url: url.clone(),
                    },
                );
            }
            state.managed = Some(url.clone());
        }
        if branding.home_page.as_deref().is_none_or(older) {
            branding.home_page = Some(url.clone());
        }
    }
    put_contest_first(settings, state.managed.as_deref(), now.as_deref());
}

/// The round is the first bookmark, kept there while the form manages it, and its judge the first allowed site.
fn put_contest_first(settings: &mut Settings, managed: Option<&str>, round: Option<&str>) {
    let Some(url) = round else { return };
    if managed == Some(url)
        && let Some(at) = settings
            .branding
            .bookmarks
            .iter()
            .position(|b| b.url == url)
    {
        let bookmark = settings.branding.bookmarks.remove(at);
        settings.branding.bookmarks.insert(0, bookmark);
    }
    allow_platform_site(settings);
}

/// Lets contestants reach the site of the platform the contest is on, first in the allowed sites.
fn allow_platform_site(settings: &mut Settings) {
    if let Some(domain) = platform_domain(settings.contest.platform) {
        let sites = &mut settings.network.allowed_domains;
        sites.retain(|d| d != domain);
        sites.insert(0, domain.to_owned());
    }
}

/// Explicit UTC dates keep a saved contest independent of the organizer's time zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickKeyWindow {
    pub valid_from: String,
    pub valid_until: String,
}

/// What the form remembers about the contest bookmark it keeps, so the admin's own choices last.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ContestBookmark {
    /// The address of the bookmark the form added, while it is still there as it was added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed: Option<String>,
    /// The admin removed or changed that bookmark. The form then never adds or moves one again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub admin_owned: bool,
}

impl ContestBookmark {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// The contest a write is for: what a stick gets from the contest and not from the profile.
/// It comes from the Hub's list, or is typed when the admin is signed out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContestChoice {
    pub name: String,
    pub platform: Option<Platform>,
    pub contest_id: String,
    pub window: Option<ck_protocol::ContestWindow>,
    pub notice_language: Option<String>,
    /// The hash of the contest's `admin` password; none when the Hub sent none.
    pub admin_password_hash: Option<String>,
    /// The Hub id of the profile the contest starts from.
    pub default_profile_id: Option<String>,
}

impl ContestChoice {
    /// A contest of the Hub, with the judge and number of its first round.
    pub fn from_hub(hub: &crate::HubContest) -> Result<Self, Error> {
        let (platform, contest_id) = match hub.rounds.first() {
            Some(round) if round.judge == "vjudge" => {
                (Platform::Vjudge, round.round_id.to_string())
            }
            Some(round) => (Platform::Codeforces, round.round_id.to_string()),
            None => (Platform::Other, String::new()),
        };
        Ok(Self {
            name: hub.name.clone(),
            platform: Some(platform),
            contest_id,
            window: hub.window(),
            notice_language: hub.notice_language(),
            admin_password_hash: hub
                .admin_password
                .as_ref()
                .map(crate::HubSecret::hash)
                .transpose()?,
            default_profile_id: hub.default_profile_id.clone(),
        })
    }

    /// A warning when the contest is over already: the stick would show "Contest over". A date
    /// entered in the wrong time zone gives this too. A contest that is running now is fine.
    #[must_use]
    pub fn window_warning(&self, now: OffsetDateTime) -> Option<String> {
        let end = self.window?.end;
        (end.as_offset_date_time() <= now).then(|| {
            format!("This contest ended at {end} (UTC), so sticks would show \"Contest over\". Please check its dates on the Hub.")
        })
    }

    /// A contest typed by hand, without the Hub.
    #[must_use]
    pub fn typed(name: &str, platform: Platform, contest_id: &str) -> Self {
        Self {
            name: name.trim().to_owned(),
            platform: Some(platform),
            contest_id: contest_id.trim().to_owned(),
            ..Self::default()
        }
    }
}

/// The admin's settings for one contest, saved as a JSON file.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub settings: Settings,
    /// The id of this profile on the Hub, once it was saved there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stick_key_window: Option<StickKeyWindow>,
    #[serde(default, skip_serializing_if = "ContestBookmark::is_default")]
    pub contest_bookmark: ContestBookmark,
    /// Files for the contestant's Desktop or Documents. They are kept beside the profile file and
    /// stay on this computer: the Hub's copy of a profile does not carry them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<ProfileFile>,
}

impl Profile {
    /// A profile with sensible defaults for the admin to edit.
    #[must_use]
    pub fn template() -> Self {
        let mut settings = Settings::default();
        // Nothing is prefilled that the admin has not chosen: no judge, no team, no recording.
        settings.contest.platform = Platform::Other;
        settings.team.clear();
        settings.site.clear();
        settings.recording.mode = RecordingMode::Off;
        // On for a new profile (decision 6). A saved profile without it stays off.
        settings.fallback = Some(FallbackPolicy {
            enabled: true,
            after_s: 120,
            resolvers: Vec::new(),
        });
        set_language(&mut settings, Some(LANGUAGES[0].code));
        settings.network.allowed_domains = DEFAULT_ALLOWED_DOMAINS
            .iter()
            .map(|domain| (*domain).to_owned())
            .collect();
        Self {
            name: "My contest".to_owned(),
            settings,
            hub_id: None,
            stick_key_window: None,
            contest_bookmark: ContestBookmark::default(),
            files: Vec::new(),
        }
    }

    /// The profile as one stick of `contest` gets it: the contest's name, judge, number, times,
    /// language and password come from the contest, `team` and `site` from the sticks page, and
    /// the rest stays the profile's. Whatever contest, team or site an older profile still holds
    /// is overwritten, so the chosen contest always wins.
    #[must_use]
    pub fn for_contest(&self, contest: &ContestChoice, team: &str, site: &str) -> Self {
        let mut profile = self.clone();
        let (was_platform, was_id) = (
            profile.settings.contest.platform,
            profile.settings.contest.contest_id.clone(),
        );
        let settings = &mut profile.settings;
        settings.contest.name.clone_from(&contest.name);
        settings.contest.platform = contest.platform.unwrap_or(Platform::Other);
        settings.contest.contest_id.clone_from(&contest.contest_id);
        settings.contest_window = contest.window;
        settings
            .notice_language
            .clone_from(&contest.notice_language);
        settings
            .admin_password_hash
            .clone_from(&contest.admin_password_hash);
        team.trim().clone_into(&mut settings.team);
        site.trim().clone_into(&mut settings.site);
        follow_contest(&mut profile, was_platform, &was_id);
        profile
    }

    /// Drops what belongs to a contest or a stick, which an older profile may still hold: the
    /// contest, team and site, and the contest's bookmark. A saved profile keeps none of them.
    pub fn without_contest(&mut self) {
        let settings = &mut self.settings;
        if let Some(url) = self.contest_bookmark.managed.take() {
            settings.branding.bookmarks.retain(|b| b.url != url);
            if settings.branding.home_page.as_ref() == Some(&url) {
                settings.branding.home_page = None;
            }
        }
        self.contest_bookmark = ContestBookmark::default();
        settings.contest = Contest {
            platform: Platform::Other,
            ..Contest::default()
        };
        settings.team.clear();
        settings.site.clear();
        settings.contest_window = None;
        settings.notice_language = None;
        settings.admin_password_hash = None;
    }

    pub fn credential_scope(&self) -> Result<Option<CredentialScope>, Error> {
        let Some(window) = &self.stick_key_window else {
            return Ok(None);
        };
        let contest_id = self.settings.contest.contest_id.trim();
        if contest_id.is_empty()
            || contest_id.len() > 200
            || contest_id.chars().any(char::is_control)
        {
            return Err(Error::InvalidStickKeyWindow("Please enter a contest ID."));
        }
        let valid_from = parse_utc(&window.valid_from)?;
        let valid_until = parse_utc(&window.valid_until)?;
        if valid_from >= valid_until {
            return Err(Error::InvalidStickKeyWindow(
                "The end must be after the start.",
            ));
        }
        Ok(Some(CredentialScope {
            contest_id: contest_id.to_owned(),
            valid_from,
            valid_until,
        }))
    }

    /// The settings to put on a stick. The profile's name becomes the contest name unless the
    /// settings already give one, so a stick always shows which contest it is for.
    #[must_use]
    pub fn stick_settings(&self) -> Settings {
        let mut settings = self.settings.clone();
        if settings.contest.name.is_empty() {
            settings.contest.name.clone_from(&self.name);
        }
        if settings.team.trim().is_empty() {
            DEFAULT_TEAM.clone_into(&mut settings.team);
        }
        if settings.site.trim().is_empty() {
            DEFAULT_SITE.clone_into(&mut settings.site);
        }
        if let Some(url) = contest_url(settings.contest.platform, &settings.contest.contest_id) {
            // The contest itself comes first, so contestants find it before the reference sites.
            // One the admin already has, under any title, is left as it is, and one the admin
            // removed or changed is not put back.
            let theirs = taken_over(&self.contest_bookmark, &settings);
            if !theirs && !settings.branding.bookmarks.iter().any(|b| b.url == url) {
                settings.branding.bookmarks.insert(
                    0,
                    Bookmark {
                        title: platform_name(settings.contest.platform).to_owned(),
                        url,
                    },
                );
            }
        }
        // A bookmark to a site the stick does not allow would open nothing.
        let added = added_sites(&settings);
        settings.network.allowed_domains.extend(added);
        settings
    }

    /// The settings without the Wi-Fi password. This is what is saved in a profile
    /// file: the password is kept encrypted in the Hub (see `sync_wifi_password`), never on disk.
    #[must_use]
    pub fn settings_without_secrets(&self) -> Settings {
        let mut settings = self.settings.clone();
        if let Some(wifi) = &mut settings.wifi {
            wifi.password = None;
        }
        settings
    }

    /// Sets the Wi-Fi password for this build. It does nothing when the profile has no Wi-Fi
    /// network, so a password is never added to settings that have no place for it.
    pub fn set_wifi_password(&mut self, password: Option<WifiPassword>) {
        if let Some(wifi) = &mut self.settings.wifi {
            wifi.password = password;
        }
    }

    /// Things that are allowed but probably not what the admin wants. They do not stop a build.
    #[must_use]
    pub fn warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        let contest_id = self.settings.contest.contest_id.trim();
        let numbered = matches!(
            self.settings.contest.platform,
            Platform::Codeforces | Platform::Vjudge
        );
        if numbered && !contest_id.is_empty() && !is_contest_id(contest_id) {
            warnings.push(
                "The contest ID is not a number, so contestants will not receive a bookmark for the contest."
                    .to_owned(),
            );
        }
        if self.settings.api.url.is_empty() {
            warnings.push(
                "No server address (api.url) is set, so sticks created from this profile cannot report to a Hub."
                    .to_owned(),
            );
        }
        // An open network is what an empty password field means, also when the password could not be
        // read from this PC: the stick then never joins a network that does have one.
        if let Some(wifi) = self
            .settings
            .wifi
            .as_ref()
            .filter(|wifi| wifi.security == Some(WifiSecurity::Open) && !wifi.ssid.is_empty())
        {
            warnings.push(format!(
                "The Wi-Fi network \u{201c}{}\u{201d} is set as open, with no password. If it has one, enter it on the Network tab: a stick cannot join a network with a password without it.",
                wifi.ssid
            ));
        }
        if self.settings.recording.upload == UploadMode::AfterContest
            && self.settings.contest.end.is_none()
            && self.settings.contest_window.is_none()
        {
            warnings.push(
                "Please set the contest end time to upload recordings after the contest."
                    .to_owned(),
            );
        }
        warnings
    }

    /// Empty when the profile is fine.
    #[must_use]
    pub fn problems(&self) -> Vec<ck_protocol::Problem> {
        // As it is built: a blank team or site is not a problem, it gets a default name.
        self.stick_settings().validate()
    }

    /// Reads a profile and checks its settings: a profile with problems is an error.
    pub fn load(path: &Path) -> Result<Self, Error> {
        let profile: Self =
            read_json(path)?.ok_or_else(|| Error::ProfileMissing(path.display().to_string()))?;
        profile.check()?;
        Ok(profile)
    }

    /// Checks the settings and writes the profile. An invalid profile is never saved.
    pub fn save(&self, path: &Path) -> Result<(), Error> {
        self.check()?;
        let mut without_secrets = self.clone();
        without_secrets.settings = self.settings_without_secrets();
        write_json_atomically(path, &without_secrets)
    }

    fn check(&self) -> Result<(), Error> {
        let problems = self.problems();
        if problems.is_empty() {
            self.credential_scope()?;
            Ok(())
        } else {
            Err(Error::InvalidProfile(problems))
        }
    }
}

fn parse_utc(value: &str) -> Result<OffsetDateTime, Error> {
    OffsetDateTime::parse(value.trim(), &Rfc3339)
        .ok()
        .filter(|timestamp| timestamp.offset() == UtcOffset::UTC)
        .ok_or(Error::InvalidStickKeyWindow(
            "Please enter dates in UTC, for example 2026-11-19T08:00:00Z.",
        ))
}
