//! sgl-cargo: Rust crates as packages of your own apt repository (see README.md).
mod deb;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use deb::{Deb, Entry};
use serde::Deserialize;

/// The revision of every crate package: the crate's version is in the name, the package itself is only ever rebuilt.
const REV: &str = "1~smallgearlab1";
const MAINTAINER: &str = "small-gear-lab <289302950+marie-222@users.noreply.github.com>";

#[derive(Parser)]
#[command(version, about = "Rust crates as packages of your own apt repository")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// One deb for each crate of a `cargo vendor` directory, and what an application needs to build from them
    Debs {
        /// the directory `cargo vendor` wrote
        #[arg(long)]
        vendor: PathBuf,
        /// the Cargo.lock of the application
        #[arg(long)]
        lock: PathBuf,
        /// the .cargo/config.toml that `cargo vendor` printed (its git sources are mapped again)
        #[arg(long)]
        config: PathBuf,
        /// where the debs go (with --app: OUT/crates, and the files of the application in OUT/apps/NAME)
        #[arg(long)]
        out: PathBuf,
        /// the application's name
        #[arg(long)]
        app: Option<String>,
        /// time stamp of the packages (default: SOURCE_DATE_EPOCH, else 1700000000)
        #[arg(long)]
        epoch: Option<u64>,
        /// <git address>=<name>: the crates of that git source are this application's own variant (patched): the packages are named +git<commit>-<name> and go to
        /// the directory sgl-git/<commit>-<name>, so that they do not meet the same crates of other applications. Can be given several times.
        #[arg(long = "variant-source", value_name = "URL=NAME")]
        variant_source: Vec<String>,
        /// a file with the names of the packages that the repository has already, one on each line: of those, no deb is made (the directory of the crate is not
        /// even read), but they are in build-depends.txt all the same. The same name is the same crate: a version of crates.io does not change, a git crate has its commit in its name.
        #[arg(long, value_name = "FILE")]
        have: Option<PathBuf>,
    },
}

#[derive(Deserialize)]
struct Lock {
    #[serde(default)]
    package: Vec<LockPackage>,
}
#[derive(Deserialize)]
struct LockPackage {
    name: String,
    version: String,
    source: Option<String>,
}
#[derive(Deserialize)]
struct Manifest {
    package: ManifestPackage,
}
#[derive(Deserialize)]
struct ManifestPackage {
    name: String,
    version: String,
    description: Option<String>,
    license: Option<String>,
    #[serde(rename = "license-file")]
    license_file: Option<String>,
    repository: Option<String>,
    homepage: Option<String>,
}

/// Where a crate of the lock file comes from.
#[derive(Clone, Debug, PartialEq)]
enum Source {
    Registry,
    Git { url: String, commit: String, id: String },
}

fn lock_sources(path: &Path) -> Result<BTreeMap<(String, String), Source>> {
    let lock: Lock = toml::from_str(&fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?)?;
    let mut out = BTreeMap::new();
    for p in lock.package {
        let Some(src) = p.source else { continue }; // a member of the workspace
        let source = if src.starts_with("registry+") || src.starts_with("sparse+") {
            Source::Registry
        } else if let Some(rest) = src.strip_prefix("git+") {
            let (url, commit) = rest.split_once('#').unwrap_or((rest, "0000000"));
            Source::Git { url: normalize_git_url(url.split('?').next().unwrap_or(url)), commit: commit.to_string(), id: unescape(url) }
        } else {
            continue;
        };
        out.insert((p.name, p.version), source);
    }
    Ok(out)
}

