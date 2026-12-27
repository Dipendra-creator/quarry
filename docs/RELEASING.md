# Desktop releases

The release workflow covers Windows, macOS and Linux on x64 and ARM64. Each target
uses a native GitHub-hosted runner and Rust 1.98.0, runs the workspace tests, builds
the app and MCP server, checks their machine types, and starts the MCP server with
an isolated configuration directory. macOS dependencies are checked for unbundled
non-system libraries; Linux executables are checked with ldd.

## Build and package locally

Run on the matching operating system and CPU:

```sh
cargo test --workspace --release --locked --target-dir target/dist
cargo build --release --locked -p quarry-app -p quarry-ai --target-dir target/dist
python3 packaging/verify.py --platform macos --arch arm64
python3 packaging/release.py package --platform macos --arch arm64
```

After a change to editing in tables or in the row detail pane, also run the tests that
type and click in the app's window. They need no screen, and build GPUI once more:

```sh
cargo test -p quarry-app --features ui-tests
```

Use `--platform linux` on Linux, `--arch x64` for Intel/AMD, and `python` instead
of `python3` on Windows. On Windows, use
`packaging/windows/build-installer.ps1` for the build: it links the static C runtime
and creates the EXE installer. Its optional `-Architecture x64|arm64` argument must
match the active Rust toolchain. macOS needs Xcode command-line tools; Linux's build
packages are listed in the workflow.

Outputs go to `target/downloads`:

- Windows: EXE installer and portable ZIP per CPU.
- macOS: DMG with an Applications shortcut, and a ZIP containing Quarry.app per CPU.
  The MCP helper sits next to the app executable inside Contents/MacOS.
- Linux: DEB with desktop entry, icon and computed shared-library dependencies, and
  a tarball per CPU. Portable binaries need the graphics/TLS libraries installed on
  the host; the Ubuntu 22.04 build establishes a glibc 2.35 baseline.

The platform packages preserve the existing settings locations and keychain service.
The Windows installer retains its AppId so upgrades find earlier installations.

## Publish

1. Update the workspace version in Cargo.toml and refresh Cargo.lock with
   `cargo update --workspace --offline`.
   Write what is new at the top of `packaging/release-notes.md`.
2. Merge or push to main. That run builds all six platforms and, when every one of
   them passes and this version has no release yet, publishes it: it requires all 12
   expected packages, generates SHA256SUMS.txt, and makes the tag `v<version>` at that
   commit. **So a new version number on main goes out to everyone.** Try a version on a
   branch first, with "Run workflow", which builds the same packages and publishes nothing.
3. A push to main whose version is released already builds and tests, and publishes nothing.

Pushing the tag by hand still works: the run of the tag publishes then, and the one of
main leaves it to it.

Publication starts from a draft. A failed upload leaves a draft that the next run of the
same version completes. The workflow refuses to replace a release that is already public.
Correct a public build with a new version instead of moving its tag.

## Signing and compatibility

Windows packages are unsigned. macOS binaries and the app bundle are ad hoc signed;
they are not Developer ID signed or Apple notarized. The download instructions make
this explicit. Frictionless macOS distribution needs an Apple Developer ID
certificate and notarization credentials; these are not part of the source repository.

Windows x64 targets Windows 10 1809 and newer; ARM64 installers target Windows 11.
macOS targets version 12 and newer and is built/tested on macOS 15. Linux targets
glibc-based distributions compatible with the Ubuntu 22.04 runtime. CI proves native
compilation, unit/SQLite tests and MCP startup; it does not exercise every desktop
environment, database server or old OS version.

## Self-update

Installed copies update themselves from these releases (`crates/quarry-app/src/update.rs`).
They read `https://api.github.com/repos/Dipendra-creator/quarry/releases/latest`, pick
the package by name, verify it against `SHA256SUMS.txt` and install it:

| Install | Package used | How it is installed |
| --- | --- | --- |
| macOS app | `Quarry-<v>-macos-<arch>.zip` | Unpacked next to the app, signature checked, swapped in, relaunched |
| Windows installer | `QuarrySetup-<v>-<arch>.exe` | Run with `/SILENT /RELAUNCH=1`; the installer restarts Quarry |
| Windows portable | `Quarry-<v>-windows-<arch>.zip` | Files replaced in place (old ones renamed `*.old`) |
| Linux tarball | `Quarry-<v>-linux-<arch>.tar.gz` | Files replaced in place |
| Linux DEB | `Quarry-<v>-linux-<arch>.deb` | Downloaded and opened in the system installer |

So the package names in `packaging/release.py` and `SHA256SUMS.txt` are part of the
update protocol: keep them stable. Only published, non-draft, non-prerelease releases are
offered, and only when their version is higher than the running one.

To try the updater against an existing release, run a packaged build with
`QUARRY_UPDATE_TEST_VERSION=0.0.1` (and a scratch `QUARRY_CONFIG_DIR`); it then treats the
latest release as newer. Builds run from a Cargo `target` directory never update in place.
