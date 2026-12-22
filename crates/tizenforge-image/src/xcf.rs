use crate::light::{HALF_TO_SRGB, SRGB_TO_LINEAR, byte, from_linear, half, lab_to_linear, linear_to_lab, srgb, to_linear};
use crate::output::{buffer, byte_len, finish_rgba};
use crate::{Error, Image, Options, Result};
use miniz_oxide::inflate::{TINFLStatus, core::DecompressorOxide, core::decompress, core::inflate_flags};
use std::ops::Range;
use std::sync::LazyLock;

const TILE: usize = 64;
const TILE_PIXELS: usize = TILE * TILE;
// A damaged file can use one tile many times, so the number of the tiles has a limit.
const MAX_TILES: usize = 1 << 20;
// The drawing of the groups is recursive.
const MAX_DEPTH: usize = 64;

/// Draws the visible layers of a GIMP file in the same way as GIMP.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    let mut reader = Reader { data, at: 9, wide: false };
    let version = match reader.take(5)? {
        b"file\0" => 0,
        [b'v', digits @ .., 0] => {
            std::str::from_utf8(digits).ok().and_then(|d| d.parse::<u32>().ok()).ok_or_else(|| damaged("the version"))?
        }
        _ => return Err(damaged("the version")),
    };
    reader.wide = version >= 11;
    let (width, height, base) = (reader.word()?, reader.word()?, reader.word()?);
    byte_len(width, height, 4)?;
    let sample = match (version, if version >= 4 { reader.word()? } else { 0 }) {
        (0..=3, _) => Sample::of(1, false, false),
        (4, code @ 0..=4) => Sample::of([1, 2, 4, 2, 4][code as usize], code >= 3, code >= 2),
        (5..=6, code) => Sample::from_code(code, &[(1, false), (2, false), (4, false), (2, true), (4, true)])?,
        (_, code) => Sample::from_code(code, &[(1, false), (2, false), (4, false), (0, false), (2, true), (4, true), (8, true)])?,
    };
    let mut file = File { data, wide: reader.wide, big_endian: version >= 12, compression: 0, sample, palette: Vec::new() };
    reader.properties(|reader, kind, len| {
        match kind {
            1 => {
                // The length of the property is wrong in old files.
                let count = reader.word()?.min(256) as usize;
                if version == 0 {
                    reader.take(count)?;
                    file.palette = (0..=255).map(|v| [v; 3]).collect();
                } else {
                    file.palette = reader.take(count * 3)?.as_chunks::<3>().0.to_vec();
                }
                return Ok(());
            }
            17 => file.compression = reader.take(1)?[0],
            _ => {
                reader.take(len)?;
            }
        }
        Ok(())
    })?;
    if base == 2 && file.palette.is_empty() {
        return Err(damaged("the palette"));
    }
    let mut layers = Vec::new();
    while let Some(at) = reader.offset()? {
        layers.push(Layer::read(&file, at)?);
    }

    let mut pixels = buffer(width, height, 4)?;
    pixels.resize(width as usize * height as usize * 4, 0);
    let mut canvas = Canvas { width: width as usize, height: height as usize, pixels, empty: true, tiles: 0 };
    canvas.draw(&file, &layers, 0..layers.len())?;
    finish_rgba(options, width, height, canvas.pixels)
}

fn damaged(what: &str) -> Error {
    Error::Decode { call: "XCF", code: 0, reason: format!("{what} is damaged") }
}

fn unsupported(what: &str) -> Error {
    Error::Unsupported(format!("XCF: {what}"))
}

struct File<'a> {
    data: &'a [u8],
    wide: bool,
    big_endian: bool,
    compression: u8,
    sample: Sample,
    palette: Vec<[u8; 3]>,
}

/// The numbers that a file uses for the colors.
#[derive(Clone, Copy)]
struct Sample {
    bytes: usize,
    float: bool,
    linear: bool,
}

impl Sample {
    fn of(bytes: usize, float: bool, linear: bool) -> Sample {
        Sample { bytes, float, linear }
    }

    // The codes are 100, 200 and so on for linear colors, and more than that for colors with the sRGB curve.
    fn from_code(code: u32, types: &[(usize, bool)]) -> Result<Sample> {
        match (code as usize / 100).checked_sub(1).and_then(|i| types.get(i)) {
            Some(&(bytes, float)) if bytes > 0 && matches!(code % 100, 0 | 50 | 75) => {
                Ok(Sample::of(bytes, float, code.is_multiple_of(100)))
            }
            _ => Err(unsupported(&format!("the precision {code}"))),
        }
    }

    fn number(self, raw: &[u8], big_endian: bool) -> f32 {
        let mut word = [0; 8];
        let word = &mut word[..self.bytes];
        word.copy_from_slice(raw);
        if !big_endian {
            word.reverse();
        }
        let bits = word.iter().fold(0u64, |all, &b| all << 8 | u64::from(b));
        match (self.bytes, self.float) {
            (1, _) => bits as f32 / 255.0,
            (2, false) => bits as f32 / 65535.0,
            (2, true) => half(bits as u16),
            (4, false) => (bits as f64 / f64::from(u32::MAX)) as f32,
            (4, true) => f32::from_bits(bits as u32),
            _ => f64::from_bits(bits) as f32,
        }
    }

