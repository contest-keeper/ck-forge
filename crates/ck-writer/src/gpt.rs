//! The backup GPT of an image that is written to a bigger disk.
//!
//! An image's backup partition table sits in its last sectors. Written to a larger stick it would
//! stay there, in the middle of the disk, and the kernel complains that the backup is not at the end
//! of the disk. This moves it: the primary header is rewritten for the disk, and the backup is made
//! to go at the end.

const SECTOR: usize = 512;
const SIGNATURE: &[u8; 8] = b"EFI PART";

/// A backup partition table to write at the end of a disk.
pub(crate) struct Backup {
    /// Where it goes, in bytes from the start of the disk.
    pub offset: u64,
    /// The partition entries, then the header, in whole sectors.
    pub bytes: Vec<u8>,
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().expect("eight bytes"))
}

/// Puts the checksum of the header, which covers `size` bytes with its own field zeroed.
fn seal(header: &mut [u8], size: usize) {
    header[16..20].fill(0);
    let crc = crc32fast::hash(&header[..size]);
    header[16..20].copy_from_slice(&crc.to_le_bytes());
}

/// `start` holds the first sectors of an image of `image_len` bytes. When they hold a valid GPT
/// whose backup is at the end of the image and the disk is bigger, the primary header in `start` is
/// rewritten for the disk and the backup to write at its end is returned. Anything else, such as an
/// image with no GPT, a table that does not check out or a disk that is not bigger, is left as it
/// is: the image is written unchanged.
pub(crate) fn relocate_backup(start: &mut [u8], image_len: u64, disk_len: u64) -> Option<Backup> {
    let sector = SECTOR as u64;
    let (image_sectors, disk_sectors) = (image_len / sector, disk_len / sector);
    if !image_len.is_multiple_of(sector)
        || disk_sectors <= image_sectors
        || start.len() < 2 * SECTOR
    {
        return None;
    }
    let (_, rest) = start.split_at_mut(SECTOR);
    let (header, entries_area) = rest.split_at_mut(SECTOR);
    let size = usize::try_from(u32_at(header, 12)).ok()?;
    if &header[..8] != SIGNATURE || !(92..=SECTOR).contains(&size) {
        return None;
    }
    let mut check = header[..size].to_vec();
    seal(&mut check, size);
    let (entries, entry_size) = (
        usize::try_from(u32_at(header, 80)).ok()?,
        usize::try_from(u32_at(header, 84)).ok()?,
    );
    let entries_len = entries.checked_mul(entry_size)?;
    // Guards against rewriting a table that is already damaged, or laid out another way.
    if check[16..20] != header[16..20]
        || u64_at(header, 24) != 1
        || u64_at(header, 32) != image_sectors - 1
        || u64_at(header, 72) != 2
        || entries_len == 0
        || !entries_len.is_multiple_of(SECTOR)
        || entries_len > entries_area.len()
        || crc32fast::hash(&entries_area[..entries_len]) != u32_at(header, 88)
    {
        return None;
    }
    let entries_sectors = (entries_len / SECTOR) as u64;
    let alternate = disk_sectors - 1;
    let last_usable = alternate - entries_sectors - 1;

    let mut backup_header = vec![0_u8; SECTOR];
    backup_header[..size].copy_from_slice(&header[..size]);
    backup_header[24..32].copy_from_slice(&alternate.to_le_bytes());
    backup_header[32..40].copy_from_slice(&1_u64.to_le_bytes());
    backup_header[48..56].copy_from_slice(&last_usable.to_le_bytes());
    backup_header[72..80].copy_from_slice(&(alternate - entries_sectors).to_le_bytes());
    seal(&mut backup_header, size);

    header[32..40].copy_from_slice(&alternate.to_le_bytes());
    header[48..56].copy_from_slice(&last_usable.to_le_bytes());
    seal(header, size);

    let mut bytes = entries_area[..entries_len].to_vec();
    bytes.extend_from_slice(&backup_header);
    Some(Backup {
        offset: (alternate - entries_sectors) * sector,
        bytes,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The first sectors of a GPT image of `sectors` sectors with one partition.
    pub(crate) fn image_start(sectors: u64) -> Vec<u8> {
        let mut start = vec![0_u8; 1024 * 1024];
        let entries = &mut start[2 * SECTOR..2 * SECTOR + 128 * 128];
        entries[..16].fill(7);
        entries[32..40].copy_from_slice(&2048_u64.to_le_bytes());
        let crc = crc32fast::hash(entries);
        let header = &mut start[SECTOR..2 * SECTOR];
        header[..8].copy_from_slice(SIGNATURE);
        header[8..12].copy_from_slice(&0x0001_0000_u32.to_le_bytes());
        header[12..16].copy_from_slice(&92_u32.to_le_bytes());
        header[24..32].copy_from_slice(&1_u64.to_le_bytes());
        header[32..40].copy_from_slice(&(sectors - 1).to_le_bytes());
        header[40..48].copy_from_slice(&34_u64.to_le_bytes());
        header[48..56].copy_from_slice(&(sectors - 34).to_le_bytes());
        header[72..80].copy_from_slice(&2_u64.to_le_bytes());
        header[80..84].copy_from_slice(&128_u32.to_le_bytes());
        header[84..88].copy_from_slice(&128_u32.to_le_bytes());
        header[88..92].copy_from_slice(&crc.to_le_bytes());
        seal(header, 92);
        start
    }

    fn valid(header: &[u8]) -> bool {
        let mut copy = header[..92].to_vec();
        seal(&mut copy, 92);
        copy[16..20] == header[16..20]
    }

    #[test]
    fn the_backup_moves_to_the_end_of_a_bigger_disk_with_both_headers_valid() {
        let image_sectors = 20_000;
        let disk_sectors = 100_000;
        let mut start = image_start(image_sectors);
        let backup = relocate_backup(&mut start, image_sectors * 512, disk_sectors * 512).unwrap();

        let primary = &start[512..1024];
        assert!(valid(primary));
        assert_eq!(u64_at(primary, 32), disk_sectors - 1);
        assert_eq!(u64_at(primary, 48), disk_sectors - 34);
        assert_eq!(backup.offset, (disk_sectors - 33) * 512);
        assert_eq!(backup.bytes.len(), 33 * 512);
        let header = &backup.bytes[32 * 512..];
        assert!(valid(header));
        assert_eq!(u64_at(header, 24), disk_sectors - 1);
        assert_eq!(u64_at(header, 32), 1);
        assert_eq!(u64_at(header, 72), disk_sectors - 33);
        assert_eq!(u32_at(header, 88), u32_at(primary, 88));
    }

    #[test]
    fn anything_that_is_not_a_plain_gpt_image_on_a_bigger_disk_is_left_alone() {
        let image_sectors = 20_000;
        let good = image_start(image_sectors);
        // A disk that is not bigger, an image whose backup is elsewhere, a damaged header.
        let mut start = good.clone();
        assert!(relocate_backup(&mut start, image_sectors * 512, image_sectors * 512).is_none());
        assert!(relocate_backup(&mut start, (image_sectors - 1) * 512, 90_000 * 512).is_none());
        let mut start = good.clone();
        start[512 + 40] ^= 1;
        assert!(relocate_backup(&mut start, image_sectors * 512, 90_000 * 512).is_none());
        let mut start = vec![0_u8; 1024 * 1024];
        assert!(relocate_backup(&mut start, image_sectors * 512, 90_000 * 512).is_none());
        assert_eq!(start, vec![0_u8; 1024 * 1024]);
    }
}
