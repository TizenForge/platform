use super::Size;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};
use tizenforge_graphics::{Error, Plane};

#[derive(Debug)]
struct Pair {
    size: Size,
    planes: Vec<Plane>,
    // Identity survives recycling. File descriptor numbers can be reused.
    id: Arc<()>,
}
#[derive(Default, Debug)]
pub(super) struct Pool(Mutex<Vec<Pair>>);

#[derive(Debug)]
pub(super) struct Lease {
    owner: Weak<Pool>,
    pair: Option<Pair>,
    retired: AtomicBool,
}

impl Pool {
    pub(super) fn copy(self: &Arc<Self>, size: Size) -> Result<Lease, Error> {
        let cached = self.0.lock().ok().and_then(|mut free| {
            let index = free.iter().position(|p| p.size == size)?;
            Some(free.swap_remove(index))
        });
        let mut pair = match cached {
            Some(pair) => pair,
            None => Pair {
                size,
                planes: (0..size.planes()).map(|i| Plane::new(size.native_pitch(i), size.rows(i))).collect::<Result<_, _>>()?,
                id: Arc::new(()),
            },
        };
        for (i, plane) in pair.planes.iter_mut().enumerate() {
            // SAFETY: capture has validated each plane of slot zero under ENGINE.
            // The free list only receives pairs after their last synchronized use.
            unsafe { plane.copy_jpeg(i as u32, size.plane_pitch(i))? };
        }
        Ok(Lease { owner: Arc::downgrade(self), pair: Some(pair), retired: AtomicBool::new(false) })
    }
}
impl Lease {
    pub(super) fn planes(&self) -> &[Plane] {
        &self.pair.as_ref().unwrap().planes
    }
    pub(super) fn id(&self) -> Weak<()> {
        Arc::downgrade(&self.pair.as_ref().unwrap().id)
    }
    pub(super) fn retire(&self) {
        self.retired.store(true, Ordering::Relaxed)
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        if self.retired.load(Ordering::Relaxed) {
            return;
        }
        let Some(pool) = self.owner.upgrade() else { return };
        if let Ok(mut free) = pool.0.lock() {
            let pair = self.pair.take().unwrap();
            // Keep at most one spare per size and two sizes per loader.
            if free.iter().any(|p| p.size == pair.size) {
                return;
            }
            if free.len() == 2 {
                free.remove(0);
            }
            free.push(pair);
        }
    }
}
