use crate::orientation::{Mirror, Orientation};
use crate::ycbcr::Colors;
use crate::{Error, Result};
use std::borrow::Cow;

// The parser of the HEIF container (ISO/IEC 23008-12) for AVIF files, and for the properties of HEIC files.

/// A coded picture: one tile, or the tiles of a grid from left to right and from the top down.
#[derive(Debug)]
pub(crate) struct Item<'a> {
    pub tiles: Vec<Cow<'a, [u8]>>,
    /// The type of the tiles, for example `av01`.
    pub codec: [u8; 4],
    /// The columns and rows of a grid.
    pub grid: Option<(u32, u32)>,
    pub width: u32,
    pub height: u32,
    /// The range of the `colr` property.
    pub full_range: Option<bool>,
}

#[derive(Debug)]
pub(crate) struct Parsed<'a> {
    pub color: Item<'a>,
    pub alpha: Option<Item<'a>>,
    pub premultiplied: bool,
    /// The `colr` property, which wins over the colors in the AV1 data.
    pub colors: Option<Colors>,
    /// The ICC profile, which a file can have next to the `colr` property.
    pub profile: Option<&'a [u8]>,
    pub orientation: Orientation,
}

fn damaged(what: &str) -> Error {
    Error::Decode { call: "AVIF container", code: 0, reason: format!("the {what} is damaged") }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(len).ok_or_else(|| damaged("length of a box"))?;
        self.0 = rest;
        Ok(head)
    }

    // Reads a big-endian number of 0 to 8 bytes.
    fn number(&mut self, bytes: usize) -> Result<u64> {
        Ok(self.take(bytes)?.iter().fold(0, |value, &byte| value << 8 | u64::from(byte)))
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.number(1)? as u8)
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(self.number(2)? as u16)
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(self.number(4)? as u32)
    }

    fn tag(&mut self) -> Result<[u8; 4]> {
        Ok(self.take(4)?.try_into().unwrap())
    }

    // Reads the version and the flags of a full box.
    fn version(&mut self) -> Result<(u8, u32)> {
        let word = self.u32()?;
        Ok(((word >> 24) as u8, word & 0xff_ffff))
    }

    fn next_box(&mut self) -> Result<Option<([u8; 4], Reader<'a>)>> {
        if self.0.len() < 8 {
            return Ok(None);
        }
        let size = self.u32()?;
        let tag = self.tag()?;
        let len = match size {
            0 => self.0.len(),
            1 => usize::try_from(self.number(8)?).ok().and_then(|n| n.checked_sub(16)).ok_or_else(|| damaged("size of a box"))?,
            _ => (size as usize).checked_sub(8).ok_or_else(|| damaged("size of a box"))?,
        };
        // A cut file can still hold the whole picture.
        Ok(Some((tag, Reader(self.take(len.min(self.0.len()))?))))
    }
}

#[derive(Clone, Copy)]
enum Property<'a> {
    Size(u32, u32),
    Colors(Colors),
    Profile(&'a [u8]),
    Turn(u8),
    Mirror(Mirror),
    Auxiliary(&'a [u8]),
    Other,
}

struct Location {
    id: u32,
    in_meta: bool,
    extents: Vec<(u64, u64)>,
}

struct Reference {
    kind: [u8; 4],
    from: u32,
    to: Vec<u32>,
}

#[derive(Default)]
struct Meta<'a> {
    primary: Option<u32>,
    types: Vec<(u32, [u8; 4])>,
    locations: Vec<Location>,
    references: Vec<Reference>,
    properties: Vec<Property<'a>>,
    // The items and the numbers of their properties, from 1.
    associations: Vec<(u32, u16)>,
    data: &'a [u8],
}

