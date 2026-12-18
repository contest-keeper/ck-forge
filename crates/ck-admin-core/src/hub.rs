//! Telling the Hub about the sticks that were made.
//!
//! The password is used for one login and then dropped. It is never stored or printed, and neither
//! is the session cookie the Hub answers with.
//!
//! The window signs in through the browser instead: it asks the Hub for a pairing code, shows it and
//! opens the Hub's page, which shows the same code. When the admin agrees there, the Hub hands this
//! Forge a session token once. The token is only kept in memory and never printed.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::Engine;
use ck_protocol::{EnrolmentCode, Settings, StickId, WifiPassword};
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;
use ureq::http::header::{AUTHORIZATION, COOKIE};
use ureq::http::{HeaderName, HeaderValue};

use crate::error::Error;
use crate::hardware::HardwareId;
use crate::profile::StickKeyWindow;
use crate::registry::CredentialScope;
use crate::wallpaper::{MAX_WALLPAPER_BYTES, Wallpaper};

#[derive(Debug, Deserialize, PartialEq, Eq)]
pub struct Pushed {
    pub added: usize,
    pub already_known: usize,
    pub conflicts: Vec<String>,
}

/// Logs in to the Hub as `user` and sends it every stick of the registry file.
///
/// Sending the same registry twice is safe. A stick the Hub already has with a different secret is
/// listed in `conflicts` and left as it was.
pub fn push_registry(
    hub: &str,
    user: &str,
    password: &str,
    registry: &Path,
) -> Result<Pushed, Error> {
    let base = hub.trim_end_matches('/');
    if !safe_for_password(base) {
        return Err(Error::Hub(format!(
            "{base} does not use HTTPS, so the password would cross the network unencrypted. Please use an HTTPS address."
        )));
    }
    let body = registry_payload(registry)?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        // A redirect would resend the password body to wherever it points.
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();

    let login = agent
        .post(format!("{base}/api/v1/login"))
        .send_json(json!({ "email": user, "password": password }))
        .map_err(|e| Error::Hub(format!("The Hub at {base} could not be reached: {e}")))?;
    match login.status().as_u16() {
        200 => {}
        401 => {
            return Err(Error::Hub(
                "The Hub refused that name or password. Please try again.".into(),
            ));
        }
        429 => {
            return Err(Error::Hub(
                "There have been too many incorrect password attempts. Please wait a few minutes."
                    .into(),
            ));
        }
        code => {
            return Err(Error::Hub(format!(
                "The Hub responded to the login with {code}."
            )));
        }
    }
    let cookie = login
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(|value| value.strip_prefix("ck_session="))
        .and_then(|rest| rest.split(';').next())
        .map(|token| format!("ck_session={token}"))
        .ok_or_else(|| Error::Hub("The Hub did not start a session.".into()))?;

    let cookie = sensitive_header(&cookie)?;
    let url = format!("{}/sticks", org_url(&agent, base, &COOKIE, &cookie)?.0);
    post_registry(&agent, base, &url, COOKIE, cookie, body)
}

fn registry_payload(registry: &Path) -> Result<String, Error> {
    let body = std::fs::read_to_string(registry)
        .map_err(|error| Error::io(format!("reading {}", registry.display()), error))?;
    if let Ok(serde_json::Value::Object(mut fields)) = serde_json::from_str(&body)
        && fields.remove("enrolments").is_some()
    {
        return Ok(serde_json::Value::Object(fields).to_string());
    }
    Ok(body)
}

/// Sends the registry text with one request header that says who is sending it.
fn post_registry(
    agent: &ureq::Agent,
    base: &str,
    url: &str,
    name: HeaderName,
    value: HeaderValue,
    body: String,
) -> Result<Pushed, Error> {
    let mut answer = agent
        .post(url)
        .header(name, value)
        .header("content-type", "application/json")
        .send(body)
        .map_err(|e| Error::Hub(format!("The Hub at {base} could not be reached: {e}")))?;
    let status = answer.status().as_u16();
    let text = answer
        .body_mut()
        .read_to_string()
        .map_err(|e| Error::Hub(format!("The Hub returned an unreadable response: {e}")))?;
    // 409 still carries the counts: the sticks without a conflict were registered.
    match status {
        200 | 409 => serde_json::from_str(&text)
            .map_err(|e| Error::Hub(format!("The Hub returned an unreadable response: {e}"))),
        401 => Err(Error::SignedOut(
            "Your session has ended. Please sign in again.".into(),
        )),
        403 => Err(Error::Hub("This account is not an administrator.".into())),
        400 => Err(Error::Hub(format!("The Hub refused the registry: {text}"))),
        code => Err(Error::Hub(format!("The Hub responded with {code}."))),
    }
}

#[derive(Deserialize)]
struct MeAnswer {
    organizations: Vec<Organization>,
}

/// One organization the signed-in account belongs to, as `/api/v1/me` lists it.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct Organization {
    pub slug: String,
    #[serde(default)]
    pub name: String,
}

impl Organization {
    /// The name to show: the slug when the Hub sent no name.
    #[must_use]
    pub fn title(&self) -> &str {
        if self.name.is_empty() {
            &self.slug
        } else {
            &self.name
        }
    }
}

/// The organization the admin chose when the account has several. Kept for this run only, in step
/// with the session: the window clears it when the account changes.
static CHOSEN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Sets the organization used for `/api/v1/orgs/{org}/...`, or clears it with `None`. A slug the
/// Hub did not list is refused, so it can never be put into a URL.
pub fn choose_organization(slug: Option<&str>) -> Result<(), Error> {
    if let Some(slug) = slug {
        check_slug(slug)?;
    }
    if let Ok(mut chosen) = CHOSEN.lock() {
        *chosen = slug.map(str::to_owned);
    }
    Ok(())
}

fn chosen_organization() -> Option<String> {
    CHOSEN.lock().ok().and_then(|chosen| chosen.clone())
}

/// A slug goes into a URL path, so only the characters of a slug are allowed.
fn check_slug(slug: &str) -> Result<(), Error> {
    if slug.is_empty()
        || !slug
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(Error::Hub(
            "The Hub sent an organization name that Forge cannot use.".into(),
        ));
    }
    Ok(())
}

