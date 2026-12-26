use crate::Result;
use tizenforge_app::Value;
use tizenforge_app::support::Getters;
use tizenforge_sys::capi_system_info as sys;

/// The properties of the TV, as `Tizen.System.Information`. It does not have the runtime features of C#.
pub struct Information;

impl Information {
    /// Gives a platform value, or the custom value of the TV if the platform does not know `key`.
    /// A `key` is for example `http://tizen.org/system/model_name`. A wrong type gives an error.
    pub fn get<T: Value>(key: &str) -> Result<T> {
        let platform = Getters {
            boolean: sys::system_info_get_platform_bool,
            integer: sys::system_info_get_platform_int,
            double: sys::system_info_get_platform_double,
            string: sys::system_info_get_platform_string,
        };
        let custom = Getters {
            boolean: sys::system_info_get_custom_bool,
            integer: sys::system_info_get_custom_int,
            double: sys::system_info_get_custom_double,
            string: sys::system_info_get_custom_string,
        };
        T::read(&platform, key).or_else(|_| T::read(&custom, key))
    }
}

// SystemInfoKeyFwLuminance of the Samsung system information.
const PEAK_LUMINANCE: sys::system_info_key_e = sys::system_info_key_e(872);
// The plugin of Tizen 5.0 has no keys with the name featureconf. Its table maps these numbers to
// system_info_get_panel_resolution_w, system_info_get_panel_resolution_h and system_info_hdr_support.
const PANEL_WIDTH: sys::system_info_key_e = sys::system_info_key_e(202);
const PANEL_HEIGHT: sys::system_info_key_e = sys::system_info_key_e(203);
const HDR_SUPPORT: sys::system_info_key_e = sys::system_info_key_e(593);

/// The size when a TV panel can have it. Another TV version can use a number for another key.
fn plausible_size(width: i32, height: i32) -> Option<(u32, u32)> {
    let size = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
    ((1280..=7680).contains(&size.0) && (720..=4320).contains(&size.1) && size.0 > size.1).then_some(size)
}

/// Gives the value, or logs the missing key.
fn known<T>(name: &str, value: Option<T>) -> Option<T> {
    if value.is_none() {
        log::warn!("panel: the TV does not give the {name}");
    }
    value
}

/// The panel of the TV, from the Samsung keys of the system information.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Panel {
    /// The native resolution in pixels, or `None` when the TV does not give it.
    pub size: Option<(u32, u32)>,
    pub hdr: bool,
    pub hdr10_plus: bool,
    /// The peak luminance in nits, or `None` when the TV does not give it.
    pub peak_luminance: Option<u32>,
}

impl Information {
    /// The panel of the TV. A key that the TV does not have gives `None` or `false`, and the log names it.
    pub fn panel() -> Result<Panel> {
        sys::LIBRARY.open()?;
        let positive = |key: &str| Information::get::<i32>(key).ok().and_then(|value| u32::try_from(value).ok()).filter(|&value| value > 0);
        let flag = |key: &str| Information::get::<bool>(key).ok();
        let number = |key| {
            let mut value = 0;
            // SAFETY: the library is open, and `value` lives for the call.
            matches!(unsafe { sys::system_info_get_value_int(key, &mut value) }.map(|code| code.value), Ok(0)).then_some(value)
        };
        let hdr_number = || {
            let mut value = false;
            // SAFETY: the library is open, and `value` lives for the call.
            matches!(unsafe { sys::system_info_get_value_bool(HDR_SUPPORT, &mut value) }.map(|code| code.value), Ok(0)).then_some(value)
        };
        let numbered_size = || plausible_size(number(PANEL_WIDTH)?, number(PANEL_HEIGHT)?);
        let size = positive("com.samsung/featureconf/panel_resolution_width")
            .zip(positive("com.samsung/featureconf/panel_resolution_height"))
            .or_else(numbered_size);
        // The number has this meaning only in a table that also has the size.
        let hdr = flag("com.samsung/featureconf/hdr_support").or_else(|| numbered_size().and_then(|_| hdr_number()));
        let hdr10_plus = [flag("com.samsung/featureconf/product.hdr10plus_support"), flag("com.samsung/featureconf/hdr_plus_support")];
        let peak_luminance = number(PEAK_LUMINANCE).and_then(|nits| u32::try_from(nits).ok()).filter(|&nits| nits > 0);
        Ok(Panel {
            size: known("panel size", size),
            hdr: known("HDR support", hdr).unwrap_or(false),
            hdr10_plus: known("HDR10+ support", hdr10_plus.into_iter().flatten().reduce(|a, b| a || b)).unwrap_or(false),
            peak_luminance: known("peak luminance", peak_luminance),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_size_must_be_plausible() {
        for size in [(1366, 768), (1920, 1080), (3840, 2160), (7680, 4320), (3440, 1440)] {
            assert_eq!(plausible_size(size.0, size.1), Some((size.0 as u32, size.1 as u32)));
        }
        for (width, height) in [(0, 0), (-1, -1), (1, 1), (60, 60), (3840, 0), (2160, 3840), (100_000, 50_000)] {
            assert_eq!(plausible_size(width, height), None, "{width}x{height}");
        }
    }

    /// `tests/firmware/run` runs this with the files of a TV.
    #[test]
    #[ignore = "needs the TV firmware"]
    fn firmware_gives_the_panel() {
        let panel = Information::panel().unwrap();
        // The later versions have the keys with the name featureconf. The service that reads them does not run in qemu.
        if ["4.0", "5.0"].contains(&std::env::var("TIZEN_VERSION").unwrap().as_str()) {
            assert_eq!(panel, Panel { size: Some((3840, 2160)), hdr: true, hdr10_plus: false, peak_luminance: None });
        }
    }
}
