<p align="center">
  <img src="docs/brand/logo.svg" width="96" height="96" alt="Contest Keeper logo">
</p>

<h1 align="center">Keeper Forge</h1>

<p align="center">
  Prepare Keeper OS sticks for a contest: settings, branding, and writing the image to USB drives.
</p>

<p align="center">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-b7410e?style=flat-square&logo=rust">
  <img alt="Windows and macOS" src="https://img.shields.io/badge/Windows%20%C2%B7%20macOS-2f7bf5?style=flat-square">
  <img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-3a3a3a?style=flat-square">
  <img alt="Status: work in progress" src="https://img.shields.io/badge/status-work%20in%20progress-d69e2e?style=flat-square">
  <br>
  <a href="https://github.com/contest-keeper/ck-forge/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/contest-keeper/ck-forge?style=flat-square"></a>
  <a href="https://coderabbit.ai"><img alt="Reviewed by CodeRabbit" src="https://img.shields.io/coderabbit/prs/github/contest-keeper/ck-forge?style=flat-square&label=Reviewed%20by%20CodeRabbit&logo=coderabbit"></a>
<a href="https://sonarcloud.io/project/overview?id=contest-keeper_ck-forge"><img alt="Quality gate" src="https://img.shields.io/sonar/quality_gate/contest-keeper_ck-forge?server=https%3A%2F%2Fsonarcloud.io&style=flat-square&logo=sonarcloud"></a>
</p>

<p align="center">
  <a href="#download">Download</a> ·
  <a href="https://github.com/contest-keeper">Contest Keeper</a> ·
  <a href="#how-it-fits">How it fits</a> ·
  <a href="docs/cli.md">Command line</a>
</p>

<p align="center">
  <img src="docs/images/forge-window.png" width="720" alt="The Keeper Forge window on the General tab of a profile, with sample data">
  <br>
  <sub>The window, with sample data.</sub>
</p>

## Download