/// The organization to work in: the only one, or the one chosen among several.
pub fn pick_organization<'a>(
    organizations: &'a [Organization],
    chosen: Option<&str>,
) -> Result<&'a Organization, Error> {
    let found = match organizations {
        [] => {
            return Err(Error::Hub(
                "This account does not belong to any organization.".into(),
            ));
        }
        [only] => only,
        several => chosen
            .and_then(|slug| several.iter().find(|o| o.slug == slug))
            .ok_or_else(|| {
                Error::Hub(
                    "This account belongs to several organizations: choose one in Forge.".into(),
                )
            })?,
    };
    check_slug(&found.slug)?;
    Ok(found)
}

fn fetch_organizations(
    agent: &ureq::Agent,
    base: &str,
    name: &HeaderName,
    value: &HeaderValue,
) -> Result<Vec<Organization>, Error> {
    let mut answer = agent
        .get(format!("{base}/api/v1/me"))
        .header(name, value.clone())
        .call()
        .map_err(|e| unreachable_hub(base, &e))?;
    match answer.status().as_u16() {
        200 => {}
        401 => {
            return Err(Error::SignedOut(
                "Your session has ended. Please sign in again.".into(),
            ));
        }
        code => return Err(Error::Hub(format!("The Hub responded with {code}."))),
    }
    let me: MeAnswer = answer
        .body_mut()
        .read_json()
        .map_err(|e| Error::Hub(format!("The Hub returned an unreadable response: {e}")))?;
    Ok(me.organizations)
}

/// `{base}/api/v1/orgs/{slug}` and the slug, for the organization the account works in.
fn org_url(
    agent: &ureq::Agent,
    base: &str,
    name: &HeaderName,
    value: &HeaderValue,
) -> Result<(String, String), Error> {
    let organizations = fetch_organizations(agent, base, name, value)?;
    let found = pick_organization(&organizations, chosen_organization().as_deref())?;
    Ok((
        format!("{base}/api/v1/orgs/{}", found.slug),
        found.slug.clone(),
    ))
}

/// The organizations the account belongs to, for the chooser and the name next to the sign-in.
pub fn list_organizations(hub: &str, session: &HubSession) -> Result<Vec<Organization>, Error> {
    let base = checked_base(hub)?;
    fetch_organizations(&agent(), base, &AUTHORIZATION, &session.authorization()?)
}

/// Builds a header value that carries a secret and marks it sensitive, so the HTTP stack leaves it
/// out of `Debug` output. Every Hub header with a token or cookie is made here.
pub(crate) fn sensitive_header(value: &str) -> Result<HeaderValue, Error> {
    let mut header = HeaderValue::from_str(value)
        .map_err(|_| Error::Hub("Please sign in to the Hub again.".into()))?;
    header.set_sensitive(true);
    Ok(header)
}

/// What the Hub gave this window when the admin signed in. The program keeps it in memory and in
/// the operating system's credential vault, never in a file.
pub struct HubSession {
    token: String,
    pub email: String,
    /// The slug of the one organization the account belongs to, asked of the Hub when first needed.
    org: std::sync::OnceLock<String>,
}

impl HubSession {
    /// Rebuilds a session the program saved earlier.
    #[must_use]
    pub fn restore(token: String, email: String) -> Self {
        Self {
            token,
            email,
            org: std::sync::OnceLock::new(),
        }
    }

    /// The secret the Hub gave. Only for saving it in the operating system's vault.
    #[must_use]
    pub fn token(&self) -> &str {
        &self.token
    }

    /// The address of `tail` inside this account's organization, like `{base}/api/v1/orgs/acm/sticks`.
    pub(crate) fn org_url(&self, base: &str, tail: &str) -> Result<String, Error> {
        // A choice made in the window wins over what was looked up before it.
        if let Some(slug) = chosen_organization() {
            return Ok(format!("{base}/api/v1/orgs/{slug}{tail}"));
        }
        if let Some(slug) = self.org.get() {
            return Ok(format!("{base}/api/v1/orgs/{slug}{tail}"));
        }
        let (url, slug) = org_url(&agent(), base, &AUTHORIZATION, &self.authorization()?)?;
        let _ = self.org.set(slug);
        Ok(format!("{url}{tail}"))
    }

    /// The `Authorization` header for a Hub request, marked sensitive so no log prints it.
    pub(crate) fn authorization(&self) -> Result<HeaderValue, Error> {
        sensitive_header(&format!("Bearer {}", self.token))
    }
}

// A derived `Debug` would print the token.
impl std::fmt::Debug for HubSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HubSession")
            .field("email", &self.email)
            .finish_non_exhaustive()
    }
}

/// An id for a profile that is saved to the Hub for the first time.
#[must_use]
pub fn new_profile_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// An address the code and the session may be sent to: https, or this PC (a Hub started for a test).
pub(crate) fn checked_base(hub: &str) -> Result<&str, Error> {
    let base = hub.trim_end_matches('/');
    if safe_for_password(base) {
        Ok(base)
    } else {
        Err(Error::Hub(format!(
            "{base} does not use HTTPS, so the sign-in would cross the network unencrypted."
        )))
    }
}

/// A sign-in waiting for the admin to agree in the browser.
pub struct Pairing {
    /// The code to show the admin, who types it on the Hub page so the page answers this Forge and
    /// not someone else's.
    pub code: String,
    /// The Hub page where the admin types the code (`<hub>/code`).
    pub url: String,
    // What this Forge asks about the answer with. Only the Hub and this Forge know it.
    poll_key: String,
}

impl std::fmt::Debug for Pairing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pairing")
            .field("code", &self.code)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct Started {
    code: String,
    poll_key: String,
}

#[derive(Deserialize)]
struct Polled {
    status: String,
    token: Option<String>,
    email: Option<String>,
}

/// Asks the Hub for a pairing code. Nothing is typed in Forge: the admin agrees in the browser.
pub fn start_pairing(hub: &str) -> Result<Pairing, Error> {
    let base = checked_base(hub)?;
    let mut answer = agent()
        .post(format!("{base}/api/v1/forge/pairings"))
        .send_json(json!({}))
        .map_err(|e| unreachable_hub(base, &e))?;
    match answer.status().as_u16() {
        200 => {}
        404 | 405 => {
            return Err(Error::Hub(
                "This Hub is too old for this version of Forge. Please ask for it to be updated."
                    .into(),
            ));
        }
        429 => {
            return Err(Error::Hub(
                "Too many sign-ins have been started. Please wait a minute and try again.".into(),
            ));
        }
        code => {
            return Err(Error::Hub(format!(
                "The Hub responded to the sign-in with {code}."
            )));
        }
    }
    let started: Started = answer
        .body_mut()
        .read_json()
        .map_err(|e| Error::Hub(format!("The Hub returned an unreadable response: {e}")))?;
    // The code goes into an address; a Hub that sends anything else is not one to follow.
    if started.code.is_empty()
        || started.code.len() > 16
        || !started
            .code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err(Error::Hub(
            "The Hub sent a sign-in code that cannot be used.".into(),
        ));
    }
    Ok(Pairing {
        url: format!("{base}/code"),
        code: started.code,
        poll_key: started.poll_key,
    })
}

