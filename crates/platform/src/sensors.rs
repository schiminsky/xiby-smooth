//! The graphics card, through the NVIDIA driver's own library: no administrator needed. The
//! processor's temperatures need one; a helper of ours reads those (see `smooth-hardware`).
use crate::util::reg_text;
use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};
use smooth_core::sensors::Temps;
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;

/// Opened the first time it is needed; nothing at all without an NVIDIA card.
#[derive(Default)]
pub struct Gpu {
    nvml: Option<nvml_wrapper::Nvml>,
    tried: bool,
}

impl Gpu {
    pub fn read(&mut self) -> Option<Temps> {
        if !std::mem::replace(&mut self.tried, true) {
            self.nvml = nvml_wrapper::Nvml::init().ok();
        }
        let d = self.nvml.as_ref()?.device_by_index(0).ok()?;
        let memory = d.memory_info().ok();
        let name = d.name().ok().unwrap_or_default();
        Some(Temps {
            gpu: d.temperature(TemperatureSensor::Gpu).ok().map(|t| t as f32),
            gpu_load: d.utilization_rates().ok().map(|u| u.gpu as f32 / 100.0),
            gpu_watts: d.power_usage().ok().map(|mw| mw as f32 / 1000.0),
            gpu_limit: d.enforced_power_limit().ok().map(|mw| mw as f32 / 1000.0).filter(|w| *w > 0.0),
            fan: d.fan_speed(0).ok().map(|f| f as f32 / 100.0),
            gpu_clock: d.clock_info(Clock::Graphics).ok().map(|c| c as f32),
            memory_clock: d.clock_info(Clock::Memory).ok().map(|c| c as f32),
            vram: memory.map(|m| ((m.used >> 20) as f32, (m.total >> 20) as f32)).filter(|v| v.1 > 0.0),
            gpu_name: name.replace("NVIDIA ", "").replace("GeForce ", "").trim().to_string(),
            ..Default::default()
        })
    }
}

/// The processor's name as Windows keeps it, shortened.
pub fn cpu_name() -> String {
    reg_text(HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString").map_or(String::new(), |n| smooth_core::sensors::cpu_name(&n))
}