    fn color(self, raw: &[u8], big_endian: bool) -> u8 {
        if let (2, true, true, &[a, b]) = (self.bytes, self.float, self.linear, raw) {
            let bits = if big_endian { u16::from_be_bytes([a, b]) } else { u16::from_le_bytes([a, b]) };
            return HALF_TO_SRGB[usize::from(bits)];
        }
        let number = self.number(raw, big_endian);
        if self.linear { srgb(number) } else { byte(number) }
    }
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
    // Newer files have offsets with 64 bits.
    wide: bool,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let taken = self.data.get(self.at..).and_then(|rest| rest.get(..len)).ok_or_else(|| damaged("the end of the file"))?;
        self.at += len;
        Ok(taken)
    }

    fn word(&mut self) -> Result<u32> {
        Ok(self.take(4)?.iter().fold(0, |all, &b| all << 8 | u32::from(b)))
    }

    fn offset(&mut self) -> Result<Option<usize>> {
        let high = if self.wide { self.word()? } else { 0 };
        let offset = u64::from(high) << 32 | u64::from(self.word()?);
        let offset = usize::try_from(offset).map_err(|_| damaged("an offset"))?;
        Ok((offset != 0).then_some(offset))
    }

    fn name(&mut self) -> Result<()> {
        let len = self.word()? as usize;
        self.take(len).map(|_| ())
    }

    // The function gets the type and the length of each property, and must read the property.
    fn properties(&mut self, mut read: impl FnMut(&mut Self, u32, usize) -> Result<()>) -> Result<()> {
        loop {
            let (kind, len) = (self.word()?, self.word()? as usize);
            if kind == 0 {
                return Ok(());
            }
            read(self, kind, len)?;
        }
    }
}

/// The tiles of a layer or a mask.
struct Tiles<'a> {
    width: usize,
    height: usize,
    offsets: Reader<'a>,
}

impl<'a> Tiles<'a> {
    fn read(file: &File<'a>, at: usize, channels: usize) -> Result<Tiles<'a>> {
        let mut reader = file.reader(at);
        let (width, height, bytes) = (reader.word()? as usize, reader.word()? as usize, reader.word()? as usize);
        if bytes != channels * file.sample.bytes {
            return Err(damaged("the size of a pixel"));
        }
        // Only the first level has pixels.
        let level = reader.offset()?.ok_or_else(|| damaged("a layer"))?;
        let mut offsets = file.reader(level);
        if (offsets.word()? as usize, offsets.word()? as usize) != (width, height) {
            return Err(damaged("the size of a layer"));
        }
        Ok(Tiles { width, height, offsets })
    }

    fn columns(&self) -> usize {
        self.width.div_ceil(TILE)
    }

    // Reads the samples of a tile, and gives false for a tile that the file does not have.
    fn unpack(&mut self, file: &File, (column, row): (usize, usize), raw: &mut Vec<u8>, channels: usize) -> Result<bool> {
        let index = row.checked_mul(self.columns()).and_then(|i| i.checked_add(column)).ok_or_else(|| damaged("the size of a layer"))?;
        let mut pointer = self.offsets.clone_at(index)?;
        let Some(at) = pointer.offset()? else { return Ok(false) };
        let (width, height) = ((self.width - column * TILE).min(TILE), (self.height - row * TILE).min(TILE));
        let data = file.data.get(at..).ok_or_else(|| damaged("a tile"))?;
        let bytes = channels * file.sample.bytes;
        raw.resize(width * height * bytes, 0);
        let complete = match file.compression {
            0 => data.get(..raw.len()).map(|data| raw.copy_from_slice(data)).is_some(),
            1 => unpack_runs(data, raw, bytes),
            2 => {
                let flags = inflate_flags::TINFL_FLAG_PARSE_ZLIB_HEADER | inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
                let (status, _, len) = decompress(&mut DecompressorOxide::new(), data, raw, 0, flags);
                // The decoder has no space for more pixels when the stream ends with an empty block.
                matches!(status, TINFLStatus::Done | TINFLStatus::HasMoreOutput) && len == raw.len()
            }
            other => return Err(unsupported(&format!("the compression {other}"))),
        };
        if complete { Ok(true) } else { Err(damaged("a tile")) }
    }
}

impl<'a> Reader<'a> {
    // Gives a reader at the offset with this index.
    fn clone_at(&self, index: usize) -> Result<Reader<'a>> {
        let size = if self.wide { 8 } else { 4 };
        let at = index.checked_mul(size).and_then(|i| i.checked_add(self.at)).ok_or_else(|| damaged("the size of a layer"))?;
        Ok(Reader { data: self.data, at, wide: self.wide })
    }
}

// Each byte of the pixels has its own series of runs.
fn unpack_runs(mut data: &[u8], raw: &mut [u8], bytes: usize) -> bool {
    let count = raw.len() / bytes;
    for plane in 0..bytes {
        let mut at = 0;
        while at < count {
            let Some((&code, rest)) = data.split_first() else { return false };
            data = rest;
            let copy = code >= 128;
            let mut len = if copy { 256 - usize::from(code) } else { usize::from(code) + 1 };
            if len == 128 {
                let Some((wide, rest)) = data.split_first_chunk() else { return false };
                len = u16::from_be_bytes(*wide).into();
                data = rest;
            }
            if len > count - at {
                return false;
            }
            let pixels = raw[at * bytes + plane..].iter_mut().step_by(bytes).take(len);
            let used = if copy {
                let Some(values) = data.get(..len) else { return false };
                pixels.zip(values).for_each(|(to, from)| *to = *from);
                len
            } else {
                let Some(&value) = data.first() else { return false };
                pixels.for_each(|to| *to = value);
                1
            };
            data = &data[used..];
            at += len;
        }
    }
    true
}

