//! The card of a player that is not Smooth's Spotify: a video, a stream, a browser tab. Its part of
//! the pill opens it; Smooth's Spotify opens its library instead.
use super::home;
use crate::state::*;
use crate::ui::*;
use smooth_core::i18n::tr;
use smooth_core::{rect, Rect};

const W: f32 = 400.0;
const PAD: f32 = 10.0;
const CARD: f32 = 116.0;
const ROW: f32 = 34.0;

/// The program behind a media name: "MSEdge", "C:\…\Spotify.exe" and "SpotifyAB…!Spotify" alike.
fn stem(p: &str) -> String {
    p.rsplit(['\\', '!']).next().unwrap_or(p).trim_end_matches(".exe").trim_end_matches(".EXE").to_lowercase()
}

/// The main player's sound in the mixer, for its volume. The second one shows its own in its card.
fn sound(st: &State, second: bool) -> Option<&smooth_platform::audio::Session> {
    let app = st.track.as_ref().filter(|_| !second)?.app.as_str();
    st.sound.sessions.iter().find(|s| !s.exe.is_empty() && stem(&s.exe) == stem(app))
}

pub fn size(st: &State, second: bool) -> (f32, f32) {
    let row = if sound(st, second).is_some() { 8.0 + ROW } else { 0.0 };
    (W, PAD * 2.0 + CARD + row)
}

pub fn draw(ui: &mut Ui, second: bool) {
    let st = ui.st;
    let mut a = ui.p.area().inset(PAD, PAD);
    if st.track.is_none() {
        return ui.empty(a, g::HEADPHONES, tr("Nothing playing"), "");
    }
    if second {
        home::beside(ui, a.cut_top(CARD));
    } else {
        home::media(ui, a.cut_top(CARD));
    }
    if let (Some(s), Some(t)) = (sound(st, second), st.track.as_ref()) {
        let c = ui.c;
        a.cut_top(8.0);
        let mut r: Rect = a.cut_top(ROW);
        r.cut_left(6.0);
        ui.picture(&IconRef::App(t.app.clone()), r.cut_left(20.0).center(20.0, 20.0));
        r.cut_left(10.0);
        let name = st.app_name(&t.app);
        let w = ui.p.measure(&name, 12.5, 500).min(150.0);
        ui.text(&name, rect(r.x, r.cy() - 9.0, w, 18.0), 12.5, 500, c.dim);
        r.cut_left(w + 12.0);
        r.cut_right(6.0);
        ui.slider(rect(r.x, r.cy() - 13.0, r.w, 26.0), s.volume, Some(g::VOLUME[2]), tr("Volume"), Slide::App(s.exe.clone()));
    }
}
