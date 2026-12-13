//! A .deb written in one piece, the same bytes every time: sorted names, one fixed time, root as owner, a fixed compression.
use std::collections::BTreeMap;
use std::io::Write;

use anyhow::Result;
use md5::{Digest, Md5};

/// What a file of the package is.
pub enum Entry {
    File { data: Vec<u8>, executable: bool },
    Symlink(String),
}

pub struct Deb {
    pub control: String,
    /// path inside the package, without a leading "./" or "/"
    pub files: BTreeMap<String, Entry>,
    /// seconds since the epoch: every time stamp of the package (SOURCE_DATE_EPOCH)
    pub mtime: u64,
}

fn xz(data: &[u8]) -> Result<Vec<u8>> {
    let mut e = xz2::write::XzEncoder::new(Vec::new(), 6);
    e.write_all(data)?;
    Ok(e.finish()?)
}

fn header(kind: tar::EntryType, mode: u32, size: u64, mtime: u64) -> tar::Header {
    let mut h = tar::Header::new_gnu();
    h.set_entry_type(kind);
    h.set_mode(mode);
    h.set_size(size);
    h.set_mtime(mtime);
    h.set_uid(0);
    h.set_gid(0);
    let _ = h.set_username("root");
    let _ = h.set_groupname("root");
    h
}

impl Deb {
    /// The package as the bytes of the .deb file.
    pub fn build(&self) -> Result<Vec<u8>> {
        // data.tar: every directory above a file, then the files, in the order of their names
        let mut all: BTreeMap<String, Option<&Entry>> = BTreeMap::new();
        for (path, entry) in &self.files {
            let mut parts: Vec<&str> = path.split('/').collect();
            parts.pop();
            let mut dir = String::new();
            for p in parts {
                dir = format!("{dir}{p}/");
                all.entry(dir.clone()).or_insert(None);
            }
            all.insert(path.clone(), Some(entry));
        }
        let mut data = tar::Builder::new(Vec::new());
        let mut md5s = String::new();
        let mut size_bytes = 0u64;
        for (path, entry) in &all {
            let name = format!("./{path}");
            match entry {
                None => {
                    let mut h = header(tar::EntryType::Directory, 0o755, 0, self.mtime);
                    data.append_data(&mut h, &name, std::io::empty())?;
                }
                Some(Entry::File { data: bytes, executable }) => {
                    let mut h = header(tar::EntryType::Regular, if *executable { 0o755 } else { 0o644 }, bytes.len() as u64, self.mtime);
                    data.append_data(&mut h, &name, bytes.as_slice())?;
                    md5s.push_str(&format!("{:x}  {path}\n", Md5::digest(bytes)));
                    size_bytes += bytes.len() as u64;
                }
                Some(Entry::Symlink(target)) => {
                    let mut h = header(tar::EntryType::Symlink, 0o777, 0, self.mtime);
                    data.append_link(&mut h, &name, target)?;
                }
            }
        }
        let data_tar = xz(&data.into_inner()?)?;

        // control.tar: control (with Installed-Size) and md5sums
        let control = format!("{}Installed-Size: {}\n", self.control.trim_end_matches('\n').to_string() + "\n", size_bytes.div_ceil(1024));
        let mut ctl = tar::Builder::new(Vec::new());
        for (name, bytes) in [("./control", control.as_bytes()), ("./md5sums", md5s.as_bytes())] {
            let mut h = header(tar::EntryType::Regular, 0o644, bytes.len() as u64, self.mtime);
            ctl.append_data(&mut h, name, bytes)?;
        }
        let control_tar = xz(&ctl.into_inner()?)?;

        let mut out = ar::Builder::new(Vec::new());
        for (name, bytes) in [("debian-binary", b"2.0\n".to_vec()), ("control.tar.xz", control_tar), ("data.tar.xz", data_tar)] {
            let mut h = ar::Header::new(name.as_bytes().to_vec(), bytes.len() as u64);
            h.set_mtime(self.mtime);
            h.set_uid(0);
            h.set_gid(0);
            h.set_mode(0o100644);
            out.append(&h, bytes.as_slice())?;
        }
        Ok(out.into_inner()?)
    }
}
