//! The temperatures of the processor and the graphics card. The processor takes the PawnIO
//! driver and an administrator, so a small helper of ours reads it (`hardware.json` in our
//! folder); the graphics card is read here. Xiby Shield, when it runs, writes the same numbers
//! (`%APPDATA%\Xiby Shield\sensores.json`), and fills in whatever we lack.
use serde::Deserialize;

/// Temperatures in degrees Celsius, power in watts, clocks in MHz, memory in MB.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Temps {
    pub cpu: Option<f32>,
    pub gpu: Option<f32>,
    /// The hottest core.
    pub cpu_max: Option<f32>,
    pub cpu_watts: Option<f32>,
    /// Each logical processor, in the order Windows counts them.
    pub cores: Vec<f32>,
    pub cpu_name: String,
    /// 0–1.
    pub gpu_load: Option<f32>,
    pub gpu_watts: Option<f32>,
    pub gpu_limit: Option<f32>,
    /// 0–1.
    pub fan: Option<f32>,
    pub gpu_clock: Option<f32>,
    pub memory_clock: Option<f32>,
    /// Used and total.
    pub vram: Option<(f32, f32)>,
    pub gpu_name: String,
}

/// The file, with the names Xiby Shield gives the numbers.
#[derive(Deserialize, Default)]
#[serde(default)]
struct File {
    cpu: Option<f32>,
    cpu_max: Option<f32>,
    cpu_w: Option<f32>,
    nucleos: Vec<f32>,
    cpu_nome: String,
    gpu: Option<f32>,
    gpu_uso: Option<f32>,
    gpu_w: Option<f32>,
    gpu_limite: Option<f32>,
    gpu_fan: Option<f32>,
    gpu_clock: Option<f32>,
    mem_clock: Option<f32>,
    vram_usada: Option<f32>,
    vram_total: Option<f32>,
    gpu_nome: String,
    /// When it was written, in seconds since 1970.
    momento: u64,
    /// Why the helper has nothing to say.
    erro: String,
}

/// How the helper is doing, for the settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Helper {
    /// Not set up, or not running.
    #[default]
    Off,
    Reading,
    /// The PawnIO driver is not installed.
    NoDriver,
    /// It runs without being an administrator.
    Denied,
    /// The processor is not one it can read.
    Unsupported,
}
impl Helper {
    fn of(code: &str) -> Helper {
        match code {
            "pawnio-missing" => Helper::NoDriver,
            "pawnio-denied" => Helper::Denied,
            "cpu-unsupported" => Helper::Unsupported,
            _ => Helper::Off,
        }
    }
}
/// What the helper's file says about it, read at `now`.
pub fn helper(json: Option<&str>, now: u64) -> Helper {
    let Some(f) = json.and_then(|j| serde_json::from_str::<File>(j).ok()) else { return Helper::Off };
    if now.saturating_sub(f.momento) > STALE * 3 {
        Helper::Off
    } else if !f.erro.is_empty() {
        Helper::of(&f.erro)
    } else {
        Helper::Reading
    }
}

/// Our own readings, filled in from Xiby Shield where they are missing: the processor from the
/// helper, the graphics card from the driver. Each `(reading, written at)`.
pub fn merge(cpu: Option<&(Temps, u64)>, gpu: Option<Temps>, xiby: Option<&(Temps, u64)>, now: u64) -> Option<Temps> {
    fn fresh(r: Option<&(Temps, u64)>, now: u64) -> Option<&Temps> {
        r.filter(|(_, at)| now.saturating_sub(*at) <= STALE).map(|(t, _)| t)
    }
    let (mine, other) = (fresh(cpu, now).filter(|t| t.cpu.is_some()), fresh(xiby, now));
    let mut t = Temps::default();
    if let Some(c) = mine.or(other.filter(|o| o.cpu.is_some())) {
        (t.cpu, t.cpu_max, t.cpu_watts, t.cores) = (c.cpu, c.cpu_max, c.cpu_watts, c.cores.clone());
    }
    t.cpu_name = mine.or(other).map(|c| c.cpu_name.clone()).unwrap_or_default();
    if let Some(g) = gpu.filter(|g| g.gpu.is_some()).or_else(|| other.cloned()) {
        (t.gpu, t.gpu_load, t.gpu_watts, t.gpu_limit, t.fan) = (g.gpu, g.gpu_load, g.gpu_watts, g.gpu_limit, g.fan);
        (t.gpu_clock, t.memory_clock, t.vram, t.gpu_name) = (g.gpu_clock, g.memory_clock, g.vram, g.gpu_name);
    }
    (t.cpu.is_some() || t.gpu.is_some()).then_some(t)
}