| Your computer | Download |
|---|---|
| Windows 10 or newer (64-bit) | [**keeper-forge-setup-x64.exe**](https://github.com/contest-keeper/ck-forge/releases/latest/download/keeper-forge-setup-x64.exe) (about 6 MB) |
| macOS (Intel and Apple silicon) | [**keeper-forge-macos-universal.dmg**](https://github.com/contest-keeper/ck-forge/releases/latest/download/keeper-forge-macos-universal.dmg) (about 19 MB) |

These links always give the newest release. All files and the checksums are on the
[releases page](https://github.com/contest-keeper/ck-forge/releases/latest).

**Install from a terminal.** The files are not code-signed yet, so Windows and macOS warn about them.
These commands download the latest release, check it against `SHA256SUMS.txt` and install it, without
that warning (a file a terminal downloads is not marked as coming from the internet):

```powershell
irm https://contestkeeper.com/install.ps1 | iex
```

```sh
curl -fsSL https://contestkeeper.com/install-macos.sh | sh
```

The first runs in PowerShell on Windows, the second in Terminal on macOS. Read a script before you run
it: open the address in a browser.

**Windows, from the download.** Open the installer. Windows may say it "protected your PC". Choose
**More info**, then **Run anyway**. It installs for all users and asks for administrator rights once.

**macOS, from the download.** Open the disk image and drag Keeper Forge to Applications. If macOS will
not open it, open **System Settings > Privacy & Security** and choose **Open Anyway**.

**What you need.** A USB stick you can erase, a Keeper OS image (the window downloads one from the
Hub after you sign in) and a Keeper Hub account. Keep enough free space for both the download and the unpacked image: about 12 GB (30 GB to build your own).

Once installed, Keeper Forge offers new versions itself. Want to check a download first? See
[docs/releasing.md](docs/releasing.md).

## What it does

Keeper Forge prepares USB sticks for a contest. You fill in the contest, its network and branding,
pick a Keeper OS image and write it to as many sticks as you need. Each stick is read back and
checked, and registered with the Hub, so you can see it when the contest starts.

The window is written in Rust with [egui](https://github.com/emilk/egui) (the `app-egui/` folder). Its
sidebar has three groups: **Make a stick** (profile, base image, sticks to write, erase and write),
**Library** (profiles, images, files) and **Other** (add sticks to the Hub, retire old sticks, check a stick). Your
account and Settings are at the bottom left.

## How it fits

<p align="center"><img src="docs/images/how-it-fits.svg" width="100%" alt="Keeper Forge writes the USB sticks and registers them with Keeper Hub. Each stick sends signed reports to the Hub and gets commands back. Contestants submit to the judge, and the Hub reads the judge's submission list to compare."></p>

[Keeper Forge](https://github.com/contest-keeper/ck-forge) prepares the sticks,
[Keeper OS](https://github.com/contest-keeper/ck-os) runs on them,
[Keeper Hub](https://github.com/contest-keeper/ck-hub) collects what they report and compares it with
the judge. They share the code in [ck-protocol](https://github.com/contest-keeper/ck-protocol); the Hub is
deployed with [ck-infra](https://github.com/contest-keeper/ck-infra).

## Forging a stick

<p align="center"><img src="docs/images/forge-make-sticks.svg" width="100%" alt="A base image and a contest profile become one image per stick, which is written to USB and read back to compare. When signed in, Forge also registers each stick with Keeper Hub and has its settings signed."></p>

Each stick gets its own identity. Sticks made while signed out reach the Hub later with
**Add sticks to Hub**.

## The window

The sidebar walks through the steps.

- **Profile**: **Contest** (name, contest, team, site), **Branding** (desktop picture, welcome text,
  bookmarks, files), **Network** (sites, Wi-Fi, Bluetooth, USB) and **Screen recording**.
- **Write**: **Base image** (import a file, download one from the Hub or create one), **Sticks to
  write** and **Review and write** (erase and write).
- **Add sticks to Hub** adds sticks made by earlier versions while offline, and **Retire old sticks** retires the keys
  of rewritten ones.

Files added under Branding (handouts, input data, templates; up to 20 files and 12 MB in all) appear
on the contestant's Desktop or in Documents. They stay on this computer, so the Hub copy of a profile
does not carry them, and they need a recent Keeper OS image. When you choose a Hub contest that has an
admin password, the sticks' `admin` account gets it; the profile keeps only its hash.

The Hub sign-in and the appearance settings are in the account menu at the foot of the sidebar (in the
default Modern look). Writing a stick opens the system's permission prompt (on Windows and macOS);
the window itself runs without administrator rights.

## The command line

```sh
ck-forge profile new p.json                  # then edit it, and: ck-forge profile check p.json
ck-forge stick list                          # disks, and which ones may be written
ck-forge stick write stick.img --disk 3      # administrator terminal (sudo on macOS); erases the stick
ck-forge registry push --hub https://hub.example.org --user ana
ck-forge hub sign-in                         # in the browser
ck-forge hub images                          # then: ck-forge hub download <id> --out base.img
```

Sticks are made in the window, which enrols each one with the Hub; the command line writes and
checks them. A stick is written, read back and compared by SHA-256. Only USB disks are written, never the disk the
computer runs from. Making a base image and writing several sticks at once are in
[docs/cli.md](docs/cli.md).

## First use

1. Install Keeper Forge (above) and sign in to the Hub from the window.
2. Fill in the profile and the contest.
3. Under **Base image**, import a file, download one from the Hub or create one. Base images are not
   distributed here; creating one is described in [docs/cli.md](docs/cli.md).
4. Choose the USB sticks and write them. **Writing erases the stick.**
5. Boot a computer from a stick and check that it appears in the Hub.

## Security and privacy

- Contact for privacy, security, legal matters and abuse: [support@contestkeeper.com](mailto:support@contestkeeper.com).
- The registry file next to a profile holds the sticks' secrets. Keep it private; on Windows it takes the
  folder's permissions.
- A kept Hub sign-in goes into the operating system's credential vault, never into a file.
- The window runs without administrator rights; only the write asks for them. Only USB disks are written,
  never the disk the computer runs from.
- Sticks record the screen and report logins and submissions: see
  [ck-os](https://github.com/contest-keeper/ck-os/blob/develop/README.md#security-and-privacy) before using them with contestants.
- What Keeper Forge sends over the network: at start it reads the release feed on GitHub (`update.json`)
  to offer new versions. It talks to a Keeper Hub only after you sign in to that Hub. Signing in sends that
  Hub the open profile's registry (`ck-registry.json`, including each stick's secret, without its
  `enrolments` list) so the sticks are known there; after that, it downloads images and adds sticks when you
  ask. It sends no usage statistics or crash reports.

## Code signing policy

The Windows installer is to be signed through the [SignPath Foundation](https://signpath.org) programme
for open-source projects. Until it accepts this project, releases are not code-signed; use the terminal
install in [Download](#download).

- Only files built by this repository's release workflow from a release tag are signed. No file built on
  a person's computer is signed, and neither are the `develop` previews: the develop workflow's own signing
  step has no certificate set up and is to be removed when SignPath signing starts.
- Committers and reviewers: the members of the
  [maintainers team](https://github.com/orgs/contest-keeper/teams/maintainers). Every change reaches
  `develop` through a pull request with the required checks passing.
- Approver: [@robbertpopa](https://github.com/robbertpopa) approves each signing request, after checking
  that it comes from a release run of this repository.
- Every account in these roles uses two-factor authentication.

## Troubleshooting

| Problem | Check |
|---|---|
| Windows or macOS refuses to start it | The files are not code-signed yet: install from a terminal, or use **Run anyway** / **Open Anyway**. See [Download](#download). |
| A disk is not offered | Only external USB disks are listed. `ck-forge stick list` says which may be written. |
| A stick is missing in the Hub | Sign in and use **Add sticks to Hub**, or `ck-forge registry push --hub <address> --user <you>` (add `--registry <file>` for another registry file). |
| Added files do not show on the stick | They need a recent Keeper OS image. |

## Known limits

- No code signing yet: Windows waits for SignPath Foundation (see [Code signing policy](#code-signing-policy));
  macOS signing and notarization need the Apple credentials in the pipeline.
- The `dev` pre-release is a preview of `develop` for testers; it signs in to the develop Hub.
- Not tested end to end on a real stick and contest computer.

## For developers

Keeper Forge is a window and a command line (`ck-forge`) that do the same work through the same code
(`crates/ck-admin-core`, `crates/ck-writer`).

### Build and test

On Windows, with the toolchain in `ck-os/docs/dev-setup.md`:

```powershell
cargo build -p ck-forge                      # the helper that writes the stick
cargo run --manifest-path app-egui/Cargo.toml
cargo test                                   # the crates
cargo test --manifest-path app-egui/Cargo.toml   # the window, a separate workspace
```

To try the writer without a stick, see [docs/testing-the-writer.md](docs/testing-the-writer.md).

## Links

[Releasing and updates](docs/releasing.md) · [Command line in detail](docs/cli.md) ·
[Contributing](https://github.com/contest-keeper/.github/blob/main/CONTRIBUTING.md) ·
[Security policy](https://github.com/contest-keeper/.github/blob/main/SECURITY.md) ·
[License](LICENSE) (Apache 2.0)
