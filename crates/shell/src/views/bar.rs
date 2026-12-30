//! The bar: the islands and the pill at rest.
use crate::state::*;
use crate::ui::*;
use smooth_compose::painter::Shared;
use smooth_compose::Align;
use smooth_core::agents::Phase;
use smooth_core::color::{Color, Palette};
use smooth_core::config::{Ai, Count, Detail, DiskShows, Island, Logo};
use smooth_core::date::{countdown, minutes, Date};
use smooth_core::feeds::Sky;
use smooth_core::i18n::{plural, span, tr, weekday_short};
use smooth_core::{rect, Rect};

pub const H: f32 = 40.0;
pub const PILL_H: f32 = 46.0;
pub const SLOT: f32 = 42.0;
/// The sprite of the mark, among those of the apps.
const START: &str = "start:";
/// The picture of a screenshot in the pill.
const SHOT_H: f32 = 34.0;
const SHOT_GAP: f32 = 6.0;
pub const SHOT_ROUND: f32 = 10.0;
pub const CODE_SIZE: (f32, f32) = (400.0, 196.0);

/// Lays things out from left to right. Without a painter it only measures.
struct Flow<'u, 'a, 'p> {
    ui: Option<&'u mut Ui<'a, 'p>>,
    sh: &'u Shared,
    c: Palette,
    x: f32,
    h: f32,
}
impl<'a, 'p> Flow<'_, 'a, 'p> {
    fn add(&mut self, w: f32, f: impl FnOnce(&mut Ui<'a, 'p>, Rect)) {
        let r = rect(self.x, 0.0, w, self.h);
        if let Some(ui) = &mut self.ui {
            f(ui, r);
        }
        self.x += w;
    }
    fn gap(&mut self, w: f32) {
        self.x += w;
    }
    fn text(&mut self, s: &str, size: f32, weight: u16, col: Color) {
        self.sized(s, s, size, weight, col);
    }
    /// Text in the space `like` would take, so that the island does not twitch with every digit.
    fn sized(&mut self, s: &str, like: &str, size: f32, weight: u16, col: Color) {
        let w = self.sh.measure(s, size, weight, None).0.max(self.sh.measure(like, size, weight, None).0).ceil() + 1.0;
        self.add(w, |ui, r| ui.text(s, r, size, weight, col));
    }
    fn icon(&mut self, glyph: char, size: f32, col: Color) {
        self.add(size + 2.0, |ui, r| ui.p.icon(glyph, r, size, col));
    }
}

pub fn size(st: &State, sh: &Shared, ctx: Ctx, i: Island) -> (f32, f32) {
    let h = if i == Island::Pill { pill_height(st) } else { H };
    let mut f = Flow { ui: None, sh, c: st.pal, x: 0.0, h };
    island(&mut f, st, ctx, i);
    (f.x.ceil(), h)
}
pub fn pill_height(st: &State) -> f32 {
    match st.pill() {
        Pill::Toast => 62.0,
        _ if st.cfg.bar.strip => H,
        _ => PILL_H,
    }
}
pub fn draw(ui: &mut Ui, i: Island) {
    let (st, ctx, c, h) = (ui.st, ui.ctx, ui.c, ui.p.area().h);
    let sh = ui.p.shared();
    if let Some(whole) = whole(st, i) {
        let mut a = ui.p.area();
        // The mark and the headphones at the start of the strip are buttons of their own: the
        // pill's own button begins after them, so pressing it does not press them too.
        if i == Island::Pill && st.cfg.bar.strip {
            a.cut_left(logo_width(st));
        }
        let s = ui.spot(a, &whole.0, a.h / 2.0, whole.1);
        s.alt = Act::Open(What::Menu(Menu::Bar));
        s.detail = detail(st, i);
        s.take = st.shot.map(|s| s.id).filter(|_| i == Island::Pill && st.pill() == Pill::Shot);
        // Without words on it, it says them when pointed at.
        s.tip = match i {
            Island::Ai if st.cfg.ai.detail == Detail::Rings => Some(s.detail.clone()),
            Island::ShowDesktop => Some(s.label.clone()),
            _ => None,
        };
    }
    island(&mut Flow { ui: Some(ui), sh, c, x: 0.0, h }, st, ctx, i);
}

/// What an island says, in words.
fn detail(st: &State, i: Island) -> String {
    let s = &st.stats;
    match i {
        Island::Memory if s.mem_total > 0 => format!("{}, {}", percent(s.mem_used as f32 / s.mem_total as f32), bytes(s.mem_used)),
        Island::Cpu => percent(s.cpu),
        Island::Temps => {
            let t = st.temps.clone().unwrap_or_default();
            let say = |v: Option<f32>| v.map_or("—".into(), |v| degrees(st, v));
            format!("CPU {}, GPU {}", say(t.cpu), say(t.gpu))
        }
        Island::Disk => s.disks.first().map_or(String::new(), |d| match st.cfg.bar.disk {
            DiskShows::Free => format!("{}: {}", d.letter, tr("{} free").replace("{}", &bytes(d.free))),
            DiskShows::Activity => format!("{}: {}", d.letter, tr("{} active").replace("{}", &percent(d.busy))),
        }),
        Island::Network => format!("{} {}, {} {}", tr("Download"), speed(s.down), tr("Upload"), speed(s.up)),
        Island::Ai => {
            let all: Vec<_> = on_bar(st).map(|(p, w)| format!("{} {}", p.name, percent(st.cfg.ai.shown(w.used / 100.0)))).collect();
            let what = if st.cfg.ai.count == Count::Left && !all.is_empty() { format!("{} ", tr("Left:")) } else { String::new() };
            what + &all.join(", ")
        }
        Island::ScreenTime => span(st.screen.total(Date::of(st.now))),
        _ => String::new(),
    }
}

/// Where a click on a notification leads.
pub fn toast_act(t: &Toast) -> Act {
    match &t.to {
        To::Sender => Act::NoteOpen(t.note.id),
        To::Thread(id) => Act::Agent(id.clone()),
        To::Update => Act::Open(What::Update),
    }
}