/// How a pairing ended.
pub enum PairingEnd {
    Approved(HubSession),
    /// The Hub said no more. It answers the same for a refusal and for an end, so the caller tells
    /// them apart by its own clock.
    Gone,
    /// `wait` ran out first.
    TimedOut,
    Cancelled,
}

/// Waits, asking the Hub every `every`, until the admin agrees in the browser. The session is
/// handed out once, kept in memory and never printed.
pub fn wait_for_pairing(
    hub: &str,
    pairing: &Pairing,
    wait: Duration,
    every: Duration,
) -> Result<HubSession, Error> {
    match watch_pairing(hub, pairing, wait, every, &AtomicBool::new(false))? {
        PairingEnd::Approved(session) => Ok(session),
        PairingEnd::Gone | PairingEnd::Cancelled => Err(Error::Hub(
            "The sign-in was refused or ran out of time. Please try again.".into(),
        )),
        PairingEnd::TimedOut => Err(Error::Hub(
            "The sign-in in the browser was not finished in time. Please try again.".into(),
        )),
    }
}

/// Like `wait_for_pairing`, and stops early when `cancel` is set.
pub fn watch_pairing(
    hub: &str,
    pairing: &Pairing,
    wait: Duration,
    every: Duration,
    cancel: &AtomicBool,
) -> Result<PairingEnd, Error> {
    let base = checked_base(hub)?;
    let until = Instant::now() + wait;
    while Instant::now() < until {
        if cancel.load(Ordering::Relaxed) {
            return Ok(PairingEnd::Cancelled);
        }
        let mut answer = agent()
            .post(format!("{base}/api/v1/forge/pairings/poll"))
            .send_json(json!({ "poll_key": pairing.poll_key }))
            .map_err(|e| unreachable_hub(base, &e))?;
        match answer.status().as_u16() {
            200 => {}
            410 => return Ok(PairingEnd::Gone),
            code => {
                return Err(Error::Hub(format!(
                    "The Hub responded to the sign-in with {code}."
                )));
            }
        }
        let polled: Polled = answer
            .body_mut()
            .read_json()
            .map_err(|e| Error::Hub(format!("The Hub returned an unreadable response: {e}")))?;
        if let (true, Some(token), Some(email)) =
            (polled.status == "approved", polled.token, polled.email)
        {
            return Ok(PairingEnd::Approved(HubSession::restore(token, email)));
        }
        // Short sleeps, so a cancel is felt at once.
        let next = Instant::now() + every;
        while Instant::now() < next && !cancel.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(PairingEnd::TimedOut)
}

/// Sends every stick of the registry file, as the signed-in admin.
///
/// Sending the same registry twice is safe. A stick the Hub already has with a different secret is
/// listed in `conflicts` and left as it was.
pub fn push_registry_signed_in(
    hub: &str,
    session: &HubSession,
    registry: &Path,
) -> Result<Pushed, Error> {
    let base = checked_base(hub)?;
    let body = registry_payload(registry)?;
    let url = session.org_url(base, "/sticks")?;
    post_registry(
        &agent(),
        base,
        &url,
        AUTHORIZATION,
        session.authorization()?,
        body,
    )
}

#[derive(Debug, Deserialize)]
pub struct MintedEnrolmentCode {
    pub code: EnrolmentCode,
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
}

/// How long an enrolment code works. Sticks may be prepared days ahead of a contest, so 30 days
/// matches the longest lifetime the Hub allows.
const ENROLMENT_CODE_MINUTES: i64 = 30 * 24 * 60;

#[derive(Serialize)]
struct EnrolmentRequest<'a> {
    stick_id: &'a StickId,
    team: &'a str,
    site: &'a str,
    contest: &'a str,
    machine_number: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    credential_scope: Option<&'a CredentialScope>,
    /// The disk the stick is written to. The Hub counts a second write of it as a rewrite.
    #[serde(skip_serializing_if = "Option::is_none")]
    hardware: Option<&'a HardwareId>,
    lifetime_minutes: i64,
}

pub fn mint_enrolment_code(
    hub: &str,
    session: &HubSession,
    stick_id: &StickId,
    settings: &Settings,
    machine_number: u32,
    credential_scope: Option<&CredentialScope>,
    hardware: Option<&HardwareId>,
) -> Result<MintedEnrolmentCode, Error> {
    let hub = checked_base(hub)?;
    let bearer = session.authorization()?;
    let request = EnrolmentRequest {
        stick_id,
        team: settings.team.trim(),
        site: settings.site.trim(),
        contest: &settings.contest.name,
        machine_number,
        credential_scope,
        hardware,
        lifetime_minutes: ENROLMENT_CODE_MINUTES,
    };
    let mut answer = agent()
        .post(session.org_url(hub, "/enrolment-codes")?)
        .header(AUTHORIZATION, bearer)
        .send_json(&request)
        .map_err(|_| {
            Error::Hub("The Hub could not be reached to create an enrolment code.".into())
        })?;
    let message = match answer.status().as_u16() {
        201 => {
            return answer
                .body_mut()
                .with_config()
                .limit(4096)
                .read_json()
                .map_err(|_| Error::Hub("The Hub returned an invalid enrolment code.".into()));
        }
        401 => return Err(Error::SignedOut("Please sign in to the Hub again.".into())),
        403 => "This account is not permitted to create enrolment codes.".into(),
        409 => "Creating enrolment codes in Forge requires an account with a single organization."
            .into(),
        429 => "Too many enrolment codes have been requested. Please try again in a minute.".into(),
        status => format!("The Hub returned HTTP {status} while creating an enrolment code."),
    };
    Err(Error::Hub(message))
}

#[derive(Serialize)]
struct HardwareWriteRequest<'a> {
    stick_id: &'a StickId,
    #[serde(flatten)]
    hardware: &'a HardwareId,
}