/// The lock file writes the address of a source percent-encoded (`?branch=feature%2Fcopy_clone`), `cargo vendor` writes it in its config as it is (`?branch=feature/copy_clone`):
/// the two are the same source. Without this the source of a crate that is taken from a branch with a slash in its name is left out of the config as "a source that no crate comes from".
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// One way of writing the address of a repository: the same commit is written `…/libcosmic`, `…/libcosmic.git` and `…/libcosmic/` in the lock files of different applications.
fn normalize_git_url(url: &str) -> String {
    let u = url.trim_end_matches('/');
    let u = u.strip_suffix(".git").unwrap_or(u).trim_end_matches('/');
    // `https://github.com/pop-os//cosmic-protocols` (as one lock file writes it) is the same repository as `…/pop-os/cosmic-protocols`
    match u.split_once("://") {
        Some((scheme, rest)) => {
            let mut path = rest.to_string();
            while path.contains("//") {
                path = path.replace("//", "/");
            }
            format!("{scheme}://{path}")
        }
        None => u.to_string(),
    }
}

/// Files that one `cargo vendor` writes and another does not (a `.gitignore` or `.gitattributes` of the crate's repository): left out, with their line
/// in `.cargo-checksum.json`, or the same crate vendored by two applications would be two different packages. Nothing builds from them.
fn is_noise(name: &str) -> bool {
    matches!(name, ".gitignore" | ".gitattributes")
}

fn package_name(name: &str, version: &str, key: Option<&str>) -> String {
    let base = format!("sgl-crate-{name}-{version}").to_lowercase().replace('_', "-");
    match key {
        Some(k) => format!("{base}+git{}", k.to_lowercase()),
        None => base,
    }
}

/// The key of the directory of a git crate: seven digits of the commit, and `-<variant>` for the sources that the application has its own variant of.
/// `variants`: (address of a git source, name); the address as the lock file writes it (with its ?rev=...) or the address of the repository.
fn key_of(source: &Source, variants: &[(String, String)]) -> Option<String> {
    let Source::Git { url, commit, id } = source else { return None };
    let c7 = &commit[..commit.len().min(7)];
    let strip = |a: &str| normalize_git_url(a.strip_prefix("git+").unwrap_or(a).split('?').next().unwrap_or(a));
    for (addr, name) in variants {
        let a = addr.strip_prefix("git+").unwrap_or(addr);
        if a == id || (!a.contains('?') && strip(a) == *url) {
            return Some(format!("{c7}-{name}"));
        }
    }
    Some(c7.to_string())
}

/// every file of a directory, by its path relative to it
fn collect(dir: &Path, prefix: &str, into: &mut BTreeMap<String, Entry>) -> Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().to_string();
        if is_noise(&name) {
            continue;
        }
        let path = format!("{prefix}/{name}");
        let kind = e.file_type()?;
        if kind.is_symlink() {
            into.insert(path, Entry::Symlink(fs::read_link(e.path())?.to_string_lossy().to_string()));
        } else if kind.is_dir() {
            collect(&e.path(), &path, into)?;
        } else if kind.is_file() {
            use std::os::unix::fs::PermissionsExt;
            let executable = e.metadata()?.permissions().mode() & 0o100 != 0;
            into.insert(path, Entry::File { data: fs::read(e.path())?, executable });
        }
    }
    Ok(())
}

/// The `.cargo-checksum.json` of a vendored crate in one form: without the "$comment" of newer cargo, keys in order, no spaces.
fn normalize_checksum(raw: &[u8]) -> Result<Vec<u8>> {
    let mut v: serde_json::Value = serde_json::from_slice(raw).context(".cargo-checksum.json is not JSON")?;
    if let Some(o) = v.as_object_mut() {
        o.remove("$comment");
        if let Some(files) = o.get_mut("files").and_then(|f| f.as_object_mut()) {
            files.retain(|path, _| !is_noise(path.rsplit('/').next().unwrap_or(path)));
        }
    }
    Ok(serde_json::to_vec(&v)?) // serde_json keeps keys sorted (a BTreeMap) unless "preserve_order" is on
}