/// Who a notification is from: its sender's face or app, a colour it names, or our mark.
pub fn note_icon(ui: &mut Ui, n: &smooth_platform::notify::Note, r: Rect) {
    match smooth_core::color::Color::parse(&n.body) {
        _ if !n.aumid.is_empty() || n.face.is_some() => ui.sender(n, r),
        Some(picked) => ui.p.fill(r.inset(2.0, 2.0), 8.0, picked),
        None if n.app == smooth_core::APP => super::welcome::mark(ui, r.inset(3.0, 3.0)),
        None => ui.p.icon(g::BELL, r, r.h * 0.55, ui.c.dim),
    }
}

/// With the strip, a notification after what the pill shows: short, in one line, gone by itself.
fn aside(f: &mut Flow, st: &State, x: Pill) {
    let c = f.c;
    match x {
        Pill::Toast => {
            let Some(t) = &st.toast else { return };
            let n = &t.note;
            let title = if n.title.is_empty() { n.app.clone() } else { n.title.clone() };
            let body = n.body.replace('\n', " ");
            let line = if body.is_empty() { title } else { format!("{title}: {body}") };
            let w = f.sh.measure(&line, 12.5, 500, None).0.ceil().clamp(60.0, 260.0);
            f.add(6.0 + 24.0 + 8.0 + w + 6.0 + 24.0 + 6.0, |ui, r| {
                let pill = r.center(r.w, 30.0);
                ui.p.fill(pill, 15.0, c.accent.alpha(0.16));
                ui.spot(pill, &line, 15.0, toast_act(t));
                let mut q = pill;
                q.cut_left(6.0);
                note_icon(ui, n, q.cut_left(24.0).center(22.0, 22.0));
                q.cut_left(8.0);
                ui.text(&line, q.cut_left(w), 12.5, 500, c.text);
                q.cut_left(6.0);
                ui.icon_button(q.cut_left(24.0).center(22.0, 22.0), g::CLOSE, tr("Dismiss"), Act::NoteDismiss(n.id));
            });
            f.gap(10.0);
        }
        Pill::Shot => {
            let Some((shot, item)) = st.shot.and_then(|s| Some((s, st.stash.get(s.id)?))) else { return };
            let tw = item.picture.map_or(32.0, |p| (24.0 * p.w as f32 / p.h.max(1) as f32).clamp(24.0, 48.0)).round();
            let label = tr("Screenshot");
            let w = f.sh.measure(label, 12.5, 500, None).0.ceil();
            f.add(4.0 + tw + 8.0 + w + 12.0, |ui, r| {
                let pill = r.center(r.w, 30.0);
                ui.p.fill(pill, 15.0, c.accent.alpha(0.16));
                let s = ui.spot(pill, label, 15.0, Act::Open(What::Shot));
                s.take = Some(shot.id);
                let mut q = pill;
                q.cut_left(4.0);
                let pic = q.cut_left(tw).center(tw, 24.0);
                match item.face().and_then(|p| st.icon(&format!("{}{p}", crate::icons::BIG))) {
                    Some(b) if !shot.away => ui.p.image(&b, pic, 6.0, 1.0),
                    _ => ui.p.fill(pic, 6.0, c.track),
                }
                q.cut_left(8.0);
                ui.text(label, q, 12.5, 500, c.text);
            });
            f.gap(10.0);
        }
        _ => {}
    }
}

/// Islands that are one big button: what they are called and what they open.
fn whole(st: &State, i: Island) -> Option<(String, Act)> {
    let w = |s: &'static str| Some((tr(s).to_string(), Act::Toggle(What::Widget(i))));
    match i {
        Island::Pill => Some(match st.pill() {
            Pill::Toast => {
                let t = st.toast.as_ref()?;
                (format!("{}: {}. {}", t.note.app, t.note.title, t.note.body), toast_act(t))
            }
            Pill::Agents => match st.busy_agents()[..] {
                [a] => (format!("{}: {}", a.title, doing(a.phase)), Act::Agent(a.id.clone())),
                _ => ("T3 Code".into(), st.t3().map_or(Act::Toggle(What::Home), |a| Act::App(a.id.clone()))),
            },
            Pill::Shot => (tr("Screenshot").into(), Act::Open(What::Shot)),
            Pill::Code => (format!("{}: {}", tr("Copy"), st.code.as_ref()?.digits), Act::CopyCode),
            Pill::Media => {
                let t = st.track.as_ref()?;
                let open = if st.ours(&t.title) { What::Library } else { What::Player(false) };
                (format!("{} – {}", t.title, t.artist), Act::Toggle(open))
            }
            _ => (tr("Home").to_string(), Act::Toggle(What::Home)),
        }),
        Island::Memory => w("Memory"),
        Island::Cpu => w("Processor"),
        Island::Disk => w("Disks"),
        Island::Network => w("Network"),
        Island::Ai => w("AI limits"),
        Island::Github => w("GitHub"),
        Island::ScreenTime => w("Screen time"),
        Island::Wallpaper => w("Wallpaper"),
        Island::ShowDesktop => Some((super::settings::island_name(i).into(), Act::ShowDesktop)),
        Island::Temps => w("Temperatures"),
        Island::Status | Island::Apps | Island::Tray => None,
    }
}

/// The AI accounts on the bar, each with the limit that stands for it.
fn on_bar(st: &State) -> impl Iterator<Item = (&smooth_core::usage::Plan, smooth_core::usage::Window)> {
    let seats = smooth_core::usage::seats(&st.cfg.ai, &st.accounts);
    st.accounts.iter().zip(seats).filter(|x| x.1 == smooth_core::config::Seat::Bar).filter_map(|(p, _)| Some((p, p.main(st.cfg.ai.number, utc(st))?)))
}