impl<'a> File<'a> {
    fn reader(&self, at: usize) -> Reader<'a> {
        Reader { data: self.data, at, wide: self.wide }
    }

    // Converts the samples of a tile to straight sRGB pixels.
    fn colors(&self, kind: usize, raw: &[u8], out: &mut [[u8; 4]]) {
        let size = self.sample.bytes;
        let plain = size == 1 && !self.sample.linear;
        match kind {
            0 if plain => out.iter_mut().zip(raw.as_chunks::<3>().0).for_each(|(to, &[r, g, b])| *to = [r, g, b, 255]),
            1 if plain => out.iter_mut().zip(raw.as_chunks::<4>().0).for_each(|(to, from)| *to = *from),
            _ => {
                let channels = CHANNELS[kind];
                for (to, pixel) in out.iter_mut().zip(raw.chunks_exact(channels * size)) {
                    let raw = |c: usize| &pixel[c * size..(c + 1) * size];
                    let color = |c: usize| self.sample.color(raw(c), self.big_endian);
                    let [r, g, b] = match kind {
                        0 | 1 => [color(0), color(1), color(2)],
                        2 | 3 => [color(0); 3],
                        _ => self.palette.get(usize::from(pixel[0])).copied().unwrap_or_default(),
                    };
                    let alpha = if kind % 2 == 1 { byte(self.sample.number(raw(channels - 1), self.big_endian)) } else { 255 };
                    *to = [r, g, b, alpha];
                }
            }
        }
    }
}

// The channels of RGB, RGBA, gray, gray with alpha, indexed, and indexed with alpha.
const CHANNELS: [usize; 6] = [3, 4, 1, 2, 1, 2];

struct Layer {
    kind: usize,
    tiles: usize,
    mask: Option<usize>,
    depth: usize,
    group: bool,
    visible: bool,
    x: i64,
    y: i64,
    opacity: f32,
    mode: Mode,
}

impl Layer {
    fn read(file: &File, at: usize) -> Result<Layer> {
        let mut reader = file.reader(at);
        reader.take(8)?;
        let kind = reader.word()? as usize;
        if kind >= CHANNELS.len() || (kind >= 4 && (file.palette.is_empty() || file.sample.bytes != 1)) {
            return Err(damaged("the type of a layer"));
        }
        reader.name()?;
        let (mut depth, mut group, mut visible, mut apply_mask, mut x, mut y, mut opacity) = (1, false, true, true, 0, 0, 1.0f32);
        let (mut mode, mut blend_space, mut composite_space, mut composite) = (0, 0, 0, 0);
        reader.properties(|reader, kind, len| {
            match kind {
                6 => opacity = reader.word()? as f32 / 255.0,
                33 => opacity = f32::from_bits(reader.word()?),
                7 => mode = reader.word()?,
                8 => visible = reader.word()? != 0,
                11 => apply_mask = reader.word()? != 0,
                15 => (x, y) = (i64::from(reader.word()? as i32), i64::from(reader.word()? as i32)),
                29 => group = true,
                30 => {
                    reader.take(len)?;
                    depth = len / 4;
                }
                // A negative number tells that the user did not select the value.
                35 => composite = (reader.word()? as i32).unsigned_abs(),
                36 => composite_space = (reader.word()? as i32).unsigned_abs(),
                37 => blend_space = (reader.word()? as i32).unsigned_abs(),
                _ => {
                    reader.take(len)?;
                }
            }
            Ok(())
        })?;
        if depth > MAX_DEPTH {
            return Err(unsupported("the depth of the groups"));
        }
        let tiles = reader.offset()?.ok_or_else(|| damaged("a layer"))?;
        let mask = reader.offset()?.filter(|_| apply_mask);
        // The cast of NaN gives 0.
        let opacity = if opacity > 0.0 { opacity.min(1.0) } else { 0.0 };
        let mode = Mode::of(mode, blend_space, composite_space, composite);
        // The modes of the hidden layers do not matter.
        let mode = if visible { mode? } else { Mode::NORMAL };
        Ok(Layer { kind, tiles, mask, depth, group, visible, x, y, opacity, mode })
    }
}