fn make_deb(vendor_dir: &Path, manifest: &ManifestPackage, source: &Source, epoch: u64, variants: &[(String, String)]) -> Result<(String, Vec<u8>)> {
    let (name, version) = (&manifest.name, &manifest.version);
    let area = match source {
        Source::Git { .. } => "sgl-git",
        Source::Registry => "sgl-registry",
    };
    let key = key_of(source, variants);
    let pkg = package_name(name, version, key.as_deref());
    // the git crates of one commit are one `directory` source (sgl-git/<commit>): two commits of the same crate version (0.2.0 of cosmic-protocols at two
    // commits) cannot be told apart inside one directory source
    let dest = match &key {
        Some(k) => format!("{k}/{name}-{version}"),
        None => format!("{name}-{version}"),
    };
    let mut files = BTreeMap::new();
    collect(vendor_dir, &format!("usr/share/cargo/{area}/{dest}"), &mut files)?;
    // `cargo vendor` of different versions writes the same checksums in different words (newer ones add a "$comment"): one form, or the same crate
    // vendored by two applications would be two different packages
    let sum_path = format!("usr/share/cargo/{area}/{dest}/.cargo-checksum.json");
    if let Some(Entry::File { data, .. }) = files.get_mut(&sum_path) {
        *data = normalize_checksum(data)?;
    }

    let licence = manifest.license.clone().or(manifest.license_file.clone()).unwrap_or_else(|| "see the sources".into());
    let upstream = match source {
        Source::Git { url, .. } => url.clone(),
        Source::Registry => format!("https://crates.io/crates/{name}/{version}"),
    };
    let copyright = format!(
        "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/\nUpstream-Name: {name}\nSource: {upstream}\n\nFiles: *\nLicense: {licence}\n The licence is the one named in Cargo.toml (the SPDX expression above); the texts that the crate ships are in\n /usr/share/cargo/{area}/{dest}/.\n"
    );
    files.insert(format!("usr/share/doc/{pkg}/copyright"), Entry::File { data: copyright.into_bytes(), executable: false });

    let homepage = manifest.repository.clone().or(manifest.homepage.clone()).unwrap_or_default();
    let desc: String = manifest.description.clone().unwrap_or_else(|| format!("Rust crate {name}")).replace('\n', " ").trim().chars().take(70).collect();
    let from = match source {
        Source::Git { url, commit, .. } => format!(" from {url} at {commit}"),
        Source::Registry => " from crates.io".to_string(),
    };
    let mut control = format!("Package: {pkg}\nVersion: {REV}\nArchitecture: all\nMulti-Arch: foreign\nMaintainer: {MAINTAINER}\nSection: rust\nPriority: optional\n");
    if !homepage.is_empty() {
        control.push_str(&format!("Homepage: {homepage}\n"));
    }
    control.push_str(&format!(
        "Description: Rust crate {name} {version}, the source for cargo ({desc})\n The source of the crate {name} {version}{from}, as `cargo vendor` wrote it, for builds\n that take their crates from /usr/share/cargo/{area} (sgl-cargo).\n"
    ));
    let deb = Deb { control, files, mtime: epoch };
    Ok((pkg, deb.build()?))
}

/// The cargo vendor config with crates.io sent to the directory of the registry packages and every git source to the directory of its commit
/// (`commits`: the source as the lock file writes it, without the commit, to the first seven digits of the commit).
fn config_text(original: &str, commits: &BTreeMap<String, String>) -> String {
    let mut out = vec![
        "[source.crates-io]\nreplace-with = \"sgl-registry\"".to_string(),
        "[source.sgl-registry]\ndirectory = \"/usr/share/cargo/sgl-registry\"".to_string(),
    ];
    let mut stanzas: Vec<String> = Vec::new();
    for line in original.trim().lines() {
        if line.starts_with('[') {
            stanzas.push(String::new());
        }
        if let Some(s) = stanzas.last_mut() {
            s.push_str(line);
            s.push('\n');
        }
    }
    let (mut used, mut body) = (BTreeSet::new(), Vec::new());
    for s in stanzas {
        let s = s.trim_end().to_string();
        if s.starts_with("[source.\"git+") || s.starts_with("[source.\"https") {
            let head = s.lines().next().unwrap_or("");
            let key = head.trim_start_matches("[source.\"").trim_end_matches("\"]");
            let id = key.strip_prefix("git+").unwrap_or(key);
            let Some(c) = commits.get(id) else { continue }; // a source that no crate of the lock file comes from
            used.insert(c.clone());
            body.push(s.lines().map(|l| if l.starts_with("replace-with") { format!("replace-with = \"sgl-git-{c}\"") } else { l.to_string() }).collect::<Vec<_>>().join("\n"));
        } else if s.starts_with("[env]") {
            body.push(s);
        }
    }
    for c in &used {
        out.push(format!("[source.sgl-git-{c}]\ndirectory = \"/usr/share/cargo/sgl-git/{c}\""));
    }
    out.extend(body);
    out.join("\n\n") + "\n"
}