pub fn percent(v: f32) -> String {
    smooth_core::i18n::percent((v.clamp(0.0, 1.0) * 100.0).round() as u32)
}
/// A temperature in its colour: `calm` while it is fine, then warning and danger.
pub fn heat_color(c: &Palette, t: f32, calm: Color) -> Color {
    if t >= 90.0 {
        c.bad
    } else if t >= 80.0 {
        c.warn
    } else {
        calm
    }
}
/// A thermometer drawn in `r`, filled as far as `t` reaches on a scale up to 100°.
pub fn thermometer(ui: &mut Ui, r: Rect, t: f32) {
    let c = ui.c;
    let (cx, bulb) = (r.cx(), r.cy() + 5.0);
    let stem = rect(cx - 2.0, r.cy() - 9.0, 4.0, 13.0);
    ui.p.fill(stem, 2.0, c.track);
    let full = (t / 100.0).clamp(0.0, 1.0) * stem.h;
    let col = heat_color(&c, t, c.accent);
    ui.p.fill(rect(stem.x, stem.bottom() - full, stem.w, full), 2.0, col);
    ui.p.circle(cx, bulb, 3.6, col);
}
pub fn load_color(c: &Palette, v: f32) -> Color {
    if v > 0.92 {
        c.bad
    } else if v > 0.8 {
        c.warn
    } else {
        c.accent
    }
}
/// The empty part next to it. That is all there is to see of a limit with nothing left, so it has to say so.
pub fn load_track(c: &Palette, v: f32) -> Color {
    if v > 0.8 {
        load_color(c, v).alpha(0.3)
    } else {
        c.track
    }
}
/// How far a limit is used, in words.
pub fn limit(ai: &Ai, used: f32) -> String {
    let p = percent(ai.shown(used / 100.0));
    match ai.count {
        Count::Left => tr("{} left").replace("{}", &p),
        Count::Used => p,
    }
}
pub fn speed(v: f64) -> String {
    format!("{}{}", bytes(v as u64), tr("/s"))
}

fn gauge(f: &mut Flow, v: f32, glyph: char) {
    let c = f.c;
    f.add(24.0, |ui, r| {
        ui.p.ring(r.cx(), r.cy(), 11.0, 2.4, v, load_color(&c, v), c.track);
        ui.p.icon(glyph, r, 10.0, c.dim);
    });
}

pub fn sky_glyph(s: Sky, day: bool) -> &'static str {
    match s {
        Sky::Clear if day => "☀️",
        Sky::Clear => "🌙",
        Sky::Partly if day => "⛅",
        Sky::Partly | Sky::Cloudy => "☁️",
        Sky::Fog => "🌫️",
        Sky::Rain => "🌧️",
        Sky::Snow => "🌨️",
        Sky::Storm => "⛈️",
    }
}
pub fn degrees(st: &State, t: f32) -> String {
    let t = if st.cfg.weather.units == smooth_core::config::Units::Fahrenheit { t * 1.8 + 32.0 } else { t };
    format!("{}°", t.round() as i32)
}
pub fn net_glyph(st: &State) -> char {
    let n = &st.net;
    if n.name.is_empty() {
        g::OFFLINE
    } else if n.wireless {
        g::WIFI[n.bars.min(4) as usize]
    } else {
        g::ETHERNET
    }
}
pub fn volume_glyph(st: &State) -> char {
    let s = &st.sound;
    match (s.volume * 100.0) as u32 {
        _ if s.muted => g::MUTE,
        0 => g::VOLUME[0],
        1..=33 => g::VOLUME[1],
        34..=66 => g::VOLUME[2],
        _ => g::VOLUME[3],
    }
}
pub fn battery_glyph(b: &smooth_platform::power::Battery) -> char {
    let i = (b.percent as usize + 5) / 10;
    if b.plugged {
        g::CHARGING[i.min(10)]
    } else {
        g::BATTERY[i.min(10)]
    }
}

fn pinned_tray(st: &State) -> impl Iterator<Item = usize> + '_ {
    st.cfg.bar.tray_pins.iter().filter_map(|key| st.tray.iter().position(|t| t.available() && t.pin_key == *key))
}

fn tray(f: &mut Flow, st: &State, ctx: Ctx) {
    let pins: Vec<_> = pinned_tray(st).collect();
    if pins.is_empty() {
        return;
    }
    let slots = ((ctx.w * 0.18 / 32.0) as usize).max(2);
    let visible = if pins.len() > slots { slots - 1 } else { pins.len() };
    f.gap(5.0);
    for &i in &pins[..visible] {
        f.add(32.0, |ui, r| super::quick::tray_icon(ui, i, r.center(32.0, 32.0)));
    }
    if visible < pins.len() {
        f.add(36.0, |ui, r| {
            let q = r.center(36.0, 32.0);
            ui.center(&format!("+{}", pins.len() - visible), q, 12.0, 600, ui.c.dim);
            ui.spot(q, tr("In the background"), 11.0, Act::Open(What::Quick(Quick::Main)));
        });
    }
    f.gap(5.0);
}

