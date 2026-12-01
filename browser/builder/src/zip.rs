//! A small zip reader/writer, enough for Firefox's omni.ja archives and the
//! installer's payload. Unchanged entries are copied without recompressing,
//! and archives are reproducible (fixed timestamps).

use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;

const SIG_LOCAL: u32 = 0x04034b50;
const SIG_CENTRAL: u32 = 0x02014b50;
const SIG_END: u32 = 0x06054b50;

pub struct Entry {
    pub name: String,
    method: u16,
    crc: u32,
    size: u32,
    /// Compressed bytes as stored in the archive.
    raw: Option<Vec<u8>>,
    /// Uncompressed bytes, once read or set.
    data: Option<Vec<u8>>,
    pub mode: u32,
}

impl Entry {
    pub fn new(name: &str, data: Vec<u8>) -> Self {
        let mut entry = Entry { name: name.to_string(), method: 8, crc: 0, size: 0, raw: None, data: None, mode: 0 };
        entry.set(data);
        entry
    }

    pub fn data(&mut self) -> Result<&[u8]> {
        if self.data.is_none() {
            let raw = self.raw.as_deref().unwrap_or_default();
            let data = match self.method {
                0 => raw.to_vec(),
                8 => {
                    let mut out = Vec::with_capacity(self.size as usize);
                    DeflateDecoder::new(raw).read_to_end(&mut out)?;
                    out
                }
                m => bail!("{}: unsupported compression method {m}", self.name),
            };
            self.data = Some(data);
        }
        Ok(self.data.as_deref().unwrap())
    }

    pub fn text(&mut self) -> Result<String> {
        Ok(String::from_utf8_lossy(self.data()?).into_owned())
    }

    pub fn set(&mut self, data: impl Into<Vec<u8>>) {
        let data = data.into();
        self.crc = crc32fast::hash(&data);
        self.size = data.len() as u32;
        self.raw = None;
        self.data = Some(data);
    }
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The entries of a zip archive, in archive order.
pub fn read_zip(buf: &[u8]) -> Result<Vec<Entry>> {
    let floor = buf.len().saturating_sub(65557);
    let end = (floor..=buf.len().saturating_sub(22)).rev().find(|&i| u32_at(buf, i) == SIG_END).context("not a zip archive (no end record)")?;
    let count = u16_at(buf, end + 10) as usize;
    let mut offset = u32_at(buf, end + 16) as usize;
    // Mozilla's optimized jars keep the central directory near the start; the
    // end record still points at it, but check the signature to be sure.
    if offset + 4 > buf.len() || u32_at(buf, offset) != SIG_CENTRAL {
        offset = buf.windows(4).position(|w| w == [0x50, 0x4b, 0x01, 0x02]).context("no central directory")?;
    }
    let mut entries = Vec::with_capacity(count);
    for i in 0..count {
        if u32_at(buf, offset) != SIG_CENTRAL {
            bail!("bad central directory entry {i}");
        }
        let made_by = u16_at(buf, offset + 4);
        let flags = u16_at(buf, offset + 8);
        let method = u16_at(buf, offset + 10);
        let crc = u32_at(buf, offset + 16);
        let comp_size = u32_at(buf, offset + 20) as usize;
        let size = u32_at(buf, offset + 24);
        let name_len = u16_at(buf, offset + 28) as usize;
        let extra_len = u16_at(buf, offset + 30) as usize;
        let comment_len = u16_at(buf, offset + 32) as usize;
        let external = u32_at(buf, offset + 38);
        let local = u32_at(buf, offset + 42) as usize;
        let name_bytes = &buf[offset + 46..offset + 46 + name_len];
        let name = if flags & 0x800 != 0 { String::from_utf8_lossy(name_bytes).into_owned() } else { name_bytes.iter().map(|&b| b as char).collect() };
        offset += 46 + name_len + extra_len + comment_len;
        if u32_at(buf, local) != SIG_LOCAL {
            bail!("{name}: bad local header");
        }
        let start = local + 30 + u16_at(buf, local + 26) as usize + u16_at(buf, local + 28) as usize;
        let mode = if made_by >> 8 == 3 { external >> 16 } else { 0 };
        entries.push(Entry { name, method, crc, size, raw: Some(buf[start..start + comp_size].to_vec()), data: None, mode });
    }
    Ok(entries)
}

pub fn find<'a>(entries: &'a mut [Entry], name: &str) -> Option<&'a mut Entry> {
    entries.iter_mut().find(|e| e.name == name)
}

// DOS date/time for 2010-01-01 00:00, so archives are reproducible.
const DOS_TIME: u16 = 0;
const DOS_DATE: u16 = ((2010 - 1980) << 9) | (1 << 5) | 1;

struct Central {
    name: Vec<u8>,
    method: u16,
    crc: u32,
    comp_size: u32,
    size: u32,
    offset: u32,
    mode: u32,
}

/// Writes zip entries one at a time.
pub struct ZipWriter<W: Write> {
    out: W,
    position: u64,
    central: Vec<Central>,
    level: u32,
}

impl<W: Write> ZipWriter<W> {
    pub fn new(out: W, level: u32) -> Self {
        ZipWriter { out, position: 0, central: Vec::new(), level }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.out.write_all(bytes)?;
        self.position += bytes.len() as u64;
        Ok(())
    }

