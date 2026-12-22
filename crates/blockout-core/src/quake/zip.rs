//! Just enough of the zip format to take a level out of a `.pk3` file.

use std::io::{Read, Seek, SeekFrom};

use anyhow::{Context as _, Result, bail};

/// The largest file taken out. The game's levels are up to about 10 MB.
const LARGEST: usize = 256 << 20;

struct Entry {
    name: String,
    method: u16,
    packed: usize,
    size: usize,
    at: usize,
}

/// A zip file, of which only the parts asked for are read: the game's own
/// is half a gigabyte.
pub struct Zip<R> {
    from: R,
    len: usize,
    entries: Vec<Entry>,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    let v = b.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(v.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    let v = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(v.try_into().ok()?) as usize)
}

/// `size` bytes of a file of `len`, from `at`.
fn part<R: Read + Seek>(from: &mut R, len: usize, at: usize, size: usize) -> Result<Vec<u8>> {
    if at.checked_add(size).is_none_or(|end| end > len) {
        bail!("the file is cut short");
    }
    let mut out = vec![0; size];
    from.seek(SeekFrom::Start(at as u64))?;
    from.read_exact(&mut out)?;
    Ok(out)
}

impl<R: Read + Seek> Zip<R> {
    pub fn open(mut from: R) -> Result<Self> {
        let len = from.seek(SeekFrom::End(0))? as usize;
        // The list of files is at the end, found through its last record.
        let last = len.min(22 + 65_536);
        let bytes = part(&mut from, len, len - last, last)?;
        let end = (0..bytes.len().saturating_sub(21))
            .rev()
            .find(|&i| bytes[i..].starts_with(b"PK\x05\x06"))
            .context("not a zip file")?;
        let list = (|| Some((u32_at(&bytes, end + 12)?, u32_at(&bytes, end + 16)?)))();
        let count = u16_at(&bytes, end + 10);
        let bytes = match list {
            Some((size, at)) => part(&mut from, len, at, size),
            None => bail!("the zip file's list of files is damaged"),
        }
        .context("the zip file's list of files is damaged")?;
        let entries = (|| {
            let bytes = &bytes[..];
            let mut at = 0;
            let mut out = Vec::new();
            for _ in 0..count? {
                if !bytes.get(at..)?.starts_with(b"PK\x01\x02") {
                    return None;
                }
                let [name, extra, comment] =
                    [28, 30, 32].map(|o| u16_at(bytes, at + o).map(usize::from));
                let (name, extra, comment) = (name?, extra?, comment?);
                out.push(Entry {
                    name: String::from_utf8_lossy(bytes.get(at + 46..at + 46 + name)?).into(),
                    method: u16_at(bytes, at + 10)?,
                    packed: u32_at(bytes, at + 20)?,
                    size: u32_at(bytes, at + 24)?,
                    at: u32_at(bytes, at + 42)?,
                });
                at += 46 + name + extra + comment;
            }
            Some(out)
        })()
        .context("the zip file's list of files is damaged")?;
        Ok(Self { from, len, entries })
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|e| e.name.as_str())
    }

    pub fn read(&mut self, name: &str) -> Result<Vec<u8>> {
        let e = self
            .entries
            .iter()
            .find(|e| e.name == name)
            .with_context(|| format!("no file is named {name:?}"))?;
        if e.size > LARGEST {
            bail!("{name} is too large");
        }
        let short = || format!("{name} is cut short");
        let head = part(&mut self.from, self.len, e.at, 30).with_context(short)?;
        let [names, extra] = [26, 28].map(|at| u16_at(&head, at).map_or(0, usize::from));
        let from = e.at + 30 + names + extra;
        let packed = part(&mut self.from, self.len, from, e.packed).with_context(short)?;
        let out = match e.method {
            0 => packed,
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(&packed, e.size)
                .map_err(|err| anyhow::anyhow!("{name} is damaged: {err}"))?,
            m => bail!("{name} is packed in a way this does not read ({m})"),
        };
        if out.len() != e.size {
            bail!("{name} is damaged");
        }
        Ok(out)
    }
}