/// The mode of a layer: how its colors change the colors below, and which alpha the result has.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Mode {
    blend: Blend,
    blend_space: Space,
    space: Space,
    composite: Composite,
    legacy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Space {
    Linear,
    Encoded,
    Lab,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Composite {
    Union,
    Backdrop,
    Layer,
    Intersection,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Blend {
    Normal,
    Dissolve,
    Behind,
    Multiply,
    Screen,
    Overlay,
    Difference,
    Addition,
    Subtract,
    Darken,
    Lighten,
    Hue,
    Saturation,
    HslColor,
    Value,
    Divide,
    Dodge,
    Burn,
    HardLight,
    SoftLight,
    GrainExtract,
    GrainMerge,
    ColorErase,
    LchHue,
    LchChroma,
    LchColor,
    LchLightness,
    VividLight,
    PinLight,
    LinearLight,
    HardMix,
    Exclusion,
    LinearBurn,
    LumaDarken,
    LumaLighten,
    Luminance,
    Erase,
    Merge,
    Split,
    PassThrough,
}

impl Mode {
    const NORMAL: Mode =
        Mode { blend: Blend::Normal, blend_space: Space::Encoded, space: Space::Encoded, composite: Composite::Union, legacy: true };

    fn of(mode: u32, blend_space: u32, space: u32, composite: u32) -> Result<Mode> {
        use {Blend::*, Space::*};
        let space_of = |code: u32| match code {
            1 => Some(Linear),
            2 | 4 => Some(Encoded),
            3 => Some(Lab),
            _ => None,
        };
        // Old files have the modes up to 22. They always use the colors with the sRGB curve.
        let old = [
            Normal,
            Dissolve,
            Behind,
            Multiply,
            Screen,
            SoftLight,
            Difference,
            Addition,
            Subtract,
            Darken,
            Lighten,
            Hue,
            Saturation,
            HslColor,
            Value,
            Divide,
            Dodge,
            Burn,
            HardLight,
            SoftLight,
            GrainExtract,
            GrainMerge,
            ColorErase,
        ];
        // The space of a blend that the user cannot change comes first, and then the default.
        let new = [
            (Overlay, None, Encoded),
            (LchHue, Some(Lab), Lab),
            (LchChroma, Some(Lab), Lab),
            (LchColor, Some(Lab), Lab),
            (LchLightness, Some(Lab), Lab),
            (Normal, None, Linear),
            (Behind, None, Linear),
            (Multiply, None, Linear),
            (Screen, None, Encoded),
            (Difference, None, Encoded),
            (Addition, None, Linear),
            (Subtract, None, Linear),
            (Darken, None, Linear),
            (Lighten, None, Linear),
            (Hue, Some(Encoded), Encoded),
            (Saturation, Some(Encoded), Encoded),
            (HslColor, Some(Encoded), Encoded),
            (Value, Some(Encoded), Encoded),
            (Divide, None, Linear),
            (Dodge, None, Encoded),
            (Burn, None, Encoded),
            (HardLight, None, Encoded),
            (SoftLight, None, Encoded),
            (GrainExtract, None, Encoded),
            (GrainMerge, None, Encoded),
            (VividLight, None, Encoded),
            (PinLight, None, Encoded),
            (LinearLight, None, Encoded),
            (HardMix, None, Encoded),
            (Exclusion, None, Encoded),
            (LinearBurn, None, Encoded),
            (LumaDarken, None, Linear),
            (LumaLighten, None, Linear),
            (Luminance, Some(Linear), Linear),
            (ColorErase, None, Linear),
            (Erase, None, Linear),
            (Merge, None, Linear),
            (Split, None, Linear),
            (PassThrough, None, Linear),
        ];
        let default =
            |blend| if matches!(blend, Normal | Dissolve | Behind | Merge | PassThrough) { Composite::Union } else { Composite::Backdrop };
        if let Some(&blend) = old.get(mode as usize) {
            let composite = if blend == Dissolve { composite } else { 0 };
            let mode = Mode { blend, blend_space: Encoded, space: Encoded, composite: default(blend), legacy: true };
            return if composite > 1 { Err(unsupported("the composite mode of a dissolve layer")) } else { Ok(mode) };
        }
        let &(blend, fixed, usual) = new.get(mode as usize - old.len()).ok_or_else(|| unsupported(&format!("the layer mode {mode}")))?;
        let composite = match composite {
            0 => default(blend),
            1 => Composite::Union,
            2 => Composite::Backdrop,
            3 => Composite::Layer,
            4 => Composite::Intersection,
            other => return Err(unsupported(&format!("the composite mode {other}"))),
        };
        if matches!(blend, Behind | Merge | Split) && composite != default(blend) {
            return Err(unsupported(&format!("the composite mode of the layer mode {mode}")));
        }
        let space = space_of(space).unwrap_or(Linear);
        // These modes have no space of their own.
        let usual = if matches!(blend, Darken | Lighten) { space } else { usual };
        let blend_space = fixed.unwrap_or(if matches!(blend, Darken | Lighten) { space } else { space_of(blend_space).unwrap_or(usual) });
        Ok(Mode { blend, blend_space, space, composite, legacy: false })
    }

    // Tells if a transparent pixel of the layer keeps the pixel below.
    fn keeps_below(self) -> bool {
        matches!(self.composite, Composite::Union | Composite::Backdrop)
    }
}

struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
    // The lowest layer has no layer below, so its mode has no effect.
    empty: bool,
    tiles: usize,
}

impl Canvas {
    // Draws layers of one depth, and the layers in their groups. The first layer is at the top, and a group comes
    // before its layers.
    fn draw(&mut self, file: &File, layers: &[Layer], range: Range<usize>) -> Result<()> {
        let mut items = Vec::new();
        let mut start = range.start;
        while start < range.end {
            let inner = layers[start + 1..range.end].iter().take_while(|l| l.depth > layers[start].depth).count();
            items.push(start..start + 1 + inner);
            start += 1 + inner;
        }
        for item in items.into_iter().rev() {
            let layer = &layers[item.start];
            if !layer.visible {
                continue;
            }
            if !(layer.group && layer.mode.blend == Blend::PassThrough) {
                // A group has the pixels of its layers.
                self.draw_layer(file, layer)?;
                self.empty = false;
            } else if layer.opacity == 1.0 && layer.mask.is_none() {
                self.draw(file, layers, item.start + 1..item.end)?;
            } else {
                let mut below = Vec::new();
                below.try_reserve_exact(self.pixels.len()).map_err(|_| unsupported("no memory for a group"))?;
                below.extend_from_slice(&self.pixels);
                self.draw(file, layers, item.start + 1..item.end)?;
                std::mem::swap(&mut self.pixels, &mut below);
                self.fade(file, layer, &below)?;
            }
        }
        Ok(())
    }

    fn draw_layer(&mut self, file: &File, layer: &Layer) -> Result<()> {
        let mut mode = layer.mode;
        if self.empty && !matches!(mode.blend, Blend::Dissolve) {
            mode = Mode::NORMAL;
        }
        let mut tiles = Tiles::read(file, layer.tiles, CHANNELS[layer.kind])?;
        let size = (tiles.width, tiles.height);
        let mut pixels = vec![[0; 4]; TILE_PIXELS];
        let mut raw = Vec::new();
        let direct = mode.blend == Blend::Normal && mode.composite == Composite::Union && layer.opacity == 1.0;
        self.each_tile(file, layer, size, |tile, rows, cover| {
            if tiles.unpack(file, tile, &mut raw, CHANNELS[layer.kind])? {
                file.colors(layer.kind, &raw, &mut pixels);
            } else if mode.keeps_below() {
                return Ok(());
            } else {
                pixels.fill([0; 4]);
            }
            let noise = (tile.0 as u32).wrapping_mul(0x9e37_79b9) ^ (tile.1 as u32).wrapping_mul(0x85eb_ca6b);
            rows.draw(|below, i| {
                let over = pixels[i];
                match cover {
                    None if direct && over[3] == 255 => *below = over,
                    _ if over[3] == 0 && mode.keeps_below() => {}
                    _ => {
                        let cover = layer.opacity * cover.map_or(1.0, |cover| f32::from(cover[i]) / 255.0);
                        *below = if mode.blend == Blend::Dissolve {
                            let cover = cover * f32::from(over[3]);
                            if random(noise ^ i as u32) >= cover { *below } else { [over[0], over[1], over[2], 255] }
                        } else {
                            mode.pixel(*below, over, cover)
                        };
                    }
                }
            });
            Ok(())
        })?;
        if !mode.keeps_below() {
            self.clear_around(layer, size);
        }
        Ok(())
    }

    // Puts a part of the picture after a group over the picture before it.
    fn fade(&mut self, file: &File, layer: &Layer, after: &[u8]) -> Result<()> {
        let after = after.as_chunks::<4>().0;
        let (width, height, opacity, space) = (self.width, self.height, layer.opacity, layer.mode.space);
        let mix = |below: &mut [u8; 4], over: [u8; 4], opacity: f32| {
            let (a, b) = (f32::from(below[3]) / 255.0, f32::from(over[3]) / 255.0);
            let alpha = (b - a) * opacity + a;
            let ratio = if alpha > 0.0 { opacity * b / alpha } else { 0.0 };
            let (from, to) = (space.load(*below), space.load(over));
            *below = space.store(std::array::from_fn(|c| (to[c] - from[c]) * ratio + from[c]), alpha);
        };
        if layer.mask.is_none() {
            self.pixels.as_chunks_mut::<4>().0.iter_mut().zip(after).for_each(|(below, over)| mix(below, *over, opacity));
            return Ok(());
        }
        let tiles = Tiles::read(file, layer.tiles, CHANNELS[layer.kind])?;
        self.each_tile(file, layer, (tiles.width, tiles.height), |tile, rows, cover| {
            let Some(cover) = cover else { return Ok(()) };
            let (left, top) = (layer.x + (tile.0 * TILE) as i64, layer.y + (tile.1 * TILE) as i64);
            let tile_width = (tiles.width - tile.0 * TILE).min(TILE);
            rows.draw(|below, i| {
                let (x, y) = (left + (i % tile_width) as i64, top + (i / tile_width) as i64);
                debug_assert!(x >= 0 && y >= 0 && x < width as i64 && y < height as i64);
                mix(below, after[y as usize * width + x as usize], opacity * f32::from(cover[i]) / 255.0);
            });
            Ok(())
        })
    }

    // Calls the function for each tile of a layer that touches the canvas, with the values of its mask.
    fn each_tile(
        &mut self,
        file: &File,
        layer: &Layer,
        (width, height): (usize, usize),
        mut each: impl FnMut((usize, usize), Rows, Option<&[u8]>) -> Result<()>,
    ) -> Result<()> {
        let mut mask = match layer.mask {
            Some(at) => {
                let mut reader = file.reader(at);
                reader.take(8)?;
                reader.name()?;
                reader.properties(|reader, _, len| reader.take(len).map(|_| ()))?;
                let mask = Tiles::read(file, reader.offset()?.ok_or_else(|| damaged("a mask"))?, 1)?;
                if (mask.width, mask.height) != (width, height) {
                    return Err(damaged("the size of a mask"));
                }
                Some(mask)
            }
            None => None,
        };
        let visible = |start: i64, len: usize, canvas: usize| {
            let first = (-start).clamp(0, len as i64) as usize;
            let last = (canvas as i64 - start).clamp(0, len as i64) as usize;
            first..last
        };
        let (columns, rows) = (visible(layer.x, width, self.width), visible(layer.y, height, self.height));
        if columns.is_empty() || rows.is_empty() {
            return Ok(());
        }
        let (mut raw, mut cover) = (Vec::new(), vec![0; TILE_PIXELS]);
        for row in rows.start / TILE..rows.end.div_ceil(TILE) {
            for column in columns.start / TILE..columns.end.div_ceil(TILE) {
                self.tiles += 1;
                if self.tiles > MAX_TILES {
                    return Err(unsupported("the number of the tiles"));
                }
                if let Some(mask) = &mut mask {
                    if mask.unpack(file, (column, row), &mut raw, 1)? {
                        let samples = raw.chunks_exact(file.sample.bytes);
                        cover.iter_mut().zip(samples).for_each(|(to, raw)| *to = byte(file.sample.number(raw, file.big_endian)));
                    } else {
                        cover.fill(0);
                    }
                }
                let (left, top) = (column * TILE, row * TILE);
                let part = |range: &Range<usize>, start: usize| range.start.max(start) - start..range.end.min(start + TILE) - start;
                let (x, y) = (part(&columns, left), part(&rows, top));
                let at = |start: i64, tile: usize, inner: usize| (start + (tile + inner) as i64) as usize;
                let rows = Rows {
                    pixels: self.pixels.as_chunks_mut::<4>().0,
                    stride: self.width,
                    start: at(layer.y, top, y.start) * self.width + at(layer.x, left, x.start),
                    tile_width: (width - left).min(TILE),
                    x,
                    y,
                };
                each((column, row), rows, mask.is_some().then_some(&cover[..]))?;
            }
        }
        Ok(())
    }

    fn clear_around(&mut self, layer: &Layer, (width, height): (usize, usize)) {
        let (columns, rows) = (layer.x..layer.x + width as i64, layer.y..layer.y + height as i64);
        for (y, row) in self.pixels.chunks_exact_mut(self.width * 4).enumerate() {
            let inside = rows.contains(&(y as i64));
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                if !inside || !columns.contains(&(x as i64)) {
                    pixel[3] = 0;
                }
            }
        }
    }
}

