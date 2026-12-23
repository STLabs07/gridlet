use std::collections::HashMap;
use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;

use super::IoError;

const MAX_ENTRY_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB per XML entry safety cap

#[derive(Debug, Clone)]
pub struct ZipEntryInfo {
    pub name: String,
    pub method: u16,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub local_header_offset: u64,
    pub crc32: u32,
}

pub struct ZipReader<'a> {
    data: &'a [u8],
    entries: HashMap<String, ZipEntryInfo>,
    order: Vec<String>,
}

impl<'a> ZipReader<'a> {
    pub fn open(data: &'a [u8]) -> Result<Self, IoError> {
        if data.len() < 22 {
            return Err(IoError::Corrupt("File is too small to be a valid ZIP archive".into()));
        }
        // Locate End of Central Directory record (EOCD: 0x06054b50)
        let search_start = data.len().saturating_sub(65_557);
        let mut eocd_pos = None;
        let mut i = data.len() - 22;
        loop {
            if data[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
                let comment_len = u16_le(data, i + 20) as usize;
                if i + 22 + comment_len == data.len() {
                    eocd_pos = Some(i);
                    break;
                }
            }
            if i == search_start {
                break;
            }
            i -= 1;
        }
        let eocd = eocd_pos.ok_or_else(|| IoError::Corrupt("ZIP end-of-central-directory not found".into()))?;
        let mut cd_entries = u16_le(data, eocd + 10) as u64;
        let mut cd_size = u32_le(data, eocd + 12) as u64;
        let mut cd_offset = u32_le(data, eocd + 16) as u64;

        // Basic ZIP64 EOCD locator support
        if (cd_entries == 0xffff || cd_size == 0xffff_ffff || cd_offset == 0xffff_ffff) && eocd >= 20 {
            let loc = eocd - 20;
            if data[loc..loc + 4] == [0x50, 0x4b, 0x06, 0x07] {
                let z64_off = u64_le(data, loc + 8) as usize;
                if z64_off + 56 <= data.len() && data[z64_off..z64_off + 4] == [0x50, 0x4b, 0x06, 0x06] {
                    cd_entries = u64_le(data, z64_off + 32);
                    cd_size = u64_le(data, z64_off + 40);
                    cd_offset = u64_le(data, z64_off + 48);
                }
            }
        }

        let cd_start = usize::try_from(cd_offset)
            .map_err(|_| IoError::Corrupt("Invalid ZIP central directory offset".into()))?;
        let cd_end = cd_start
            .checked_add(usize::try_from(cd_size).map_err(|_| IoError::Corrupt("Invalid ZIP CD size".into()))?)
            .ok_or_else(|| IoError::Corrupt("ZIP central directory overflows file".into()))?;
        if cd_end > data.len() {
            return Err(IoError::Corrupt("Truncated ZIP central directory".into()));
        }

        let mut pos = cd_start;
        let mut entries = HashMap::new();
        let mut order = Vec::new();
        for _ in 0..cd_entries {
            if pos + 46 > data.len() || data[pos..pos + 4] != [0x50, 0x4b, 0x01, 0x02] {
                break;
            }
            let method = u16_le(data, pos + 10);
            let crc32 = u32_le(data, pos + 16);
            let mut comp_size = u32_le(data, pos + 20) as u64;
            let mut uncomp_size = u32_le(data, pos + 24) as u64;
            let name_len = u16_le(data, pos + 28) as usize;
            let extra_len = u16_le(data, pos + 30) as usize;
            let comment_len = u16_le(data, pos + 32) as usize;
            let mut local_off = u32_le(data, pos + 42) as u64;

            let name_start = pos + 46;
            let extra_start = name_start + name_len;
            let next_pos = extra_start + extra_len + comment_len;
            if next_pos > data.len() {
                return Err(IoError::Corrupt("Truncated ZIP entry metadata".into()));
            }
            let raw_name = String::from_utf8_lossy(&data[name_start..extra_start]);
            let name = normalize_zip_path(&raw_name);

            // Parse ZIP64 extra field if needed
            if uncomp_size == 0xffff_ffff || comp_size == 0xffff_ffff || local_off == 0xffff_ffff {
                let mut ep = extra_start;
                while ep + 4 <= extra_start + extra_len {
                    let hdr_id = u16_le(data, ep);
                    let fsz = u16_le(data, ep + 2) as usize;
                    ep += 4;
                    if ep + fsz > extra_start + extra_len {
                        break;
                    }
                    if hdr_id == 0x0001 {
                        let mut p = ep;
                        if uncomp_size == 0xffff_ffff && p + 8 <= ep + fsz {
                            uncomp_size = u64_le(data, p);
                            p += 8;
                        }
                        if comp_size == 0xffff_ffff && p + 8 <= ep + fsz {
                            comp_size = u64_le(data, p);
                            p += 8;
                        }
                        if local_off == 0xffff_ffff && p + 8 <= ep + fsz {
                            local_off = u64_le(data, p);
                        }
                        break;
                    }
                    ep += fsz;
                }
            }

            if !name.is_empty() && !name.ends_with('/') {
                order.push(name.clone());
                entries.insert(
                    name.clone(),
                    ZipEntryInfo {
                        name,
                        method,
                        compressed_size: comp_size,
                        uncompressed_size: uncomp_size,
                        local_header_offset: local_off,
                        crc32,
                    },
                );
            }
            pos = next_pos;
        }

        Ok(Self { data, entries, order })
    }