/// Tells the Hub which disk a stick whose id is already known was written to, so it can show the
/// stick as rewritten when the disk is written again. Only the count is kept; a failure here
/// never changes what was written.
pub fn record_stick_write(
    hub: &str,
    session: &HubSession,
    stick_id: &StickId,
    hardware: &HardwareId,
) -> Result<(), Error> {
    let base = checked_base(hub)?;
    let bearer = session.authorization()?;
    let answer = agent()
        .post(session.org_url(base, "/hardware-writes")?)
        .header(AUTHORIZATION, bearer)
        .send_json(&HardwareWriteRequest { stick_id, hardware })
        .map_err(|e| unreachable_hub(base, &e))?;
    match answer.status().as_u16() {
        200 => Ok(()),
        401 => Err(Error::SignedOut(
            "Please sign in again to record the disk.".into(),
        )),
        403 => Err(Error::Hub(
            "This account is not permitted to record disks.".into(),
        )),
        status => Err(Error::Hub(format!(
            "The Hub responded with {status} while recording the disk."
        ))),
    }
}

/// A stick as the Hub lists it, with only what Forge needs to recognise a disk it wrote before.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct HubStick {
    pub stick_id: String,
    #[serde(default)]
    pub team: String,
    #[serde(default)]
    pub site: String,
    #[serde(default)]
    pub contest: String,
    #[serde(default)]
    pub machine_number: Option<u32>,
    /// Set when the key is already retired.
    #[serde(default)]
    pub retired_at: Option<String>,
    /// Set while the stick is archived.
    #[serde(default)]
    pub archived_at: Option<String>,
    /// The disk this stick was written to, when Forge reported it.
    #[serde(default)]
    pub hardware: Option<HubStickDisk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct HubStickDisk {
    /// The first 8 hex digits of the disk's fingerprint.
    pub id: String,
    pub write_count: u32,
}

/// One round of a judge a Hub contest follows.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HubRound {
    /// `codeforces` or `vjudge`.
    pub judge: String,
    pub round_id: u64,
}

/// A contest of the organization, as the Hub lists it. The profile takes its name, judge and
/// contest number from its round. A contest has one; of one saved with several, the first counts.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HubContest {
    pub name: String,
    #[serde(default)]
    pub rounds: Vec<HubRound>,
    /// Password of the `admin` account on this contest's sticks. The Hub sends it only to admins.
    #[serde(default)]
    pub admin_password: Option<crate::HubSecret>,
    /// When the first round starts and the last one ends, in UTC. Left out until the judges have said.
    #[serde(default)]
    pub starts_at: Option<ck_protocol::Timestamp>,
    #[serde(default)]
    pub ends_at: Option<ck_protocol::Timestamp>,
    /// The language the organiser chose for the notice and How-to. Left out for English.
    #[serde(default)]
    pub notice_language: Option<String>,
    /// The Hub id of the profile the contest starts from, to suggest it when the contest is chosen.
    #[serde(default)]
    pub default_profile_id: Option<String>,
}

impl HubContest {
    /// The value for `Settings.notice_language`: the Hub's code when it is 2 or 3 lowercase ASCII
    /// letters, else `None` (English). A code the Hub should have refused is never written.
    #[must_use]
    pub fn notice_language(&self) -> Option<String> {
        self.notice_language.clone().filter(|code| {
            (2..=3).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_lowercase())
        })
    }

    /// The window for `Settings.contest_window`: always the Hub's UTC times, never the local ones.
    /// `None` unless both are known and form a valid window.
    #[must_use]
    pub fn window(&self) -> Option<ck_protocol::ContestWindow> {
        let window = ck_protocol::ContestWindow {
            start: self.starts_at?,
            end: self.ends_at?,
        };
        window.is_valid().then_some(window)
    }
}

/// The contests of the organization the admin is signed in to.
pub fn list_contests(hub: &str, session: &HubSession) -> Result<Vec<HubContest>, Error> {
    let base = checked_base(hub)?;
    let mut answer = agent()
        .get(session.org_url(base, "/contests")?)
        .header(AUTHORIZATION, session.authorization()?)
        .call()
        .map_err(|e| unreachable_hub(base, &e))?;
    match answer.status().as_u16() {
        200 => answer
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_json()
            .map_err(|e| Error::Hub(format!("The Hub returned an unreadable response: {e}"))),
        401 => Err(Error::SignedOut(
            "Please sign in again to view the contests.".into(),
        )),
        403 => Err(Error::Hub(
            "This account is not permitted to view the contests.".into(),
        )),
        status => Err(Error::Hub(format!(
            "The Hub responded with {status} while listing the contests."
        ))),
    }
}

// Require the named field so a malformed response cannot silently disable encryption.
#[derive(Deserialize)]
#[serde(untagged)]
enum HubDataRecipient {
    Configured { data_recipient: String },
    Unconfigured { data_recipient: () },
}

/// A successful lookup can return no recipient when the organization has no data key configured.
pub fn fetch_data_recipient(hub: &str, session: &HubSession) -> Result<Option<String>, Error> {
    let base = checked_base(hub)?;
    let mut answer = agent()
        .get(session.org_url(base, "/data-recipient")?)
        .header(AUTHORIZATION, session.authorization()?)
        .call()
        .map_err(|e| unreachable_hub(base, &e))?;
    let response: HubDataRecipient = match answer.status().as_u16() {
        200 => answer
            .body_mut()
            .with_config()
            .limit(4096)
            .read_json()
            .map_err(|_| Error::Hub("The Hub returned an unreadable data recipient.".into()))?,
        401 => return Err(Error::SignedOut("Please sign in to the Hub again.".into())),
        403 => {
            return Err(Error::Hub(
                "This account is not permitted to read the organization's data recipient.".into(),
            ));
        }
        status => {
            return Err(Error::Hub(format!(
                "The Hub responded with {status} while reading the organization's data recipient."
            )));
        }
    };
    let probe = Settings {
        data_recipient: match response {
            HubDataRecipient::Configured { data_recipient } => Some(data_recipient),
            HubDataRecipient::Unconfigured { data_recipient: () } => None,
        },
        ..Settings::default()
    };
    // An invalid recipient would leave recordings unreadable.
    if probe
        .validate()
        .contains(&ck_protocol::Problem::DataRecipientInvalid)
    {
        return Err(Error::Hub(
            "The Hub returned an invalid data recipient.".into(),
        ));
    }
    Ok(probe.data_recipient)
}

/// What the Hub keeps as the organization's privacy notice. Only `text` is read: the Hub's default
/// texts are for the admin to look at and are never written to a stick.
#[derive(Deserialize)]
struct HubPrivacyNotice {
    text: Option<String>,
}

