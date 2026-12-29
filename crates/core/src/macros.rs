//! Macros: a shortcut that types a text, with keys in braces. Ported from Xiby Shield (MIT).
//!
//! `{enter} {tab} {esc} {backspace} {del} {space} {up} {down} {left} {right} {home} {end}
//! {f1}..{f24} {ctrl+c} {ctrl+shift+esc} {win+d} {alt+tab} {wait 300}`; the Portuguese names of
//! Xiby Shield work too (`{apagar}`, `{espera 300}`…).
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Macro {
    /// `Ctrl+Alt+1`
    pub keys: String,
    pub text: String,
}

pub const CTRL: u32 = 0x2;
pub const ALT: u32 = 0x1;
pub const SHIFT: u32 = 0x4;
pub const WIN: u32 = 0x8;

/// The virtual key of a name.
pub fn key(t: &str) -> Option<u16> {
    let t = t.trim().to_lowercase();
    let c: Vec<char> = t.chars().collect();
    if c.len() == 1 && c[0].is_ascii_alphanumeric() {
        return Some(c[0].to_ascii_uppercase() as u16);
    }
    if let Some(n) = t.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x70 + n - 1);
        }
    }
    Some(match t.as_str() {
        "enter" => 0x0D,
        "tab" => 0x09,
        "esc" => 0x1B,
        "apagar" | "backspace" => 0x08,
        "del" | "delete" => 0x2E,
        "espaco" | "espaço" | "space" => 0x20,
        "cima" | "up" => 0x26,
        "baixo" | "down" => 0x28,
        "esquerda" | "left" => 0x25,
        "direita" | "right" => 0x27,
        "home" => 0x24,
        "end" => 0x23,
        "pgup" => 0x21,
        "pgdn" => 0x22,
        "ins" | "insert" => 0x2D,
        _ => return None,
    })
}

/// `Ctrl+Alt+1` → (modifiers as RegisterHotKey wants them, virtual key). A shortcut needs a key.
pub fn hotkey(s: &str) -> Option<(u32, u16)> {
    let mut mods = 0;
    let mut vk = None;
    for part in s.split('+').map(|p| p.trim().to_lowercase()) {
        match part.as_str() {
            "ctrl" | "control" => mods |= CTRL,
            "alt" => mods |= ALT,
            "shift" => mods |= SHIFT,
            "win" => mods |= WIN,
            "" => return None,
            t => vk = Some(key(t)?),
        }
    }
    Some((mods, vk?))
}

/// `Mouse4`, `Ctrl+Mouse5`: the side buttons of a mouse (4 is usually "back", 5 "forward"), with
/// the modifiers that must be held. Windows has no shortcut for them: a hook watches the mouse.
pub fn mouse(s: &str) -> Option<(u32, u8)> {
    let mut mods = 0;
    let mut button = None;
    for part in s.split('+').map(|p| p.trim().to_lowercase().replace(' ', "")) {
        match part.as_str() {
            "ctrl" | "control" => mods |= CTRL,
            "alt" => mods |= ALT,
            "shift" => mods |= SHIFT,
            "win" => mods |= WIN,
            "mouse4" | "mouse5" | "mouse 4" | "mouse 5" => button = part.chars().last().and_then(|c| c.to_digit(10)).map(|d| d as u8),
            _ => return None,
        }
    }
    Some((mods, button?))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Type(String),
    /// Modifiers (virtual keys) held around one key.
    Press(Vec<u16>, u16),
    Wait(u64),
}

pub const VK_SHIFT: u16 = 0x10;
pub const VK_CONTROL: u16 = 0x11;
pub const VK_MENU: u16 = 0x12;
pub const VK_LWIN: u16 = 0x5B;