    pub fn entry_names(&self) -> &[String] {
        &self.order
    }

    pub fn contains(&self, path: &str) -> bool {
        let norm = normalize_zip_path(path);
        self.entries.contains_key(&norm)
    }

    pub fn read_entry(&self, path: &str) -> Result<Option<Vec<u8>>, IoError> {
        let norm = normalize_zip_path(path);
        let Some(info) = self.entries.get(&norm) else {
            return Ok(None);
        };
        if info.uncompressed_size > MAX_ENTRY_BYTES {
            return Err(IoError::Corrupt(format!(
                "ZIP entry '{}' exceeds safety size limit",
                info.name
            )));
        }
        let lho = usize::try_from(info.local_header_offset)
            .map_err(|_| IoError::Corrupt("Invalid local header offset".into()))?;
        if lho + 30 > self.data.len() || self.data[lho..lho + 4] != [0x50, 0x4b, 0x03, 0x04] {
            return Err(IoError::Corrupt(format!("Corrupt local header for '{}'", info.name)));
        }
        let name_len = u16_le(self.data, lho + 26) as usize;
        let extra_len = u16_le(self.data, lho + 28) as usize;
        let data_start = lho
            .checked_add(30 + name_len + extra_len)
            .ok_or_else(|| IoError::Corrupt("ZIP data offset overflow".into()))?;
        let comp_len = usize::try_from(info.compressed_size)
            .map_err(|_| IoError::Corrupt("Invalid compressed size".into()))?;
        let data_end = data_start
            .checked_add(comp_len)
            .ok_or_else(|| IoError::Corrupt("ZIP data range overflow".into()))?;
        if data_end > self.data.len() {
            return Err(IoError::Corrupt(format!("Truncated data for '{}'", info.name)));
        }
        let slice = &self.data[data_start..data_end];
        let out = match info.method {
            0 => slice.to_vec(),
            8 => {
                let mut decoder = DeflateDecoder::new(slice).take(MAX_ENTRY_BYTES + 1);
                let mut buf = Vec::with_capacity((info.uncompressed_size as usize).min(16 * 1024 * 1024));
                decoder
                    .read_to_end(&mut buf)
                    .map_err(|e| IoError::Corrupt(format!("Decompression error in '{}': {e}", info.name)))?;
                if buf.len() as u64 > MAX_ENTRY_BYTES {
                    return Err(IoError::Corrupt(format!(
                        "Decompressed entry '{}' exceeded safety cap",
                        info.name
                    )));
                }
                buf
            }
            m => {
                return Err(IoError::Corrupt(format!(
                    "Unsupported ZIP compression method {m} in '{}'",
                    info.name
                )));
            }
        };
        Ok(Some(out))
    }