/// What the Hub says about the organization's privacy notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HubNotice {
    /// This Hub has no such route yet: the profile's notice stays as it is.
    Unknown,
    /// Nobody saved a notice: the stick gets none (the Hub's defaults are never used).
    NoneSaved,
    /// A saved notice that passed the stick's rule.
    Saved(String),
}

/// The privacy notice the organization saved on the Hub, ready for `Settings.privacy_notice`.
pub fn fetch_privacy_notice(hub: &str, session: &HubSession) -> Result<HubNotice, Error> {
    let base = checked_base(hub)?;
    let mut answer = agent()
        .get(session.org_url(base, "/privacy-notice")?)
        .header(AUTHORIZATION, session.authorization()?)
        .call()
        .map_err(|e| unreachable_hub(base, &e))?;
    match answer.status().as_u16() {
        200 => {
            let saved: HubPrivacyNotice = answer
                .body_mut()
                .with_config()
                .limit(64 * 1024)
                .read_json()
                .map_err(|e| Error::Hub(format!("The Hub returned an unreadable response: {e}")))?;
            checked_privacy_notice(saved.text)
        }
        // An older Hub has no such route; that is "no notice", not a failure at every sign-in.
        404 => Ok(HubNotice::Unknown),
        401 => Err(Error::SignedOut(
            "Please sign in again to read the privacy notice.".into(),
        )),
        403 => Err(Error::Hub(
            "This account is not permitted to read the privacy notice.".into(),
        )),
        status => Err(Error::Hub(format!(
            "The Hub responded with {status} while reading the privacy notice."
        ))),
    }
}

/// Refuses a notice the stick would not accept. The notice is shown on the login screen, so one with
/// control or direction characters must never be written; the protocol's own rule decides, not a copy.
fn checked_privacy_notice(text: Option<String>) -> Result<HubNotice, Error> {
    let Some(text) = text else {
        return Ok(HubNotice::NoneSaved);
    };
    let probe = Settings {
        privacy_notice: Some(text.clone()),
        ..Settings::default()
    };
    if probe
        .validate()
        .contains(&ck_protocol::Problem::PrivacyNoticeInvalid)
    {
        return Err(Error::Hub(
            "The privacy notice saved on the Hub cannot go on a stick: it must be 1 to 2000 characters, with line breaks only. Please correct it on the Hub.".into(),
        ));
    }
    Ok(HubNotice::Saved(text))
}

/// Every stick of the organization the admin is signed in to.
pub fn list_sticks(hub: &str, session: &HubSession) -> Result<Vec<HubStick>, Error> {
    let base = checked_base(hub)?;
    let mut answer = agent()
        .get(session.org_url(base, "/sticks")?)
        .header(AUTHORIZATION, session.authorization()?)
        .call()
        .map_err(|e| unreachable_hub(base, &e))?;
    match answer.status().as_u16() {
        200 => answer
            .body_mut()
            .with_config()
            .limit(8 * 1024 * 1024)
            .read_json()
            .map_err(|e| Error::Hub(format!("The Hub returned an unreadable response: {e}"))),
        401 => Err(Error::SignedOut(
            "Please sign in again to view the sticks.".into(),
        )),
        403 => Err(Error::Hub(
            "This account is not permitted to view the sticks.".into(),
        )),
        409 => Err(Error::Hub(
            "Listing sticks in Forge requires an account with a single organization.".into(),
        )),
        status => Err(Error::Hub(format!(
            "The Hub responded with {status} while listing the sticks."
        ))),
    }
}

#[derive(Serialize)]
struct SignRequest {
    config: String,
}

#[derive(Deserialize)]
struct SignAnswer {
    signature: String,
}

/// Asks the Hub to sign the exact bytes of a stick's settings file and returns the text of the
/// signature file that goes next to it. The Hub signs only for an admin, and only settings of a
/// stick that is not another organization's.
pub fn sign_settings(hub: &str, session: &HubSession, settings: &[u8]) -> Result<String, Error> {
    let base = checked_base(hub)?;
    let bearer = session.authorization()?;
    let request = SignRequest {
        config: base64::engine::general_purpose::STANDARD.encode(settings),
    };
    let mut answer = agent()
        .post(session.org_url(base, "/config-signatures")?)
        .header(AUTHORIZATION, bearer)
        .send_json(&request)
        .map_err(|e| unreachable_hub(base, &e))?;
    match answer.status().as_u16() {
        200 => answer
            .body_mut()
            .with_config()
            .limit(4096)
            .read_json::<SignAnswer>()
            .map(|answer| answer.signature)
            .map_err(|_| Error::Hub("The Hub returned an unreadable signature.".into())),
        401 => Err(Error::SignedOut(
            "Please sign in again to have the settings signed.".into(),
        )),
        403 => Err(Error::Hub("This account is not permitted to have settings signed.".into())),
        409 => Err(Error::Hub(
            "The Hub will not sign settings for a stick ID that belongs to another organization."
                .into(),
        )),
        429 => Err(Error::Hub(
            "Too many settings were submitted for signing within one minute. Please try again shortly.".into(),
        )),
        503 => Err(Error::Hub(
            "This Hub has no settings signing key yet, so it cannot sign settings.".into(),
        )),
        status => Err(Error::Hub(format!(
            "The Hub responded with {status} while signing the settings."
        ))),
    }
}

#[derive(Serialize)]
struct ConfigHashRequest<'a> {
    stick_id: &'a StickId,
    sha256: &'a str,
}

/// Tells the Hub the SHA-256 of the settings file written for a stick, so it can warn when the stick
/// later reports another one. Not telling it never changes what was written: that stick is then
/// only not checked.
pub fn record_config_hash(
    hub: &str,
    session: &HubSession,
    stick_id: &StickId,
    sha256: &str,
) -> Result<(), Error> {
    let base = checked_base(hub)?;
    let bearer = session.authorization()?;
    let answer = agent()
        .post(session.org_url(base, "/config-hashes")?)
        .header(AUTHORIZATION, bearer)
        .send_json(&ConfigHashRequest { stick_id, sha256 })
        .map_err(|e| unreachable_hub(base, &e))?;
    match answer.status().as_u16() {
        204 => Ok(()),
        401 => Err(Error::SignedOut(
            "Please sign in again to record the settings.".into(),
        )),
        403 => Err(Error::Hub(
            "This account is not permitted to record settings.".into(),
        )),
        status => Err(Error::Hub(format!(
            "The Hub responded with {status} while recording the settings."
        ))),
    }
}