/// The part of the canvas that a tile covers.
struct Rows<'a> {
    pixels: &'a mut [[u8; 4]],
    stride: usize,
    start: usize,
    tile_width: usize,
    x: Range<usize>,
    y: Range<usize>,
}

impl Rows<'_> {
    // Calls the function with each pixel of the canvas and the index of the pixel in the tile.
    fn draw(self, mut each: impl FnMut(&mut [u8; 4], usize)) {
        for (line, y) in self.y.clone().enumerate() {
            let start = self.start + line * self.stride;
            let row = &mut self.pixels[start..start + self.x.len()];
            for (pixel, i) in row.iter_mut().zip(y * self.tile_width + self.x.start..) {
                each(pixel, i);
            }
        }
    }
}

// Gives a number from 0 to 254 for a dissolved layer. GIMP uses another series.
fn random(seed: u32) -> f32 {
    let mut v = seed.wrapping_add(1).wrapping_mul(0x9e37_79b1);
    v = (v ^ v >> 15).wrapping_mul(0x85eb_ca77);
    v = (v ^ v >> 13).wrapping_mul(0xc2b2_ae3d);
    ((v ^ v >> 16) % 255) as f32
}

impl Space {
    fn load(self, pixel: [u8; 4]) -> [f32; 3] {
        let table = &*SRGB_TO_LINEAR;
        let linear = || std::array::from_fn(|c| table[usize::from(pixel[c])]);
        match self {
            Space::Encoded => std::array::from_fn(|c| f32::from(pixel[c]) / 255.0),
            Space::Linear => linear(),
            Space::Lab => linear_to_lab(linear()),
        }
    }

