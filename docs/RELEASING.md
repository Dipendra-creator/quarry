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

Windows packages are unsigned.

macOS binaries and the app bundle are ad hoc signed, so macOS warns about a copy that was
downloaded with a browser, and the download instructions make this explicit. The release can
also sign them with an Apple Developer ID and have Apple notarize them, which takes that warning
away. It does so when the credentials below exist, and works as before when they don't.

Windows x64 targets Windows 10 1809 and newer; ARM64 installers target Windows 11.
macOS targets version 12 and newer and is built/tested on macOS 15. Linux targets
glibc-based distributions compatible with the Ubuntu 22.04 runtime. CI proves native
compilation, unit/SQLite tests and MCP startup; it does not exercise every desktop
environment, database server or old OS version.

## Signing the Mac packages with Apple's certificate

`packaging/mac_signing.py` does it, inside the normal packaging step. It needs a membership in the
Apple Developer Program and five GitHub Actions secrets, in the repository's
Settings > Secrets and variables > Actions:

| Secret | What goes in |
| --- | --- |
| `APPLE_CERTIFICATE` | A "Developer ID Application" certificate with its private key: a `.p12` file in base64 |
| `APPLE_CERTIFICATE_PASSWORD` | The password given to that `.p12` file |
| `APPLE_API_KEY` | The whole text of the `.p8` file of an App Store Connect **team** key |
| `APPLE_API_KEY_ID` | The key ID shown beside that key |
| `APPLE_API_ISSUER` | The issuer ID shown above the list of keys |

How to get them, on a Mac, as the membership's Account Holder:

1. Certificate: in Keychain Access, choose Certificate Assistant > Request a Certificate From a
   Certificate Authority, and save the request to disk. At
   <https://developer.apple.com/account/resources/certificates>, add a **Developer ID Application**
   certificate with that request, download it and double-click it. If the page asks for an
   intermediary, choose **G2 Sub-CA**: the older one ends on February 1, 2027.
2. In Keychain Access, under My Certificates, export that certificate as a `.p12` with a password.
   `base64 -i Certificate.p12 | pbcopy` puts it on the clipboard as the secret needs it.
3. Key: in App Store Connect, under Users and Access > Integrations > App Store Connect API, ask for
   access if it isn't on yet, then make a key under **Team Keys**. An individual key does not work
   for notarization. Start with the Developer role. The `.p8` can be downloaded once.

Keep the `.p12` and the `.p8` in a safe place and out of the repository. Anyone who has them can
sign programs in the name on the certificate, which is the account holder's legal name.

What then happens to a Mac package: both executables and the app are signed with the hardened
runtime and Apple's time stamp, Apple checks the app, its ticket is attached, and the ZIP and the
disk image are made from that app. The disk image is signed, checked and given a ticket too. The
release stops if any of this fails. `Install.txt` and the published release notes say by themselves
whether the packages are notarized.

- Only some of the secrets: the Mac builds fail and name the missing ones.
- **Try it first** with "Run workflow" on a branch. It signs and notarizes, and publishes nothing.
  Most uploads take minutes, but Apple can hold the first ones of a new account for days. The
  build then stops after 40 minutes with "In Progress". Wait before you run it again: later
  uploads queue behind the held one.
- Apple refuses uploads while a new version of its agreement waits for the Account Holder at
  developer.apple.com, or when the membership has ended. The certificate has an end date too.
  Copies that are out already keep working. To release without Apple again, delete all five
  secrets, and expect the warning to be back for new downloads.

After the first notarized release is public, change what still says otherwise: the note near the
top of `README.md`, its Download section (the note and the macOS part), the note in
`README.zh-CN.md`, and "Signing and compatibility" here. Not before: README.md shows at once,
the packages come later.

`python3 -m unittest discover packaging` tests the signing code without a Mac or a membership.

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
