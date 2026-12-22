use anyhow::{Result, anyhow, bail};
use std::collections::HashMap;

pub struct Entry {
    pub name: String,
    pub mode: u32,
    pub data: Vec<u8>,
}

impl Entry {
    pub fn is_symlink(&self) -> bool {
        self.mode & 0o170000 == 0o120000
    }

    pub fn is_regular(&self) -> bool {
        self.mode & 0o170000 == 0o100000
    }
}

fn field(header: &[u8], index: usize) -> Result<u32> {
    let text = std::str::from_utf8(&header[6 + index * 8..14 + index * 8])?;
    Ok(u32::from_str_radix(text, 16)?)
}

fn align(value: usize) -> usize {
    (value + 3) & !3
}

pub fn parse(bytes: &[u8]) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    let mut links: HashMap<(u32, u32, u32), Vec<usize>> = HashMap::new();
    let mut position = 0;
    loop {
        let header = bytes.get(position..position + 110).ok_or_else(|| anyhow!("the cpio data ends too soon"))?;
        if &header[..6] != b"070701" {
            bail!("the cpio magic is {:?}", &header[..6]);
        }
        let (ino, mode, nlink, size) = (field(header, 0)?, field(header, 1)?, field(header, 4)?, field(header, 6)? as usize);
        let (major, minor, name_size) = (field(header, 7)?, field(header, 8)?, field(header, 11)? as usize);
        let name_start = position + 110;
        let name = std::str::from_utf8(&bytes[name_start..name_start + name_size - 1])?.to_string();
        let data_start = align(name_start + name_size);
        if name == "TRAILER!!!" {
            break;
        }
        let data = bytes[data_start..data_start + size].to_vec();
        position = align(data_start + size);
        if nlink > 1 {
            links.entry((major, minor, ino)).or_default().push(entries.len());
        }
        entries.push(Entry { name, mode, data });
    }
    for members in links.values() {
        let source = members.iter().find(|&&index| !entries[index].data.is_empty()).copied();
        if let Some(source) = source {
            let data = entries[source].data.clone();
            for &index in members {
                if entries[index].data.is_empty() {
                    entries[index].data = data.clone();
                }
            }
        }
    }
    Ok(entries)
}
