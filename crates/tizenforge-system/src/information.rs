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
    /// The panel of the TV. A key that the TV does not have gives `None` or `false`.
    pub fn panel() -> Result<Panel> {
        sys::LIBRARY.open()?;
        let positive = |key: &str| Information::get::<i32>(key).ok().and_then(|value| u32::try_from(value).ok()).filter(|&value| value > 0);
        let flag = |key: &str| Information::get::<bool>(key).unwrap_or(false);
        let size =
            positive("com.samsung/featureconf/panel_resolution_width").zip(positive("com.samsung/featureconf/panel_resolution_height"));
        let mut nits = 0;
        // SAFETY: the library is open, and `nits` lives for the call.
        let read = unsafe { sys::system_info_get_value_int(PEAK_LUMINANCE, &mut nits) }.map(|code| code.value);
        Ok(Panel {
            size,
            hdr: flag("com.samsung/featureconf/hdr_support"),
            hdr10_plus: flag("com.samsung/featureconf/product.hdr10plus_support") || flag("com.samsung/featureconf/hdr_plus_support"),
            peak_luminance: matches!(read, Ok(0)).then_some(nits).and_then(|nits| u32::try_from(nits).ok()).filter(|&nits| nits > 0),
        })
    }
}
