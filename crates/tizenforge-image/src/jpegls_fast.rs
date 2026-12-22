use std::cell::LazyCell;

// The parameters of ITU-T T.87 for lossless files with 8 bits.
const LIMIT: u32 = 32;
const RESET: i32 = 64;
const RUNS: [u8; 32] = [0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 9, 10, 11, 12, 13, 14, 15];

thread_local! {
    // The level of each difference of two samples plus 255.
    static LEVELS: LazyCell<[i8; 511]> = const {
        LazyCell::new(|| {
            std::array::from_fn(|i| {
                let difference = i as i32 - 255;
                let level = [1, 3, 7, 21].iter().filter(|&&limit| difference.abs() >= limit).count() as i32;
                (level * difference.signum()) as i8
            })
        })
    };
}

/// Decodes a lossless file with 8 bits and the default parameters into rows of interleaved samples. Gives `None`
/// for all other files, which need the complete decoder, and for damaged files.
pub(crate) fn decode(data: &[u8], width: usize, channels: usize, samples: &mut [u8]) -> Option<()> {
    let mut rest = data.strip_prefix(&[0xff, 0xd8])?;
    let mut ids: &[u8] = &[];
    let mut done = 0;
    while done < channels {
        let [0xff, marker, high, low, ..] = *rest else { return None };
        let segment = rest.get(4..2 + usize::from(u16::from_be_bytes([high, low])))?;
        rest = &rest[4 + segment.len()..];
        match marker {
            0xf7 if segment.len() == 6 + channels * 3 && segment[0] == 8 => {
                ids = &segment[6..];
                // Other factors mean that a channel has fewer samples.
                if ids.as_chunks::<3>().0.iter().any(|id| id[1] != 0x11) {
                    return None;
                }
            }
            0xda => {
                let count = usize::from(*segment.first()?);
                if segment.len() != 4 + count * 2 || count + done > channels || ids.is_empty() {
                    return None;
                }
                let (parts, end) = segment[1..].split_at(count * 2);
                let order =
                    parts.as_chunks::<2>().0.iter().zip(&ids.as_chunks::<3>().0[done..]).all(|(part, id)| part[0] == id[0] && part[1] == 0);
                if !order || end[0] != 0 || end[2] != 0 {
                    return None;
                }
                let mut scan =
                    Scan { bits: Bits { data: rest, at: 0, value: 0, count: 0 }, contexts: [Context::NEW; 367], negative: [0; 2] };
                match (end[1], count) {
                    (0, 1) | (1, 2..) => scan.planes(samples, width, channels, done, count)?,
                    (2, 2) if channels == 2 => scan.pixels::<2>(samples, width)?,
                    (2, 3) if channels == 3 => scan.pixels::<3>(samples, width)?,
                    (2, 4) if channels == 4 => scan.pixels::<4>(samples, width)?,
                    _ => return None,
                }
                done += count;
                rest = scan.bits.next_marker()?;
            }
            // The data of SPIFF and comments. Other segments can change the decode.
            0xe0..=0xe7 | 0xfe => {}
            _ => return None,
        }
    }
    Some(())
}

#[derive(Clone, Copy)]
struct Context {
    a: i32,
    b: i32,
    c: i32,
    n: i32,
}

impl Context {
    const NEW: Self = Self { a: 4, b: 0, c: 0, n: 1 };

    fn shift(sum: i32, n: i32) -> u32 {
        // The smallest k with n << k >= sum.
        let k = (n.leading_zeros()).saturating_sub(sum.leading_zeros());
        k + u32::from(n << k < sum)
    }
}

struct Scan<'a> {
    bits: Bits<'a>,
    // The last two contexts are for the sample after a run.
    contexts: [Context; 367],
    negative: [i32; 2],
}