    fn store(self, color: [f32; 3], alpha: f32) -> [u8; 4] {
        let [r, g, b] = match self {
            Space::Encoded => color.map(byte),
            Space::Linear => color.map(srgb),
            Space::Lab => lab_to_linear(color).map(srgb),
        };
        [r, g, b, byte(alpha)]
    }

    fn convert(self, to: Space, color: [f32; 3]) -> [f32; 3] {
        // A table replaces a `powf` for each channel.
        static TABLE: LazyLock<Vec<f32>> = LazyLock::new(|| (0..4096).map(|i| to_linear(i as f32 / 4095.0)).collect());
        if self == to {
            return color;
        }
        let linear = match self {
            Space::Linear => color,
            Space::Encoded => {
                color.map(|c| if (0.0..=1.0).contains(&c) { TABLE[(c * 4095.0 + 0.5) as usize & 4095] } else { to_linear(c) })
            }
            Space::Lab => lab_to_linear(color),
        };
        match to {
            Space::Linear => linear,
            Space::Encoded => linear.map(from_linear),
            Space::Lab => linear_to_lab(linear),
        }
    }
}

impl Mode {
    // Gives the new color of a pixel. `cover` is the opacity of the layer with its mask.
    fn pixel(self, below: [u8; 4], over: [u8; 4], cover: f32) -> [u8; 4] {
        let (a, b) = (f32::from(below[3]) / 255.0, f32::from(over[3]) / 255.0);
        let (lower, upper) = (self.space.load(below), self.space.load(over));
        let mix = |from: [f32; 3], to: [f32; 3], ratio: f32| -> [f32; 3] { std::array::from_fn(|c| (to[c] - from[c]) * ratio + from[c]) };
        match self.blend {
            Blend::Behind => {
                let b = b * cover;
                let alpha = b + (1.0 - b) * a;
                return self.space.store(if alpha > 0.0 { mix(upper, lower, a / alpha) } else { upper }, alpha);
            }
            Blend::Merge => {
                let b = b * cover;
                let alpha = a.min(1.0 - b) + b;
                return self.space.store(if alpha > 0.0 { mix(lower, upper, b / alpha) } else { lower }, alpha);
            }
            Blend::Split => return [below[0], below[1], below[2], byte(a - b * cover)],
            _ => {}
        }
        // The color and the alpha of the part where both pixels have a color.
        let (both, kept) = match self.blend {
            Blend::Normal | Blend::PassThrough => (upper, 1.0),
            Blend::Erase => (lower, 0.0),
            _ if a == 0.0 || b == 0.0 => (upper, 1.0),
            blend => {
                let (lower, upper) = if self.blend_space == self.space {
                    (lower, upper)
                } else {
                    (self.blend_space.load(below), self.blend_space.load(over))
                };
                let (color, kept) = if blend == Blend::ColorErase { erase_color(lower, upper) } else { (self.blend(lower, upper), 1.0) };
                (self.blend_space.convert(self.space, color), kept)
            }
        };
        if self.legacy && self.composite == Composite::Backdrop && self.blend != Blend::ColorErase {
            let b = a.min(b) * cover;
            let alpha = a + (1.0 - a) * b;
            let ratio = if alpha > 0.0 { b / alpha } else { 0.0 };
            return self.space.store(mix(lower, both.map(|c| c.clamp(0.0, 1.0)), ratio), a);
        }
        let b = b * cover;
        match self.composite {
            Composite::Union => {
                let alpha = a + b - (2.0 - kept) * a * b;
                let color = if b == 0.0 || alpha <= 0.0 {
                    lower
                } else {
                    std::array::from_fn(|c| (lower[c] * a * (1.0 - b) + upper[c] * b * (1.0 - a) + both[c] * a * b * kept) / alpha)
                };
                self.space.store(color, alpha)
            }
            Composite::Backdrop => {
                let rest = 1.0 - b + b * kept;
                self.space.store(if a == 0.0 || b * kept == 0.0 { lower } else { mix(lower, both, b * kept / rest) }, rest * a)
            }
            Composite::Layer => {
                let rest = 1.0 - a + a * kept;
                let color = match (a, b) {
                    (_, 0.0) => lower,
                    (0.0, _) => upper,
                    _ if rest > 0.0 => mix(upper, both, a * kept / rest),
                    _ => upper,
                };
                self.space.store(color, rest * b)
            }
            Composite::Intersection => {
                let alpha = a * b * kept;
                self.space.store(if alpha == 0.0 { lower } else { both }, alpha)
            }
        }
    }

