//! The lights of the computer's parts, right on the hardware. The protocols are here; what each
//! part shows is in `smooth_core::lighting`. The memory's bus needs an administrator and lives in
//! the helper; the graphics card and Razer devices are set from here, by the shell.
pub mod ene;
#[cfg(all(windows, feature = "devices"))]
pub mod nvapi;
#[cfg(all(windows, feature = "devices"))]
pub mod razer;

#[cfg(all(windows, feature = "devices"))]
pub use gear::Gear;

#[cfg(all(windows, feature = "devices"))]
mod gear {
    use crate::nvapi::GpuLeds;
    use crate::razer::{Light, Razer};
    use smooth_core::lighting::{Device, Effect, Setting};

    /// The parts that can be reached without an administrator.
    #[derive(Default)]
    pub struct Gear {
        gpu: Option<GpuLeds>,
        keyboard: Option<Razer>,
        mouse: Option<Razer>,
    }

    impl Gear {
        pub fn find() -> Gear {
            let (keyboard, mouse) = match hidapi::HidApi::new() {
                Ok(api) => (Razer::find(&api, true), Razer::find(&api, false)),
                Err(_) => (None, None),
            };
            Gear { gpu: GpuLeds::open(), keyboard, mouse }
        }
        pub fn found(&self) -> Vec<Device> {
            [(Device::Gpu, self.gpu.is_some()), (Device::Keyboard, self.keyboard.is_some()), (Device::Mouse, self.mouse.is_some())].into_iter().filter(|p| p.1).map(|p| p.0).collect()
        }
        pub fn complete(&self) -> bool {
            self.gpu.is_some() && self.keyboard.is_some() && self.mouse.is_some()
        }
        /// `save` keeps it in the graphics card's chip too; Razer devices always keep it.
        pub fn apply(&self, s: &Setting, save: bool) -> Result<(), String> {
            match s.device {
                Device::Gpu => {
                    let g = self.gpu.as_ref().ok_or("not found")?;
                    g.chip.apply(&g.bus, s.effect.ene().ok_or("no such effect")?, s.colour, s.speed, save)
                }
                Device::Keyboard | Device::Mouse => {
                    let r = if s.device == Device::Keyboard { &self.keyboard } else { &self.mouse };
                    let r = r.as_ref().ok_or("not found")?;
                    let light = match s.effect {
                        Effect::Off => Light::Off,
                        Effect::Static => Light::Static,
                        Effect::Breathing => Light::Breathing,
                        Effect::Cycle => Light::Cycle,
                        Effect::Wave => Light::Wave,
                        Effect::Reactive => Light::Reactive,
                        Effect::Starlight => Light::Starlight,
                        _ => return Err("no such effect".into()),
                    };
                    // That mouse only has a green light.
                    let colour = if s.device.colour() { s.colour } else { [0, 255, 0] };
                    r.set_light(light, colour, s.speed)?;
                    if light != Light::Off {
                        r.set_brightness(s.brightness)?;
                    }
                    Ok(())
                }
                Device::Memory1 | Device::Memory2 => Err("set by the helper".into()),
            }
        }
        pub fn mouse(&self) -> Option<&Razer> {
            self.mouse.as_ref()
        }
        pub fn keyboard(&self) -> Option<&Razer> {
            self.keyboard.as_ref()
        }
    }
}
