use super::{Error, Plane};
use std::sync::Arc;

/// Rectangle in R8 samples. Horizontal coordinates are bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}
impl Rect {
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self { x, y, width, height }
    }
    fn check(self, pitch: u32, rows: u32) -> Result<(), Error> {
        if self.width == 0
            || self.height == 0
            || self.width > pitch
            || self.height > rows
            || self.x > pitch - self.width
            || self.y > rows - self.height
        {
            return Err(Error::InvalidLayout);
        }
        Ok(())
    }
    fn operation(self, to: Self) -> Result<u32, Error> {
        if (self.width, self.height) == (to.width, to.height) {
            return Ok(1);
        }
        for (src, dst) in [(self.width, to.width), (self.height, to.height)] {
            if src < 16 || dst < 16 || src > 16 * dst || dst > 16 * src {
                return Err(Error::InvalidLayout);
            }
        }
        Ok(2)
    }
}
impl Plane {
    /// Fill a region with a constant byte. Wait for external users first.
    pub fn fill(&mut self, region: Rect, value: u8) -> Result<(), Error> {
        region.check(self.pitch, self.rows)?;
        let mut req = [0; 32];
        req[2] = 3; // R8
        req[4] = 1;
        req[10..=16].copy_from_slice(&[
            self.handle,
            self.pitch,
            region.x,
            region.y,
            region.width,
            region.height,
            u32::from_ne_bytes([value; 4]),
        ]);
        self.submit(req, "SDP GA fill")
    }

    /// Copy a rectangle from a sibling, scaling when the sizes differ.
    /// Wait for external writes to the source and all external destination
    /// users first. Scaling treats every byte as an independent sample, so
    /// it is unsuitable for interleaved chroma or packed color.
    ///
    /// This example crops and scales a region of one plane into a sibling plane:
    ///
    /// ```no_run
    /// use tizenforge_graphics::{Plane, Rect};
    ///
    /// let mut source = Plane::new(1280, 720)?;
    /// let mut target = source.sibling(768, 512)?;
    /// source.fill(Rect::new(0, 0, 1280, 720), 64)?;
    /// target.fill(Rect::new(0, 0, 768, 512), 0)?;
    /// target.blit(&source, Rect::new(480, 264, 320, 192), Rect::new(64, 64, 640, 384))?;
    /// # Ok::<(), tizenforge_graphics::Error>(())
    /// ```
    pub fn blit(&mut self, source: &Plane, from: Rect, to: Rect) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.allocation.device, &source.allocation.device) || source.handle == self.handle {
            return Err(Error::InvalidLayout);
        }
        from.check(source.pitch, source.rows)?;
        to.check(self.pitch, self.rows)?;
        let mut req = [0; 32];
        req[0] = from.operation(to)?;
        req[2] = 3;
        req[6..12].copy_from_slice(&[source.handle, source.pitch, from.x, from.y, from.width, from.height]);
        req[14..18].copy_from_slice(&[self.handle, self.pitch, to.x, to.y]);
        if req[0] == 2 {
            req[18] = to.width;
            req[19] = to.height;
            req[21] = 1;
        }
        self.submit(req, if req[0] == 2 { "SDP GA scale" } else { "SDP GA copy" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_rectangles() {
        assert!(Rect::new(1, 1, 63, 31).check(64, 32).is_ok());
        for rect in [
            Rect::new(0, 0, 0, 1),
            Rect::new(0, 0, 1, 0),
            Rect::new(1, 0, 64, 1),
            Rect::new(0, 1, 1, 32),
            Rect::new(u32::MAX, 0, 2, 1),
            Rect::new(0, 0, 1, u32::MAX),
        ] {
            assert!(rect.check(64, 32).is_err());
        }
    }
    #[test]
    fn scale_limits() {
        let r = Rect::new(0, 0, 256, 256);
        assert_eq!(r.operation(Rect::new(16, 24, 256, 256)).unwrap(), 1);
        let small = Rect::new(0, 0, 16, 16);
        assert_eq!(r.operation(small).unwrap(), 2);
        assert_eq!(small.operation(r).unwrap(), 2);
        assert!(small.operation(Rect::new(0, 0, 257, 256)).is_err());
        assert!(r.operation(Rect::new(0, 0, 256, 15)).is_err());
    }
}