fn island(f: &mut Flow, st: &State, ctx: Ctx, i: Island) {
    let c = f.c;
    let day = Date::of(st.now);
    match i {
        Island::Pill => return pill(f, st),
        Island::Apps => return apps(f, st, ctx),
        Island::Tray => return tray(f, st, ctx),
        Island::ShowDesktop => return f.add(H, |ui, r| ui.p.icon(g::SCREEN, r, 18.0, c.text)),
        Island::Status => {
            f.gap(6.0);
            let chunk = |f: &mut Flow, label: &str, detail: String, act: Act, draw: &mut dyn FnMut(&mut Flow)| {
                let from = f.x;
                // The clickable area goes under what is drawn, so reserve it first.
                f.gap(9.0);
                draw(f);
                f.gap(9.0);
                let r = rect(from, 4.0, f.x - from, f.h - 8.0);
                if let Some(ui) = &mut f.ui {
                    let s = ui.spot(r, label, 16.0, act);
                    s.alt = Act::Open(What::Menu(Menu::Bar));
                    s.detail = detail;
                }
            };
            if let Some(w) = st.weather.as_ref().filter(|_| st.cfg.bar.status_weather) {
                chunk(f, tr("Weather"), degrees(st, w.temp), Act::Toggle(What::Weather), &mut |f| {
                    f.text(sky_glyph(w.sky, w.day), 14.0, 400, c.text);
                    f.gap(5.0);
                    f.text(&degrees(st, w.temp), 13.0, 600, c.text);
                });
            }
            let now = format!("{}, {}", if st.net.name.is_empty() { tr("Not connected") } else { &st.net.name }, percent(st.sound.volume));
            let quick = st.cfg.bar.status_quick;
            if quick {
                chunk(f, tr("Quick settings"), now, Act::Toggle(What::Quick(Quick::Main)), &mut |f| {
                    if !st.in_use.microphone.is_empty() {
                        f.icon(g::MIC, 13.0, c.warn);
                        f.gap(7.0);
                    }
                    if !st.in_use.camera.is_empty() {
                        f.icon(g::CAMERA, 13.0, c.good);
                        f.gap(7.0);
                    }
                    f.icon(net_glyph(st), 15.0, if st.net.online { c.text } else { c.dim });
                    f.gap(8.0);
                    f.icon(volume_glyph(st), 15.0, if st.sound.muted { c.dim } else { c.text });
                    if let Some(b) = &st.battery {
                        f.gap(8.0);
                        f.icon(battery_glyph(b), 17.0, if b.percent <= 10 && !b.plugged { c.bad } else { c.text });
                        f.gap(3.0);
                        f.sized(&smooth_core::i18n::percent(b.percent), "100%", 12.5, 400, c.dim);
                    }
                });
            }
            let now = smooth_core::i18n::long_date(day) + ", " + &st.clock(minutes(st.now));
            chunk(f, tr("Home"), now, Act::Toggle(What::Home), &mut |f| {
                if st.cfg.bar.status_date {
                    f.text(&format!("{} {}", weekday_short(day.weekday()), day.d), 13.0, 400, c.dim);
                    f.gap(7.0);
                }
                f.sized(&st.clock(minutes(st.now)), &st.clock(20 * 60), 13.5, 600, c.text);
            });
            f.gap(6.0);
            return;
        }
        _ => {}
    }
    f.gap(10.0);
    match i {
        Island::Memory => {
            let s = &st.stats;
            let v = if s.mem_total > 0 { s.mem_used as f32 / s.mem_total as f32 } else { 0.0 };
            gauge(f, v, g::MEMORY);
            f.gap(8.0);
            f.sized(&percent(v), "100%", 13.0, 600, c.text);
            f.gap(6.0);
            f.sized(&bytes(s.mem_used), &bytes(s.mem_total), 12.5, 400, c.dim);
        }
        Island::Temps => {
            // One small thermometer, then both numbers. Without Xiby Shield running: dashes.
            let t = st.temps.clone().unwrap_or_default();
            let hottest = t.cpu.into_iter().chain(t.gpu).fold(0.0, f32::max);
            f.add(10.0, |ui, r| thermometer(ui, r, hottest));
            f.gap(8.0);
            let one = |f: &mut Flow, name: &str, v: Option<f32>| {
                f.text(name, 12.5, 400, c.dim);
                f.gap(5.0);
                let text = v.map_or("—".to_string(), |v| degrees(st, v));
                f.sized(&text, "188°", 13.0, 600, v.map_or(c.dim, |v| heat_color(&c, v, c.text)));
            };
            one(f, "CPU", t.cpu);
            f.gap(2.0);
            f.text("·", 13.0, 400, c.faint);
            f.gap(6.0);
            one(f, "GPU", t.gpu);
        }
        Island::Cpu => {
            let v = st.stats.cpu;
            f.icon(g::CPU, 15.0, c.dim);
            f.gap(7.0);
            f.sized(&percent(v), "100%", 13.0, 600, c.text);
            f.gap(8.0);
            f.add(52.0, |ui, r| {
                let mut h: Vec<f32> = st.cpu.iter().copied().collect();
                while h.len() < 30 {
                    h.insert(0, 0.0);
                }
                ui.p.chart(rect(r.x, 11.0, r.w, r.h - 22.0), &h[h.len() - 30..], 1.6, load_color(&c, v), true);
            });
        }
        Island::Disk => {
            let d = st.stats.disks.first().cloned().unwrap_or_default();
            match st.cfg.bar.disk {
                DiskShows::Free => {
                    let v = if d.total > 0 { 1.0 - d.free as f32 / d.total as f32 } else { 0.0 };
                    gauge(f, v, g::DISK);
                    f.gap(8.0);
                    f.sized(&bytes(d.free), "888,8 GB", 13.0, 600, c.text);
                    f.gap(5.0);
                    f.text(tr("free"), 12.5, 400, c.dim);
                }
                DiskShows::Activity => {
                    gauge(f, d.busy, g::DISK);
                    f.gap(8.0);
                    f.sized(&percent(d.busy), "100%", 13.0, 600, c.text);
                }
            }
        }
        Island::Network => {
            for (glyph, v) in [('↓', st.stats.down), ('↑', st.stats.up)] {
                f.text(&glyph.to_string(), 13.0, 600, c.accent);
                f.gap(4.0);
                f.sized(&speed(v), "88.8 MB/s", 12.5, 400, c.text);
                f.gap(if glyph == '↓' { 8.0 } else { 0.0 });
            }
        }
        Island::Ai => {
            let mut any = false;
            let cfg = &st.cfg.ai;
            if cfg.detail == Detail::Rings && on_bar(st).next().is_some() {
                // One small thing, quiet until a limit is nearly used up. The rest is a click away.
                f.x = (f.h - 24.0) / 2.0;
                f.add(24.0, |ui, r| {
                    for (i, (_, w)) in on_bar(st).take(3).enumerate() {
                        let v = w.used / 100.0;
                        ui.p.ring(r.cx(), r.cy(), 10.6 - 3.7 * i as f32, 2.3, cfg.shown(v), if v > 0.8 { load_color(&c, v) } else { c.dim }, load_track(&c, v));
                    }
                });
                f.x += (f.h - 24.0) / 2.0;
                return;
            }
            for (p, w) in on_bar(st) {
                let v = w.used / 100.0;
                let shown = cfg.shown(v);
                f.gap(if any { 12.0 } else { 0.0 });
                any = true;
                f.add(20.0, |ui, r| ui.p.ring(r.cx(), r.cy(), 8.5, 3.0, shown, load_color(&c, v), load_track(&c, v)));
                f.gap(7.0);
                if cfg.detail == Detail::Names {
                    f.text(&p.name, 12.5, 400, c.dim);
                    f.gap(5.0);
                }
                f.sized(&percent(shown), "100%", 13.0, 600, c.text);
            }
            if !any {
                f.icon(g::BOLT, 14.0, c.dim);
                f.gap(7.0);
                f.text(tr("AI limits"), 12.5, 400, c.dim);
            }
        }
        Island::Github => {
            let today = st.github.iter().find(|d| d.0 == day).map_or(0, |d| d.2);
            f.icon(g::CODE, 14.0, c.dim);
            f.gap(8.0);
            f.text(&today.to_string(), 13.0, 600, c.text);
            f.gap(5.0);
            f.text(tr("today"), 12.5, 400, c.dim);
            f.gap(9.0);
            for i in (0..7).rev() {
                let level = st.github.iter().find(|d| d.0 == day.add(-i)).map_or(0, |d| d.1);
                f.add(10.0, |ui, r| ui.p.fill(r.center(10.0, 10.0), 3.0, level_color(&c, level)));
                f.gap(if i > 0 { 3.0 } else { 0.0 });
            }
        }
        Island::ScreenTime => {
            for (id, _) in st.screen.top(day, 3) {
                f.add(20.0, |ui, r| ui.picture(&IconRef::App(id), r.center(20.0, 20.0)));
                f.gap(3.0);
            }
            f.gap(5.0);
            f.text(&span(st.screen.total(day)), 13.0, 600, c.text);
        }
        Island::Wallpaper => {
            f.x = 5.0;
            f.add(74.0, |ui, r| {
                let r = r.inset(0.0, 5.0);
                match &st.wallpaper {
                    Some(b) => ui.p.image(b, r, r.h / 2.0, 1.0),
                    None => ui.p.fill(r, r.h / 2.0, c.track),
                }
            });
            f.gap(5.0);
            return;
        }
        _ => {}
    }
    f.gap(14.0);
}