/// Retires a previous stick key without removing its history from the Hub.
pub fn retire_stick_credential(hub: &str, session: &HubSession, id: &str) -> Result<(), Error> {
    let id = StickId::parse(id.trim())
        .map_err(|_| Error::Hub("Please enter a valid stick ID.".into()))?;
    let base = checked_base(hub)?;
    let answer = agent()
        .delete(session.org_url(base, &format!("/sticks/{id}/credential"))?)
        .header(AUTHORIZATION, session.authorization()?)
        .call()
        .map_err(|e| unreachable_hub(base, &e))?;
    let status = answer.status().as_u16();
    match status {
        204 => Ok(()),
        401 => Err(Error::SignedOut(
            "Please sign in again to retire the stick key.".into(),
        )),
        403 => Err(Error::Hub(
            "This account is not permitted to retire stick keys.".into(),
        )),
        404 => Err(Error::NoSuchStick),
        409 => Err(Error::Hub(
            "Retiring this key in Forge requires an account with a single organization.".into(),
        )),
        _ => Err(Error::Hub(format!(
            "The Hub responded with {status} while retiring the stick key."
        ))),
    }
}

#[derive(Debug, Deserialize, serde::Serialize, PartialEq, Eq)]
pub struct ProfileSummary {
    pub id: String,
    pub name: String,
    /// The contests that start from this profile, as the Hub says; an older Hub says none.
    #[serde(default)]
    pub default_for: Vec<String>,
}

/// A profile as the Hub keeps it: the settings and the wallpaper picture, if any.
#[derive(Debug)]
pub struct HubProfile {
    pub name: String,
    pub settings: Settings,
    pub stick_key_window: Option<StickKeyWindow>,
    pub wallpaper: Option<Wallpaper>,
}

#[derive(Deserialize)]
struct ProfileAnswer {
    name: String,
    settings: serde_json::Value,
    wallpaper: Option<WallpaperName>,
}

#[derive(Deserialize)]
struct WallpaperName {
    name: String,
}

/// The profiles of the organization the admin works in (the chosen one when there are several).
pub fn list_profiles(hub: &str, session: &HubSession) -> Result<Vec<ProfileSummary>, Error> {
    let base = checked_base(hub)?;
    let mut answer = agent()
        .get(session.org_url(base, "/profiles")?)
        .header(AUTHORIZATION, session.authorization()?)
        .call()
        .map_err(|e| unreachable_hub(base, &e))?;
    check_profile_status(&mut answer)?;
    answer
        .body_mut()
        .read_json()
        .map_err(|e| Error::Hub(format!("The Hub returned an unreadable response: {e}")))
}

/// One profile of the organization, with its wallpaper picture.
pub fn fetch_profile(hub: &str, session: &HubSession, id: &str) -> Result<HubProfile, Error> {
    request_profile(hub, session, id, true)
}

#[derive(Deserialize)]
struct WifiPasswordAnswer {
    password: WifiPassword,
}

/// The Wi-Fi password the Hub keeps for profile `id`, or `None` when it keeps none.
///
/// # Errors
/// [`Error::Hub`] when the Hub cannot hand it out (an older Hub without the route), or any error of
/// the request.
pub fn fetch_wifi_password(
    hub: &str,
    session: &HubSession,
    id: &str,
) -> Result<Option<WifiPassword>, Error> {
    check_profile_id(id)?;
    let base = checked_base(hub)?;
    let mut answer = agent()
        .get(session.org_url(base, &format!("/profiles/{id}/wifi-password"))?)
        .header(AUTHORIZATION, session.authorization()?)
        .call()
        .map_err(|e| unreachable_hub(base, &e))?;
    match answer.status().as_u16() {
        // The route answers a missing password with an error in JSON; a Hub without the route
        // answers an empty 404 or a 405, and must not end up as an open network on the stick.
        404 | 405 => {
            let text = answer.body_mut().read_to_string().unwrap_or_default();
            if serde_json::from_str::<serde_json::Value>(&text)
                .is_ok_and(|v| v.get("error").is_some())
            {
                Ok(None)
            } else {
                Err(Error::Hub(
                    "This Hub cannot hand out the saved Wi-Fi password yet. Please try again after the Hub is updated.".to_owned(),
                ))
            }
        }
        _ => {
            check_profile_status(&mut answer)?;
            let found: WifiPasswordAnswer = answer.body_mut().read_json().map_err(|_| {
                Error::Hub("The Hub returned an unreadable Wi-Fi password.".to_owned())
            })?;
            Ok(Some(found.password))
        }
    }
}

/// Without `with_wallpaper` the picture is not asked for and the answer has none, so such a profile
/// must not be uploaded again.
pub(crate) fn request_profile(
    hub: &str,
    session: &HubSession,
    id: &str,
    with_wallpaper: bool,
) -> Result<HubProfile, Error> {
    check_profile_id(id)?;
    let base = checked_base(hub)?;
    let bearer = session.authorization()?;
    let mut answer = agent()
        .get(session.org_url(base, &format!("/profiles/{id}"))?)
        .header(AUTHORIZATION, bearer.clone())
        .call()
        .map_err(|e| unreachable_hub(base, &e))?;
    check_profile_status(&mut answer)?;
    let profile: ProfileAnswer = answer
        .body_mut()
        .read_json()
        .map_err(|e| Error::Hub(format!("The Hub returned an unreadable response: {e}")))?;
    let stick_key_window = serde_json::from_value(
        profile
            .settings
            .get("stick_key_window")
            .cloned()
            .unwrap_or_default(),
    )
    .map_err(|e| {
        Error::Hub(format!(
            "The Hub has an unreadable stick key validity window: {e}"
        ))
    })?;
    let settings = serde_json::from_value(profile.settings).map_err(|e| {
        Error::Hub(format!(
            "The Hub has settings that this version cannot read: {e}"
        ))
    })?;
    let wallpaper = match profile.wallpaper.filter(|_| with_wallpaper) {
        Some(WallpaperName { name }) => {
            let mut picture = agent()
                .get(session.org_url(base, &format!("/profiles/{id}/wallpaper"))?)
                .header(AUTHORIZATION, bearer.clone())
                .call()
                .map_err(|e| unreachable_hub(base, &e))?;
            check_profile_status(&mut picture)?;
            let bytes = picture
                .body_mut()
                .with_config()
                .limit(MAX_WALLPAPER_BYTES)
                .read_to_vec()
                .map_err(|e| {
                    Error::Hub(format!("The Hub returned an unreadable wallpaper: {e}"))
                })?;
            Some(Wallpaper { name, bytes })
        }
        None => None,
    };
    Ok(HubProfile {
        name: profile.name,
        settings,
        stick_key_window,
        wallpaper,
    })
}

