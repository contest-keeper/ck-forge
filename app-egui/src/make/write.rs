//! Steps 2 and 3, the sticks and the write: one image for each stick, written to the ticked disks by
//! `ck-forge stick write` started with administrator rights (the permission prompt of Windows or
//! macOS). The window stays unelevated, shows the helper's progress and can cancel. On other
//! systems it explains that writing to a file is available instead. The rules are those of `MakePage.svelte` of the earlier window.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Instant;

use ck_admin_core::{
    HUB_URL, HardwareId, HubStick, Profile, image_refuses, list_sticks, supports_enrolment, vault,
};
use ck_writer::{Disk, list_disks};
use eframe::egui::{self, Align, Context, Ui};

use crate::kit;
use crate::make::format::{self, stick_label};
use crate::make::progress::Bar;
use crate::make::stick_job::{Event as JobEvent, Request, run};
use crate::make::sticks::{Choice, confirm_retire};
use crate::theme::{Weight, tokens};
use crate::widgets::{self, Btn, Tone};

/// What a worker thread reports. The number tells which listing the answer belongs to.
enum Event {
    /// The size of the base image and the disks of this computer.
    Disks(u64, Result<(u64, Vec<Disk>), String>),
    /// What a base image supports, asked while signed in or not.
    Support(PathBuf, bool, Support),
    /// The Hub's sticks, asked as this account.
    Earlier(u64, String, Result<Vec<HubStick>, String>),
}

/// What the base image asks of a write.
#[derive(Clone, Default)]
pub(super) struct Support {
    /// Whether it can make each stick's key at first boot; unknown until it was asked, which is
    /// only done while signed in.
    pub(super) enrolment: Option<bool>,
    /// Why the image cannot read the saved profile (it is too old for a bookmark in it), if so.
    pub(super) refusal: Option<String>,
}

/// Whether it is known which sticks the listed disks held before.
enum Lookup {
    /// Known, not to be known (signed out, no serial numbers), or the admin goes on without it.
    Settled,
    /// The Hub is being asked. Nothing is erased meanwhile, or the question about old keys would
    /// be skipped.
    Pending,
    Failed(String),
}

/// Asks the Hub for its sticks.
fn hub_sticks() -> Result<Vec<HubStick>, String> {
    let session = vault::load().ok_or_else(|| "Please sign in to the Hub first.".to_owned())?;
    vault::forget_ended(&session, list_sticks(HUB_URL, &session)).map_err(|e| e.to_string())
}

/// Where a write goes.
enum Target {
    /// The disks to erase, each with its identity token as it was listed.
    Disks(Vec<(u32, String)>),
    /// A file: a test without a stick.
    File(PathBuf),
}

/// A write that waits for the answer about the old keys. What it erases and replaces is taken when
/// the button is pressed, so the question names exactly what the write then does.
pub(super) struct Asking {
    disks: Vec<(u32, String)>,
    before: Vec<HubStick>,
}

// The checkboxes and flags of a window are plain state, not a state machine.
#[allow(clippy::struct_excessive_bools)]
pub struct Screen {
    pub(super) disks: Vec<Disk>,
    /// The size of the base image the disks were listed for.
    pub(super) size: u64,
    /// Whether the disks are being listed, which can take seconds.
    listing: bool,
    /// True after "Find sticks" completed so an empty USB list can show an empty-state message.
    has_listed: bool,
    /// Goes up whenever the disks are forgotten, so a late answer is dropped.
    generation: u64,
    /// The base image the sticks are made from.
    pub(super) base: Option<PathBuf>,
    /// The saved profile the sticks get their settings from.
    pub(super) profile: Option<PathBuf>,
    /// The contest, team and site every stick of the next write gets.
    pick: crate::state::WritePick,
    /// The signed-in admin.
    pub(super) email: Option<String>,
    pub(super) support: Support,
    allow_virtual: bool,
    /// Go on without contest documents when the Hub has no list for the contest.
    allow_no_docs: bool,
    /// A file to write to instead of a disk.
    to_file: Option<PathBuf>,
    /// The disks the admin ticked.
    pub(super) chosen: BTreeSet<u32>,
    /// The admin ticked "I understand everything on this disk will be erased."
    pub(super) understood: bool,
    /// The erase question is on screen.
    asking_erase: bool,
    /// A write started and the window has not gone to its page yet.
    started: bool,
    /// What the Hub knows about each disk, from the sticks written to it before.
    pub(super) earlier: BTreeMap<u32, HubStick>,
    lookup: Lookup,
    /// How the lookup asks; tests never reach the credential vault or the Hub.
    hub_sticks: fn() -> Result<Vec<HubStick>, String>,
    asking: Option<Asking>,
    pub(super) failure: String,
    /// What the last write that worked reported.
    pub(super) success: String,
    job: Option<Job>,
    /// A write succeeded in this run.
    pub written: bool,
    /// A write that worked, until the page takes it: the sticks it replaced, and whether to retire
    /// their keys.
    finished: Option<Finished>,
    events: Receiver<Event>,
    sender: Sender<Event>,
}

/// The sticks a write replaced, whether to retire their keys, and the account it was started in.
pub type Finished = (Vec<HubStick>, bool, Option<String>);

/// A write that is running on its own thread.
struct Job {
    cancel: Arc<AtomicBool>,
    bar: Bar,
    events: Receiver<JobEvent>,
    before: Vec<HubStick>,
    retire: bool,
    account: Option<String>,
    /// How many sticks it writes; none for a test file.
    disks: usize,
    started: Instant,
}

