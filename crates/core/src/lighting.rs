//! The lights of the computer's parts, set right on the hardware: memory and graphics cards with
//! an ENE chip (as ASUS Aura uses), and Razer keyboards and mice. What each part shows is kept in
//! the settings; the memory is set by our helper (it needs the PawnIO driver), the rest by us.
//! Ported from Xiby Shield (MIT), by the same author; the protocols follow OpenRGB and openrazer.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Device {
    Memory1,
    Memory2,
    Gpu,
    Keyboard,
    Mouse,
}
impl Device {
    pub const ALL: [Device; 5] = [Device::Memory1, Device::Memory2, Device::Gpu, Device::Keyboard, Device::Mouse];
    /// Set by the helper, which may touch the memory's bus.
    pub fn memory(self) -> bool {
        matches!(self, Device::Memory1 | Device::Memory2)
    }
    /// Razer parts have a brightness of their own.
    pub fn brightness(self) -> bool {
        matches!(self, Device::Keyboard | Device::Mouse)
    }
    /// This mouse only lights up in green: no colour to choose.
    pub fn colour(self) -> bool {
        self != Device::Mouse
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Effect {
    Static,
    Breathing,
    Flash,
    Cycle,
    Rainbow,
    Chase,
    Trail,
    Sparkle,
    Wave,
    Reactive,
    Starlight,
    Off,
}
impl Effect {
    pub fn uses_colour(self) -> bool {
        matches!(self, Effect::Static | Effect::Breathing | Effect::Flash | Effect::Chase | Effect::Trail | Effect::Reactive | Effect::Starlight)
    }
    /// The mode number of an ENE chip, as OpenRGB has them.
    pub fn ene(self) -> Option<u8> {
        Some(match self {
            Effect::Off => 0,
            Effect::Static => 1,
            Effect::Breathing => 2,
            Effect::Flash => 3,
            Effect::Cycle => 4,
            Effect::Rainbow => 5,
            Effect::Trail => 7,
            Effect::Chase => 9,
            Effect::Sparkle => 13,
            _ => return None,
        })
    }
}

/// What each part can show, in the order Xiby Shield lists them.
pub fn effects(d: Device) -> &'static [Effect] {
    use Effect::*;
    match d {
        Device::Memory1 | Device::Memory2 => &[Static, Breathing, Flash, Cycle, Rainbow, Chase, Trail, Sparkle, Off],
        Device::Gpu => &[Static, Breathing, Flash, Cycle, Rainbow, Off],
        Device::Keyboard => &[Static, Breathing, Cycle, Wave, Reactive, Starlight, Off],
        Device::Mouse => &[Static, Breathing, Off],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Setting {
    pub device: Device,
    pub effect: Effect,
    pub colour: [u8; 3],
    /// 0–100.
    pub brightness: u8,
    /// 0–100, 100 the fastest.
    pub speed: u8,
}
impl Default for Setting {
    fn default() -> Self {
        Setting { device: Device::Gpu, effect: Effect::Static, colour: [0, 255, 0], brightness: 100, speed: 50 }
    }
}
impl Setting {
    /// Whether the effect has a speed to choose, on this part.
    pub fn has_speed(&self) -> bool {
        use Effect::*;
        match self.device {
            Device::Keyboard => matches!(self.effect, Reactive | Starlight),
            Device::Mouse => false,
            _ => !matches!(self.effect, Static | Off),
        }
    }
    pub fn has_colour(&self) -> bool {
        self.device.colour() && self.effect.uses_colour()
    }
    /// The next effect this part can show, after the one it shows.
    pub fn next(mut self) -> Setting {
        let list = effects(self.device);
        let at = list.iter().position(|e| *e == self.effect).map_or(0, |i| (i + 1) % list.len());
        self.effect = list[at];
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lighting {
    pub parts: Vec<Setting>,
    /// The mouse's sensitivity and how often it reports, when chosen here.
    pub dpi: Option<u16>,
    /// Hz: 125, 500 or 1000.
    pub polling: Option<u16>,
    /// The keyboard's game light on, and the Windows key does nothing.
    pub game_mode: bool,
}
impl Lighting {
    pub fn get(&self, d: Device) -> Setting {
        let s = self.parts.iter().find(|s| s.device == d).copied().unwrap_or(Setting { device: d, ..Default::default() });
        // A part shows only what it can.
        if effects(d).contains(&s.effect) {
            s
        } else {
            Setting { effect: effects(d)[0], ..s }
        }
    }
    pub fn set(&mut self, s: Setting) {
        self.parts.retain(|p| p.device != s.device);
        self.parts.push(s);
        self.parts.sort_by_key(|p| Device::ALL.iter().position(|d| *d == p.device));
    }
    /// The parts that differ between two versions.
    pub fn changed(&self, other: &Lighting) -> Vec<Setting> {
        Device::ALL.iter().map(|d| other.get(*d)).filter(|s| self.get(s.device) != *s).collect()
    }
    /// What Xiby Shield kept in `iluminacao.json`, so that nothing has to be chosen again.
    pub fn from_xiby(json: &str) -> Option<Lighting> {
        #[derive(Deserialize)]
        struct Ajuste {
            peca: String,
            efeito: usize,
            cor: (u8, u8, u8),
            brilho: u8,
            velocidade: u8,
        }
        let list: Vec<Ajuste> = serde_json::from_str(json).ok()?;
        let mut l = Lighting::default();
        for a in list {
            let device = match a.peca.as_str() {
                "Ram1" => Device::Memory1,
                "Ram2" => Device::Memory2,
                "Gpu" => Device::Gpu,
                "Teclado" => Device::Keyboard,
                "Mouse" => Device::Mouse,
                _ => continue,
            };
            let list = effects(device);
            l.set(Setting { device, effect: list[a.efeito.min(list.len() - 1)], colour: [a.cor.0, a.cor.1, a.cor.2], brightness: a.brilho.min(100), speed: a.velocidade.min(100) });
        }
        Some(l)
    }
}
/// The memory's part of the settings, for the helper: one line, simple to read without a parser
/// of the whole settings file. `memory1 static 0 255 0 100 50`.
pub fn memory_lines(l: &Lighting) -> String {
    [Device::Memory1, Device::Memory2]
        .iter()
        .map(|d| {
            let s = l.get(*d);
            let [r, g, b] = s.colour;
            format!("{} {} {r} {g} {b} {} {}\n", if *d == Device::Memory1 { 1 } else { 2 }, s.effect.ene().unwrap_or(1), s.brightness, s.speed)
        })
        .collect()
}
/// One line of [`memory_lines`]: stick (1 or 2), ENE mode, colour and speed.
pub fn read_memory_line(line: &str) -> Option<(usize, u8, [u8; 3], u8)> {
    let v: Vec<u16> = line.split_whitespace().map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let [stick, mode, r, g, b, _brightness, speed] = v[..] else { return None };
    let byte = |x: u16| u8::try_from(x).ok();
    Some((stick as usize, byte(mode)?, [byte(r)?, byte(g)?, byte(b)?], byte(speed)?.min(100)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_part_shows_only_what_it_can() {
        let mut l = Lighting::default();
        assert_eq!(l.get(Device::Mouse).effect, Effect::Static);
        l.set(Setting { device: Device::Mouse, effect: Effect::Rainbow, ..Default::default() });
        assert_eq!(l.get(Device::Mouse).effect, Effect::Static);
        let s = l.get(Device::Keyboard).next().next().next();
        assert_eq!(s.effect, Effect::Wave);
        assert_eq!(Setting { device: Device::Mouse, effect: Effect::Off, ..Default::default() }.next().effect, Effect::Static);
    }
    #[test]
    fn what_changed() {
        let a = Lighting::default();
        let mut b = a.clone();
        b.set(Setting { device: Device::Gpu, colour: [255, 0, 0], ..Default::default() });
        assert_eq!(a.changed(&b).iter().map(|s| s.device).collect::<Vec<_>>(), vec![Device::Gpu]);
        assert!(a.changed(&a).is_empty());
    }
    #[test]
    fn from_xiby_shield() {
        let j = r#"[{"peca":"Ram1","efeito":4,"cor":[0,255,0],"brilho":100,"velocidade":50},{"peca":"Teclado","efeito":3,"cor":[1,2,3],"brilho":70,"velocidade":20},
                    {"peca":"Mouse","efeito":9,"cor":[0,255,0],"brilho":40,"velocidade":50}]"#;
        let l = Lighting::from_xiby(j).unwrap();
        assert_eq!(l.get(Device::Memory1).effect, Effect::Rainbow);
        assert_eq!((l.get(Device::Keyboard).effect, l.get(Device::Keyboard).brightness), (Effect::Wave, 70));
        assert_eq!(l.get(Device::Mouse).effect, Effect::Off);
    }
    #[test]
    fn the_helpers_lines() {
        let mut l = Lighting::default();
        l.set(Setting { device: Device::Memory2, effect: Effect::Rainbow, colour: [1, 2, 3], speed: 80, ..Default::default() });
        let text = memory_lines(&l);
        let lines: Vec<_> = text.lines().filter_map(read_memory_line).collect();
        assert_eq!(lines, vec![(1, 1, [0, 255, 0], 50), (2, 5, [1, 2, 3], 80)]);
        assert_eq!(read_memory_line("1 1 300 0 0 100 50"), None);
    }
}
