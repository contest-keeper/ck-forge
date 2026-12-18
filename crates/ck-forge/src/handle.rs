//! Checks that an opened stick is the disk the admin confirmed, by asking the open handle itself
//! (not the disk list, which is a separate look at the disk numbers). Strictly read-only.
//!
//! This is the only module of the crate with `unsafe`: one `DeviceIoControl` call on Windows.

#![allow(unsafe_code)]

use std::fs::File;
use std::io;

use ck_writer::Disk;

/// Fails closed: an identity that cannot be read, or that differs, refuses the stick.
pub(crate) fn verify_open_disk(file: &File, expected: &Disk) -> Result<(), String> {
    imp::verify(file, expected).map_err(|e| format!("The opened disk could not be verified: {e}"))
}

/// The serial number is compared only when the confirmed disk has one; a handle without one then
/// fails. Case and padding spaces do not count.
#[cfg_attr(not(windows), allow(dead_code))]
fn same_disk(
    expected_number: u32,
    expected_serial: Option<&str>,
    number: u32,
    serial: Option<&str>,
) -> bool {
    let clean = |s: &str| s.trim().to_ascii_lowercase();
    number == expected_number
        && match expected_serial.map(clean).filter(|s| !s.is_empty()) {
            None => true,
            Some(want) => serial.map(clean) == Some(want),
        }
}

#[cfg(windows)]
mod imp {
    use std::os::windows::io::AsRawHandle;

    use super::{Disk, File, io, same_disk};

    const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002D_1080;
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn DeviceIoControl(
            device: *mut core::ffi::c_void,
            code: u32,
            input: *const core::ffi::c_void,
            input_len: u32,
            output: *mut core::ffi::c_void,
            output_len: u32,
            returned: *mut u32,
            overlapped: *mut core::ffi::c_void,
        ) -> i32;
    }

    /// The one `unsafe` call: a synchronous ioctl on a handle that `file` keeps open, with buffers
    /// whose lengths are the ones passed. It only reads from the device.
    fn ioctl(file: &File, code: u32, input: &[u8], output: &mut [u8]) -> io::Result<usize> {
        let (Ok(input_len), Ok(output_len)) =
            (u32::try_from(input.len()), u32::try_from(output.len()))
        else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        let mut returned = 0u32;
        // SAFETY: the handle is valid for the borrow of `file`; both buffers are live and exactly
        // as long as the lengths given; the call is synchronous (no OVERLAPPED), so nothing is
        // kept after it returns.
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle().cast(),
                code,
                input.as_ptr().cast(),
                input_len,
                output.as_mut_ptr().cast(),
                output_len,
                &raw mut returned,
                core::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(returned as usize)
    }

    fn u32_at(buf: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(buf.get(at..at + 4)?.try_into().ok()?))
    }

    pub(super) fn verify(file: &File, expected: &Disk) -> io::Result<()> {
        let invalid = |m: &str| io::Error::new(io::ErrorKind::InvalidData, m.to_owned());
        // STORAGE_DEVICE_NUMBER { DeviceType, DeviceNumber, PartitionNumber }
        let mut number = [0u8; 12];
        ioctl(file, IOCTL_STORAGE_GET_DEVICE_NUMBER, &[], &mut number)?;
        let number = u32_at(&number, 4).ok_or_else(|| invalid("short device number"))?;
        // STORAGE_PROPERTY_QUERY { StorageDeviceProperty = 0, PropertyStandardQuery = 0, 1 spare byte }
        let mut buf = [0u8; 1024];
        let len = ioctl(file, IOCTL_STORAGE_QUERY_PROPERTY, &[0u8; 12], &mut buf)?;
        // STORAGE_DEVICE_DESCRIPTOR.SerialNumberOffset (at byte 24) points at a NUL-ended string.
        let serial = u32_at(&buf[..len.min(buf.len())], 24)
            .filter(|offset| *offset != 0)
            .and_then(|offset| buf.get(offset as usize..))
            .map(|rest| {
                let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
                String::from_utf8_lossy(&rest[..end]).into_owned()
            });
        if same_disk(
            expected.number,
            expected.serial_number.as_deref(),
            number,
            serial.as_deref(),
        ) {
            Ok(())
        } else {
            Err(invalid("the open disk is not the confirmed one"))
        }
    }
}

#[cfg(unix)]
mod imp {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};

    use super::{Disk, File, io};

    /// The device behind the open file must be a block or character device, and the node of the
    /// confirmed disk must still be that same device, so a node replaced after the open is refused.
    pub(super) fn verify(file: &File, expected: &Disk) -> io::Result<()> {
        let open = file.metadata()?;
        let kind = open.file_type();
        if !(kind.is_block_device() || kind.is_char_device()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not a disk device",
            ));
        }
        let now = std::fs::metadata(ck_writer::disk_path(expected.number))?;
        if open.rdev() == now.rdev() {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the open disk is not the confirmed one",
            ))
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod imp {
    use super::{Disk, File, io};

    pub(super) fn verify(_: &File, _: &Disk) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

#[cfg(test)]
mod tests {
    use super::same_disk;

    #[test]
    fn the_number_must_match() {
        assert!(same_disk(3, None, 3, None));
        assert!(!same_disk(3, None, 4, None));
    }

    #[test]
    fn a_serial_is_compared_without_case_or_padding() {
        assert!(same_disk(1, Some(" AB12 "), 1, Some("ab12")));
        assert!(!same_disk(1, Some("AB12"), 1, Some("CD34")));
    }

    #[test]
    fn a_confirmed_serial_fails_closed_when_the_handle_has_none() {
        assert!(!same_disk(1, Some("AB12"), 1, None));
        assert!(same_disk(1, Some("  "), 1, None));
    }
}