/// `12th Gen Intel(R) Core(TM) i5-12400F` → `i5-12400F`; `AMD Ryzen 5 5600X 6-Core Processor` → `Ryzen 5 5600X`.
pub fn cpu_name(raw: &str) -> String {
    let mut s = raw.replace("(R)", "").replace("(TM)", "").replace("(tm)", "");
    if let Some(at) = s.find(" CPU @").or_else(|| s.find(" @ ")) {
        s.truncate(at);
    }
    for noise in ["Intel Core", "Intel", "AMD", "Processor"] {
        s = s.replace(noise, " ");
    }
    let words: Vec<&str> = s.split_whitespace().filter(|w| !w.ends_with("-Core") && !(w.ends_with("th") && w.len() <= 4 && w.starts_with(char::is_numeric)) && *w != "Gen").collect();
    words.join(" ")
}

/// Numbers older than this, in seconds, mean the program is no longer running.
pub const STALE: u64 = 30;

/// The sensible numbers in the file, and when it was written.
pub fn parse(json: &str) -> Option<(Temps, u64)> {
    let f: File = serde_json::from_str(json).ok()?;
    let heat = |t: Option<f32>| t.filter(|t| t.is_finite() && (1.0..150.0).contains(t));
    let some = |v: Option<f32>| v.filter(|v| v.is_finite() && *v >= 0.0);
    let share = |v: Option<f32>| some(v).map(|v| (v / 100.0).min(1.0));
    let t = Temps {
        cpu: heat(f.cpu),
        gpu: heat(f.gpu),
        cpu_max: heat(f.cpu_max),
        cpu_watts: some(f.cpu_w),
        cores: physical(f.nucleos.into_iter().filter(|t| heat(Some(*t)).is_some()).collect()),
        cpu_name: f.cpu_nome.trim().to_string(),
        gpu_load: share(f.gpu_uso),
        gpu_watts: some(f.gpu_w),
        gpu_limit: some(f.gpu_limite).filter(|w| *w > 0.0),
        fan: share(f.gpu_fan),
        gpu_clock: some(f.gpu_clock),
        memory_clock: some(f.mem_clock),
        vram: some(f.vram_usada).zip(some(f.vram_total).filter(|t| *t > 0.0)),
        gpu_name: f.gpu_nome.trim().to_string(),
    };
    Some((t, f.momento))
}
/// Two logical processors of one core share its sensor, so they come in equal pairs: one each.
fn physical(cores: Vec<f32>) -> Vec<f32> {
    let pairs = cores.len().is_multiple_of(2) && cores.chunks(2).all(|p| p[0] == p[1]);
    if pairs && !cores.is_empty() {
        cores.chunks(2).map(|p| p[0]).collect()
    } else {
        cores
    }
}
/// What to show of a reading taken at `at`: nothing once it is stale or has no temperature.
pub fn fresh((t, at): &(Temps, u64), now: u64) -> Option<Temps> {
    (now.saturating_sub(*at) <= STALE && (t.cpu.is_some() || t.gpu.is_some())).then(|| t.clone())
}
/// The numbers in the file, if it is fresh and says anything sensible.
pub fn read(json: &str, now: u64) -> Option<Temps> {
    fresh(&parse(json)?, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fresh_and_sane_numbers_only() {
        let now = 1_798_301_686;
        let t = read(r#"{"cpu": 58.5, "gpu": 64, "momento": 1798301680}"#, now).unwrap();
        assert_eq!((t.cpu, t.gpu), (Some(58.5), Some(64.0)));
        assert_eq!(read(r#"{"cpu": null, "gpu": 64, "momento": 1798301680}"#, now).unwrap().cpu, None);
        // Written long ago: the program is gone.
        assert_eq!(read(r#"{"cpu": 58.5, "gpu": 64, "momento": 1798300000}"#, now), None);
        // A clock a little ahead is no reason to throw them away.
        assert!(read(r#"{"cpu": 58.5, "momento": 1798301690}"#, now).is_some());
        assert_eq!(read(r#"{"cpu": 0, "gpu": 9999, "momento": 1798301680}"#, now), None);
        assert_eq!(read("not json", now), None);
    }
    #[test]
    fn our_own_first_then_xiby() {
        let cpu = (Temps { cpu: Some(58.0), cores: vec![55.0, 58.0], ..Default::default() }, 100);
        let gpu = Temps { gpu: Some(50.0), gpu_name: "RTX 3050".into(), ..Default::default() };
        let xiby = (Temps { cpu: Some(70.0), gpu: Some(71.0), cpu_name: "i5".into(), ..Default::default() }, 100);
        let t = merge(Some(&cpu), Some(gpu.clone()), Some(&xiby), 105).unwrap();
        assert_eq!((t.cpu, t.gpu, t.gpu_name.as_str(), t.cores.len()), (Some(58.0), Some(50.0), "RTX 3050", 2));
        // Everything that writes files has stopped: the graphics card, read here, still shows.
        let t = merge(Some(&cpu), Some(gpu), Some(&xiby), 200).map(|t| (t.cpu, t.gpu));
        assert_eq!(t, Some((None, Some(50.0))));
        // The helper is gone and Xiby Shield runs: the processor comes from there.
        let t = merge(None, None, Some(&(xiby.0.clone(), 200)), 200).unwrap();
        assert_eq!((t.cpu, t.gpu), (Some(70.0), Some(71.0)));
        assert_eq!(merge(None, None, None, 5), None);
    }
    #[test]
    fn how_the_helper_is_doing() {
        assert_eq!(helper(None, 5), Helper::Off);
        assert_eq!(helper(Some(r#"{"momento": 5, "cpu": 50}"#), 6), Helper::Reading);
        assert_eq!(helper(Some(r#"{"momento": 5, "erro": "pawnio-missing"}"#), 6), Helper::NoDriver);
        assert_eq!(helper(Some(r#"{"momento": 5, "cpu": 50}"#), 5000), Helper::Off);
    }
    #[test]
    fn processor_names() {
        assert_eq!(cpu_name("12th Gen Intel(R) Core(TM) i5-12400F"), "i5-12400F");
        assert_eq!(cpu_name("Intel(R) Core(TM) i7-8700K CPU @ 3.70GHz"), "i7-8700K");
        assert_eq!(cpu_name("AMD Ryzen 5 5600X 6-Core Processor"), "Ryzen 5 5600X");
        assert_eq!(cpu_name("Intel(R) Core(TM) Ultra 7 155H"), "Ultra 7 155H");
    }
    #[test]
    fn the_details() {
        let j = r#"{"cpu":59,"cpu_max":64,"cpu_w":42.4,"nucleos":[56,61,0,64],"cpu_nome":" i5-12400F ","gpu":50,"gpu_uso":12,"gpu_w":31.2,
            "gpu_limite":130,"gpu_fan":30,"gpu_clock":1215,"mem_clock":7001,"vram_usada":2150,"vram_total":8192,"gpu_nome":"RTX 3050","momento":5}"#;
        let t = read(j, 5).unwrap();
        assert_eq!(t.cores, vec![56.0, 61.0, 64.0]);
        let pairs = read(r#"{"cpu":56,"nucleos":[54,54,59,59,58,58],"momento":5}"#, 5).unwrap();
        assert_eq!(pairs.cores, vec![54.0, 59.0, 58.0]);
        assert_eq!((t.cpu_max, t.cpu_name.as_str(), t.gpu_name.as_str()), (Some(64.0), "i5-12400F", "RTX 3050"));
        assert_eq!((t.gpu_load, t.fan, t.gpu_limit), (Some(0.12), Some(0.3), Some(130.0)));
        assert_eq!(t.vram, Some((2150.0, 8192.0)));
        // An older Xiby that writes only the two temperatures still works.
        let t = read(r#"{"cpu": 58, "gpu": null, "momento": 5}"#, 5).unwrap();
        assert!(t.cores.is_empty() && t.vram.is_none());
    }
}