    fn blend(self, below: [f32; 3], over: [f32; 3]) -> [f32; 3] {
        let each = |f: fn(f32, f32) -> f32| -> [f32; 3] { std::array::from_fn(|c| f(below[c], over[c])) };
        let luma = |[r, g, b]: [f32; 3]| 0.222_505 * r + 0.716_879 * g + 0.060_617 * b;
        let middle = if self.legacy { 128.0 / 255.0 } else { 0.5 };
        match self.blend {
            Blend::Multiply => each(|a, b| a * b),
            Blend::Screen => each(|a, b| 1.0 - (1.0 - a) * (1.0 - b)),
            Blend::Overlay => each(|a, b| if a < 0.5 { 2.0 * a * b } else { 1.0 - 2.0 * (1.0 - b) * (1.0 - a) }),
            Blend::Difference => each(|a, b| (a - b).abs()),
            Blend::Addition => each(|a, b| a + b),
            Blend::Subtract => each(|a, b| a - b),
            Blend::Darken => each(f32::min),
            Blend::Lighten => each(f32::max),
            Blend::Divide => each(ratio),
            Blend::Dodge => each(|a, b| ratio(a, 1.0 - b)),
            Blend::Burn => each(|a, b| 1.0 - ratio(1.0 - a, b)),
            Blend::HardLight => std::array::from_fn(|c| {
                let (a, b) = (below[c], over[c]);
                if b > middle { (1.0 - (1.0 - a) * (1.0 - (b - middle) * 2.0)).min(1.0) } else { (a * b * 2.0).min(1.0) }
            }),
            Blend::SoftLight => each(|a, b| (1.0 - a) * a * b + a * (1.0 - (1.0 - a) * (1.0 - b))),
            Blend::GrainExtract => std::array::from_fn(|c| below[c] - over[c] + middle),
            Blend::GrainMerge => std::array::from_fn(|c| below[c] + over[c] - middle),
            Blend::VividLight => {
                each(|a, b| if b <= 0.5 { (1.0 - ratio(1.0 - a, 2.0 * b)).max(0.0) } else { ratio(a, 2.0 * (1.0 - b)).min(1.0) })
            }
            Blend::PinLight => each(|a, b| if b > 0.5 { a.max(2.0 * (b - 0.5)) } else { a.min(2.0 * b) }),
            Blend::LinearLight => each(|a, b| a + 2.0 * b - 1.0),
            Blend::HardMix => each(|a, b| if a + b < 1.0 { 0.0 } else { 1.0 }),
            Blend::Exclusion => each(|a, b| 0.5 - 2.0 * (a - 0.5) * (b - 0.5)),
            Blend::LinearBurn => each(|a, b| a + b - 1.0),
            Blend::LumaDarken => {
                if luma(below) <= luma(over) {
                    below
                } else {
                    over
                }
            }
            Blend::LumaLighten => {
                if luma(below) >= luma(over) {
                    below
                } else {
                    over
                }
            }
            Blend::Luminance => {
                let ratio = ratio(luma(over), luma(below));
                below.map(|c| c * ratio)
            }
            Blend::Hue => {
                let ((low, high), (over_low, over_high)) = (range(below), range(over));
                let delta = over_high - over_low;
                if delta <= EPSILON {
                    return below;
                }
                let ratio = (high - low) / delta;
                over.map(|c| c * ratio + high - over_high * ratio)
            }
            Blend::Saturation => {
                let ((low, high), (over_low, over_high)) = (range(below), range(over));
                let saturation = if over_high != 0.0 { (over_high - over_low) / over_high } else { 0.0 };
                if high - low <= EPSILON {
                    // The old mode gives a red color to a gray pixel.
                    let other = if self.legacy { high * (1.0 - saturation) } else { high };
                    return [high, other, other];
                }
                let ratio = saturation * high / (high - low);
                below.map(|c| c * ratio + (1.0 - ratio) * high)
            }
            Blend::Value => {
                let (value, new) = (range(below).1, range(over).1);
                if value.abs() > EPSILON { below.map(|c| c * new / value) } else { [new; 3] }
            }
            Blend::HslColor => {
                let lightness = |color| {
                    let (low, high) = range(color);
                    (low + high) / 2.0
                };
                let (old, new) = (lightness(below), lightness(over));
                if new.abs() <= EPSILON || (1.0 - new).abs() <= EPSILON {
                    return [old; 3];
                }
                let (near, over_near) = (old.min(1.0 - old), new.min(1.0 - new));
                let ratio = near / over_near;
                let offset = if old > 0.5 { 1.0 - 2.0 * near } else { 0.0 } + if new > 0.5 { 2.0 * near - ratio } else { 0.0 };
                over.map(|c| c * ratio + offset)
            }
            Blend::LchHue | Blend::LchChroma => {
                let (old, new) = (below[1].hypot(below[2]), over[1].hypot(over[2]));
                let (color, from, to) = if self.blend == Blend::LchHue { (over, new, old) } else { (below, old, new) };
                // The chroma of a gray pixel is only a rounding error, so its direction has no meaning.
                if from > 0.1 { [below[0], color[1] * to / from, color[2] * to / from] } else { below }
            }
            Blend::LchColor => [below[0], over[1], over[2]],
            Blend::LchLightness => [over[0], below[1], below[2]],
            _ => over,
        }
    }
}