/// Seconds since 1970 in UTC; the state keeps local time.
pub fn utc(_: &State) -> i64 {
    smooth_platform::util::now()
}
pub fn level_color(c: &Palette, level: u8) -> Color {
    match level {
        0 => c.track,
        n => c.accent.alpha([0.35, 0.55, 0.78, 1.0][(n as usize - 1).min(3)]),
    }
}

fn apps(f: &mut Flow, st: &State, ctx: Ctx) {
    let c = f.c;
    let icon = st.cfg.bar.icon_size;
    f.gap(5.0);
    f.add(SLOT, |ui, r| {
        let a = r.center(36.0, 32.0);
        ui.out.sprites.push(Sprite { key: START.into(), r: a.center(icon, icon), draw: Drawn::Mark, magnify: true });
        let s = ui.spot(a, tr("Start"), 11.0, Act::Toggle(What::Start));
        s.alt = Act::Open(What::Menu(Menu::Power));
        s.pic = Some(START.into());
    });
    let tasks = st.tasks_on(ctx.monitor);
    let n = tasks.len().min(ctx.apps);
    for t in &tasks[..n] {
        f.add(SLOT, |ui, r| {
            let name = st.app_name(&t.id);
            let on = t.windows.contains(&st.active);
            let alert = st.alert(t);
            let open = if t.windows.is_empty() { String::new() } else { format!(", {}", plural(t.windows.len() as u64, "window", "windows")) };
            let s = ui.spot(r.center(38.0, 34.0), &format!("{name}{open}"), 11.0, Act::App(t.id.clone()));
            s.alt = Act::Open(What::Menu(Menu::App(t.id.clone())));
            s.tip = Some(name.clone());
            s.drag = Some(t.id.clone());
            s.pic = s.drag.clone();
            let icon = rect(r.cx() - icon / 2.0, r.cy() - icon / 2.0 - 1.0, icon, icon);
            let key = st.cfg.bar.icons.get(&t.id).unwrap_or(&t.id);
            let draw = match ui.st.icon(key) {
                Some(b) => Drawn::Icon(b, 1.0),
                None => Drawn::Letter(name),
            };
            ui.out.sprites.push(Sprite { key: t.id.clone(), r: icon, draw, magnify: true });
            if !t.windows.is_empty() {
                let w = if on {
                    16.0
                } else if t.windows.len() > 1 {
                    9.0
                } else {
                    4.0
                };
                let col = if alert {
                    c.warn
                } else if on {
                    c.accent
                } else {
                    c.faint
                };
                ui.out.sprites.push(Sprite { key: format!("dot:{}", t.id), r: rect(r.cx() - w / 2.0, r.bottom() - 6.0, w, 3.4), draw: Drawn::Dot(col), magnify: false });
            }
        });
    }
    if n < tasks.len() {
        f.add(SLOT, |ui, r| {
            let alert = tasks[n..].iter().any(|t| st.alert(t));
            ui.p.icon(g::MORE, r, 16.0, if alert { c.warn } else { c.dim });
            ui.spot(r.center(36.0, 32.0), tr("More apps"), 11.0, Act::Toggle(What::Widget(Island::Apps)));
        });
    }
    f.gap(5.0);
}

/// What an agent is up to.
pub fn doing(p: Phase) -> &'static str {
    match p {
        Phase::Question => tr("Waiting for your answer"),
        Phase::Approval => tr("Waiting for your permission"),
        Phase::Failed => tr("Stopped by an error"),
        Phase::Done => tr("Finished"),
        Phase::Working | Phase::Idle => tr("At work"),
    }
}
pub fn greeting(st: &State) -> String {
    let hello = match minutes(st.now) / 60 {
        5..=11 => tr("Good morning"),
        12..=17 => tr("Good afternoon"),
        18..=22 => tr("Good evening"),
        _ => tr("Good night"),
    };
    let name = if st.cfg.general.name.is_empty() { st.user.split(' ').next().unwrap_or("") } else { &st.cfg.general.name };
    if name.is_empty() {
        hello.into()
    } else {
        format!("{hello}, {name}")
    }
}
/// The colour of the album cover, if that is wanted and there is one.
pub fn music_color(st: &State) -> Color {
    st.cover.as_ref().and_then(|c| c.2).filter(|_| st.cfg.look.album_colour).unwrap_or(st.pal.accent)
}

/// Where the picture of a screenshot sits in the pill.
pub fn shot_place(st: &State) -> Option<Rect> {
    let p = st.stash.get(st.shot?.id)?.picture?;
    let w = (SHOT_H * p.w as f32 / p.h.max(1) as f32).clamp(SHOT_H, 64.0).round();
    Some(rect(SHOT_GAP, (PILL_H - SHOT_H) / 2.0, w, SHOT_H))
}

/// Where `nf:` logos are looked for first: any Nerd Font has the same icons.
const NERD: &str = "Nerd Font";

