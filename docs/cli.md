# The command line in detail

The short version is in the [README](../README.md#the-command-line).

```sh
ck-forge image create --distro ubuntu-24.04 --out base.img --patch ck-os-patch.tar.gz
```

The `--patch` file is the Keeper OS patch from the [ck-os releases](https://github.com/contest-keeper/ck-os/releases/latest); without it the image is a plain desktop, not a Keeper OS base image. `image create` is for an organizer with no contest image. It downloads the official Ubuntu cloud image
(checked against the hash in the catalog), boots it once in QEMU to install a desktop and the contest
tools, and applies the Keeper OS patch (needs WSL). It takes 15 to 40 minutes, needs QEMU and 30 GB
free, and writes `base.img.base.json` with what the image was made from. The window does the same in
the Base image step ("build one"). Use the result as the base image in the window.

The command line does not make sticks: make them in the window, signed in to the Hub, with a Keeper OS
image that supports enrolment. Each stick enrols with the Hub the first time it starts, so its settings file
never holds a secret.

The window writes a *thin* image for each stick. A stick's settings sit on the `CKCONFIG` partition near the
start of the disk, so the thin image holds only that start (about 150 MB, or about 700 MB for an image with
room for documentation) plus a manifest, `stick.img.thin.json`, naming the base image. `stick write` reads
the start from the thin image and the rest from the base, and refuses to write if the base has changed. Keep
the base where it was.

Several sticks can be written at once, which takes about as long as the slowest one. Give one image per
stick (each has its own identity), in the same order as the disks:

```sh
ck-forge stick write a.img b.img c.img --disk 3 --disk 4 --disk 5
```

The base is read once for all of them. A stick that already holds the image, such as one written for
the last contest from the same base, is written only where it differs; every stick is read back and
checked completely either way. Only a plain base image, with no stick identity, may be written
to several sticks as one image.

A stick is written, read back and compared by SHA-256. Only USB disks are written, never the disk
the computer runs from.

On macOS build the command line tool with `cargo build --release -p ck-forge` and run it with `sudo`
for the write (`sudo ./target/release/ck-forge stick write stick.img --disk 3`); `stick list` needs no `sudo`. Only
external removable USB sticks are offered. The window runs on macOS too; its Write page lists the disks and prints the `sudo` command. To try the writer without a stick, see [docs/testing-the-writer.md](testing-the-writer.md).
