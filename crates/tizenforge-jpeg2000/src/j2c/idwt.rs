use alloc::vec;
use alloc::vec::Vec;

use super::build::{Decomposition, SubBand};
use super::codestream::WaveletTransform;
use super::decode::{DecompositionStorage, TileDecodeContext};
use super::rect::IntRect;
use crate::cancel::Cancel;
use crate::error::Result;
use crate::j2c::Header;
use crate::math::{self, Level, SIMD_WIDTH, Simd, dispatch, f32x8};
use std::sync::{Mutex, PoisonError};

const NEG_ALPHA: f32 = 1.586_134_3;
const NEG_BETA: f32 = 0.052_980_117;
const NEG_GAMMA: f32 = -0.882_911_1;
const NEG_DELTA: f32 = -0.443_506_87;
const KAPPA: f32 = 1.230_174_1;
const INV_KAPPA: f32 = 1.0 / KAPPA;

pub(crate) struct IDWTOutput {
    pub(crate) coefficients: Vec<f32>,
    pub(crate) rect: IntRect,
}

impl Default for IDWTOutput {
    fn default() -> Self {
        Self {
            coefficients: vec![],
            rect: IntRect::from_ltrb(0, 0, u32::MAX, u32::MAX),
        }
    }
}

struct IDWTTempOutput {
    rect: IntRect,
}

pub(crate) fn apply(
    storage: &DecompositionStorage<'_>,
    tile_ctx: &mut TileDecodeContext,
    component_idx: usize,
    header: &Header,
    transform: WaveletTransform,
    cancel: Cancel<'_>,
) -> Result<()> {
    let tile_decompositions = &storage.tile_decompositions[component_idx];

    let mut decompositions = &storage.decompositions[tile_decompositions.decompositions.clone()];
    decompositions = &decompositions[..decompositions
        .len()
        .saturating_sub(header.skipped_resolution_levels as usize)];
    let ll_sub_band = &storage.sub_bands[tile_decompositions.first_ll_sub_band];

    let (scratch_buf, output) = (&mut tile_ctx.idwt_scratch_buffer, &mut tile_ctx.idwt_output);

    let estimate_buffer_size = |decomposition: &Decomposition| {
        let total_width = decomposition.rect.width() as usize;
        let total_height = decomposition.rect.height() as usize;

        let min = total_width * total_height;
        // Sub-bands can be offset by one sample.
        let max = (total_width + 1) * (total_height + 1);

        (min, max)
    };

    if decompositions.is_empty() {
        output.coefficients.clear();
        output
            .coefficients
            .extend_from_slice(&storage.coefficients[ll_sub_band.coefficients.clone()]);

        output.rect = ll_sub_band.rect;

        return Ok(());
    }

    let (s_min, s_max) = estimate_buffer_size(decompositions.last().unwrap());
    if output.coefficients.len() < s_min {
        output
            .coefficients
            .reserve_exact(s_max - output.coefficients.len());
    }

    if decompositions.len() > 1 {
        // The scratch buffer never holds more than the second-to-last decomposition.
        let (s_min, s_max) = estimate_buffer_size(&decompositions[decompositions.len() - 2]);

        if scratch_buf.len() < s_min {
            scratch_buf.reserve_exact(s_max - scratch_buf.len());
        }
    }

    // Start with the buffer that makes the last decomposition land in `coefficients`.
    let mut use_scratch = decompositions.len().is_multiple_of(2);

    let mut temp_output = filter_2d(
        IDWTInput::from_sub_band(ll_sub_band, storage),
        if use_scratch {
            scratch_buf
        } else {
            &mut output.coefficients
        },
        &decompositions[0],
        transform,
        storage,
        cancel,
    )?;

    for decomposition in decompositions.iter().skip(1) {
        use_scratch = !use_scratch;

        temp_output = if use_scratch {
            filter_2d(
                IDWTInput::from_output(&output.coefficients),
                scratch_buf,
                decomposition,
                transform,
                storage,
                cancel,
            )?
        } else {
            filter_2d(
                IDWTInput::from_output(scratch_buf),
                &mut output.coefficients,
                decomposition,
                transform,
                storage,
                cancel,
            )?
        };
    }

    output.rect = temp_output.rect;

    Ok(())
}

struct IDWTInput<'a> {
    coefficients: &'a [f32],
}

