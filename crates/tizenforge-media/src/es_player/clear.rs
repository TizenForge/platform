//! The clear packets of a protected stream.

use super::gst::Buffer;
use super::types::SecurePacket;
use crate::{ErrorKind, Result, message};
use std::ptr::null_mut;
use tizenforge_sys::dummydrm::{self, dummydrm_client};

/// Copies clear packets into the TrustZone, because the secure decoders take only handles.
///
/// Use it directly before the decoder and not for a queue. The TrustZone of the S90C has about 25 MB for such packets, and
/// when they are full, its programs fail until the TV restarts.
pub(super) struct ClearPackets(*mut dummydrm_client);

// SAFETY: the library locks the client in each call.
unsafe impl Send for ClearPackets {}

impl ClearPackets {
    /// The connection starts with the first clear packet.
    pub fn new() -> ClearPackets {
        ClearPackets(null_mut())
    }

    /// Gives a packet a handle if it has none.
    pub fn protect(&mut self, packet: &Buffer) -> Result<()> {
        if packet.is_secure()? {
            return Ok(());
        }
        let secure = packet.read(|data| self.copy(data))??;
        packet.attach_secure(secure.handle, secure.size)?;
        // The decoder frees the handle.
        std::mem::forget(secure);
        Ok(())
    }

    fn copy(&mut self, data: &[u8]) -> Result<SecurePacket> {
        if self.0.is_null() {
            // SAFETY: the function has no conditions.
            self.0 = unsafe { dummydrm::dummydrm_client_create() }?.value;
        }
        let size = i32::try_from(data.len()).map_err(|_| message(ErrorKind::InvalidParameter, "the packet is too large"))?;
        let mut handle = 0;
        // SAFETY: the function refuses a missing client, and the data and the handle are valid during the call.
        match unsafe { dummydrm::dummydrm_client_decrypt(self.0, data.as_ptr().cast(), size, &mut handle) }?.value {
            0 => Ok(SecurePacket::from_raw(handle, data.len() as u32)),
            code => Err(message(ErrorKind::InvalidOperation, format!("the TrustZone refuses a clear packet: {code}"))),
        }
    }
}

impl Drop for ClearPackets {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self` owns the client.
            let _ = unsafe { dummydrm::dummydrm_client_destroy(&mut self.0) };
        }
    }
}
