# Stick identity on macOS

**In short:** on macOS, Forge cannot yet read a USB stick's serial number. If you swap the chosen stick for
an identical one (same model and size) between confirming and writing, Forge may write the other stick.
Plug in only the sticks you mean to write. This page explains the gap and how to close it.

Status: open, recorded 2026-12-06.

## The gap

Before a write the window shows a stick and confirms it with an identity token (disk number, name,
serial number, size, raw path). The elevated helper lists the disks again and refuses a disk whose
token differs. On Windows the serial number is part of the token. On macOS `diskutil info -plist` has no
serial number, so `ck-writer` (`macos.rs`, `serial_number: None`) builds the token from number, name,
size and path only. Two sticks of the same model and size are then interchangeable: if the admin
unplugs the confirmed stick and plugs in another one of the same model before the helper starts, macOS
may give it the same `diskN`, the token matches and the helper writes over the other stick.

What limits it today: `Disk::check` only lets disks through that macOS reports as external USB, and the
helper lists the disks again before writing. Nothing else: the helper does not start at a fixed time after
the confirmation (the images are built first, which can take a while), and because `HardwareId::of` returns
nothing on macOS the Hub lookup cannot recognise a registered replacement stick, so the new image meant
for the confirmed stick can be written over it. The loss is the data on the second, identical USB stick.

## What a fix needs

The USB serial number lives on the `IOUSBHostDevice` that is an ancestor of the `IOMedia` of the disk, in
the I/O Registry, not in `diskutil`. The reading would be `ioreg -a -r -c IOUSBHostDevice -l` (a plist
tree), walking down to the `IOMedia` whose `BSD Name` is the disk and taking `USB Serial Number` of the
nearest device above it. That also fills `HardwareId::of`, which today returns nothing on macOS, so the
window can show and keep a hardware id per stick there too.

## Why it is not in this change

The shape of that plist differs between macOS versions and between USB and card readers, and it was
not possible to record real output on a Mac for this change. A parser written from memory would either
reject real sticks (the admin cannot write) or accept the wrong device, so it is not shipped blind.

## Next step

1. On a Mac, record `ioreg -a -r -c IOUSBHostDevice -l` with two different sticks and with a card
   reader; save the plists under `crates/ck-writer/tests/fixtures/`.
2. Add `usb_serial(bsd_name, plist)` to `macos.rs`, tested with those recordings: a serial for a USB
   stick, `None` for a disk without one.
3. Put it into `disk_from`; `identity_token` already includes `serial_number`.
4. A stick with no serial (some cheap sticks have none) keeps today's token, so nothing that works now
   stops working.
