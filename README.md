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
- The sources go to `/usr/share/cargo/sgl-registry/` (crates.io) and `/usr/share/cargo/sgl-git/` (git); the `.cargo/config.toml` that cargo needs is generated
  (`replace-with` for both kinds of source), so `cargo build --offline --locked` works as it does after `cargo vendor`.
- The same crate in the same version is one package for every application. Several versions of a crate can be installed side by side.

## Build and use

```
cargo build --release        # target/release/sgl-cargo
```

```
sgl-cargo debs --vendor VENDOR_DIR --lock Cargo.lock --config .cargo/config.toml --out OUT [--app NAME] [--epoch SECONDS]
```

writes `OUT/crates/*.deb` (shared; with `--app`), `OUT/apps/NAME/build-depends.txt` and `OUT/apps/NAME/cargo-config.toml`. A crate that two applications have in common is
made once (the second time it is compared byte for byte), and a different content under the same name is reported. The time stamp of the packages is `--epoch`,
else `SOURCE_DATE_EPOCH`, else 1700000000.

## Not here

The recipes (which application, where its lock file comes from, the `debian/` of the application) and the repository that holds the packages stay in
[apt-packaging](https://github.com/small-gear-lab/apt-packaging).

## License

MIT OR Apache-2.0, at your option.
