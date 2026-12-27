//! A notification out of the bar: under the icon of the app that sent it, or under the mark for
//! Windows and Smooth itself. Chosen in the settings ("Extended"); "Compact" keeps it in the strip.
use super::bar::{note_icon, toast_act};
use crate::state::*;
use crate::ui::*;
use smooth_core::i18n::tr;
use smooth_core::rect;

/// The newest of a screenshot and a message.
fn newest(st: &State) -> Option<Pill> {
    let now = std::time::Instant::now();
    let toast = st.toast.as_ref().map(|t| t.until).filter(|t| *t > now);
    let shot = st.shot.map(|s| s.until).filter(|t| *t > now);
    match (toast, shot) {
        (_, Some(s)) if Some(s) > toast => Some(Pill::Shot),
        (Some(_), _) => Some(Pill::Toast),
        _ => None,
    }
}
pub fn showing(st: &State) -> bool {
    newest(st).is_some()
}

pub fn size(st: &State) -> (f32, f32) {
    match newest(st) {
        Some(Pill::Shot) => (300.0, 84.0),
        _ => (360.0, 76.0),
    }
}

pub fn draw(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let mut a = ui.p.area().inset(12.0, 12.0);
    match newest(st) {
        Some(Pill::Shot) => {
            let Some((shot, item)) = st.shot.and_then(|s| Some((s, st.stash.get(s.id)?))) else { return };
            let s = ui.spot(ui.p.area(), tr("Screenshot"), 16.0, Act::Open(What::Shot));
            s.take = Some(shot.id);
            let pic = a.cut_left(96.0);
            match item.face().and_then(|p| st.icon(&format!("{}{p}", crate::icons::BIG))) {
                Some(b) if !shot.away => ui.p.image(&b, pic, 8.0, 1.0),
                _ => ui.p.fill(pic, 8.0, c.track),
            }
            a.cut_left(12.0);
            ui.text(tr("Screenshot"), rect(a.x, a.cy() - 19.0, a.w, 20.0), 13.5, 600, c.text);
            ui.text(tr("Drag it anywhere"), rect(a.x, a.cy() + 1.0, a.w, 18.0), 12.0, 400, c.dim);
        }
        Some(Pill::Toast) => {
            let Some(t) = &st.toast else { return };
            let n = &t.note;
            ui.spot(ui.p.area(), &format!("{}: {}", n.app, n.title), 16.0, toast_act(t));
            note_icon(ui, n, a.cut_left(40.0).center(40.0, 40.0));
            a.cut_left(12.0);
            ui.icon_button(a.cut_right(28.0).center(26.0, 26.0), g::CLOSE, tr("Dismiss"), Act::NoteDismiss(n.id));
            a.cut_right(6.0);
            let title = if n.title.is_empty() { &n.app } else { &n.title };
            let body = n.body.replace('\n', " · ");
            ui.text(title, rect(a.x, a.cy() - 19.0, a.w, 20.0), 13.5, 600, c.text);
            ui.text(if body.is_empty() { &n.app } else { &body }, rect(a.x, a.cy() + 1.0, a.w, 18.0), 12.5, 400, c.dim);
        }
        _ => {}
    }
}