impl Scan<'_> {
    // The rows of `count` channels follow each other.
    fn planes(&mut self, samples: &mut [u8], width: usize, channels: usize, first: usize, count: usize) -> Option<()> {
        let mut lines = vec![(vec![[0u8]; width + 2], vec![[0u8]; width + 2], 0); count];
        for out in samples.chunks_exact_mut(width * channels) {
            for (channel, (above, line, run)) in lines.iter_mut().enumerate() {
                self.line(above, line, run)?;
                for (to, from) in out.iter_mut().skip(first + channel).step_by(channels).zip(&line[1..]) {
                    *to = from[0];
                }
                std::mem::swap(above, line);
            }
        }
        Some(())
    }

    // The channels of each pixel follow each other.
    fn pixels<const N: usize>(&mut self, samples: &mut [u8], width: usize) -> Option<()> {
        let (mut above, mut line, mut run) = (vec![[0u8; N]; width + 2], vec![[0u8; N]; width + 2], 0);
        for out in samples.chunks_exact_mut(width * N) {
            self.line(&mut above, &mut line, &mut run)?;
            out.copy_from_slice(line[1..=width].as_flattened());
            std::mem::swap(&mut above, &mut line);
        }
        Some(())
    }

    // Decodes a line, which has one more pixel on each side.
    fn line<const N: usize>(&mut self, above: &mut [[u8; N]], line: &mut [[u8; N]], run: &mut usize) -> Option<()> {
        LEVELS.with(|levels| {
            let levels: &[i8; 511] = levels;
            let level = |a: u8, b: u8| i32::from(levels[usize::from(a) + 255 - usize::from(b)]);
            let width = line.len() - 2;
            let above = &mut above[..width + 2];
            above[width + 1] = above[width];
            line[0] = above[1];
            let mut x = 1;
            while x <= width {
                let (left, up, corner, next) = (line[x - 1], above[x], above[x - 1], above[x + 1]);
                let contexts: [i32; N] =
                    std::array::from_fn(|i| level(next[i], up[i]) * 81 + level(up[i], corner[i]) * 9 + level(corner[i], left[i]));
                if contexts.iter().fold(0, |all, context| all | context) != 0 {
                    for i in 0..N {
                        line[x][i] = self.sample(contexts[i], left[i], up[i], corner[i])?;
                    }
                    x += 1;
                    continue;
                }
                let len = self.run(width + 1 - x, run)?;
                line[x..x + len].fill(left);
                x += len;
                if x > width {
                    break;
                }
                let up = above[x];
                for i in 0..N {
                    line[x][i] = self.after_run(left[i], up[i], N == 1 && left[i] == up[i], RUNS[*run])?;
                }
                *run = run.saturating_sub(1);
                x += 1;
            }
            (self.bits.count >= 0).then_some(())
        })
    }

    #[inline(always)]
    fn sample(&mut self, context: i32, left: u8, up: u8, corner: u8) -> Option<u8> {
        let sign = context >> 31;
        let context = self.contexts.get_mut(context.unsigned_abs() as usize)?;
        let k = Context::shift(context.a, context.n);
        let code = self.bits.golomb(k, LIMIT)?;
        let mut error = (code >> 1) as i32 ^ -((code & 1) as i32);
        if k == 0 && 2 * context.b <= -context.n {
            error = !error;
        }
        let (left, up, corner) = (i32::from(left), i32::from(up), i32::from(corner));
        let guess = (left + up - corner).clamp(left.min(up), left.max(up));
        let guess = (guess + ((context.c ^ sign) - sign)).clamp(0, 255);

        context.a += error.abs();
        context.b += error;
        if context.n == RESET {
            (context.a, context.b, context.n) = (context.a >> 1, context.b >> 1, context.n >> 1);
        }
        context.n += 1;
        if context.b <= -context.n {
            context.b = (context.b + context.n).max(1 - context.n);
            context.c = (context.c - 1).max(-128);
        } else if context.b > 0 {
            context.b = (context.b - context.n).min(0);
            context.c = (context.c + 1).min(127);
        }
        Some((guess + ((error ^ sign) - sign)) as u8)
    }

    // Gives the length of a run of equal pixels.
    fn run(&mut self, room: usize, index: &mut usize) -> Option<usize> {
        let mut len = 0;
        while self.bits.read(1)? == 1 {
            let step = 1 << RUNS[*index];
            if len + step > room {
                return Some(room);
            }
            len += step;
            *index = (*index + 1).min(31);
            if len == room {
                return Some(room);
            }
        }
        len += self.bits.read(RUNS[*index].into())? as usize;
        // The sample that ends the run is in the same line.
        (len < room).then_some(len)
    }

    fn after_run(&mut self, left: u8, up: u8, same: bool, run: u8) -> Option<u8> {
        let kind = i32::from(same);
        let context = &mut self.contexts[365 + usize::from(same)];
        let negative = &mut self.negative[usize::from(same)];
        let k = Context::shift(context.a + if same { context.n >> 1 } else { 0 }, context.n);
        let code = self.bits.golomb(k, LIMIT - u32::from(run) - 1)? as i32;
        let odd = (code + kind) & 1;
        let size = (code + kind + odd) / 2;
        let error = if (k != 0 || 2 * *negative >= context.n) == (odd == 1) { -size } else { size };

        *negative += i32::from(error < 0);
        context.a += (code + 1 - kind) >> 1;
        if context.n == RESET {
            (context.a, context.n, *negative) = (context.a >> 1, context.n >> 1, *negative >> 1);
        }
        context.n += 1;
        Some((i32::from(up) + if left > up { -error } else { error }) as u8)
    }
}

// Reads bits from the highest to the lowest.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    // The next bit is the highest bit, and the bits after the last one are 0.
    value: u32,
    // Negative after a read past the end of the data.
    count: i32,
}

impl<'a> Bits<'a> {
    // Makes at least 24 bits ready.
    #[inline(always)]
    fn fill(&mut self) {
        while self.count <= 24 {
            let Some(&byte) = self.data.get(self.at) else { return };
            // A byte after 255 has 7 bits, and its highest bit is 0. It is 1 in a marker.
            let stuffed = self.at > 0 && self.data[self.at - 1] == 0xff;
            if stuffed && byte & 0x80 != 0 {
                return;
            }
            let len = 8 - i32::from(stuffed);
            if self.count < 0 {
                return;
            }
            self.value |= u32::from(byte) << (32 - len - self.count);
            self.count += len;
            self.at += 1;
        }
    }

    #[inline(always)]
    fn read(&mut self, len: u32) -> Option<u32> {
        self.fill();
        let value = (self.value >> 1) >> (31 - len);
        self.skip(len);
        (self.count >= 0).then_some(value)
    }

    #[inline(always)]
    fn skip(&mut self, len: u32) {
        self.value <<= len;
        self.count -= len as i32;
    }

    #[inline(always)]
    fn golomb(&mut self, k: u32, limit: u32) -> Option<u32> {
        self.fill();
        let zeros = self.value.leading_zeros();
        let most = limit - 9;
        if zeros < most {
            self.skip(zeros + 1);
            return Some(zeros << k | self.read(k)?);
        }
        if zeros > most {
            return None;
        }
        self.skip(zeros + 1);
        Some(self.read(8)? + 1)
    }

    // Gives the data from the marker after the scan.
    fn next_marker(&self) -> Option<&'a [u8]> {
        let start = self.data.windows(2).skip(self.at.saturating_sub(6)).position(|pair| pair[0] == 0xff && pair[1] & 0x80 != 0)?;
        Some(&self.data[self.at.saturating_sub(6) + start..])
    }
}