const EPSILON: f32 = 1e-6;

// Divides like GIMP, where 0 / 0 is 0.
fn ratio(a: f32, b: f32) -> f32 {
    if a.abs() > EPSILON { (a / b).clamp(-1.0 / EPSILON, 1.0 / EPSILON) } else { 0.0 }
}

fn range([r, g, b]: [f32; 3]) -> (f32, f32) {
    (r.min(g).min(b), r.max(g).max(b))
}

// Gives the color and the alpha that are left when a color is removed.
fn erase_color(color: [f32; 3], removed: [f32; 3]) -> ([f32; 3], f32) {
    let parts = color.iter().zip(removed).map(|(c, r)| (c.clamp(0.0, 1.0), r.clamp(0.0, 1.0))).filter(|(c, r)| (c - r).abs() > EPSILON);
    let alpha = parts.fold(0.0f32, |all, (c, r)| all.max(if c > r { (c - r) / (1.0 - r) } else { (r - c) / r }));
    if alpha <= EPSILON {
        return ([0.0; 3], alpha);
    }
    (std::array::from_fn(|c| (color[c] - removed[c]) / alpha + removed[c]), alpha)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_unpack_into_planes() {
        let mut raw = [0; 8];
        assert!(unpack_runs(&[3, 7, 252, 1, 2, 3, 4], &mut raw, 2));
        assert_eq!(raw, [7, 1, 7, 2, 7, 3, 7, 4]);
        assert!(unpack_runs(&[127, 0, 8, 9], &mut raw, 1));
        assert_eq!(raw, [9; 8]);
        assert!(unpack_runs(&[128, 0, 8, 1, 2, 3, 4, 5, 6, 7, 8], &mut raw, 1));
        assert_eq!(raw, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(!unpack_runs(&[8, 1], &mut raw, 1));
        assert!(!unpack_runs(&[253, 1, 2], &mut raw, 1));
        assert!(!unpack_runs(&[], &mut raw, 1));
    }

    #[test]
    fn modes_have_their_default_spaces() {
        let mode = Mode::of(23, 0, 0, 0).unwrap();
        assert_eq!(
            (mode.blend, mode.blend_space, mode.space, mode.composite),
            (Blend::Overlay, Space::Encoded, Space::Linear, Composite::Backdrop)
        );
        assert_eq!(Mode::of(28, 0, 2, 0).unwrap().space, Space::Encoded);
        assert_eq!(Mode::of(61, 0, 0, 0).unwrap().blend, Blend::PassThrough);
        assert_eq!(Mode::of(56, 2, 0, 1).unwrap().blend_space, Space::Linear);
        assert_eq!(Mode::of(5, 0, 0, 0).unwrap().blend, Blend::SoftLight);
        assert!(Mode::of(62, 0, 0, 0).is_err());
        assert!(Mode::of(u32::MAX, 0, 0, 0).is_err());
    }
}
