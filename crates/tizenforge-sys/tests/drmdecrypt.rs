//! `drm_cipher_data` against `libdrmdecrypt.so.0` of the TV.
#![cfg(all(feature = "drmdecrypt", target_pointer_width = "32"))]

use tizenforge_sys::drmdecrypt::{drm_cipher_data, get_size_of_msd_cipher_param_s};

#[test]
fn a_cipher_structure_has_the_pattern_at_its_end() {
    assert_eq!(std::mem::offset_of!(drm_cipher_data, use_pattern), 56);
    assert_eq!(size_of::<drm_cipher_data>(), 68);
}

#[test]
#[ignore = "needs the TV firmware"]
fn firmware_has_the_size_of_the_cipher_structure() {
    // SAFETY: the function has no arguments and gives a constant.
    let size = unsafe { get_size_of_msd_cipher_param_s() }.ok().map(|size| size.value as usize);
    let old = ["3.0", "4.0", "5.0", "5.5"].contains(&std::env::var("TIZEN_VERSION").unwrap().as_str());
    assert_eq!(size, (!old).then_some(size_of::<drm_cipher_data>()));
}