fn property<'a>(tag: [u8; 4], mut r: Reader<'a>) -> Result<Property<'a>> {
    Ok(match &tag {
        b"ispe" => {
            r.version()?;
            Property::Size(r.u32()?, r.u32()?)
        }
        b"colr" => match &r.tag()? {
            b"nclx" => {
                let (primaries, transfer, matrix) = (r.u16()?, r.u16()?, r.u16()?);
                Property::Colors(Colors { primaries, transfer, matrix, full_range: r.u8()? & 0x80 != 0 })
            }
            b"prof" | b"rICC" => Property::Profile(r.0),
            _ => Property::Other,
        },
        b"irot" => Property::Turn(r.u8()? & 3),
        b"imir" => Property::Mirror(if r.u8()? & 1 == 0 { Mirror::Vertical } else { Mirror::Horizontal }),
        b"auxC" => {
            r.version()?;
            let end = r.0.iter().position(|&b| b == 0).unwrap_or(r.0.len());
            Property::Auxiliary(&r.0[..end])
        }
        _ => Property::Other,
    })
}

impl<'a> Meta<'a> {
    fn parse(mut boxes: Reader<'a>) -> Result<Meta<'a>> {
        let mut meta = Meta::default();
        boxes.version()?;
        while let Some((tag, mut r)) = boxes.next_box()? {
            match &tag {
                b"pitm" => {
                    let (version, _) = r.version()?;
                    meta.primary = Some(if version == 0 { r.u16()?.into() } else { r.u32()? });
                }
                b"iinf" => meta.item_types(r)?,
                b"iloc" => meta.item_locations(r)?,
                b"iref" => meta.item_references(r)?,
                b"iprp" => {
                    while let Some((tag, mut r)) = r.next_box()? {
                        match &tag {
                            b"ipco" => {
                                while let Some((tag, r)) = r.next_box()? {
                                    meta.properties.push(property(tag, r)?);
                                }
                            }
                            b"ipma" => meta.item_properties(r)?,
                            _ => {}
                        }
                    }
                }
                b"idat" => meta.data = r.0,
                _ => {}
            }
        }
        Ok(meta)
    }

    fn item_types(&mut self, mut r: Reader<'a>) -> Result<()> {
        let (version, _) = r.version()?;
        r.number(if version == 0 { 2 } else { 4 })?;
        while let Some((tag, mut r)) = r.next_box()? {
            let (version, _) = r.version()?;
            if tag == *b"infe" && version >= 2 {
                let id = r.number(if version == 2 { 2 } else { 4 })? as u32;
                r.u16()?;
                self.types.push((id, r.tag()?));
            }
        }
        Ok(())
    }

    fn item_locations(&mut self, mut r: Reader<'a>) -> Result<()> {
        let (version, _) = r.version()?;
        let sizes = r.u16()?;
        let nibble = |shift: u16| usize::from(sizes >> shift & 15);
        let (offset, length, base, index) = (nibble(12), nibble(8), nibble(4), if version == 0 { 0 } else { nibble(0) });
        if [offset, length, base, index].iter().any(|&size| size > 8) {
            return Err(damaged("iloc box"));
        }
        let wide = if version < 2 { 2 } else { 4 };
        for _ in 0..r.number(wide)? {
            let id = r.number(wide)? as u32;
            let method = if version == 0 { 0 } else { r.u16()? & 15 };
            r.u16()?;
            let base = r.number(base)?;
            let mut extents = Vec::new();
            for _ in 0..r.u16()? {
                r.number(index)?;
                extents.push((base.saturating_add(r.number(offset)?), r.number(length)?));
                // With sizes of 0, the numbers take no bytes, and a count would not end at the box.
                if offset + length == 0 {
                    break;
                }
            }
            if method < 2 {
                self.locations.push(Location { id, in_meta: method == 1, extents });
            }
        }
        Ok(())
    }

    fn item_references(&mut self, mut r: Reader<'a>) -> Result<()> {
        let (version, _) = r.version()?;
        let wide = if version == 0 { 2 } else { 4 };
        while let Some((kind, mut r)) = r.next_box()? {
            let from = r.number(wide)? as u32;
            let to = (0..r.u16()?).map(|_| r.number(wide).map(|id| id as u32)).collect::<Result<_>>()?;
            self.references.push(Reference { kind, from, to });
        }
        Ok(())
    }

    fn item_properties(&mut self, mut r: Reader<'a>) -> Result<()> {
        let (version, flags) = r.version()?;
        for _ in 0..r.u32()? {
            let id = r.number(if version == 0 { 2 } else { 4 })? as u32;
            for _ in 0..r.u8()? {
                // The top bit marks a property that the reader must know.
                let index = if flags & 1 == 0 { u16::from(r.u8()? & 0x7f) } else { r.u16()? & 0x7fff };
                self.associations.push((id, index));
            }
        }
        Ok(())
    }

    fn properties_of(&self, id: u32) -> impl Iterator<Item = Property<'a>> {
        let indexes = self.associations.iter().filter(move |a| a.0 == id).map(|a| usize::from(a.1));
        indexes.filter_map(|index| self.properties.get(index.checked_sub(1)?).copied())
    }

