# sgl-cargo

Rust crates as packages of your own apt repository: one `sgl-crate-<name>-<version>` deb for each crate of a `cargo vendor` directory,
so that an application is built from packages, without a `vendor/` directory of its own.

**Status: a prototype, in Rust.** It started as a Python script next to the recipes it serves ([small-gear-lab/apt-packaging](https://github.com/small-gear-lab/apt-packaging),
`scripts/sgl-cargo.py`); this is the same thing rewritten, with one difference that matters: **a package is the same bytes every time** (sorted names, one fixed time stamp, no
owner, a fixed compression), so that a repository that refuses "the same version with different content" (reprepro) accepts it again.

## What it does differently from debcargo

[debcargo](https://salsa.debian.org/rust-team/debcargo) packages the releases that are on crates.io, one version series per package, and lets the versions of
an application float within semver. [ubucargo](https://documentation.ubuntu.com/project/maintainers/niche-package-maintenance/rustc/rust-packaging-faq/)
helps to see which crates Ubuntu has already. This tool takes the other road:

- **The input is what `Cargo.lock` pins**, as `cargo vendor` wrote it. There is no version resolution: the package name carries the exact version
  (`sgl-crate-serde-1.0.228`), and an application's `Build-Depends` is generated from its lock file.
- **Crates from git are packages like the others** (`sgl-crate-<name>-<version>+git<7 characters of the commit>`). That is the case debcargo cannot
  handle, and the reason COSMIC and many GUI applications cannot be packaged crate by crate with it.
- The sources go to `/usr/share/cargo/sgl-registry/` (crates.io) and, for git, to **one directory for each commit**: `/usr/share/cargo/sgl-git/<7 characters of the
  commit>/`. Two commits of the same crate version (`cosmic-protocols 0.2.0` at two commits, which two applications lock) cannot share one `directory` source of
  cargo, because cargo tells the packages of such a source apart by name and version only; in their own directories they can be installed together. The
  `.cargo/config.toml` that cargo needs is generated (`replace-with` for crates.io and, for every git source, the directory of its commit), so
  `cargo build --offline --locked` works as it does after `cargo vendor`.
- The same crate in the same version (and, from git, at the same commit) is one package for every application. Several versions of a crate can be installed side by side.
- The package is the same whichever application it was vendored for: the address of a repository is written one way (`…/pop-os//x`, `…/x.git` and `…/x/` are one),
  and the files that one `cargo vendor` writes and another does not (`.gitignore`, `.gitattributes`, and their lines in `.cargo-checksum.json`) are left out.
  If a crate still differs between two applications, the tool says `DIFFERENT` and keeps the first.
- **Compiled crates can be shared too, if the sources are at the same path**: the fingerprint of cargo contains the path of the source, so a shared
  `CARGO_TARGET_DIR` reuses the crates of another application only when they are installed at one path (`/usr/share/cargo/…`) and not vendored into every
  application. It also needs the same profile (`lto` and the others): `thin` and `fat` are different builds.

## Build and use

```
cargo build --release        # target/release/sgl-cargo
```

```
sgl-cargo debs --vendor VENDOR_DIR --lock Cargo.lock --config .cargo/config.toml --out OUT [--app NAME] [--epoch SECONDS]
                [--have FILE] [--variant-source URL=NAME]...
```

writes `OUT/crates/*.deb` (shared; with `--app`), `OUT/apps/NAME/build-depends.txt` and `OUT/apps/NAME/cargo-config.toml`. A crate that two applications have in common is
made once (the second time it is compared byte for byte), and a different content under the same name is reported. The time stamp of the packages is `--epoch`,
else `SOURCE_DATE_EPOCH`, else 1700000000.

- `--have FILE`: the names of the packages that the repository has already, one on each line (`reprepro list <suite> | awk '{print $2}'`). Of those no deb is made, and
  the directory of the crate is not even read (the name comes from its `Cargo.toml`); they are in `build-depends.txt` all the same. The same name is the same crate: a version
  of crates.io does not change, and the name of a git crate has its commit. Without it every run makes every package of the application again, which is slow for the large ones.
- `--variant-source URL=NAME`: the crates of that git source are this application's own variant (it patches them): the packages are named `+git<commit>-<NAME>` and go
  to `sgl-git/<commit>-<NAME>/`, so they do not meet the same crates of other applications. The lock file is the same, only the directory of the source differs.

## Not here

The recipes (which application, where its lock file comes from, the `debian/` of the application) and the repository that holds the packages stay in
[apt-packaging](https://github.com/small-gear-lab/apt-packaging).

## License

MIT OR Apache-2.0, at your option.