    pub fn read_entry_string(&self, path: &str) -> Result<Option<String>, IoError> {
        match self.read_entry(path)? {
            Some(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
            None => Ok(None),
        }
    }
}

pub fn normalize_zip_path(path: &str) -> String {
    let p = path.replace('\\', "/");
    let p = p.trim_start_matches('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

struct WrittenEntry {
    name: Vec<u8>,
    method: u16,
    crc32: u32,
    comp_size: u32,
    uncomp_size: u32,
    local_offset: u32,
}

#[derive(Default)]
pub struct ZipWriter {
    buf: Vec<u8>,
    entries: Vec<WrittenEntry>,
}

impl ZipWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Write an entry uncompressed (required by ODF for `mimetype`).
    pub fn add_stored(&mut self, name: &str, data: &[u8]) -> Result<(), IoError> {
        self.add_inner(name, data, 0)
    }

    /// Write an entry with standard DEFLATE compression.
    pub fn add_deflated(&mut self, name: &str, data: &[u8]) -> Result<(), IoError> {
        self.add_inner(name, data, 8)
    }

    fn add_inner(&mut self, name: &str, data: &[u8], method: u16) -> Result<(), IoError> {
        let name_bytes = name.as_bytes().to_vec();
        let crc32 = crc32fast::hash(data);
        let uncomp_size = u32::try_from(data.len())
            .map_err(|_| IoError::Corrupt("ZIP entry exceeds 4 GiB".into()))?;
        let local_offset = u32::try_from(self.buf.len())
            .map_err(|_| IoError::Corrupt("ZIP archive exceeds 4 GiB".into()))?;

        let payload: Vec<u8> = if method == 8 {
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::fast());
            enc.write_all(data)
                .map_err(|e| IoError::Io(e.to_string()))?;
            enc.finish().map_err(|e| IoError::Io(e.to_string()))?
        } else {
            data.to_vec()
        };
        let comp_size = u32::try_from(payload.len())
            .map_err(|_| IoError::Corrupt("Compressed ZIP entry exceeds 4 GiB".into()))?;

        // Local file header (UTF-8 flag 0x0800)
        self.buf.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        push_u16(&mut self.buf, 20); // version needed
        push_u16(&mut self.buf, 0x0800); // UTF-8 filename flag
        push_u16(&mut self.buf, method);
        push_u16(&mut self.buf, 0); // mod time
        push_u16(&mut self.buf, 0x5421); // mod date (2022-01-01)
        push_u32(&mut self.buf, crc32);
        push_u32(&mut self.buf, comp_size);
        push_u32(&mut self.buf, uncomp_size);
        push_u16(&mut self.buf, name_bytes.len() as u16);
        push_u16(&mut self.buf, 0); // extra len
        self.buf.extend_from_slice(&name_bytes);
        self.buf.extend_from_slice(&payload);

        self.entries.push(WrittenEntry {
            name: name_bytes,
            method,
            crc32,
            comp_size,
            uncomp_size,
            local_offset,
        });
        Ok(())
    }

    pub fn finish(mut self) -> Result<Vec<u8>, IoError> {
        let cd_offset = u32::try_from(self.buf.len())
            .map_err(|_| IoError::Corrupt("ZIP archive exceeds 4 GiB".into()))?;
        for e in &self.entries {
            self.buf.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
            push_u16(&mut self.buf, 20); // version made by
            push_u16(&mut self.buf, 20); // version needed
            push_u16(&mut self.buf, 0x0800); // UTF-8 flag
            push_u16(&mut self.buf, e.method);
            push_u16(&mut self.buf, 0);
            push_u16(&mut self.buf, 0x5421);
            push_u32(&mut self.buf, e.crc32);
            push_u32(&mut self.buf, e.comp_size);
            push_u32(&mut self.buf, e.uncomp_size);
            push_u16(&mut self.buf, e.name.len() as u16);
            push_u16(&mut self.buf, 0); // extra len
            push_u16(&mut self.buf, 0); // comment len
            push_u16(&mut self.buf, 0); // disk number
            push_u16(&mut self.buf, 0); // internal attrs
            push_u32(&mut self.buf, 0); // external attrs
            push_u32(&mut self.buf, e.local_offset);
            self.buf.extend_from_slice(&e.name);
        }
        let cd_size = u32::try_from(self.buf.len() - cd_offset as usize)
            .map_err(|_| IoError::Corrupt("ZIP CD exceeds 4 GiB".into()))?;
        let count = u16::try_from(self.entries.len())
            .map_err(|_| IoError::Corrupt("Too many ZIP entries".into()))?;

        // End of central directory
        self.buf.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        push_u16(&mut self.buf, 0);
        push_u16(&mut self.buf, 0);
        push_u16(&mut self.buf, count);
        push_u16(&mut self.buf, count);
        push_u32(&mut self.buf, cd_size);
        push_u32(&mut self.buf, cd_offset);
        push_u16(&mut self.buf, 0);
        Ok(self.buf)
    }
}

fn u16_le(data: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([data[off], data[off + 1]])
}
fn u32_le(data: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}
fn u64_le(data: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        data[off],
        data[off + 1],
        data[off + 2],
        data[off + 3],
        data[off + 4],
        data[off + 5],
        data[off + 6],
        data[off + 7],
    ])
}
fn push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}
