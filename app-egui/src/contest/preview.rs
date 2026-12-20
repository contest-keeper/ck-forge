//! The wallpaper: its picture, the choice of it and the preview of what a contestant sees.

use std::path::PathBuf;

use base64::Engine;
use ck_admin_core::wallpaper_data_url;
use eframe::egui::{
    self, Align2, Color32, Rect, Role, Sense, Shape, TextureHandle, Ui, WidgetInfo, pos2, vec2,
};

use crate::i18n::{tr, trf};
use crate::state::AppState;
use crate::theme::{Weight, font, tokens};
use crate::widgets::{self, Btn, Tone};

/// The longest side of the picture, so a large wallpaper never exceeds a texture size.
const SIDE: u32 = 1024;

/// The wallpaper as a texture, made once when it changes and not on every frame.
#[derive(Default)]
pub struct Picture {
    /// The profile file, picture name and picture revision the texture was made from.
    made_from: Option<(PathBuf, String, u64)>,
    texture: Option<TextureHandle>,
}

impl Picture {
    /// The saved wallpaper, when there is one; an unsaved profile has no folder to read it from.
    pub fn follow(&mut self, ctx: &egui::Context, state: &AppState) {
        let wanted = state.profile_path.as_ref().and_then(|file| {
            let branding = &state.profile.as_ref()?.settings.branding;
            // Choosing a picture of the same type replaces the file but not its name.
            Some((
                file.clone(),
                branding.wallpaper.clone()?,
                state.wallpaper_revision,
            ))
        });
        if self.made_from == wanted {
            return;
        }
        self.texture = wanted
            .as_ref()
            .and_then(|(file, name, _)| wallpaper_data_url(file, name))
            .as_deref()
            .and_then(picture_of)
            .map(|picture| ctx.load_texture("wallpaper", picture, egui::TextureOptions::LINEAR));
        self.made_from = wanted;
    }

    /// The picture filling `rect`, cut at the sides that are too long (CSS `cover`).
    fn cover(&self, rect: Rect, radius: f32) -> Option<Shape> {
        let texture = self.texture.as_ref()?;
        let uv = cover_uv(texture.size_vec2(), rect.size());
        let shape = egui::epaint::RectShape::filled(rect, radius, Color32::WHITE)
            .with_texture(texture.id(), uv);
        Some(shape.into())
    }
}

/// The part of a picture of size `picture` that covers a place of size `place`.
fn cover_uv(picture: egui::Vec2, place: egui::Vec2) -> Rect {
    let scale = (place.x / picture.x).max(place.y / picture.y);
    let part = vec2(place.x / (picture.x * scale), place.y / (picture.y * scale));
    Rect::from_center_size(pos2(0.5, 0.5), part)
}

/// The picture inside a `data:<type>;base64,<data>` address, made small enough to show.
fn picture_of(data_url: &str) -> Option<egui::ColorImage> {
    let (_, encoded) = data_url.split_once(";base64,")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    let mut picture = image::load_from_memory(&bytes).ok()?;
    // `thumbnail` also enlarges, which a small picture does not need.
    if picture.width() > SIDE || picture.height() > SIDE {
        picture = picture.thumbnail(SIDE, SIDE);
    }
    let picture = picture.to_rgba8();
    let size = [picture.width() as usize, picture.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(
        size,
        picture.as_raw(),
    ))
}

/// What the buttons of the picker ask for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    Choose,
    Remove,
}

/// The wallpaper row of the branding card (`WallpaperPicker.svelte`).
pub fn picker(ui: &mut Ui, picture: &Picture, name: Option<&str>, failure: &str) -> Option<Asked> {
    let mut asked = None;
    let hint = match name {
        Some(name) => trf("preview.wallpaper_hint_named", &[("name", &name)]),
        None => tr("preview.wallpaper_hint_default").to_owned(),
    };
    crate::kit::form_row(ui, tr("preview.wallpaper"), &hint, |ui, _| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            asked = buttons(ui, name.is_some());
            thumbnail(ui, picture, name);
        });
    });
    widgets::note(ui, Tone::Error, failure);
    asked
}

fn buttons(ui: &mut Ui, chosen: bool) -> Option<Asked> {
    let mut asked = None;
    if chosen && Btn::new(tr("common.remove")).small().show(ui).clicked() {
        asked = Some(Asked::Remove);
    }
    if Btn::new(tr("preview.choose")).small().show(ui).clicked() {
        asked = Some(Asked::Choose);
    }
    asked
}

fn thumbnail(ui: &mut Ui, picture: &Picture, name: Option<&str>) {
    let t = tokens(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(96.0, 54.0), Sense::hover());
    let radius = if t.classic() { 0.0 } else { 6.0 };
    if let Some(shape) = picture.cover(rect, radius) {
        response
            .widget_info(|| WidgetInfo::labeled(Role::Image, true, tr("preview.chosen_wallpaper")));
        ui.painter().add(shape);
        return;
    }
    ui.painter().rect_filled(rect, radius, t.c.soft);
    let text = if name.is_some() {
        tr("preview.no_preview")
    } else {
        tr("preview.default")
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        font(Weight::Regular, t.s.hint),
        t.c.muted,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wallpaper_address_becomes_a_picture_and_garbage_does_not() {
        // A 2 by 1 PNG made in memory, then handed over as the data address the engine builds.
        let mut png = Vec::new();
        image::DynamicImage::new_rgba8(2, 1)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("png");
        let encoded = base64::engine::general_purpose::STANDARD.encode(&png);
        let picture = picture_of(&format!("data:image/png;base64,{encoded}")).expect("picture");
        assert_eq!(picture.size, [2, 1]);
        assert!(picture_of("data:image/png;base64,@@@").is_none());
        assert!(picture_of("not an address").is_none());
    }

    #[test]
    fn a_wallpaper_covers_its_place_and_is_cut_at_the_long_side() {
        let uv = cover_uv(vec2(200.0, 100.0), vec2(100.0, 100.0));
        assert_eq!(uv, Rect::from_min_max(pos2(0.25, 0.0), pos2(0.75, 1.0)));
    }
}