/// The mark the strip begins with. In the strip the pill has no greeting: only the mark, and
/// what the pill has to say beside it.
/// How wide `logo` draws: the mark, and the headphones while logged in to Spotify.
fn logo_width(st: &State) -> f32 {
    8.0 + 30.0 + if headphones(st) { 30.0 } else { 0.0 } + 4.0
}
/// The headphones are there while logged in, until Smooth's Spotify plays: then its player takes
/// their place.
fn headphones(st: &State) -> bool {
    let playing = st.pill() == Pill::Media && st.track.as_ref().is_some_and(|t| st.ours(&t.title) || t.beside.as_ref().is_some_and(|b| st.ours(&b.title)));
    st.spotify.ready() && !playing
}
fn logo(f: &mut Flow, st: &State) {
    let c = f.c;
    f.gap(8.0);
    // The mark opens Home, whatever the pill shows beside it; it has a button of its own.
    let home = |ui: &mut Ui, r: Rect| {
        ui.spot(r.center(r.w, 28.0), tr("Home"), 14.0, Act::Toggle(What::Home));
    };
    match Logo::parse(&st.cfg.bar.logo) {
        Logo::Shield => f.add(30.0, |ui, r| {
            home(ui, r);
            ui.p.icon(g::SHIELD, r, 16.0, c.accent)
        }),
        Logo::Glyph(ch) => f.add(30.0, |ui, r| {
            home(ui, r);
            ui.p.icon(ch, r, 16.0, c.accent)
        }),
        Logo::Nerd(ch) => f.add(30.0, |ui, r| {
            home(ui, r);
            ui.p.glyph_in(NERD, ch, r, 16.0, c.accent)
        }),
        Logo::Picture(path) => f.add(30.0, |ui, r| {
            home(ui, r);
            match ui.st.icon(&path) {
                Some(b) => ui.p.image_fit(&b, r.center(20.0, 20.0), 1.0),
                None => ui.p.icon(g::SHIELD, r, 16.0, c.accent),
            }
        }),
    }
    // Spotify's library, next to it, while logged in.
    if headphones(st) {
        f.add(30.0, |ui, r| {
            ui.spot(r.center(r.w, 28.0), tr("Spotify library"), 14.0, Act::Toggle(What::Library));
            ui.p.icon(g::HEADPHONES, r, 15.0, c.dim)
        });
    }
    f.gap(4.0);
}

fn pill(f: &mut Flow, st: &State) {
    shown(f, st);
    if let Some(x) = st.aside() {
        aside(f, st, x);
    }
    if let Some(t) = st.recording {
        recording(f, t);
    } else if let Some(s) = &st.capture_saved {
        saved(f, st, s);
    }
}

/// While recording: a red dot, how long, and the way to stop. It stays as long as it records.
fn recording(f: &mut Flow, since: std::time::Instant) {
    let c = f.c;
    let s = since.elapsed().as_secs();
    let time = if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) };
    let w = f.sh.measure("00:00", 12.5, 600, None).0.ceil().max(f.sh.measure(&time, 12.5, 600, None).0.ceil());
    f.gap(4.0);
    f.add(10.0 + 10.0 + 8.0 + w + 6.0 + 28.0 + 4.0, |ui, r| {
        let pill = r.center(r.w, 32.0);
        ui.p.fill(pill, 16.0, c.bad.alpha(0.18));
        let mut q = pill;
        q.cut_left(10.0);
        let dot = q.cut_left(10.0).center(10.0, 10.0);
        ui.p.fill(dot, 5.0, c.bad);
        q.cut_left(8.0);
        ui.text(&time, q.cut_left(w), 12.5, 600, c.text);
        q.cut_left(6.0);
        ui.icon_button(q.cut_left(28.0).center(28.0, 28.0), g::STOP, tr("Stop recording"), Act::Record);
    });
    f.gap(8.0);
}