impl<'a> IDWTInput<'a> {
    fn from_sub_band(sub_band: &'a SubBand, storage: &'a DecompositionStorage<'_>) -> Self {
        IDWTInput {
            coefficients: &storage.coefficients[sub_band.coefficients.clone()],
        }
    }

    fn from_output(coefficients: &'a [f32]) -> Self {
        IDWTInput { coefficients }
    }
}

fn filter_2d(
    input: IDWTInput<'_>,
    coefficients: &mut Vec<f32>,
    decomposition: &Decomposition,
    transform: WaveletTransform,
    storage: &DecompositionStorage<'_>,
    cancel: Cancel<'_>,
) -> Result<IDWTTempOutput> {
    let width = decomposition.rect.width() as usize;
    let height = decomposition.rect.height() as usize;

    assert!(coefficients.capacity() >= width * height);

    // No clearing needed: interleaving overwrites every sample.
    cancel.resize(coefficients, width * height)?;

    if width != 0 && height != 0 {
        let [hl, lh, hh] = decomposition
            .sub_bands
            .map(|idx| &storage.coefficients[storage.sub_bands[idx].coefficients.clone()]);
        let bands = Bands {
            ll: input.coefficients,
            hl,
            lh,
            hh,
            rect: decomposition.rect,
            transform,
        };
        filter_bands(&bands, coefficients, cancel)?;
    }

    Ok(IDWTTempOutput {
        rect: decomposition.rect,
    })
}

/// Number of rows of a band that the lifting steps read on each side of it.
const MARGIN: usize = 4;

/// The sub-bands of a decomposition.
struct Bands<'a> {
    ll: &'a [f32],
    hl: &'a [f32],
    lh: &'a [f32],
    hh: &'a [f32],
    rect: IntRect,
    transform: WaveletTransform,
}