/// What a macro does, in order. Unknown commands are left out.
pub fn steps(text: &str) -> Vec<Step> {
    let mut out = Vec::new();
    let mut rest = text;
    let typed = |s: &str, out: &mut Vec<Step>| {
        if !s.is_empty() {
            out.push(Step::Type(s.to_string()));
        }
    };
    while !rest.is_empty() {
        let Some(start) = rest.find('{') else {
            typed(rest, &mut out);
            break;
        };
        typed(&rest[..start], &mut out);
        let Some(end) = rest[start..].find('}') else {
            typed(&rest[start..], &mut out);
            break;
        };
        if let Some(s) = command(&rest[start + 1..start + end]) {
            out.push(s);
        }
        rest = &rest[start + end + 1..];
    }
    out
}

fn command(c: &str) -> Option<Step> {
    let c = c.trim().to_lowercase();
    if let Some(ms) = c.strip_prefix("espera").or_else(|| c.strip_prefix("wait")).map(str::trim).and_then(|n| n.parse::<u64>().ok()) {
        return Some(Step::Wait(ms.min(10_000)));
    }
    let mut mods = vec![];
    let mut main = None;
    for part in c.split('+').map(str::trim) {
        match part {
            "ctrl" => mods.push(VK_CONTROL),
            "alt" => mods.push(VK_MENU),
            "shift" => mods.push(VK_SHIFT),
            "win" => mods.push(VK_LWIN),
            t => main = key(t),
        }
    }
    Some(Step::Press(mods, main?))
}

/// Macros of Xiby Shield's `macros.json`.
pub fn from_xiby(json: &str) -> Vec<Macro> {
    #[derive(Deserialize)]
    struct M {
        atalho: String,
        texto: String,
    }
    serde_json::from_str::<Vec<M>>(json).map(|v| v.into_iter().map(|m| Macro { keys: m.atalho, text: m.texto }).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mouse_buttons() {
        assert_eq!(mouse("Mouse4"), Some((0, 4)));
        assert_eq!(mouse("ctrl + mouse 5"), Some((CTRL, 5)));
        assert_eq!(mouse("Ctrl+Alt+1"), None);
        assert_eq!(mouse("Mouse3"), None);
        assert_eq!(hotkey("Mouse4"), None);
    }
    #[test]
    fn shortcuts() {
        assert_eq!(hotkey("Ctrl+Alt+1"), Some((CTRL | ALT, b'1' as u16)));
        assert_eq!(hotkey("win + F5"), Some((WIN, 0x74)));
        assert_eq!(hotkey("Ctrl+Alt"), None);
        assert_eq!(hotkey("Ctrl++"), None);
        assert_eq!(hotkey("Ctrl+nada"), None);
    }
    #[test]
    fn what_a_macro_does() {
        assert_eq!(
            steps("oi{enter}{ctrl+shift+esc}{espera 300}x{nada}{"),
            vec![Step::Type("oi".into()), Step::Press(vec![], 0x0D), Step::Press(vec![VK_CONTROL, VK_SHIFT], 0x1B), Step::Wait(300), Step::Type("x".into()), Step::Type("{".into()),]
        );
        assert_eq!(steps("{wait 99999}"), vec![Step::Wait(10_000)]);
    }
    #[test]
    fn from_xiby_shield() {
        let m = from_xiby(r#"[{"atalho":"Ctrl+Alt+1","texto":"oi{enter}"}]"#);
        assert_eq!(m, vec![Macro { keys: "Ctrl+Alt+1".into(), text: "oi{enter}".into() }]);
    }
    #[test]
    fn kept_in_the_settings() {
        let mut c = crate::config::Config::default();
        c.macros.list.push(Macro { keys: "Ctrl+1".into(), text: "a\"b".into() });
        c.lighting.set(crate::lighting::Setting { device: crate::lighting::Device::Keyboard, ..Default::default() });
        c.lighting.dpi = Some(800);
        let back = crate::config::Config::parse(&toml::to_string(&c).unwrap());
        assert_eq!(back.macros, c.macros);
        assert_eq!(back.lighting, c.lighting);
    }
}