/// What was just taken, round, in place of the capture pill: a click opens it; a video also has the scissors.
fn saved(f: &mut Flow, st: &State, s: &Saved) {
    let c = f.c;
    let path = s.path.to_string_lossy().into_owned();
    let video = path.ends_with(".mp4");
    let pic = st.icon(&s.key());
    f.gap(4.0);
    f.add(if video { 32.0 + 30.0 } else { 32.0 }, |ui, r| {
        let pill = r.center(r.w, 32.0);
        ui.p.fill(pill, 16.0, c.text.alpha(0.08));
        let mut q = pill;
        let round = q.cut_left(32.0);
        let (label, open) = if video { (tr("Video saved and copied"), Act::Url(path.clone())) } else { (tr("Picture saved and copied"), Act::View(path.clone())) };
        ui.spot(round, label, 16.0, open);
        let p = round.center(26.0, 26.0);
        match pic {
            Some(b) => ui.p.image(&b, p, 13.0, 1.0),
            None => ui.p.fill(p, 13.0, c.track),
        }
        if video {
            ui.icon_button(q.cut_left(28.0).center(28.0, 28.0), g::CUT, tr("Cut the clip"), Act::Trim(path));
        }
    });
    f.gap(8.0);
}
fn shown(f: &mut Flow, st: &State) {
    let c = f.c;
    if st.cfg.bar.strip {
        logo(f, st);
        if st.pill() == Pill::Idle {
            f.gap(2.0);
            return;
        }
    }
    match st.pill() {
        Pill::Idle => {
            f.gap(18.0);
            f.add(8.0, |ui, r| ui.p.circle(r.cx(), r.cy(), 3.5, c.accent));
            f.gap(9.0);
            f.text(&greeting(st), 13.5, 600, c.text);
            f.gap(20.0);
        }
        Pill::Agents => {
            let list = st.busy_agents();
            let Some(a) = list.first() else { return };
            let waits = a.phase.waits();
            f.gap(11.0);
            f.add(26.0, |ui, r| match st.t3() {
                Some(a) => ui.picture(&IconRef::App(a.id.clone()), r.center(26.0, 26.0)),
                None => ui.p.icon(g::CODE, r, 16.0, c.dim),
            });
            f.gap(10.0);
            let n = list.len() as u64;
            let title = match n {
                1 => a.title.clone(),
                _ if waits => plural(n, "agent waits for you", "agents wait for you"),
                _ => plural(n, "agent at work", "agents at work"),
            };
            let w = f.sh.measure(&title, 13.0, 600, None).0.ceil() + 2.0;
            f.add(w.clamp(60.0, 230.0), |ui, r| {
                if n > 1 {
                    return ui.text(&title, r, 13.0, 600, if waits { c.warn } else { c.text });
                }
                ui.text(&title, rect(r.x, 6.0, r.w, 18.0), 13.0, 600, c.text);
                ui.text(doing(a.phase), rect(r.x, 23.0, r.w, 16.0), 11.5, 400, if waits { c.warn } else { c.dim });
            });
            f.gap(18.0);
        }
        Pill::Media => {
            let Some(t) = &st.track else { return };
            let first = |f: &mut Flow| {
                f.gap(8.0);
                f.add(30.0, |ui, r| {
                    let r = r.center(30.0, 30.0);
                    match &st.cover {
                        Some(k) => ui.p.image(&k.1, r, 9.0, 1.0),
                        None => ui.picture(&IconRef::App(t.app.clone()), r),
                    }
                });
                f.gap(10.0);
                let w = f.sh.measure(&t.title, 13.0, 600, None).0.max(f.sh.measure(&t.artist, 11.5, 400, None).0).ceil() + 2.0;
                let shown = w.clamp(60.0, 210.0);
                f.add(shown, |ui, r| {
                    let full = ui.p.measure(&t.title, 13.0, 600);
                    let (title, artist) = if t.artist.is_empty() { (r, None) } else { (rect(r.x, 6.0, r.w, 18.0), Some(rect(r.x, 23.0, r.w, 16.0))) };
                    let style = Ui::style(13.0, 600, c.text, Align::Left);
                    if full > r.w && st.cfg.look.marquee && st.look.animations {
                        ui.out.marquee = Some((title, t.title.clone(), style));
                    } else {
                        ui.p.text(&t.title, title, style);
                    }
                    if let Some(a) = artist {
                        ui.text(&t.artist, a, 11.5, 400, c.dim);
                    }
                });
                f.gap(14.0);
                f.add(26.0, |ui, r| ui.out.wave = Some((r.center(26.0, 20.0), music_color(st))));
                f.gap(16.0);
            };
            // A second player playing too: a pill of its own, drawn like the first.
            let second = |f: &mut Flow| {
                if let Some(b) = &t.beside {
                    // The second player gets a pill of its own, drawn like the first.
                    let colour = st.beside_cover.as_ref().and_then(|c| c.2).filter(|_| st.cfg.look.album_colour).unwrap_or(st.pal.accent);
                    let w = f.sh.measure(&b.title, 13.0, 600, None).0.max(f.sh.measure(&b.artist, 11.5, 400, None).0).ceil().clamp(60.0, 180.0) + 2.0;
                    let whole = 6.0 + 30.0 + 10.0 + w + 14.0 + 26.0 + 12.0;
                    f.add(whole, |ui, r| {
                        let pill = r.center(r.w, (r.h - 6.0).min(40.0));
                        let mut q = pill;
                        q.cut_left(6.0);
                        let pic = q.cut_left(30.0).center(30.0, 30.0);
                        match &st.beside_cover {
                            Some(k) => ui.p.image(&k.1, pic, 9.0, 1.0),
                            None => ui.picture(&IconRef::App(b.app.clone()), pic),
                        }
                        q.cut_left(10.0);
                        let text = q.cut_left(w);
                        let (title, artist) = if b.artist.is_empty() { (rect(text.x, r.y, text.w, r.h), None) } else { (rect(text.x, 6.0, text.w, 18.0), Some(rect(text.x, 23.0, text.w, 16.0))) };
                        ui.text(&b.title, title, 13.0, 600, c.text);
                        if let Some(a) = artist {
                            ui.text(&b.artist, a, 11.5, 400, c.dim);
                        }
                        q.cut_left(14.0);
                        ui.out.wave2 = Some((q.cut_left(26.0).center(26.0, 20.0), colour));
                        ui.spot(pill, &b.title, pill.h / 2.0, Act::Beside);
                    });
                    f.gap(12.0);
                }
            };
            // Smooth's Spotify comes first, where the headphones were.
            let spotify_second = t.beside.as_ref().is_some_and(|b| st.ours(&b.title)) && !st.ours(&t.title);
            if spotify_second {
                f.gap(4.0);
                second(f);
                first(f);
            } else {
                first(f);
                second(f);
            }
        }
        Pill::Timer => {
            let Some(t) = &st.timer else { return };
            let left = t.left().as_secs_f32();
            f.gap(10.0);
            f.add(28.0, |ui, r| {
                ui.p.ring(r.cx(), r.cy(), 12.0, 3.0, left / t.total.max(1) as f32, c.accent, c.track);
                ui.p.icon(if t.focus { g::FOCUS } else { g::TIMER }, r, 11.0, c.dim);
            });
            f.gap(10.0);
            f.sized(&countdown(left.ceil() as i64), &countdown(t.total), 15.0, 600, c.text);
            f.gap(8.0);
            f.text(
                if t.paused.is_some() {
                    tr("Paused")
                } else if t.focus {
                    tr("Focus")
                } else {
                    tr("Timer")
                },
                12.5,
                400,
                c.dim,
            );
            f.gap(10.0);
            f.add(30.0, |ui, r| {
                let r = r.center(30.0, 30.0);
                let (gl, l) = if t.paused.is_some() { (g::PLAY, tr("Resume")) } else { (g::PAUSE, tr("Pause")) };
                ui.icon_button(r, gl, l, Act::TimerPause);
            });
            f.gap(8.0);
        }
        Pill::Toast => {
            let Some(Toast { note: n, .. }) = &st.toast else { return };
            f.gap(16.0);
            f.add(32.0, |ui, r| match smooth_core::color::Color::parse(&n.body) {
                _ if !n.aumid.is_empty() || n.face.is_some() => ui.sender(n, r.center(34.0, 34.0)),
                Some(picked) => ui.p.fill(r.center(30.0, 30.0), 9.0, picked),
                None if n.app == smooth_core::APP => super::welcome::mark(ui, r.center(26.0, 26.0)),
                None => ui.p.icon(g::BELL, r, 20.0, c.dim),
            });
            f.gap(13.0);
            let body = n.body.replace('\n', " · ");
            let w = f.sh.measure(&n.title, 13.5, 600, None).0.max(f.sh.measure(&body, 12.5, 400, None).0).clamp(150.0, 330.0).ceil() + 2.0;
            f.add(w, |ui, r| {
                ui.text(if n.title.is_empty() { &n.app } else { &n.title }, rect(r.x, 11.0, r.w, 20.0), 13.5, 600, c.text);
                ui.text(if body.is_empty() { &n.app } else { &body }, rect(r.x, 31.0, r.w, 18.0), 12.5, 400, c.dim);
            });
            f.gap(8.0);
            f.add(30.0, |ui, r| {
                ui.icon_button(r.center(28.0, 28.0), g::CLOSE, tr("Dismiss"), Act::NoteDismiss(n.id));
            });
            f.gap(12.0);
        }
        Pill::Shot => {
            let Some((shot, item, place)) = st.shot.and_then(|s| Some((s, st.stash.get(s.id)?, shot_place(st)?))) else { return };
            f.gap(SHOT_GAP);
            f.add(place.w, |ui, r| {
                let r = r.center(place.w, place.h);
                match item.face().and_then(|p| st.icon(&format!("{}{p}", crate::icons::BIG))) {
                    Some(b) if !shot.away => {
                        ui.p.image(&b, r, SHOT_ROUND, 1.0);
                        ui.p.stroke(r, SHOT_ROUND, 1.0, c.line);
                    }
                    // Its place, until it is there.
                    _ => ui.p.fill(r, SHOT_ROUND, c.track),
                }
            });
            f.gap(11.0);
            let (title, sub) = (tr("Screenshot"), tr("Drag it anywhere"));
            let w = f.sh.measure(title, 13.0, 600, None).0.max(f.sh.measure(sub, 11.5, 400, None).0).ceil() + 2.0;
            f.add(w, |ui, r| {
                ui.text(title, rect(r.x, 6.0, r.w, 18.0), 13.0, 600, c.text);
                ui.text(sub, rect(r.x, 23.0, r.w, 16.0), 11.5, 400, c.dim);
            });
            f.gap(20.0);
        }
        Pill::Code => {
            let Some(k) = &st.code else { return };
            f.gap(18.0);
            f.icon(g::KEY, 14.0, c.dim);
            f.gap(9.0);
            f.text(&spaced(&k.digits), 16.0, 600, c.text);
            f.gap(10.0);
            f.icon(if k.copied { g::CHECK } else { g::COPY }, 14.0, if k.copied { c.good } else { c.dim });
            f.gap(18.0);
        }
        Pill::Volume => {
            let v = if st.sound.muted { 0.0 } else { st.sound.volume };
            f.gap(16.0);
            f.icon(volume_glyph(st), 16.0, c.text);
            f.gap(12.0);
            f.add(130.0, |ui, r| {
                let b = rect(r.x, r.cy() - 3.0, r.w, 6.0);
                ui.p.fill(b, 3.0, c.track);
                ui.p.fill(rect(b.x, b.y, (b.w * v).max(if v > 0.0 { 6.0 } else { 0.0 }), b.h), 3.0, c.accent);
            });
            f.gap(12.0);
            f.sized(&percent(v), "100%", 13.0, 600, c.text);
            f.gap(16.0);
        }
        Pill::Next(start, title) => {
            let min = (start - st.now + 59) / 60;
            f.gap(16.0);
            f.icon(g::CALENDAR, 15.0, c.accent);
            f.gap(10.0);
            let w = f.sh.measure(&title, 13.0, 600, None).0.min(210.0).ceil() + 1.0;
            f.add(w, |ui, r| ui.text(&title, r, 13.0, 600, c.text));
            f.gap(8.0);
            f.text(&if min > 0 { tr("in {}").replace("{}", &format!("{min} {}", tr("min"))) } else { tr("now").to_string() }, 12.5, 400, c.dim);
            f.gap(18.0);
        }
    }
}

