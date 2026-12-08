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
  <a href="https://github.com/contest-keeper/ck-forge/releases/tag/dev">Download</a> ·
  <a href="https://github.com/contest-keeper">Contest Keeper</a> ·
  <a href="#how-it-fits">How it fits</a> ·
  <a href="docs/cli.md">Command line</a>
</p>

<p align="center">
  <img src="docs/images/forge-window.png" width="720" alt="The Keeper Forge window on the Base image step, with sample data">
  <br>
  <sub>The window, with sample data.</sub>
</p>

Keeper Forge is a window and a command line (`ck-forge`) that do the same work through the same code
(`crates/ck-admin-core`, `crates/ck-writer`). It is for contest organizers who prepare the sticks. It is a
work in progress: see [Known limits](#known-limits).

## How it fits

```mermaid
flowchart LR
    Forge["Keeper Forge"] -->|writes| Stick["USB stick<br/>Keeper OS + ck-agent"]
    Forge -->|registers sticks| Hub["Keeper Hub"]
    Stick -->|signed reports| Hub
    Hub -->|commands| Stick
    Stick -->|submissions| Judge["Judge<br/>Codeforces, vJudge"]
    Judge -->|submission list| Hub
```

[Keeper Forge](https://github.com/contest-keeper/ck-forge) prepares the sticks,
[Keeper OS](https://github.com/contest-keeper/ck-os) runs on them,
[Keeper Hub](https://github.com/contest-keeper/ck-hub) collects what they report and compares it with
the judge. They share the code in [ck-protocol](https://github.com/contest-keeper/ck-protocol); the Hub is
deployed with [ck-infra](https://github.com/contest-keeper/ck-infra).

## Forging a stick

```mermaid
flowchart LR
    Input["Base image<br/>+ contest profile"] --> Build["One image<br/>per stick"]
    Build --> Write["Write to USB"]
    Write --> Check["Read back<br/>and compare"]
    Build -.->|if signed in:<br/>register, sign settings| Hub["Keeper Hub"]
```

Each stick gets its own identity. Sticks made while signed out reach the Hub later with
**Add sticks to Hub**.

## Download

The tagged releases have no files yet: signing them needs the production Azure setup, which is not
in place (see [docs/releasing.md](docs/releasing.md)). Until then, take the preview build of
`develop` from the [`dev` pre-release](https://github.com/contest-keeper/ck-forge/releases/tag/dev).
It is replaced on every merge and signs in to the develop Hub (`hub.dev.contestkeeper.com`). The names never change, so
`.../releases/download/dev/<file>` gives the newest preview:

| File | What it is |
|---|---|
| `keeper-forge-setup-x64.exe` | Windows installer (Windows 10 or newer, installs for all users) |
| `ck-forge-windows-x64.exe` | The command line tool alone |
| `keeper-forge-macos-universal.dmg` | The window for macOS (Intel and Apple silicon), when the macOS build of that preview succeeded |
| `SHA256SUMS.txt` | The checksum of every file |

The Windows files are not code-signed yet, so SmartScreen may warn ("More info", then "Run anyway").
The macOS image is signed and notarized when the pipeline has the Apple credentials (`CK_APPLE_*`, see
`tools/make-macos-dmg.sh`). Without them it is signed ad hoc, and you allow it once in System Settings >
Privacy & Security. Check a download before running it:

```powershell
(Get-FileHash .\keeper-forge-setup-x64.exe -Algorithm SHA256).Hash   # compare with SHA256SUMS.txt
gh attestation verify .\keeper-forge-setup-x64.exe --repo contest-keeper/ck-forge --signer-repo contest-keeper/.github
```

The second command proves the file was built and attested by this repository's workflows (the attesting
step is shared, in `contest-keeper/.github`). Installed copies offer new builds themselves; see
[docs/releasing.md](docs/releasing.md).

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

1. Install the preview build (above) and sign in to the Hub from the window.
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

## Troubleshooting

| Problem | Check |
|---|---|
| Windows or macOS refuses to start it | The files are not code-signed yet: see [Download](#download). |
| A disk is not offered | Only external USB disks are listed. `ck-forge stick list` says which may be written. |
| A stick is missing in the Hub | Sign in and use **Add sticks to Hub**, or `ck-forge registry push --hub <address> --user <you>` (add `--registry <file>` for another registry file). |
| Added files do not show on the stick | They need a recent Keeper OS image. |

## Known limits

- The tagged releases have no files; only the `dev` preview can be downloaded, and it signs in to the
  develop Hub.
- No Windows code signing. macOS signing and notarization need the Apple credentials in the pipeline.
- Not tested end to end on a real stick and contest computer.

## Build and test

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