    fn type_of(&self, id: u32) -> Option<[u8; 4]> {
        self.types.iter().find(|t| t.0 == id).map(|t| t.1)
    }

    fn bytes(&self, file: &'a [u8], id: u32) -> Result<Cow<'a, [u8]>> {
        let location = self.locations.iter().find(|l| l.id == id).ok_or_else(|| damaged("location of an item"))?;
        let source = if location.in_meta { self.data } else { file };
        let part = |&(offset, len): &(u64, u64)| {
            let rest = source.get(usize::try_from(offset).ok()?..)?;
            // A length of 0 means all data to the end.
            if len == 0 { Some(rest) } else { rest.get(..usize::try_from(len).ok()?) }
        };
        let parts: Vec<&[u8]> = location.extents.iter().map(part).collect::<Option<_>>().ok_or_else(|| damaged("location of an item"))?;
        // Extents can overlap, so a small file could ask for a large copy.
        if parts.len() > 1 && parts.iter().map(|p| p.len()).sum::<usize>() > source.len() {
            return Err(damaged("location of an item"));
        }
        Ok(match parts[..] {
            [one] => Cow::Borrowed(one),
            _ => Cow::Owned(parts.concat()),
        })
    }

    fn item(&self, file: &'a [u8], id: u32) -> Result<Item<'a>> {
        let kind = self.type_of(id).ok_or_else(|| damaged("type of an item"))?;
        let (mut width, mut height, mut full_range) = (0, 0, None);
        for property in self.properties_of(id) {
            match property {
                Property::Size(w, h) => (width, height) = (w, h),
                Property::Colors(colors) => full_range = Some(colors.full_range),
                _ => {}
            }
        }
        if kind != *b"grid" {
            crate::output::byte_len(width, height, 1)?;
            return Ok(Item { tiles: vec![self.bytes(file, id)?], codec: kind, grid: None, width, height, full_range });
        }
        let description = self.bytes(file, id)?;
        let mut r = Reader(&description);
        let (_, flags, rows, columns) = (r.u8()?, r.u8()?, u32::from(r.u8()?) + 1, u32::from(r.u8()?) + 1);
        let wide = if flags & 1 == 0 { 2 } else { 4 };
        let (width, height) = (r.number(wide)? as u32, r.number(wide)? as u32);
        crate::output::byte_len(width, height, 1)?;
        let tiles = self.references.iter().find(|r| r.kind == *b"dimg" && r.from == id).map(|r| &r.to[..]).unwrap_or_default();
        if tiles.len() != (rows * columns) as usize {
            return Err(damaged("grid of the picture"));
        }
        let codec = self.type_of(tiles[0]).ok_or_else(|| damaged("type of an item"))?;
        let tiles = tiles.iter().map(|&tile| self.bytes(file, tile)).collect::<Result<_>>()?;
        Ok(Item { tiles, codec, grid: Some((columns, rows)), width, height, full_range })
    }

    fn is_alpha(&self, id: u32) -> bool {
        self.properties_of(id).any(|property| {
            let Property::Auxiliary(kind) = property else { return false };
            kind == b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha" || kind == b"urn:mpeg:hevc:2015:auxid:1"
        })
    }
}

fn meta(file: &[u8]) -> Result<Meta<'_>> {
    let mut boxes = Reader(file);
    loop {
        match boxes.next_box()? {
            Some((tag, r)) if tag == *b"meta" => return Meta::parse(r),
            Some(_) => {}
            None => return Err(Error::Unsupported("the AVIF file has no still picture".into())),
        }
    }
}

/// The properties of the primary picture that image-util does not apply.
#[derive(Debug, Default)]
pub(crate) struct Primary<'a> {
    pub profile: Option<&'a [u8]>,
    pub colors: Option<Colors>,
    pub orientation: Orientation,
    /// The size before the turn.
    pub size: Option<(u32, u32)>,
}