/// `482913` → `482 913`.
pub fn spaced(d: &str) -> String {
    let n = d.chars().count();
    if n < 5 || d.contains(['-', ' ']) {
        return d.into();
    }
    d.chars().take(n / 2).chain([' ']).chain(d.chars().skip(n / 2)).collect()
}

/// A one-time code from a notification.
pub fn code(ui: &mut Ui) {
    let Some(k) = &ui.st.code else { return };
    let c = ui.c;
    let mut a = ui.p.area().inset(22.0, 20.0);
    let mut head = a.cut_top(22.0);
    ui.icon_button(head.cut_right(24.0), g::CLOSE, tr("Close"), Act::Close);
    ui.p.icon(g::KEY, head.cut_left(18.0), 14.0, c.dim);
    head.cut_left(8.0);
    ui.text(&tr("Code from {}").replace("{}", &k.from), head, 13.0, 400, c.dim);
    a.cut_top(16.0);
    let row = a.cut_top(60.0);
    let n = k.digits.chars().count();
    let half = if n >= 5 { n / 2 } else { n };
    let (w, gap, mid) = (((row.w - 16.0) / n as f32 - 6.0).min(48.0), 6.0, 14.0);
    let total = n as f32 * w + (n as f32 - 1.0) * gap + if half < n { mid - gap } else { 0.0 };
    let mut x = row.cx() - total / 2.0;
    for (i, ch) in k.digits.chars().enumerate() {
        let r = rect(x, row.y, w, row.h);
        ui.p.fill(r, 13.0, if k.copied { c.good.alpha(0.22) } else { c.card });
        ui.center(&ch.to_string(), r, 28.0, 600, if k.copied { c.good } else { c.text });
        x += w + if i + 1 == half { mid } else { gap };
    }
    let b = a.cut_bottom(38.0);
    let (gl, l) = if k.copied { (g::CHECK, tr("Copied")) } else { (g::COPY, tr("Copy")) };
    ui.button(b, Some(gl), l, if k.copied { Kind::Normal } else { Kind::Primary }, Act::CopyCode);
}

#[cfg(test)]
mod tests {
    #[test]
    fn show_desktop_is_a_button_without_a_panel() {
        use super::*;
        let look = smooth_platform::util::SystemLook { dark: true, transparency: true, animations: true, h24: true, language: "en", accent: None };
        let st = State::new(Default::default(), look);
        assert!(matches!(whole(&st, Island::ShowDesktop), Some((_, Act::ShowDesktop))));
    }

    #[test]
    fn codes_are_split_in_half() {
        assert_eq!(super::spaced("482913"), "482 913");
        assert_eq!(super::spaced("1234"), "1234");
        assert_eq!(super::spaced("AB-12-CD"), "AB-12-CD");
    }
}