fn main() -> Result<()> {
    let Cli { cmd: Cmd::Debs { vendor, lock, config, out, app, epoch, variant_source, have } } = Cli::parse();
    let have: BTreeSet<String> = match &have {
        Some(f) => fs::read_to_string(f).with_context(|| format!("reading {}", f.display()))?.lines().map(|l| l.split_whitespace().next().unwrap_or("").to_string()).filter(|l| !l.is_empty()).collect(),
        None => BTreeSet::new(),
    };
    let mut skipped = 0usize;
    let variants: Vec<(String, String)> = variant_source
        .iter()
        .map(|v| v.rsplit_once('=').map(|(a, n)| (a.to_string(), n.to_string())).with_context(|| format!("--variant-source wants URL=NAME, not {v}")))
        .collect::<Result<_>>()?;
    let epoch = epoch
        .or_else(|| std::env::var("SOURCE_DATE_EPOCH").ok().and_then(|v| v.parse().ok()))
        .unwrap_or(1_700_000_000);
    let (crates_dir, app_dir) = match &app {
        Some(a) => (out.join("crates"), out.join("apps").join(a)),
        None => (out.clone(), out.clone()),
    };
    fs::create_dir_all(&crates_dir)?;
    fs::create_dir_all(&app_dir)?;
    let sources = lock_sources(&lock)?;
    let (mut deps, mut made, mut same, mut different, mut not_in_lock) = (BTreeSet::new(), 0, 0, 0, 0);
    let mut dirs: Vec<_> = fs::read_dir(&vendor)?.collect::<std::io::Result<_>>()?;
    dirs.sort_by_key(|d| d.file_name());
    for d in dirs {
        let dir = d.path();
        let Ok(text) = fs::read_to_string(dir.join("Cargo.toml")) else { continue };
        let manifest: Manifest = toml::from_str(&text).with_context(|| format!("{}", dir.display()))?;
        let key = (manifest.package.name.clone(), manifest.package.version.clone());
        let Some(source) = sources.get(&key) else {
            not_in_lock += 1;
            continue;
        };
        let pkg = package_name(&manifest.package.name, &manifest.package.version, key_of(source, &variants).as_deref());
        if have.contains(&pkg) {
            deps.insert(format!("{pkg} (= {REV}),"));
            skipped += 1;
            continue;
        }
        let (pkg, bytes) = make_deb(&dir, &manifest.package, source, epoch, &variants)?;
        let file = crates_dir.join(format!("{pkg}_{REV}_all.deb"));
        match fs::read(&file) {
            Ok(old) if old == bytes => same += 1,
            Ok(_) => {
                different += 1;
                eprintln!("DIFFERENT content for {pkg} (kept the first)");
            }
            Err(_) => {
                fs::write(&file, &bytes)?;
                made += 1;
            }
        }
        deps.insert(format!("{pkg} (= {REV}),"));
    }
    if sources.is_empty() {
        bail!("no crate in {}", lock.display());
    }
    fs::write(app_dir.join("build-depends.txt"), deps.iter().map(|d| format!("{d}\n")).collect::<String>())?;
    let commits: BTreeMap<String, String> = sources
        .values()
        .filter_map(|s| match s {
            Source::Git { id, .. } => key_of(s, &variants).map(|k| (id.clone(), k)),
            Source::Registry => None,
        })
        .collect();
    fs::write(app_dir.join("cargo-config.toml"), config_text(&fs::read_to_string(&config)?, &commits))?;
    println!(
        "{}: {} crates in the lock ({not_in_lock} in vendor/ but not in the lock); {made} new packages, {same} already there and the same, {skipped} in the repository already (not made again), {different} different",
        app.as_deref().unwrap_or(""),
        deps.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_carry_the_version_and_the_commit() {
        assert_eq!(package_name("Foo_Bar", "1.2.3", None), "sgl-crate-foo-bar-1.2.3");
        assert_eq!(package_name("libcosmic", "1.0.0", Some("0123456")), "sgl-crate-libcosmic-1.0.0+git0123456");
    }

    #[test]
    fn one_repository_is_written_one_way() {
        for u in ["https://github.com/pop-os/libcosmic", "https://github.com/pop-os/libcosmic.git", "https://github.com/pop-os/libcosmic/", "https://github.com/pop-os/libcosmic.git/"] {
            assert_eq!(normalize_git_url(u), "https://github.com/pop-os/libcosmic");
        }
    }

    #[test]
    fn checksum_json_has_one_form() {
        let old = br#"{"files":{"b":"2","a":"1"},"package":"p"}"#;
        let new = br#"{"$comment":"This file only protects against accidental modifications.","package":"p","files":{"a":"1","b":"2"}}"#;
        assert_eq!(normalize_checksum(old).unwrap(), normalize_checksum(new).unwrap());
        assert_eq!(normalize_checksum(old).unwrap(), br#"{"files":{"a":"1","b":"2"},"package":"p"}"#.to_vec());
    }

    #[test]
    fn config_sends_crates_io_to_the_registry_and_every_git_source_to_the_directory_of_its_commit() {
        let original = "[source.crates-io]\nreplace-with = \"vendored-sources\"\n\n[source.\"git+https://example.org/x.git\"]\ngit = \"https://example.org/x.git\"\nreplace-with = \"vendored-sources\"\n\n[source.\"git+https://example.org/unused\"]\ngit = \"https://example.org/unused\"\nreplace-with = \"vendored-sources\"\n\n[source.vendored-sources]\ndirectory = \"vendor\"\n\n[env]\nGIT_HASH = \"abc\"\n";
        let mut commits = BTreeMap::new();
        commits.insert("https://example.org/x.git".to_string(), "abcdef0".to_string());
        let out = config_text(original, &commits);
        assert!(out.contains("[source.crates-io]\nreplace-with = \"sgl-registry\""));
        assert!(out.contains("[source.\"git+https://example.org/x.git\"]\ngit = \"https://example.org/x.git\"\nreplace-with = \"sgl-git-abcdef0\""));
        assert!(out.contains("[source.sgl-git-abcdef0]\ndirectory = \"/usr/share/cargo/sgl-git/abcdef0\""));
        assert!(!out.contains("vendored-sources"));
        assert!(!out.contains("unused"), "a source that no crate comes from is left out");
        assert!(out.contains("[env]\nGIT_HASH = \"abc\""));
    }

    #[test]
    fn the_source_of_a_branch_with_a_slash_is_the_same_in_the_lock_and_in_the_config() {
        assert_eq!(unescape("https://github.com/Drakulix/id-tree.git?branch=feature%2Fcopy_clone"), "https://github.com/Drakulix/id-tree.git?branch=feature/copy_clone");
        assert_eq!(unescape("https://example.org/x?rev=abc"), "https://example.org/x?rev=abc");
        assert_eq!(unescape("100%"), "100%");
        assert_eq!(unescape("%zz%2"), "%zz%2");
    }

    #[test]
    fn two_commits_of_one_crate_version_are_two_directories() {
        let original = "[source.\"git+https://example.org/p?rev=aaaaaaa\"]\ngit = \"https://example.org/p\"\nrev = \"aaaaaaa\"\nreplace-with = \"v\"\n\n[source.\"git+https://example.org/p?rev=bbbbbbb\"]\ngit = \"https://example.org/p\"\nrev = \"bbbbbbb\"\nreplace-with = \"v\"\n";
        let mut commits = BTreeMap::new();
        commits.insert("https://example.org/p?rev=aaaaaaa".to_string(), "aaaaaaa".to_string());
        commits.insert("https://example.org/p?rev=bbbbbbb".to_string(), "bbbbbbb".to_string());
        let out = config_text(original, &commits);
        assert!(out.contains("rev = \"aaaaaaa\"\nreplace-with = \"sgl-git-aaaaaaa\""));
        assert!(out.contains("rev = \"bbbbbbb\"\nreplace-with = \"sgl-git-bbbbbbb\""));
        assert!(out.contains("directory = \"/usr/share/cargo/sgl-git/aaaaaaa\""));
        assert!(out.contains("directory = \"/usr/share/cargo/sgl-git/bbbbbbb\""));
    }

    #[test]
    fn a_variant_source_has_a_key_of_its_own() {
        let s = Source::Git { url: "https://github.com/pop-os/cosmic-protocols".into(), commit: "c0cff4db14c37ed9".into(), id: "https://github.com/pop-os//cosmic-protocols".into() };
        let none: Vec<(String, String)> = vec![];
        assert_eq!(key_of(&s, &none).as_deref(), Some("c0cff4d"));
        // the address of the repository, written another way than in the lock file
        let by_url = vec![("https://github.com/pop-os/cosmic-protocols.git".to_string(), "comp".to_string())];
        assert_eq!(key_of(&s, &by_url).as_deref(), Some("c0cff4d-comp"));
        // another repository is not touched
        let other = vec![("https://github.com/pop-os/libcosmic".to_string(), "comp".to_string())];
        assert_eq!(key_of(&s, &other).as_deref(), Some("c0cff4d"));
        assert_eq!(package_name("cosmic-protocols", "0.2.0", key_of(&s, &by_url).as_deref()), "sgl-crate-cosmic-protocols-0.2.0+gitc0cff4d-comp");
        assert_eq!(key_of(&Source::Registry, &by_url), None);
    }

    #[test]
    fn a_double_slash_in_the_address_is_one_slash() {
        assert_eq!(normalize_git_url("https://github.com/pop-os//cosmic-protocols"), "https://github.com/pop-os/cosmic-protocols");
        assert_eq!(normalize_git_url("https://github.com/pop-os/cosmic-protocols.git/"), "https://github.com/pop-os/cosmic-protocols");
    }

    #[test]
    fn a_gitignore_is_left_out_of_the_checksum_lines() {
        let with = br#"{"files":{"src/lib.rs":"1","tests/fst/.gitignore":"2","tests/files/.gitattributes":"3"},"package":"p"}"#;
        let without = br#"{"files":{"src/lib.rs":"1"},"package":"p"}"#;
        assert_eq!(normalize_checksum(with).unwrap(), normalize_checksum(without).unwrap());
    }

    #[test]
    fn a_deb_is_the_same_every_time() {
        let mut files = BTreeMap::new();
        files.insert("usr/share/x/a".to_string(), Entry::File { data: b"hello".to_vec(), executable: false });
        files.insert("usr/share/x/b".to_string(), Entry::File { data: b"#!/bin/sh\n".to_vec(), executable: true });
        let mk = || Deb { control: "Package: x\nVersion: 1\nArchitecture: all\nMaintainer: a\nDescription: x\n x\n".into(), files: BTreeMap::new(), mtime: 1 };
        let mut a = mk();
        a.files = files;
        assert_eq!(a.build().unwrap(), a.build().unwrap());
    }
}