impl Default for Screen {
    fn default() -> Self {
        let (sender, events) = channel();
        Self {
            disks: Vec::new(),
            size: 0,
            listing: false,
            has_listed: false,
            generation: 0,
            base: None,
            profile: None,
            pick: crate::state::WritePick::default(),
            email: None,
            support: Support::default(),
            allow_virtual: false,
            allow_no_docs: false,
            to_file: None,
            chosen: BTreeSet::new(),
            understood: false,
            asking_erase: false,
            started: false,
            earlier: BTreeMap::new(),
            lookup: Lookup::Settled,
            hub_sticks: if cfg!(test) {
                || Err("no Hub in tests".to_owned())
            } else {
                hub_sticks
            },
            asking: None,
            failure: String::new(),
            success: String::new(),
            job: None,
            written: false,
            finished: None,
            events,
            sender,
        }
    }
}

/// Whether the window writes the sticks itself, through the permission prompt of the system.
pub(super) const CAN_WRITE: bool = cfg!(any(windows, target_os = "macos"));

const UNSUPPORTED_WRITE_MESSAGE: &str = "Writing directly to a USB stick is supported only on Windows and macOS. Use \"Write into an image file\" below to save a stick image, then write it to a stick with your system's disk writer.";

/// The disks that held a stick the Hub still knows as working.
fn matched(disks: &[Disk], sticks: &[HubStick]) -> BTreeMap<u32, HubStick> {
    let mut known = BTreeMap::new();
    for disk in disks {
        let Some(hardware) = HardwareId::of(disk) else {
            continue;
        };
        // The Hub shows the first 8 digits of the fingerprint.
        let id: String = hardware.fingerprint.chars().take(8).collect();
        let stick = sticks.iter().find(|stick| {
            stick.hardware.as_ref().is_some_and(|on| on.id == id)
                && stick.retired_at.is_none()
                && stick.archived_at.is_none()
        });
        if let Some(stick) = stick {
            known.insert(disk.number, stick.clone());
        }
    }
    known
}

fn disk_word(count: usize) -> &'static str {
    if count == 1 { "disk" } else { "disks" }
}

impl Screen {
    pub fn writing(&self) -> bool {
        self.job.is_some()
    }

    /// The write that just worked, if one did.
    pub fn take_finished(&mut self) -> Option<Finished> {
        self.finished.take()
    }

    /// Drops the listed disks and everything said about them. A new listing may put another disk at
    /// a number, so no tick and no confirmation may outlive the list it was made on.
    fn forget_disks(&mut self) {
        self.generation += 1;
        self.listing = false;
        self.has_listed = false;
        self.disks.clear();
        self.chosen.clear();
        self.understood = false;
        self.asking_erase = false;
        self.earlier.clear();
        self.lookup = Lookup::Settled;
        self.asking = None;
    }

    /// The base image was chosen or made again, perhaps at the same place.
    pub fn base_replaced(&mut self) {
        self.forget_disks();
        self.base = None;
    }

    /// Takes in what the shared state has now.
    pub fn follow(
        &mut self,
        base: Option<&Path>,
        profile: Option<&Path>,
        email: Option<&str>,
        pick: &crate::state::WritePick,
        ctx: &Context,
    ) {
        let mut ask = self.profile.as_deref() != profile && self.base.is_some();
        self.profile = profile.map(Path::to_owned);
        self.pick.clone_from(pick);
        if self.base.as_deref() != base {
            // The disks were checked against the size of the old image.
            self.forget_disks();
            self.base = base.map(Path::to_owned);
            ask = true;
        }
        if self.email.as_deref() != email {
            // What one account's Hub said is not for another.
            self.email = email.map(str::to_owned);
            self.earlier.clear();
            self.asking = None;
            self.look_up_earlier(ctx.clone());
            ask = true;
        }
        if ask {
            self.ask_support(ctx.clone());
        }
    }

    /// The profile was saved: what the image makes of it has to be asked again.
    pub fn profile_saved(&mut self, ctx: &Context) {
        self.ask_support(ctx.clone());
    }

    /// Asks the base image what it supports; reading it can take a while.
    fn ask_support(&mut self, ctx: Context) {
        self.support = Support::default();
        let Some(base) = self.base.clone() else {
            return;
        };
        let signed_in = self.email.is_some();
        let profile = self.profile.clone();
        let sender = self.sender.clone();
        thread::spawn(move || {
            // An image that cannot be asked about enrolment counts as one that cannot enrol: nothing is
            // written to a stick with it.
            let support = Support {
                enrolment: signed_in.then(|| supports_enrolment(&base).unwrap_or(false)),
                refusal: profile
                    .and_then(|path| Profile::load(&path).ok())
                    .and_then(|profile| image_refuses(&base, &profile.settings)),
            };
            // The window may be gone by now; then nobody needs the answer.
            let _ = sender.send(Event::Support(base, signed_in, support));
            ctx.request_repaint();
        });
    }

    fn list(&mut self, ctx: Context) {
        self.forget_disks();
        self.failure.clear();
        self.listing = true;
        let generation = self.generation;
        let base = self.base.clone();
        let sender = self.sender.clone();
        thread::spawn(move || {
            // Without the size of the image a stick that is too small would be offered, so an
            // image that cannot be read lists nothing.
            let size = base.map_or(Ok(0), |base| {
                ck_writer::thin::image_len(&base).map_err(|e| e.to_string())
            });
            let result = size.and_then(|size| {
                let disks = list_disks().map_err(|e| e.to_string())?;
                Ok((size, disks))
            });
            let _ = sender.send(Event::Disks(generation, result));
            ctx.request_repaint();
        });
    }