/// Filter bands of rows on one thread for each processor core. A band computes some rows around it again, so it
/// does not need the results of the other bands.
fn filter_bands(bands: &Bands<'_>, coefficients: &mut [f32], cancel: Cancel<'_>) -> Result<()> {
    const MIN_SAMPLES_PER_BAND: usize = 1 << 14;

    let width = bands.rect.width() as usize;
    let height = bands.rect.height() as usize;
    let threads = match width * height / MIN_SAMPLES_PER_BAND {
        0 | 1 => 1,
        limit => std::thread::available_parallelism().map_or(1, |n| n.get()).min(limit),
    };
    // The cores of a busy system do not finish at the same time, so there are more bands than threads.
    let rows = if threads == 1 { height } else { height.div_ceil(threads * 3).max(8 * MARGIN) };

    let jobs = Mutex::new((coefficients.chunks_mut(rows * width).enumerate(), Ok(())));
    let work = || {
        loop {
            let mut guard = jobs.lock().unwrap_or_else(PoisonError::into_inner);
            let Some((idx, output)) = guard.1.is_ok().then(|| guard.0.next()).flatten() else {
                return;
            };
            drop(guard);

            let filtered = cancel.check().map_err(Into::into).and_then(
                |()| dispatch!(Level::new(), simd => filter_band(simd, bands, idx * rows, output)),
            );
            if let Err(error) = filtered {
                jobs.lock().unwrap_or_else(PoisonError::into_inner).1 = Err(error);
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..threads {
            // This thread does the work alone when the system has no room for a thread.
            let _ = std::thread::Builder::new().name("jpeg2000".into()).spawn_scoped(scope, work);
        }
        work();
    });

    jobs.into_inner().unwrap_or_else(PoisonError::into_inner).1
}

/// Filter the rows that start at `first` in one sweep. Each lifting step follows one row behind the step before
/// it, so the rows stay in the cache.
#[inline(always)]
fn filter_band<S: Simd>(simd: S, bands: &Bands<'_>, first: usize, output: &mut [f32]) -> Result<()> {
    let IntRect { x0: u0, x1: u1, y0: v0, .. } = bands.rect;
    let width = bands.rect.width() as usize;
    let height = bands.rect.height() as usize;
    let last = first + output.len() / width;
    let num_steps = match bands.transform {
        _ if height == 1 => 0,
        WaveletTransform::Reversible53 => 2,
        WaveletTransform::Irreversible97 => MARGIN,
    };

    let num_low = (u1.div_ceil(2) - u0.div_ceil(2)) as usize;
    let num_high = (u1 / 2 - u0 / 2) as usize;
    let mut filter =
        HorizontalFilter::new(bands.transform, u0.is_multiple_of(2), num_low, num_high);
    let low_first = v0.is_multiple_of(2);

    let start = first.saturating_sub(num_steps);
    // The steps read at most five rows before the newest row.
    let mut window: [Vec<f32>; 8] = core::array::from_fn(|_| vec![0.0; width]);

    for newest in start..last + num_steps {
        if newest < height {
            let row = &mut window[newest % 8];
            let is_low = newest.is_multiple_of(2) == low_first;
            let (low_band, high_band) = if is_low { (bands.ll, bands.hl) } else { (bands.lh, bands.hh) };
            filter.filter_row(simd, low_band, high_band, newest / 2, row)?;

            match bands.transform {
                _ if height == 1 => {
                    if !is_low {
                        scale(simd, row, 0.5);
                    }
                }
                WaveletTransform::Reversible53 => {}
                WaveletTransform::Irreversible97 => {
                    scale(simd, row, if is_low { KAPPA } else { INV_KAPPA });
                }
            }
        }

        for step in 1..=num_steps {
            // The first row of a band in the middle has no row above it, and no result depends on it.
            let Some(row) = newest.checked_sub(step).filter(|&row| row > start || row == 0) else {
                break;
            };
            let is_low = row.is_multiple_of(2) == low_first;
            if row >= height || is_low == step.is_multiple_of(2) {
                continue;
            }
            let above = if row == 0 { 1 } else { row - 1 };
            let below = if row == height - 1 { height - 2 } else { row + 1 };

            let mut current = core::mem::take(&mut window[row % 8]);
            lift_row(
                simd,
                bands.transform,
                step,
                &mut current,
                &window[above % 8],
                &window[below % 8],
            );
            window[row % 8] = current;
        }

        if let Some(row) = newest.checked_sub(num_steps).filter(|row| (first..last).contains(row)) {
            output[(row - first) * width..][..width].copy_from_slice(&window[row % 8]);
        }
    }

    Ok(())
}

#[inline(always)]
fn lift_row<S: Simd>(
    simd: S,
    transform: WaveletTransform,
    step: usize,
    row: &mut [f32],
    above: &[f32],
    below: &[f32],
) {
    match transform {
        WaveletTransform::Reversible53 if step == 1 => lift_samples(
            simd,
            row,
            above,
            below,
            #[inline(always)]
            |s, left, right| s - ((left + right + 2.0) * 0.25).floor(),
            #[inline(always)]
            |s, left, right| s - math::floor_f32(math::mul_add(left + right, 0.25, 0.5)),
        ),
        WaveletTransform::Reversible53 => lift_samples(
            simd,
            row,
            above,
            below,
            #[inline(always)]
            |s, left, right| s + ((left + right) * 0.5).floor(),
            #[inline(always)]
            |s, left, right| s + math::floor_f32((left + right) * 0.5),
        ),
        WaveletTransform::Irreversible97 => {
            let factor = [NEG_DELTA, NEG_GAMMA, NEG_BETA, NEG_ALPHA][step - 1];
            let factor_simd = f32x8::splat(simd, factor);
            lift_samples(
                simd,
                row,
                above,
                below,
                #[inline(always)]
                |s, left, right| (left + right).mul_add(factor_simd, s),
                #[inline(always)]
                |s, left, right| math::mul_add(left + right, factor, s),
            );
        }
    }
}

struct HorizontalFilter {
    transform: WaveletTransform,
    low_first: bool,
    num_low: usize,
    num_high: usize,
    low: Vec<f32>,
    high: Vec<f32>,
}

impl HorizontalFilter {
    fn new(transform: WaveletTransform, low_first: bool, num_low: usize, num_high: usize) -> Self {
        Self {
            transform,
            low_first,
            num_low,
            num_high,
            low: vec![0.0; num_low + 2],
            high: vec![0.0; num_high + 2],
        }
    }

    /// Filter row `v` of the two bands into `row`.
    #[inline(always)]
    fn filter_row<S: Simd>(
        &mut self,
        simd: S,
        low_band: &[f32],
        high_band: &[f32],
        v: usize,
        row: &mut [f32],
    ) -> Result<()> {
        self.low[1..=self.num_low].copy_from_slice(&low_band[v * self.num_low..][..self.num_low]);
        self.high[1..=self.num_high]
            .copy_from_slice(&high_band[v * self.num_high..][..self.num_high]);

        filter_1d(simd, self.transform, self)?;

        let low = &self.low[1..=self.num_low];
        let high = &self.high[1..=self.num_high];

        if self.low_first {
            interleave_row(simd, low, high, row);
        } else {
            interleave_row(simd, high, low, row);
        }

        Ok(())
    }
}

impl<S: Simd> Lifting<S> for HorizontalFilter {
    #[inline(always)]
    fn num_samples(&self) -> usize {
        self.num_low + self.num_high
    }

    #[inline(always)]
    fn scale_low(&mut self, simd: S, factor: f32) -> Result<()> {
        scale(simd, &mut self.low[1..=self.num_low], factor);

        Ok(())
    }

    #[inline(always)]
    fn scale_high(&mut self, simd: S, factor: f32) -> Result<()> {
        scale(simd, &mut self.high[1..=self.num_high], factor);

        Ok(())
    }

    #[inline(always)]
    fn lift_low(
        &mut self,
        simd: S,
        f_simd: impl Fn(f32x8<S>, f32x8<S>, f32x8<S>) -> f32x8<S>,
        f_scalar: impl Fn(f32, f32, f32) -> f32,
    ) -> Result<()> {
        let offset = usize::from(self.low_first);
        lift_band(
            simd,
            &mut self.low,
            &mut self.high,
            offset,
            f_simd,
            f_scalar,
        );

        Ok(())
    }

    #[inline(always)]
    fn lift_high(
        &mut self,
        simd: S,
        f_simd: impl Fn(f32x8<S>, f32x8<S>, f32x8<S>) -> f32x8<S>,
        f_scalar: impl Fn(f32, f32, f32) -> f32,
    ) -> Result<()> {
        let offset = usize::from(!self.low_first);
        lift_band(
            simd,
            &mut self.high,
            &mut self.low,
            offset,
            f_simd,
            f_scalar,
        );

        Ok(())
    }
}

// Both bands have one sample of padding on each side.
#[inline(always)]
fn lift_band<S: Simd>(
    simd: S,
    target: &mut [f32],
    source: &mut [f32],
    offset: usize,
    f_simd: impl Fn(f32x8<S>, f32x8<S>, f32x8<S>) -> f32x8<S>,
    f_scalar: impl Fn(f32, f32, f32) -> f32,
) {
    let last = source.len() - 1;
    source[0] = source[1];
    source[last] = source[last - 1];

    let len = target.len() - 2;
    let target = &mut target[1..][..len];
    let left = &source[1 - offset..][..len];
    let right = &source[2 - offset..][..len];

    lift_samples(simd, target, left, right, f_simd, f_scalar);
}

#[inline(always)]
fn interleave_row<S: Simd>(simd: S, first: &[f32], second: &[f32], output: &mut [f32]) {
    let num_pairs = first.len().min(second.len());
    let (first_chunks, first_rest) = first[..num_pairs].as_chunks::<SIMD_WIDTH>();
    let (second_chunks, second_rest) = second[..num_pairs].as_chunks::<SIMD_WIDTH>();
    let (output_chunks, output_rest) =
        output[..num_pairs * 2].as_chunks_mut::<{ 2 * SIMD_WIDTH }>();

    for ((f, s), out) in first_chunks.iter().zip(second_chunks).zip(output_chunks) {
        let f = f32x8::from_slice(simd, f);
        let s = f32x8::from_slice(simd, s);
        let (low, high) = out.split_at_mut(SIMD_WIDTH);
        f.zip_low(s).store(low);
        f.zip_high(s).store(high);
    }

    let (output_pairs, _) = output_rest.as_chunks_mut::<2>();
    for ((f, s), out) in first_rest.iter().zip(second_rest).zip(output_pairs) {
        *out = [*f, *s];
    }

    if first.len() > num_pairs {
        output[num_pairs * 2] = first[num_pairs];
    }
}

trait Lifting<S: Simd> {
    fn num_samples(&self) -> usize;

    fn scale_low(&mut self, simd: S, factor: f32) -> Result<()>;

    fn scale_high(&mut self, simd: S, factor: f32) -> Result<()>;

    fn lift_low(
        &mut self,
        simd: S,
        f_simd: impl Fn(f32x8<S>, f32x8<S>, f32x8<S>) -> f32x8<S>,
        f_scalar: impl Fn(f32, f32, f32) -> f32,
    ) -> Result<()>;

    fn lift_high(
        &mut self,
        simd: S,
        f_simd: impl Fn(f32x8<S>, f32x8<S>, f32x8<S>) -> f32x8<S>,
        f_scalar: impl Fn(f32, f32, f32) -> f32,
    ) -> Result<()>;
}

#[inline(always)]
fn filter_1d<S: Simd>(
    simd: S,
    transform: WaveletTransform,
    signal: &mut impl Lifting<S>,
) -> Result<()> {
    if signal.num_samples() == 1 {
        return signal.scale_high(simd, 0.5);
    }

    match transform {
        WaveletTransform::Reversible53 => filter_53r(simd, signal),
        WaveletTransform::Irreversible97 => filter_97i(simd, signal),
    }
}

#[inline(always)]
fn filter_53r<S: Simd>(simd: S, signal: &mut impl Lifting<S>) -> Result<()> {
    signal.lift_low(
        simd,
        #[inline(always)]
        |s, left, right| s - ((left + right + 2.0) * 0.25).floor(),
        #[inline(always)]
        |s, left, right| s - math::floor_f32(math::mul_add(left + right, 0.25, 0.5)),
    )?;

    signal.lift_high(
        simd,
        #[inline(always)]
        |s, left, right| s + ((left + right) * 0.5).floor(),
        #[inline(always)]
        |s, left, right| s + math::floor_f32((left + right) * 0.5),
    )?;

    Ok(())
}

#[inline(always)]
fn filter_97i<S: Simd>(simd: S, signal: &mut impl Lifting<S>) -> Result<()> {
    let neg_alpha = f32x8::splat(simd, NEG_ALPHA);
    let neg_beta = f32x8::splat(simd, NEG_BETA);
    let neg_gamma = f32x8::splat(simd, NEG_GAMMA);
    let neg_delta = f32x8::splat(simd, NEG_DELTA);

    signal.scale_low(simd, KAPPA)?;
    signal.scale_high(simd, INV_KAPPA)?;

    signal.lift_low(
        simd,
        #[inline(always)]
        |s, left, right| (left + right).mul_add(neg_delta, s),
        #[inline(always)]
        |s, left, right| math::mul_add(left + right, NEG_DELTA, s),
    )?;

    signal.lift_high(
        simd,
        #[inline(always)]
        |s, left, right| (left + right).mul_add(neg_gamma, s),
        #[inline(always)]
        |s, left, right| math::mul_add(left + right, NEG_GAMMA, s),
    )?;

    signal.lift_low(
        simd,
        #[inline(always)]
        |s, left, right| (left + right).mul_add(neg_beta, s),
        #[inline(always)]
        |s, left, right| math::mul_add(left + right, NEG_BETA, s),
    )?;

    signal.lift_high(
        simd,
        #[inline(always)]
        |s, left, right| (left + right).mul_add(neg_alpha, s),
        #[inline(always)]
        |s, left, right| math::mul_add(left + right, NEG_ALPHA, s),
    )?;

    Ok(())
}

#[inline(always)]
fn lift_samples<S: Simd>(
    simd: S,
    target: &mut [f32],
    left: &[f32],
    right: &[f32],
    f_simd: impl Fn(f32x8<S>, f32x8<S>, f32x8<S>) -> f32x8<S>,
    f_scalar: impl Fn(f32, f32, f32) -> f32,
) {
    let (target_chunks, target_rest) = target.as_chunks_mut::<SIMD_WIDTH>();
    let (left_chunks, left_rest) = left.as_chunks::<SIMD_WIDTH>();
    let (right_chunks, right_rest) = right.as_chunks::<SIMD_WIDTH>();

    for ((t, l), r) in target_chunks.iter_mut().zip(left_chunks).zip(right_chunks) {
        let s = f32x8::from_slice(simd, t);
        let l = f32x8::from_slice(simd, l);
        let r = f32x8::from_slice(simd, r);
        f_simd(s, l, r).store(t);
    }

    for ((t, l), r) in target_rest.iter_mut().zip(left_rest).zip(right_rest) {
        *t = f_scalar(*t, *l, *r);
    }
}

#[inline(always)]
fn scale<S: Simd>(simd: S, samples: &mut [f32], factor: f32) {
    let factor_simd = f32x8::splat(simd, factor);
    let (chunks, rest) = samples.as_chunks_mut::<SIMD_WIDTH>();

    for chunk in chunks {
        (f32x8::from_slice(simd, chunk) * factor_simd).store(chunk);
    }

    for sample in rest {
        *sample *= factor;
    }
}