/// Reads the properties of the primary picture. A damaged container gives no properties.
pub(crate) fn primary(file: &[u8]) -> Primary<'_> {
    let mut primary = Primary::default();
    let Ok(meta) = meta(file) else { return primary };
    for property in meta.primary.into_iter().flat_map(|id| meta.properties_of(id)) {
        match property {
            Property::Size(width, height) => primary.size = Some((width, height)),
            Property::Profile(profile) => primary.profile = Some(profile),
            Property::Colors(colors) => primary.colors = Some(colors),
            Property::Turn(turns) => primary.orientation.turns = turns,
            Property::Mirror(mirror) => primary.orientation.mirror = Some(mirror),
            _ => {}
        }
    }
    // A grid can have the profile only at its tiles.
    if primary.profile.is_none() {
        primary.profile =
            meta.properties.iter().find_map(|property| if let Property::Profile(profile) = *property { Some(profile) } else { None });
    }
    primary
}

/// Finds the primary picture and its alpha picture.
pub(crate) fn parse(file: &[u8]) -> Result<Parsed<'_>> {
    let meta = meta(file)?;
    let primary = meta.primary.ok_or_else(|| damaged("primary item"))?;
    let color = meta.item(file, primary)?;
    let alpha = meta.references.iter().find(|r| r.kind == *b"auxl" && r.to.contains(&primary) && meta.is_alpha(r.from)).map(|r| r.from);
    let premultiplied =
        alpha.is_some_and(|id| meta.references.iter().any(|r| r.kind == *b"prem" && r.from == primary && r.to.contains(&id)));
    let (mut colors, mut profile, mut orientation) = (None, None, Orientation::default());
    for property in meta.properties_of(primary) {
        match property {
            Property::Colors(value) => colors = Some(value),
            Property::Profile(value) => profile = Some(value),
            Property::Turn(turns) => orientation.turns = turns,
            Property::Mirror(mirror) => orientation.mirror = Some(mirror),
            _ => {}
        }
    }
    let alpha = alpha.map(|id| meta.item(file, id)).transpose()?;
    Ok(Parsed { color, alpha, premultiplied, colors, profile, orientation })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_files_give_errors() {
        assert!(parse(b"").is_err());
        assert!(parse(b"\0\0\0\x08meta").is_err());
        assert!(parse(b"\0\0\0\x03meta").is_err());
        assert!(parse(b"\0\0\0\x01meta\0\0\0\0\0\0\0\x02").is_err());
    }

    #[test]
    fn properties_of_heic() {
        for (turns, mirror, file) in [
            (2, None, &include_bytes!("../tests/images/turned-3.heic")[..]),
            (3, Some(Mirror::Horizontal), include_bytes!("../tests/images/turned-5.heic")),
            (3, None, include_bytes!("../tests/images/turned-6.heic")),
        ] {
            let primary = primary(file);
            assert_eq!(primary.orientation, Orientation { turns, mirror });
            assert_eq!(primary.size, Some((128, 96)));
            assert!(primary.profile.is_none());
        }
        assert!(primary(include_bytes!("../tests/images/profile.heic")).profile.is_some());
    }
}