/// Creates the profile `id` on the Hub or replaces it. No wallpaper removes the Hub's picture.
pub fn upload_profile(
    hub: &str,
    session: &HubSession,
    id: &str,
    profile: &HubProfile,
) -> Result<(), Error> {
    check_profile_id(id)?;
    let base = checked_base(hub)?;
    let wallpaper = profile.wallpaper.as_ref().map(|w| {
        json!({ "name": w.name, "data_base64": base64::engine::general_purpose::STANDARD.encode(&w.bytes) })
    });
    // The Hub keeps the Wi-Fi password encrypted, but it only goes over https or to this PC.
    let mut shared = profile.settings.clone();
    if let Some(wifi) = &mut shared.wifi
        && !safe_for_password(base)
    {
        wifi.password = None;
    }
    let mut settings = serde_json::to_value(&shared)
        .map_err(|e| Error::Hub(format!("The settings cannot be sent: {e}")))?;
    if let Some(window) = &profile.stick_key_window {
        settings["stick_key_window"] = json!(window);
    }
    let mut answer = agent()
        .put(session.org_url(base, &format!("/profiles/{id}"))?)
        .header(AUTHORIZATION, session.authorization()?)
        .send_json(json!({ "name": profile.name, "settings": settings, "wallpaper": wallpaper }))
        .map_err(|e| unreachable_hub(base, &e))?;
    check_profile_status(&mut answer)
}

/// Removes the profile `id` from the Hub. While contests start from it the Hub answers 409
/// (`Error::ProfileInUse`) and keeps it, unless `force`, which also clears it from those contests.
pub fn delete_profile(
    hub: &str,
    session: &HubSession,
    id: &str,
    force: bool,
) -> Result<(), Error> {
    check_profile_id(id)?;
    let base = checked_base(hub)?;
    let query = if force { "?force=true" } else { "" };
    let mut answer = agent()
        .delete(session.org_url(base, &format!("/profiles/{id}{query}"))?)
        .header(AUTHORIZATION, session.authorization()?)
        .call()
        .map_err(|e| unreachable_hub(base, &e))?;
    if answer.status().as_u16() == 404 {
        return Ok(());
    }
    check_profile_status(&mut answer)
}

/// The id goes into a Hub address, and a profile file from another admin can hold any `hub_id`,
/// so one with a `/`, `..` or `?` must not steer the admin's token to another Hub route. It is
/// also a folder name when a profile is loaded.
pub(crate) fn check_profile_id(id: &str) -> Result<(), Error> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(Error::Hub(
            "The Hub provided a profile ID that cannot be used as a folder name.".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn unreachable_hub(base: &str, error: &ureq::Error) -> Error {
    Error::Hub(format!("The Hub at {base} could not be reached: {error}"))
}

/// Plain words for what the Hub answers to a profile request; `Ok` for any success.
fn check_profile_status(answer: &mut ureq::http::Response<ureq::Body>) -> Result<(), Error> {
    let status = answer.status().as_u16();
    if (200..300).contains(&status) {
        return Ok(());
    }
    let text = answer.body_mut().read_to_string().unwrap_or_default();
    Err(Error::Hub(match status {
        401 => {
            return Err(Error::SignedOut(
                "Your session has ended. Please sign in again.".to_owned(),
            ));
        }
        403 => "This account is not an administrator.".to_owned(),
        404 => "The Hub has no such profile.".to_owned(),
        405 => "This Hub is too old to delete profiles; nothing was deleted.".to_owned(),
        400 | 413 => format!("The Hub refused the profile: {text}"),
        409 => {
            let contests = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| {
                    v["contests"].as_array().map(|all| {
                        all.iter()
                            .filter_map(|c| c.as_str().map(str::to_owned))
                            .collect::<Vec<_>>()
                    })
                })
                .unwrap_or_default();
            return Err(Error::ProfileInUse(contests));
        }
        code => format!("The Hub responded with {code}."),
    }))
}

/// Ends the session at the Hub. A Hub that cannot be reached is not an error: the session ends by
/// itself.
pub fn sign_out(hub: &str, session: &HubSession) {
    let Ok(base) = checked_base(hub) else { return };
    let Ok(bearer) = session.authorization() else {
        return;
    };
    let _ = agent()
        .post(format!("{base}/api/v1/logout"))
        .header(AUTHORIZATION, bearer)
        .send_empty();
}

pub(crate) fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        // A redirect would resend the code or the token to wherever it points.
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into()
}

/// A password may only go over https, or to this PC (a Hub started for a test).
fn safe_for_password(base: &str) -> bool {
    if base.starts_with("https://") {
        return true;
    }
    let Some(rest) = base.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    // Text before an `@` is a user name, and the real host comes after it.
    if authority.contains('@') {
        return false;
    }
    let host = authority.split(':').next().unwrap_or("");
    matches!(host, "localhost" | "127.0.0.1")
}

#[cfg(test)]
mod tests {
    use super::{HubNotice, HubSession, Organization, pick_organization, safe_for_password};

    fn org(slug: &str) -> Organization {
        Organization {
            slug: slug.to_owned(),
            name: String::new(),
        }
    }

    #[test]
    fn the_organization_is_the_only_one_or_the_one_chosen() {
        let one = [org("acm")];
        // A stale choice never overrides a single organization.
        assert_eq!(pick_organization(&one, Some("other")).unwrap().slug, "acm");
        let two = [org("acm"), org("ioi")];
        assert_eq!(pick_organization(&two, Some("ioi")).unwrap().slug, "ioi");
        assert!(pick_organization(&two, None).is_err());
        assert!(pick_organization(&two, Some("gone")).is_err());
        assert!(pick_organization(&[], None).is_err());
        // The slug goes into a URL path.
        assert!(pick_organization(&[org("../x")], None).is_err());
    }

    use std::path::Path;