    pub fn add(&mut self, entry: &mut Entry) -> Result<()> {
        if entry.raw.is_none() {
            let data = entry.data()?.to_vec();
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::new(self.level));
            encoder.write_all(&data)?;
            let deflated = encoder.finish()?;
            if deflated.len() < data.len() {
                entry.method = 8;
                entry.raw = Some(deflated);
            } else {
                entry.method = 0;
                entry.raw = Some(data);
            }
        }
        let raw = entry.raw.as_ref().unwrap();
        let name = entry.name.as_bytes().to_vec();
        let mut header = [0u8; 30];
        header[0..4].copy_from_slice(&SIG_LOCAL.to_le_bytes());
        header[4..6].copy_from_slice(&20u16.to_le_bytes());
        header[6..8].copy_from_slice(&0x800u16.to_le_bytes());
        header[8..10].copy_from_slice(&entry.method.to_le_bytes());
        header[10..12].copy_from_slice(&DOS_TIME.to_le_bytes());
        header[12..14].copy_from_slice(&DOS_DATE.to_le_bytes());
        header[14..18].copy_from_slice(&entry.crc.to_le_bytes());
        header[18..22].copy_from_slice(&(raw.len() as u32).to_le_bytes());
        header[22..26].copy_from_slice(&entry.size.to_le_bytes());
        header[26..28].copy_from_slice(&(name.len() as u16).to_le_bytes());
        if self.position > u32::MAX as u64 {
            bail!("archive larger than 4 GB");
        }
        let central = Central {
            name: name.clone(),
            method: entry.method,
            crc: entry.crc,
            comp_size: raw.len() as u32,
            size: entry.size,
            offset: self.position as u32,
            mode: entry.mode,
        };
        let raw = raw.clone();
        self.write(&header)?;
        self.write(&name)?;
        self.write(&raw)?;
        self.central.push(central);
        Ok(())
    }

    pub fn finish(mut self) -> Result<W> {
        let cd_start = self.position;
        let central = std::mem::take(&mut self.central);
        for c in &central {
            let mut record = [0u8; 46];
            record[0..4].copy_from_slice(&SIG_CENTRAL.to_le_bytes());
            record[4..6].copy_from_slice(&20u16.to_le_bytes());
            record[6..8].copy_from_slice(&20u16.to_le_bytes());
            record[8..10].copy_from_slice(&0x800u16.to_le_bytes());
            record[10..12].copy_from_slice(&c.method.to_le_bytes());
            record[12..14].copy_from_slice(&DOS_TIME.to_le_bytes());
            record[14..16].copy_from_slice(&DOS_DATE.to_le_bytes());
            record[16..20].copy_from_slice(&c.crc.to_le_bytes());
            record[20..24].copy_from_slice(&c.comp_size.to_le_bytes());
            record[24..28].copy_from_slice(&c.size.to_le_bytes());
            record[28..30].copy_from_slice(&(c.name.len() as u16).to_le_bytes());
            if c.mode != 0 {
                record[4..6].copy_from_slice(&((3u16 << 8) | 20).to_le_bytes());
                record[38..42].copy_from_slice(&(c.mode << 16).to_le_bytes());
            }
            record[42..46].copy_from_slice(&c.offset.to_le_bytes());
            self.write(&record)?;
            self.write(&c.name)?;
        }
        let mut end = [0u8; 22];
        end[0..4].copy_from_slice(&SIG_END.to_le_bytes());
        end[8..10].copy_from_slice(&(central.len() as u16).to_le_bytes());
        end[10..12].copy_from_slice(&(central.len() as u16).to_le_bytes());
        end[12..16].copy_from_slice(&((self.position - cd_start) as u32).to_le_bytes());
        end[16..20].copy_from_slice(&(cd_start as u32).to_le_bytes());
        self.write(&end)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

pub fn write_zip(file: &Path, entries: &mut [Entry], level: u32) -> Result<()> {
    let mut writer = ZipWriter::new(BufWriter::new(File::create(file)?), level);
    for entry in entries.iter_mut() {
        writer.add(entry)?;
    }
    writer.finish()?;
    Ok(())
}

/// Zips a folder file by file, without holding the archive in memory.
/// Returns the number of files written.
pub fn zip_directory(dir: &Path, out: impl Write, level: u32) -> Result<usize> {
    let mut files = Vec::new();
    fn walk(abs: &Path, rel: &str, files: &mut Vec<(std::path::PathBuf, String)>) -> Result<()> {
        let mut items: Vec<_> = std::fs::read_dir(abs)?.collect::<Result<_, _>>()?;
        items.sort_by_key(|e| e.file_name());
        for item in items {
            let name = item.file_name().to_string_lossy().into_owned();
            let child_rel = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            if item.file_type()?.is_dir() {
                walk(&item.path(), &child_rel, files)?;
            } else {
                files.push((item.path(), child_rel));
            }
        }
        Ok(())
    }
    walk(dir, "", &mut files)?;
    let mut writer = ZipWriter::new(out, level);
    for (abs, rel) in &files {
        let mut entry = Entry::new(rel, std::fs::read(abs)?);
        writer.add(&mut entry)?;
    }
    writer.finish()?;
    Ok(files.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut entries = [Entry::new("a.txt", b"hello hello hello hello".to_vec()), Entry::new("dir/b.bin", vec![1, 2, 3])];
        let mut writer = ZipWriter::new(Vec::new(), 9);
        for e in entries.iter_mut() {
            writer.add(e).unwrap();
        }
        let bytes = writer.finish().unwrap();
        let mut back = read_zip(&bytes).unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].text().unwrap(), "hello hello hello hello");
        assert_eq!(back[1].data().unwrap(), &[1, 2, 3]);
    }
}