    /// Asks the Hub which sticks the listed disks held, when somebody is signed in to ask.
    fn look_up_earlier(&mut self, ctx: Context) {
        self.lookup = Lookup::Settled;
        let Some(email) = self.email.clone() else {
            return;
        };
        if !self.disks.iter().any(|disk| HardwareId::of(disk).is_some()) {
            return;
        }
        self.lookup = Lookup::Pending;
        let generation = self.generation;
        let ask = self.hub_sticks;
        let sender = self.sender.clone();
        thread::spawn(move || {
            // The window may be gone by now; then nobody needs the answer.
            let _ = sender.send(Event::Earlier(generation, email, ask()));
            ctx.request_repaint();
        });
    }

    /// Takes what the worker threads reported.
    pub fn receive(&mut self, ctx: &Context) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Disks(generation, result) if generation == self.generation => {
                    self.listing = false;
                    match result {
                        Ok((size, disks)) => {
                            self.size = size;
                            self.disks = disks;
                            self.has_listed = true;
                            self.look_up_earlier(ctx.clone());
                        }
                        Err(why) => self.failure = why,
                    }
                }
                Event::Support(base, signed_in, support)
                    if self.base.as_ref() == Some(&base) && signed_in == self.email.is_some() =>
                {
                    self.support = support;
                }
                Event::Earlier(generation, email, result)
                    if generation == self.generation && self.email.as_ref() == Some(&email) =>
                {
                    match result {
                        Ok(sticks) => {
                            self.earlier = matched(&self.disks, &sticks);
                            self.lookup = Lookup::Settled;
                        }
                        Err(why) => self.lookup = Lookup::Failed(why),
                    }
                }
                // An answer about disks, an image or an account that is no longer the one shown.
                Event::Disks(..) | Event::Support(..) | Event::Earlier(..) => {}
            }
        }
        self.receive_job(ctx);
    }

    fn receive_job(&mut self, ctx: &Context) {
        let Some(job) = &mut self.job else {
            return;
        };
        let mut ended = None;
        while let Ok(event) = job.events.try_recv() {
            match event {
                JobEvent::Progress(progress) => job.bar.update(progress, Instant::now()),
                JobEvent::Done(result) => ended = Some(result),
            }
        }
        let Some(result) = ended else {
            return;
        };
        let Some(job) = self.job.take() else {
            return;
        };
        self.understood = false;
        self.allow_no_docs = false;
        let took = format::duration(job.started.elapsed().as_secs());
        match &result {
            Ok(_) => {
                let what = match job.disks {
                    0 => "into the test file (no stick was written)".to_owned(),
                    1 => "on the stick".to_owned(),
                    count => format!("on {count} sticks"),
                };
                self.success = format!("Written and read back {what} in {took}.");
            }
            Err(why) => self.failure.clone_from(why),
        }
        // A test file replaces no stick, so it completes nothing and retires nothing.
        if job.disks == 0 {
            return;
        }
        // The Hub may point at new sticks now, even after a write that partly failed.
        self.generation += 1;
        self.earlier.clear();
        self.look_up_earlier(ctx.clone());
        if result.is_ok() {
            self.written = true;
            // Only here: the old keys are needed until the new sticks are written and read back.
            self.finished = Some((job.before, job.retire, job.account));
        }
    }

    /// Unticks every disk that may not be written, such as a virtual one after its box is cleared.
    fn prune(&mut self) {
        let (disks, size, allow) = (&self.disks, self.size, self.allow_virtual);
        self.chosen.retain(|number| {
            disks
                .iter()
                .any(|disk| disk.number == *number && disk.check(size, allow).is_ok())
        });
    }

    fn ready(&self) -> bool {
        self.base.is_some() && self.profile.is_some()
    }

    /// Every stick is enrolled with the Hub at its first boot, so there is no writing without a
    /// sign-in. A stick with its secret in the settings file would let anyone who holds it read
    /// the secret.
    fn must_sign_in(&self) -> bool {
        self.email.is_none()
    }

    /// Signed in, but the base image cannot enrol (or is not read yet): nothing is written.
    fn enrolment_missing(&self) -> bool {
        self.email.is_some() && self.support.enrolment != Some(true)
    }

    fn can_write(&self, locked: bool) -> bool {
        // A stick belongs to a contest: its name, the Hub's documents and the machine numbers
        // all follow it, so none is written before one is chosen.
        self.ready()
            && !self.pick.contest.name.trim().is_empty()
            && !self.must_sign_in()
            && !self.enrolment_missing()
            && self.support.refusal.is_none()
            && self.job.is_none()
            && !locked
    }

    /// Whether the admin ticked the box that says they understand the disks will be erased.
    fn confirmed(&self) -> bool {
        !self.chosen.is_empty() && self.understood
    }

    /// Whether the disks may be erased now: confirmed, and the old keys are known.
    fn can_erase(&self, locked: bool) -> bool {
        self.can_write(locked) && self.confirmed() && matches!(self.lookup, Lookup::Settled)
    }

    /// The write button. When it would replace sticks the Hub knows, it asks first.
    fn press(&mut self, ctx: &Context) {
        self.prune();
        // Nothing is erased without the ticked confirmation, whatever called this.
        if !self.can_erase(false) {
            return;
        }
        // What the admin saw when confirming, as listed: the helper erases only these.
        let disks = self
            .disks
            .iter()
            .filter(|disk| self.chosen.contains(&disk.number))
            .map(|disk| (disk.number, disk.identity_token()))
            .collect();
        let before: Vec<HubStick> = self
            .chosen
            .iter()
            .filter_map(|number| self.earlier.get(number).cloned())
            .collect();
        if before.is_empty() {
            self.start(Target::Disks(disks), before, false, ctx);
        } else {
            self.asking = Some(Asking { disks, before });
        }
    }

    fn decided(&mut self, choice: Choice, ctx: &Context) {
        let Some(asking) = self.asking.take() else {
            return;
        };
        if choice != Choice::Cancel {
            let retire = choice == Choice::Retire;
            self.start(Target::Disks(asking.disks), asking.before, retire, ctx);
        }
    }

    /// What the job is asked to do. The Wi-Fi password is not part of it: the job takes the one the Network tab saved in the Hub.
    fn request(&mut self, target: Target) -> Option<Request> {
        let (base, profile) = (self.base.clone()?, self.profile.clone()?);
        let (confirmed, to_file) = match target {
            Target::Disks(disks) => (disks, None),
            Target::File(file) => (Vec::new(), Some(file)),
        };
        Some(Request {
            base,
            profile,
            disks: confirmed.iter().map(|(number, _)| *number).collect(),
            confirmed,
            to_file,
            allow_virtual: self.allow_virtual,
            allow_no_docs: self.allow_no_docs,
            pick: self.pick.clone(),
        })
    }

    /// Starts the write on its own thread.
    fn start(&mut self, target: Target, before: Vec<HubStick>, retire: bool, ctx: &Context) {
        let Some(request) = self.request(target) else {
            "Please choose a base image and save the profile first.".clone_into(&mut self.failure);
            return;
        };
        let disks = request.disks.len();
        let (sender, events) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let ctx = ctx.clone();
        thread::spawn(move || run(&request, &flag, &sender, &|| ctx.request_repaint()));
        self.failure.clear();
        self.success.clear();
        self.started = true;
        self.asking_erase = false;
        self.understood = false;
        self.job = Some(Job {
            cancel,
            bar: Bar::default(),
            events,
            before,
            retire,
            account: self.email.clone(),
            disks,
            started: Instant::now(),
        });
    }

    /// The page "Sticks to write": the disks, then the write options.
    pub fn sticks_ui(&mut self, ui: &mut Ui, locked: bool, dev: bool) {
        self.prune();
        let idle = !locked && self.job.is_none();
        self.key_ui(ui);
        // Switched off again, the developer tools must not go on allowing what they allowed.
        self.allow_virtual &= dev;
        if self.listing {
            widgets::hint(ui, "Looking for disks\u{2026}");
        } else if !self.has_listed && idle && (self.ready() || !CAN_WRITE) {
            // The list is there on arriving; "Find sticks" asks again.
            self.list(ui.ctx().clone());
        }
        if !self.ready() {
            widgets::hint(
                ui,
                "Please choose a base image first, so that Forge can check that the sticks are large enough.",
            );
        }
        self.disks_ui(ui, idle && CAN_WRITE);
        let can_find = idle && (self.ready() || !CAN_WRITE) && !self.listing;
        if Btn::new("Find sticks").enabled(can_find).show(ui).clicked() {
            self.list(ui.ctx().clone());
        }
        kit::section_label(ui, "Write options");
        kit::group(ui, |ui| {
            kit::form_row(
                ui,
                "Write without contest documents",
                "If the Hub has no document list for this contest.",
                |ui, _| {
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled_ui(idle, |ui| {
                            kit::switch(
                                ui,
                                &mut self.allow_no_docs,
                                "Write without contest documents",
                            );
                        });
                    });
                },
            );
            if dev {
                kit::separator(ui);
                kit::form_row(ui, "Also show virtual disks", "For testing.", |ui, _| {
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled_ui(idle, |ui| {
                            kit::switch(ui, &mut self.allow_virtual, "Also show virtual disks");
                        });
                    });
                });
            }
        });
    }

    /// What every page that offers a write must do first: withdraw the virtual-disk allowance when the
    /// developer tools are off.
    pub fn rebind(&mut self, dev: bool) {
        self.allow_virtual &= dev;
    }

    /// While the old keys are not known: that the Hub is asked, or why it could not be.
    fn lookup_ui(&mut self, ui: &mut Ui) {
        match &self.lookup {
            Lookup::Settled => {}
            Lookup::Pending => {
                widgets::hint(
                    ui,
                    "Checking which sticks these disks held before. Writing waits for the Hub.",
                );
            }
            Lookup::Failed(why) => {
                let text = format!(
                    "Forge could not check which sticks these disks previously held: {why}"
                );
                widgets::note(ui, Tone::Error, &text);
                ui.horizontal(|ui| {
                    if Btn::new("Check again").small().show(ui).clicked() {
                        self.look_up_earlier(ui.ctx().clone());
                    }
                    let without = Btn::new("Continue without the check").small();
                    if without.show(ui).clicked() {
                        self.lookup = Lookup::Settled;
                    }
                });
            }
        }
    }

    /// Key handling notes for the selected base image and sign-in state.
    pub(super) fn key_ui(&self, ui: &mut Ui) {
        if self.must_sign_in() {
            widgets::note(
                ui,
                Tone::Error,
                "Please sign in to the Hub (bottom left). Sticks are enrolled with the Hub when they first start.",
            );
        } else if let Some(why) = &self.support.refusal {
            widgets::note(ui, Tone::Error, why);
        } else if self.enrolment_missing() && self.base.is_some() {
            widgets::note(
                ui,
                Tone::Error,
                "This image cannot be enrolled with the Hub. Please choose a newer Keeper OS image.",
            );
        }
    }

    fn disks_ui(&mut self, ui: &mut Ui, pick: bool) {
        let mut shown = 0usize;
        kit::group(ui, |ui| {
            let mut first = true;
            for disk in &self.disks {
                let refusal = disk.check(self.size, self.allow_virtual).err();
                // A protected disk (the system disk, a disk that is not a USB stick) is never
                // shown: only sticks that can be written, or are too small, are of use here.
                if matches!(&refusal, Some(why) if !matches!(why, ck_writer::Error::TooSmall { .. }))
                {
                    continue;
                }
                shown += 1;
                if !first {
                    kit::row_line(ui);
                }
                first = false;
                let before = self.earlier.get(&disk.number);
                let state = match (&refusal, before) {
                    (Some(_), _) => "Too small for this image".to_owned(),
                    (None, Some(stick)) => format!("Written before as {}", stick_label(stick)),
                    (None, None) => "Safe to write".to_owned(),
                };
                let sub = format!("{} \u{b7} {state}", disk.bus_type);
                let name = disk
                    .friendly_name
                    .as_deref()
                    .filter(|n| !n.is_empty())
                    .unwrap_or("unnamed");
                let name = format!("Disk {} \u{b7} {name}", disk.number);
                let ticked = self.chosen.contains(&disk.number);
                let refused = refusal.is_some();
                let row = kit::ListRow::new(&name, &sub)
                    .selected(ticked && !refused)
                    .pick(kit::Pick::Box)
                    .dim(refused);
                let (response, _) = ui
                    .add_enabled_ui(pick, |ui| {
                        row.show(ui, |ui| widgets::strong(ui, &disk.size_text()).clone())
                    })
                    .inner;
                if response.clicked() && !refused {
                    if ticked {
                        self.chosen.remove(&disk.number);
                    } else {
                        self.chosen.insert(disk.number);
                    }
                }
            }
        });
        if shown == 0 && self.has_listed && !self.listing {
            widgets::hint(ui, "No removable USB sticks were found.");
        }
    }

    /// Step 3. `profile` is the name of the profile.
    pub fn erase_ui(&mut self, ui: &mut Ui, profile: &str, locked: bool) {
        self.prune();
        if !CAN_WRITE {
            Self::unsupported_ui(ui);
        } else if self.chosen.is_empty() {
            widgets::hint(
                ui,
                "Please select at least one stick on the Sticks to write step.",
            );
        } else {
            self.summary_ui(ui, profile);
            self.danger_ui(ui, locked);
            self.lookup_ui(ui);
        }
        self.job_ui(ui);
    }

    /// The ticked disk numbers, as "1, 2".
    fn names(&self) -> String {
        let numbers: Vec<String> = self.chosen.iter().map(ToString::to_string).collect();
        numbers.join(", ")
    }

    /// What will be written.
    fn summary_ui(&self, ui: &mut Ui, profile: &str) {
        let count = self.chosen.len();
        let sticks = format!("{count} ({} {})", disk_word(count), self.names());
        let base = self
            .base
            .as_deref()
            .map_or_else(|| "none chosen".to_owned(), format::file_name);
        let profile = if profile.is_empty() {
            "unnamed"
        } else {
            profile
        };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let rows = [
                ("Sticks", sticks.as_str()),
                ("Base image", base.as_str()),
                ("Profile", profile),
            ];
            widgets::summary(ui, &rows);
        });
    }

    /// The button that opens the erase question.
    fn danger_ui(&mut self, ui: &mut Ui, locked: bool) {
        let count = self.chosen.len();
        let text = match (&self.job, count) {
            (Some(_), _) => "Writing\u{2026}".to_owned(),
            (None, 1) => "Erase and write\u{2026}".to_owned(),
            (None, count) => format!("Erase and write {count} sticks\u{2026}"),
        };
        let idle = !locked && self.job.is_none();
        let enabled = idle && self.can_write(locked) && matches!(self.lookup, Lookup::Settled);
        if Btn::new(&text)
            .primary()
            .enabled(enabled)
            .show(ui)
            .clicked()
        {
            self.asking_erase = true;
        }
    }

    /// Whether "Erase and write" can be asked for now.
    pub fn can_ask_erase(&self, locked: bool) -> bool {
        CAN_WRITE
            && !self.chosen.is_empty()
            && self.can_write(locked)
            && matches!(self.lookup, Lookup::Settled)
    }

    pub fn ask_erase(&mut self) {
        self.asking_erase = true;
    }

    /// True once, when a write has started since the last call.
    pub fn take_started(&mut self) -> bool {
        std::mem::take(&mut self.started)
    }

    /// The question before the erase: what is erased, the box to tick and the red button, which
    /// stays dimmed until the box is ticked.
    #[allow(clippy::too_many_lines)]
    fn erase_dialog(&mut self, ctx: &Context, profile: &str) {
        self.prune();
        if self.chosen.is_empty() || self.job.is_some() {
            self.asking_erase = false;
            return;
        }
        let names: Vec<String> = self
            .disks
            .iter()
            .filter(|disk| self.chosen.contains(&disk.number))
            .map(|disk| {
                format!(
                    "Disk {} \u{b7} {} ({})",
                    disk.number,
                    disk.friendly_name.as_deref().unwrap_or("unnamed"),
                    format::bytes(disk.size)
                )
            })
            .collect();
        let title = match names.as_slice() {
            [one] => format!("Erase {one}?"),
            _ => format!("Erase {} sticks?", names.len()),
        };
        let image = self
            .base
            .as_deref()
            .map_or_else(|| "the base image".to_owned(), format::file_name);
        let before: Vec<String> = self
            .chosen
            .iter()
            .filter_map(|number| self.earlier.get(number))
            .map(stick_label)
            .collect();
        let profile = if profile.is_empty() {
            "the profile"
        } else {
            profile
        };
        let can_erase = self.can_erase(false);
        let understood = &mut self.understood;
        let ((), answer, dismissed) = widgets::question(
            ctx,
            "erase-question",
            460.0,
            &title,
            |ui| {
                let t = tokens(ui.ctx());
                widgets::paragraph(
                    ui,
                    &format!(
                        "Everything on {} erased and {image} is written with the profile {profile}. This cannot be undone.",
                        if names.len() == 1 { "it is" } else { "them is" }
                    ),
                    Weight::Regular,
                    t.s.rem,
                    t.c.muted,
                    1.4,
                );
                if !before.is_empty() {
                    widgets::note(
                        ui,
                        Tone::Warn,
                        &format!(
                            "Written before as {}. The old key can be retired after the write (Retire old sticks).",
                            before.join(", ")
                        ),
                    );
                }
                widgets::check(
                    ui,
                    understood,
                    "I understand everything on this disk will be erased.",
                );
            },
            |ui| {
                let mut answer = None;
                if Btn::new("Erase and write")
                    .danger()
                    .enabled(can_erase)
                    .show(ui)
                    .clicked()
                {
                    answer = Some(true);
                }
                if Btn::new("Cancel").show(ui).clicked() {
                    answer = Some(false);
                }
                answer
            },
        );
        match answer {
            Some(true) => {
                self.press(ctx);
                self.asking_erase = false;
            }
            Some(false) => {
                self.asking_erase = false;
                self.understood = false;
            }
            None => {}
        }
        if dismissed {
            self.asking_erase = false;
            self.understood = false;
        }
    }

    /// The write that is running: the warning, how far it is and the way to stop it.
    fn job_ui(&self, ui: &mut Ui) {
        let Some(job) = &self.job else {
            return;
        };
        widgets::note(
            ui,
            Tone::Error,
            "Please do not unplug the sticks or close this window until the write has finished.",
        );
        job.bar.show(ui);
        let cancelling = job.cancel.load(Ordering::Relaxed);
        if cancelling {
            widgets::hint(
                ui,
                "Cancelling. The stick will be only partly written and must be written again.",
            );
        }
        let cancel = Btn::new("Cancel").small().enabled(!cancelling);
        if cancel.show(ui).clicked() {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Where the window cannot write sticks directly, explain the file workflow instead.
    fn unsupported_ui(ui: &mut Ui) {
        widgets::hint(ui, UNSUPPORTED_WRITE_MESSAGE);
    }

    /// The question about old keys, while a write waits for its answer.
    pub fn dialog_ui(&mut self, ctx: &Context, profile: &str) {
        if self.asking_erase {
            self.erase_dialog(ctx, profile);
            return;
        }
        if let Some(asking) = &self.asking
            && let Some(choice) = confirm_retire(ctx, &asking.before)
        {
            self.decided(choice, ctx);
        }
    }

    /// The same write and check into a file, with no permission prompt.
    pub fn file_ui(&mut self, ui: &mut Ui, locked: bool) {
        widgets::hint(
            ui,
            "A dry run: the same write and the same check into a file, with no permission prompt.",
        );
        let name = self
            .to_file
            .as_deref()
            .map_or_else(|| "none chosen".to_owned(), format::file_name);
        let full = self.to_file.as_ref().map(|path| path.display().to_string());
        let below: Vec<&str> = full.iter().map(String::as_str).collect();
        let idle = !locked && self.job.is_none();
        let ready = self.can_write(locked) && self.to_file.is_some();
        let (write, choose) = widgets::path_row(ui, &name, &below, |ui| {
            let write = Btn::new("Write the file").small().enabled(ready);
            let write = write.show(ui).clicked();
            let choose = Btn::new("Target file\u{2026}").small().enabled(idle);
            (write, choose.show(ui).clicked())
        });
        if choose
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("Disk image", &["img"])
                .set_file_name("stick.img")
                .save_file()
        {
            self.to_file = Some(path);
        }
        if write && let Some(file) = self.to_file.clone() {
            self.start(Target::File(file), Vec::new(), false, ui.ctx());
        }
    }
}

/// Sample states for the pictures. Nothing runs.
#[cfg(test)]
impl Screen {
    /// The disks count as listed, so the page does not ask the system for them.
    pub(super) fn sample_listed(&mut self) {
        self.has_listed = true;
    }

    /// A write that has been going for five seconds.
    pub(super) fn sample_job(&mut self, progress: crate::make::stick_job::Progress) {
        let (_, events) = channel();
        let now = Instant::now();
        let began = now
            .checked_sub(std::time::Duration::from_secs(5))
            .unwrap_or(now);
        let mut bar = Bar::default();
        let mut start = progress;
        (start.done, start.checked) = (0, 1);
        bar.update(start, began);
        bar.update(progress, now);
        self.job = Some(Job {
            cancel: Arc::default(),
            bar,
            events,
            before: Vec::new(),
            retire: false,
            account: None,
            disks: 1,
            started: began,
        });
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn a_write_page_reached_directly_drops_the_virtual_allowance() {
        let mut screen = Screen {
            allow_virtual: true,
            ..Screen::default()
        };
        screen.rebind(false);
        assert!(!screen.allow_virtual);
    }

    pub(crate) fn disk(number: u32, name: &str, serial: &str, size: u64, bus: &str) -> Disk {
        serde_json::from_value(serde_json::json!({
            "Number": number,
            "FriendlyName": name,
            "SerialNumber": serial,
            "Path": format!("path-{number}"),
            "Size": size,
            "BusType": bus,
            "IsSystem": false,
            "IsBoot": false,
        }))
        .expect("disk")
    }

    fn stick_on(disk: &Disk, name: &str) -> HubStick {
        let id = &HardwareId::of(disk).expect("id").fingerprint[..8];
        serde_json::from_value(serde_json::json!({
            "stick_id": name,
            "team": name,
            "hardware": { "id": id, "write_count": 2 },
        }))
        .expect("stick")
    }

    /// Two good sticks ticked, the first one known to the Hub.
    fn two_chosen() -> Screen {
        let first = disk(1, "Stick", "4C5300012", 30_000_000_000, "USB");
        let second = disk(2, "Stick", "60A44C42", 60_000_000_000, "USB");
        let earlier = BTreeMap::from([(1, stick_on(&first, "old"))]);
        Screen {
            disks: vec![first, second],
            size: 5_000_000_000,
            base: Some(PathBuf::from("base.img")),
            profile: Some(PathBuf::from("profile.json")),
            pick: crate::state::WritePick {
                contest: ck_admin_core::ContestChoice::typed(
                    "Cup",
                    ck_protocol::Platform::Other,
                    "",
                ),
                ..crate::state::WritePick::default()
            },
            email: Some("admin@example.org".to_owned()),
            support: Support {
                enrolment: Some(true),
                refusal: None,
            },
            chosen: BTreeSet::from([1, 2]),
            earlier,
            ..Screen::default()
        }
    }

    // No test presses the button without a stick the Hub knows: that would start the writer.
    #[test]
    fn nothing_is_asked_or_started_until_the_box_is_ticked_and_the_button_stays_dimmed() {
        let mut screen = two_chosen();
        assert!(!screen.can_erase(false));
        screen.press(&Context::default());
        assert!(screen.job.is_none() && screen.asking.is_none());
        screen.understood = true;
        assert!(screen.can_erase(false));
        screen.press(&Context::default());
        let tokens: Vec<(u32, String)> = screen
            .disks
            .iter()
            .map(|disk| (disk.number, disk.identity_token()))
            .collect();
        let asking = screen.asking.expect("the question about the old key");
        assert_eq!(asking.disks, tokens);
        assert_eq!(asking.before.len(), 1);
        assert!(screen.job.is_none());
    }

    #[test]
    fn nothing_is_written_before_a_contest_is_chosen() {
        let mut screen = two_chosen();
        screen.understood = true;
        assert!(screen.can_erase(false));
        screen.pick.contest.name = "  ".to_owned();
        assert!(!screen.can_erase(false));
        screen.press(&Context::default());
        assert!(screen.job.is_none() && screen.asking.is_none());
    }

    #[test]
    fn nothing_is_written_while_signed_out() {
        // Every stick is enrolled with the Hub: none is made with its secret in config.json.
        let mut screen = two_chosen();
        screen.email = None;
        screen.understood = true;
        screen.press(&Context::default());
        assert!(screen.job.is_none() && screen.asking.is_none());
    }

    #[test]
    fn nothing_is_written_with_an_image_that_cannot_enrol() {
        let mut screen = two_chosen();
        screen.support.enrolment = Some(false);
        screen.understood = true;
        screen.press(&Context::default());
        assert!(screen.job.is_none() && screen.asking.is_none());
    }

    #[test]
    fn cancelling_the_question_starts_nothing_and_keeps_the_ticked_box() {
        let mut screen = two_chosen();
        screen.understood = true;
        screen.press(&Context::default());
        screen.decided(Choice::Cancel, &Context::default());
        assert!(screen.job.is_none() && screen.asking.is_none());
    }

    #[test]
    fn a_disk_that_may_not_be_written_does_not_stay_ticked() {
        let mut screen = two_chosen();
        let bus = "File Backed Virtual";
        let virtual_disk = disk(3, "Virtual", "abcd1234", 60_000_000_000, bus);
        screen.disks.push(virtual_disk);
        screen
            .disks
            .push(disk(4, "Small", "efgh5678", 1_000, "USB"));
        screen.allow_virtual = true;
        screen.chosen.extend([3, 4, 9]);
        screen.prune();
        assert_eq!(screen.chosen, BTreeSet::from([1, 2, 3]));
        screen.allow_virtual = false;
        screen.prune();
        assert_eq!(screen.chosen, BTreeSet::from([1, 2]));
    }

    #[test]
    fn another_base_image_forgets_the_disks_and_a_late_listing_is_dropped() {
        let mut screen = two_chosen();
        screen.understood = true;
        let late = Event::Disks(screen.generation, Ok((1, screen.disks.clone())));
        screen.base_replaced();
        assert!(screen.disks.is_empty() && screen.chosen.is_empty());
        assert!(!screen.understood && screen.earlier.is_empty());
        assert!(screen.sender.send(late).is_ok());
        screen.receive(&Context::default());
        assert_eq!(screen.disks.len(), 0);
    }

    #[test]
    fn a_test_file_write_names_no_disk() {
        let mut screen = two_chosen();
        let file = Target::File(PathBuf::from("out.img"));
        let request = screen.request(file).expect("request");
        assert!(request.disks.is_empty() && request.confirmed.is_empty());
        assert_eq!(request.to_file, Some(PathBuf::from("out.img")));
        let disks = Target::Disks(vec![(2, "ab".to_owned())]);
        let request = screen.request(disks).expect("request");
        assert_eq!((request.disks, request.to_file), (vec![2], None));
    }

    #[test]
    fn only_a_write_that_worked_hands_on_the_old_sticks() {
        let results = [
            (Err("removed".to_owned()), false),
            (Ok("abc".to_owned()), true),
        ];
        for (result, worked) in results {
            let mut screen = two_chosen();
            screen.understood = true;
            screen.sample_job(crate::make::stick_job::Progress {
                phase: "writing",
                done: 1,
                total: 2,
                checked: 0,
            });
            let (sender, events) = channel();
            let before = screen.earlier.values().cloned().collect();
            let job = screen.job.as_mut().expect("job");
            (job.events, job.before, job.retire) = (events, before, true);
            assert!(sender.send(JobEvent::Done(result)).is_ok());
            screen.receive(&Context::default());
            assert!(screen.job.is_none() && !screen.understood);
            assert_eq!(screen.written, worked);
            let finished = screen.take_finished();
            assert_eq!(finished.is_some(), worked);
            assert!(finished.is_none_or(|(before, retire, _)| retire && before.len() == 1));
        }
    }

    #[test]
    fn nothing_is_erased_while_the_old_keys_are_looked_up_or_after_that_failed() {
        let mut screen = two_chosen();
        screen.understood = true;
        for lookup in [Lookup::Pending, Lookup::Failed("down".to_owned())] {
            screen.lookup = lookup;
            screen.press(&Context::default());
            assert!(screen.job.is_none() && screen.asking.is_none());
        }
        screen.lookup = Lookup::Settled;
        screen.press(&Context::default());
        assert!(screen.asking.is_some());
    }

    #[test]
    fn signing_in_after_the_listing_starts_the_lookup() {
        let mut screen = two_chosen();
        let (base, profile) = (screen.base.clone(), screen.profile.clone());
        screen.email = None;
        screen.follow(
            base.as_deref(),
            profile.as_deref(),
            Some("b@example.org"),
            &crate::state::WritePick::default(),
            &Context::default(),
        );
        assert!(matches!(screen.lookup, Lookup::Pending));
        assert!(screen.earlier.is_empty());
    }

    #[test]
    fn a_test_file_that_worked_completes_no_stick_and_keeps_what_the_disks_held() {
        let mut screen = two_chosen();
        screen.sample_job(crate::make::stick_job::Progress {
            phase: "writing",
            done: 1,
            total: 2,
            checked: 0,
        });
        let (sender, events) = channel();
        let job = screen.job.as_mut().expect("job");
        (job.events, job.disks) = (events, 0);
        assert!(sender.send(JobEvent::Done(Ok("abc".to_owned()))).is_ok());
        screen.receive(&Context::default());
        assert!(screen.success.contains("no stick was written"));
        assert!(!screen.written && screen.take_finished().is_none());
        assert_eq!(screen.earlier.len(), 1);
    }

    #[test]
    fn a_retired_or_archived_stick_is_not_what_a_disk_held() {
        let first = disk(1, "Stick", "4C5300012", 30_000_000_000, "USB");
        let working = stick_on(&first, "now");
        let mut retired = stick_on(&first, "retired");
        retired.retired_at = Some("2026-11-24".to_owned());
        let mut archived = stick_on(&first, "archived");
        archived.archived_at = Some("2026-11-24".to_owned());
        let disks = [first];
        assert!(matched(&disks, &[retired.clone(), archived]).is_empty());
        let known = matched(&disks, &[retired, working]);
        assert_eq!(known[&1].stick_id, "now");
    }

    #[test]
    fn a_write_needs_the_base_image_and_the_profile_and_starts_nothing_without_them() {
        let mut screen = Screen::default();
        let file = Target::File(PathBuf::from("out.img"));
        screen.start(file, Vec::new(), false, &Context::default());
        assert!(screen.job.is_none());
        assert!(screen.failure.contains("base image"));
    }

    #[test]
    fn the_unsupported_write_message_does_not_suggest_sudo_stick_write() {
        assert!(!UNSUPPORTED_WRITE_MESSAGE.contains("sudo"));
        assert!(!UNSUPPORTED_WRITE_MESSAGE.contains("ck-forge stick write"));
        assert!(UNSUPPORTED_WRITE_MESSAGE.contains("Write into an image file"));
    }
}