    /// Serves one canned answer to each request on this PC and returns the Hub's address.
    fn stub_hub(status_line: &'static str, body: &'static str) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut request = [0_u8; 2048];
                let _ = stream.read(&mut request);
                let answer = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        address
    }

    #[test]
    fn the_notice_route_maps_each_answer() {
        let session = HubSession::restore("token".to_owned(), "a@example.test".to_owned());
        session.org.set("acme".to_owned()).unwrap();
        let fetch = |status, body| super::fetch_privacy_notice(&stub_hub(status, body), &session);
        // An older Hub: no failure at every sign-in, and nothing to write.
        assert_eq!(fetch("404 Not Found", "{}").unwrap(), HubNotice::Unknown);
        assert_eq!(
            fetch("200 OK", r#"{"text":null,"defaults":{"en":"D","ro":"D"}}"#).unwrap(),
            HubNotice::NoneSaved
        );
        assert_eq!(
            fetch("200 OK", r#"{"text":"Hello"}"#).unwrap(),
            HubNotice::Saved("Hello".to_owned())
        );
        assert!(fetch("200 OK", r#"{"text":"a\u202eb"}"#).is_err());
        assert!(fetch("401 Unauthorized", "{}").is_err());
        assert!(fetch("403 Forbidden", "{}").is_err());
        assert!(fetch("500 Internal Server Error", "{}").is_err());
    }

    #[test]
    fn the_wifi_password_route_maps_each_answer() {
        let session = HubSession::restore("token".to_owned(), "a@example.test".to_owned());
        session.org.set("acme".to_owned()).unwrap();
        let fetch =
            |status, body| super::fetch_wifi_password(&stub_hub(status, body), &session, "p-1");
        // Built at runtime so secret scanners do not flag a fixture as a hard-coded credential.
        let saved = ["from", "the", "hub"].join(" ");
        let body = serde_json::json!({ "password": saved }).to_string().leak();
        let found = fetch("200 OK", body).unwrap();
        assert_eq!(
            found.as_ref().map(super::WifiPassword::expose),
            Some(saved.as_str())
        );
        // None saved: the Hub says so in JSON.
        assert!(
            fetch("404 Not Found", r#"{"error":"none"}"#)
                .unwrap()
                .is_none()
        );
        // A Hub without the route must not end up as an open network on the stick.
        assert!(fetch("404 Not Found", "").is_err());
        assert!(fetch("405 Method Not Allowed", "").is_err());
        assert!(fetch("401 Unauthorized", "{}").is_err());
        assert!(fetch("403 Forbidden", "{}").is_err());
        assert!(fetch("500 Internal Server Error", "{}").is_err());
        assert!(fetch("200 OK", "{}").is_err());
    }

    #[test]
    fn a_saved_privacy_notice_is_used_and_a_default_never_is() {
        let body =
            r#"{"text":null,"defaults":{"en":"Default.","ro":"Implicit."},"max_chars":2000}"#;
        let saved: super::HubPrivacyNotice = serde_json::from_str(body).unwrap();
        assert_eq!(
            super::checked_privacy_notice(saved.text).unwrap(),
            HubNotice::NoneSaved
        );
        let own = "We record the screen.\nAsk us.".to_owned();
        assert_eq!(
            super::checked_privacy_notice(Some(own.clone())).unwrap(),
            HubNotice::Saved(own)
        );
        // Characters, not bytes: 2000 of these are 4000 bytes.
        assert!(super::checked_privacy_notice(Some("\u{103}".repeat(2000))).is_ok());
    }

    #[test]
    fn a_hostile_or_oversize_privacy_notice_is_refused() {
        let too_long = "a".repeat(2001);
        for bad in [
            "",
            "\r",
            "a\tb",
            "a\0b",
            "\u{7f}",
            "\u{85}",
            "\u{1b}[31mred",
            "\u{202e}txt",
            "\u{2066}txt",
            too_long.as_str(),
        ] {
            let refused = super::checked_privacy_notice(Some(bad.to_owned()));
            assert!(refused.is_err(), "{bad:?}");
        }
        assert!(serde_json::from_str::<super::HubPrivacyNotice>(r#"{"text":5}"#).is_err());
    }

    #[test]
    fn only_https_or_this_pc_may_get_a_password() {
        assert!(safe_for_password("https://hub.example.org"));
        assert!(safe_for_password("http://127.0.0.1:8088"));
        assert!(safe_for_password("http://localhost:8088"));
        assert!(!safe_for_password("http://hub.example.org"));
        assert!(!safe_for_password("http://127.0.0.1.evil.org"));
        assert!(!safe_for_password("http://localhost:80@evil.org"));
        assert!(!safe_for_password("http://localhost@evil.org/"));
        assert!(!safe_for_password("hub.example.org"));
    }

    #[test]
    fn a_profile_id_cannot_steer_the_request_to_another_hub_route() {
        let session = HubSession::restore("token".to_owned(), "a@example.test".to_owned());
        // Port 1 is closed: a request that was sent would say "could not be reached", not "profile ID".
        let hub = "http://127.0.0.1:1";
        let profile = super::HubProfile {
            name: String::new(),
            settings: serde_json::from_value(serde_json::json!({})).unwrap_or_default(),
            stick_key_window: None,
            wallpaper: None,
        };
        for id in ["../me", "a/b", "a?b", ""] {
            let fetched = super::fetch_profile(hub, &session, id)
                .unwrap_err()
                .to_string();
            let sent = super::upload_profile(hub, &session, id, &profile)
                .unwrap_err()
                .to_string();
            let removed = super::delete_profile(hub, &session, id, false)
                .unwrap_err()
                .to_string();
            assert!(
                fetched.contains("profile ID")
                    && sent.contains("profile ID")
                    && removed.contains("profile ID"),
                "{id}"
            );
        }
    }

    #[test]
    fn the_authorization_header_is_sensitive_and_hidden_from_debug() {
        let session = HubSession::restore("secret-token".to_owned(), "a@example.test".to_owned());
        let header = session.authorization().unwrap();
        assert!(header.is_sensitive());
        assert_eq!(header.to_str().unwrap(), "Bearer secret-token");
        assert!(!format!("{header:?}").contains("secret-token"));
    }

    #[test]
    fn a_token_the_header_cannot_hold_is_refused_without_printing_it() {
        let session = HubSession::restore(
            "bad
token"
                .to_owned(),
            "a@example.test".to_owned(),
        );
        let error = session.authorization().unwrap_err();
        assert!(!format!("{error} {error:?}").contains("bad"));
    }

    #[test]
    fn no_source_builds_a_bearer_header_outside_hub_rs() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for entry in std::fs::read_dir(src).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("hub.rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                assert!(!text.contains("\"Bearer "), "{}", path.display());
                assert!(!text.contains("\"authorization\""), "{}", path.display());
            }
        }
    }
}
