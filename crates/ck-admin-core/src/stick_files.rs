//! Files for the contestant's Desktop or Documents.
//!
//! The admin adds files to a profile; each is copied into the profile's `files` folder. When a stick
//! is made, the files are read and checked once, their entries go into the stick's settings (which
//! the Hub signs) and their bytes onto the stick's `CKCONFIG` partition, where the agent finds them
//! and copies each one that matches its entry. See `ck_protocol::files`.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use ck_image::{
    find_config, has_config_partition, read_config_file, read_partitions, write_config_file,
};
use ck_protocol::{
    FileTarget, MAX_STICK_FILE_NAME_BYTES, MAX_STICK_FILES, MAX_STICK_FILES_TOTAL_BYTES, StickFile,
    is_valid_stick_file_name, stored_name,
};
use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::file::folder_of;
use crate::profile::Profile;

/// The folder beside a profile file where its files are kept.
pub const FILES_FOLDER: &str = "files";

/// What the settings file, its signature and the FAT structures need on the partition, besides the
/// wallpaper and the files: the real use is a few KiB, the rest is rounding up to whole clusters.
pub(crate) const PARTITION_RESERVE: u64 = 1024 * 1024;

/// A file of a profile: the name the contestant sees and the folder it goes to. The bytes are in
/// the profile's `files` folder under that name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileFile {
    pub name: String,
    pub target: FileTarget,
}

fn problem(text: impl Into<String>) -> Error {
    Error::Files(text.into())
}

pub(crate) fn megabytes(bytes: u64) -> String {
    let tenths = bytes.saturating_mul(10) / (1024 * 1024);
    format!("{}.{} MB", tenths / 10, tenths % 10)
}

/// A name the contestant can see, made from a name that may not be one: folders and forbidden
/// characters become `_`, hidden and reserved names get a `_` in front, a launcher gets `.txt`.
/// Never returns a name that [`is_valid_stick_file_name`] refuses, except for the empty name.
#[must_use]
pub fn sanitise_name(raw: &str) -> String {
    // Only the last part of a path is a name: `C:\data\in.txt` is `in.txt`.
    let last = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut name: String = last
        .chars()
        .map(|c| if is_valid_character(c) { c } else { '_' })
        .collect();
    name = name.trim_matches([' ', '.']).to_owned();
    if name.is_empty() {
        return name;
    }
    if name.to_ascii_lowercase().ends_with(".desktop") {
        name.push_str(".txt");
    }
    let mut candidate = cut(&name, MAX_STICK_FILE_NAME_BYTES);
    // Reserved names are the only ones left that the check can refuse.
    if !is_valid_stick_file_name(&candidate) {
        candidate = cut(&format!("_{name}"), MAX_STICK_FILE_NAME_BYTES);
    }
    candidate
}

fn is_valid_character(c: char) -> bool {
    is_valid_stick_file_name(&format!("a{c}a"))
}

/// `text` shortened to at most `limit` bytes at a character boundary, keeping a short extension.
fn cut(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let (stem, extension) = match text.rfind('.') {
        Some(at) if text.len() - at <= 12 && at > 0 => text.split_at(at),
        _ => (text, ""),
    };
    let room = limit - extension.len();
    let mut end = room.min(stem.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{extension}", stem[..end].trim_end_matches([' ', '.']))
}

/// How many bytes of files a stick made from `base` can carry together with a wallpaper of
/// `wallpaper_bytes`: what is left of its `CKCONFIG` partition, at most
/// [`MAX_STICK_FILES_TOTAL_BYTES`]. Zero for an image that has no such partition.
///
/// # Errors
/// [`Error`] when the image cannot be read.
pub fn capacity(base: &Path, wallpaper_bytes: u64) -> Result<u64, Error> {
    let mut file =
        File::open(base).map_err(|e| Error::io(format!("opening {}", base.display()), e))?;
    let partitions = read_partitions(&mut file)?;
    let Some(config) = find_config(&partitions) else {
        return Ok(0);
    };
    let size = config.end_byte() - config.start_byte();
    Ok(size
        .saturating_sub(wallpaper_bytes)
        .saturating_sub(PARTITION_RESERVE)
        .min(MAX_STICK_FILES_TOTAL_BYTES))
}

/// Copies `source` into the profile's `files` folder and adds it to the profile. Returns the name
/// it has on the stick, which is `source`'s name made safe by [`sanitise_name`].
///
/// `limit` is the most the files may weigh together, from [`capacity`] or
/// [`MAX_STICK_FILES_TOTAL_BYTES`].
///
/// # Errors
/// [`Error::Files`] when the file is not a regular file, is too large, has a name that is taken, or
/// would be one file too many; or an I/O error.
pub fn add_file(
    profile_path: &Path,
    profile: &mut Profile,
    source: &Path,
    target: FileTarget,
    limit: u64,
) -> Result<String, Error> {
    let raw = source
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| problem("The file name is not text."))?;
    // `raw` is already only a name: on Linux and macOS a backslash in it does not start a folder.
    let name = sanitise_name(&raw.replace('\\', "_"));
    if name.is_empty() || !is_valid_stick_file_name(&name) {
        return Err(problem("The file has no usable name."));
    }
    if profile.files.len() >= MAX_STICK_FILES {
        return Err(problem(format!(
            "A stick can carry {MAX_STICK_FILES} files at most."
        )));
    }
    if profile
        .files
        .iter()
        .any(|file| file.name.eq_ignore_ascii_case(&name))
    {
        return Err(problem(format!("A file called {name} is already added.")));
    }
    let meta = fs::metadata(source)
        .map_err(|e| problem(format!("{} could not be read: {e}", source.display())))?;
    if !meta.is_file() {
        return Err(problem(format!("{} is not a file.", source.display())));
    }
    let used: u64 = profile
        .files
        .iter()
        .filter_map(|file| stored_path(profile_path, &file.name).ok())
        .filter_map(|path| fs::metadata(path).ok())
        .map(|meta| meta.len())
        .sum();
    if meta.len().saturating_add(used) > limit {
        return Err(problem(format!(
            "The files may weigh {} together, so {name} does not fit.",
            megabytes(limit)
        )));
    }
    let copy = stored_path(profile_path, &name)?;
    let folder = folder_of(profile_path).join(FILES_FOLDER);
    fs::create_dir_all(&folder)
        .map_err(|e| Error::io(format!("creating {}", folder.display()), e))?;
    let mut input =
        File::open(source).map_err(|e| Error::io(format!("opening {}", source.display()), e))?;
    // `create_new`: a copy with other bytes, left over or another profile's, is never replaced.
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&copy)
    {
        Ok(mut output) => {
            if let Err(e) = copy_whole(&mut input, &mut output, meta.len()) {
                let _ = fs::remove_file(&copy);
                return Err(Error::io(format!("copying {}", source.display()), e));
            }
        }
        // A removed file whose copy another profile still uses can be added again.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if !same_content(source, &copy, meta.len())? {
                return Err(problem(format!(
                    "The files folder already has a different file called {name}. Please rename the file and add it again."
                )));
            }
        }
        Err(e) => return Err(Error::io(format!("creating {}", copy.display()), e)),
    }
    profile.files.push(ProfileFile {
        name: name.clone(),
        target,
    });
    Ok(name)
}

/// Copies exactly `length` bytes. A source that changed since it was measured would leave a cut copy
/// that is later hashed and put on sticks as if it were whole.
fn copy_whole(
    input: impl Read,
    output: &mut impl std::io::Write,
    length: u64,
) -> std::io::Result<()> {
    // One byte more than the length, so growth is noticed without copying it all.
    if std::io::copy(&mut input.take(length + 1), output)? == length {
        Ok(())
    } else {
        Err(std::io::Error::other(
            "The file changed while it was copied.",
        ))
    }
}

/// Whether `source` and `copy` both hold exactly `length` bytes, the same ones. `length` is what the
/// limit was checked against: a source that grew since then is not taken.
fn same_content(source: &Path, copy: &Path, length: u64) -> Result<bool, Error> {
    let read = |path: &Path| {
        let mut bytes = Vec::new();
        // One byte more than the length, so growth is noticed without reading it all.
        File::open(path)
            .and_then(|file| file.take(length + 1).read_to_end(&mut bytes))
            .map_err(|e| Error::io(format!("reading {}", path.display()), e))?;
        Ok::<_, Error>(bytes)
    };
    let (source, copy) = (read(source)?, read(copy)?);
    Ok(source.len() as u64 == length && source == copy)
}

/// Whether another profile saved beside this one lists `name`: they share the `files` folder.
fn used_by_another_profile(profile_path: &Path, name: &str) -> Result<bool, Error> {
    // Only the names are read: a profile that no longer passes the checks still needs its files.
    #[derive(Deserialize)]
    struct Listing {
        files: Vec<Listed>,
    }
    #[derive(Deserialize)]
    struct Listed {
        name: String,
    }
    let folder = folder_of(profile_path);
    let failed = |e| Error::io(format!("reading {}", folder.display()), e);
    for entry in fs::read_dir(folder).map_err(failed)? {
        let path = entry.map_err(failed)?.path();
        if path.file_name() == profile_path.file_name() || !path.is_file() {
            continue;
        }
        let file =
            File::open(&path).map_err(|e| Error::io(format!("reading {}", path.display()), e))?;
        // Read as a stream, whatever the size: an image beside the profile fails at its first byte.
        match serde_json::from_reader::<_, Listing>(std::io::BufReader::new(file)) {
            Ok(other) => {
                if other
                    .files
                    .iter()
                    .any(|f| f.name.eq_ignore_ascii_case(name))
                {
                    return Ok(true);
                }
            }
            Err(e) if e.is_io() => {
                return Err(Error::io(format!("reading {}", path.display()), e.into()));
            }
            Err(_) => {}
        }
    }
    Ok(false)
}

/// Takes a file out of the profile and deletes its copy, unless another profile in the same folder
/// uses it.
///
/// # Errors
/// An I/O error other than the copy being gone already.
pub fn remove_file(profile_path: &Path, profile: &mut Profile, name: &str) -> Result<(), Error> {
    profile.files.retain(|file| file.name != name);
    // A hand-edited profile can hold any text as a name; only a name a file could have been added
    // under is joined to the folder, so nothing outside it is ever deleted.
    if !is_valid_stick_file_name(name) {
        return Ok(());
    }
    let copy = stored_path(profile_path, name)?;
    if used_by_another_profile(profile_path, name)? {
        return Ok(());
    }
    match fs::remove_file(&copy) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(format!("removing {}", copy.display()), e)),
    }
}

/// Copies a profile's files next to a profile file saved somewhere else. A file of the same name
/// that is already there with other content belongs to another profile and is never replaced.
///
/// # Errors
/// [`Error::Files`] for such a file; an I/O error, or a file of the profile that is missing.
pub fn copy_files(from: &Path, to: &Path, files: &[ProfileFile]) -> Result<(), Error> {
    if files.is_empty() || folder_of(from) == folder_of(to) {
        return Ok(());
    }
    let folder = folder_of(to).join(FILES_FOLDER);
    fs::create_dir_all(&folder)
        .map_err(|e| Error::io(format!("creating {}", folder.display()), e))?;
    for file in files {
        // The same check as when the files are read for a stick: a hand-edited name must not lead
        // the copy outside either folder.
        if !is_valid_stick_file_name(&file.name) {
            return Err(problem(format!("The name {} is not allowed.", file.name)));
        }
        let (source, target) = (stored_path(from, &file.name)?, stored_path(to, &file.name)?);
        let bytes =
            fs::read(&source).map_err(|e| Error::io(format!("reading {}", source.display()), e))?;
        match fs::read(&target) {
            Ok(there) if there == bytes => continue,
            Ok(_) => {
                return Err(problem(format!(
                    "That folder already has a different file called {}. Please choose another folder.",
                    file.name
                )));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io(format!("reading {}", target.display()), e)),
        }
        fs::write(&target, bytes)
            .map_err(|e| Error::io(format!("writing {}", target.display()), e))?;
    }
    Ok(())
}

/// Where the copy of the file `name` is kept.
fn stored_path(profile_path: &Path, name: &str) -> Result<PathBuf, Error> {
    let folder = folder_of(profile_path).join(FILES_FOLDER);
    let path = folder.join(name);
    // A link in place of the folder or the file would lead a read, write or delete outside the
    // profile. Links above the profile folder are the admin's own choice of place.
    for part in [&folder, &path] {
        if fs::symlink_metadata(part).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(problem(format!(
                "{} is a link, which is not allowed.",
                part.display()
            )));
        }
    }
    Ok(path)
}

/// A profile's files as they are read for one build: the entries for the settings and the bytes
/// for the partition, in the same order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StickFiles {
    entries: Vec<StickFile>,
    contents: Vec<Vec<u8>>,
}

impl StickFiles {
    /// Reads the files of `profile` from beside `profile_path`, checks them against `limit` and
    /// hashes them. Nothing is trusted from the profile file: names are checked again and the
    /// sizes and hashes are those of the bytes read now.
    ///
    /// # Errors
    /// [`Error::Files`] for a missing file, a name that is not allowed, or too many bytes.
    pub fn read(profile_path: &Path, profile: &Profile, limit: u64) -> Result<Self, Error> {
        let mut files = Self::default();
        if profile.files.len() > MAX_STICK_FILES {
            return Err(problem(format!(
                "A stick can carry {MAX_STICK_FILES} files at most."
            )));
        }
        let mut total: u64 = 0;
        for (index, file) in profile.files.iter().enumerate() {
            if !is_valid_stick_file_name(&file.name) {
                return Err(problem(format!("The name {} is not allowed.", file.name)));
            }
            // A local file must not bypass the Hub selection and its download checks.
            if file.target == FileTarget::Docs {
                return Err(problem("Choose contest documents in the Hub library."));
            }
            let path = stored_path(profile_path, &file.name)?;
            let bytes = read_limited(&path, limit.saturating_sub(total), &file.name)?;
            total += bytes.len() as u64;
            files.entries.push(StickFile {
                name: file.name.clone(),
                target: file.target,
                stored: stored_name(index + 1),
                size: bytes.len() as u64,
                sha256: ck_crypto::sha256_hex(&bytes),
            });
            files.contents.push(bytes);
        }
        Ok(files)
    }

    /// Reads the profile's files for a stick made from `base`, checks that the image can carry them
    /// next to a wallpaper of `wallpaper_bytes`, and lists them in the profile's stick settings.
    /// Call it before anything is made or minted. A profile without files gives no files and
    /// does not look at the image.
    ///
    /// # Errors
    /// Any error of [`StickFiles::read`] and [`StickFiles::check_fits`].
    pub fn prepare(
        profile_path: &Path,
        profile: &mut Profile,
        base: &Path,
        wallpaper_bytes: u64,
    ) -> Result<Self, Error> {
        profile.settings.docs.clear();
        if profile.files.is_empty() {
            // A list left in the settings would be signed and name files that are not on the stick.
            profile.settings.files.clear();
            return Ok(Self::default());
        }
        let files = Self::read(profile_path, profile, MAX_STICK_FILES_TOTAL_BYTES)?;
        files.check_fits(base, wallpaper_bytes)?;
        files.list_in(profile);
        Ok(files)
    }

    /// The entries for the stick's settings.
    #[must_use]
    pub fn entries(&self) -> &[StickFile] {
        &self.entries
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Bytes of all the files together.
    #[must_use]
    pub fn total_bytes(&self) -> u64 {
        self.entries.iter().map(|file| file.size).sum()
    }

    /// Puts the entries into the profile's stick settings, so the settings that are written and
    /// signed list exactly these files.
    pub fn list_in(&self, profile: &mut Profile) {
        profile.settings.files.clone_from(&self.entries);
    }

    /// Fails before an image is made when `base` cannot carry these files.
    ///
    /// # Errors
    /// [`Error::Files`] when the image has no `CKCONFIG` partition or too little room left.
    pub fn check_fits(&self, base: &Path, wallpaper_bytes: u64) -> Result<(), Error> {
        if self.is_empty() {
            return Ok(());
        }
        let room = capacity(base, wallpaper_bytes)?;
        if room == 0 {
            return Err(problem(
                "This image cannot carry files. Please use a Keeper OS image with a settings partition.",
            ));
        }
        if self.total_bytes() > room {
            return Err(problem(format!(
                "The files weigh {} and this image has room for {}.",
                megabytes(self.total_bytes()),
                megabytes(room)
            )));
        }
        Ok(())
    }

    /// Writes the bytes onto the `CKCONFIG` partition of `image` as `file-1`, `file-2`, ... The
    /// files of an earlier set are emptied first.
    ///
    /// # Errors
    /// [`Error::Files`] when the image has no `CKCONFIG` partition; or an error of the writer.
    pub fn write_to(&self, image: &Path) -> Result<(), Error> {
        if !has_config_partition(image)? {
            return if self.is_empty() {
                Ok(())
            } else {
                Err(problem("This image has no settings partition for files."))
            };
        }
        // All of them before any new one: old bytes still on the partition would take the room the
        // capacity check counted on, and the write would stop half way.
        for number in 1..=MAX_STICK_FILES {
            let name = stored_name(number);
            let filled = match read_config_file(image, &name) {
                Ok(old) => !old.is_empty(),
                // Longer than the reader's cap, so it is certainly there and takes room: empty it too.
                Err(ck_image::Error::FileTooLarge { .. }) => true,
                Err(_) => false,
            };
            if filled {
                write_config_file(image, &name, &[])?;
            }
        }
        for (entry, bytes) in self.entries.iter().zip(&self.contents) {
            write_config_file(image, &entry.stored, bytes)?;
        }
        Ok(())
    }
}

/// The bytes of a file, refusing one that is not a regular file or is longer than `room`.
fn read_limited(path: &Path, room: u64, name: &str) -> Result<Vec<u8>, Error> {
    let file = File::open(path).map_err(|e| problem(format!("{name} could not be read: {e}")))?;
    let meta = file
        .metadata()
        .map_err(|e| problem(format!("{name} could not be read: {e}")))?;
    if !meta.is_file() {
        return Err(problem(format!("{name} is not a file.")));
    }
    if meta.len() > room {
        return Err(problem(format!(
            "The files are larger than the {} this stick can carry.",
            megabytes(MAX_STICK_FILES_TOTAL_BYTES.min(room))
        )));
    }
    let mut bytes = Vec::new();
    file.take(room + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| problem(format!("{name} could not be read: {e}")))?;
    if bytes.len() as u64 > room {
        return Err(problem(format!("{name} grew while it was read.")));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_that_changed_since_it_was_measured_is_not_taken() {
        for length in [3, 5] {
            assert!(copy_whole(&b"four"[..], &mut Vec::new(), length).is_err());
        }
        copy_whole(&b"four"[..], &mut Vec::new(), 4).expect("unchanged");
    }

    #[test]
    fn a_stored_copy_is_reused_only_while_the_source_keeps_its_measured_length() {
        let folder = std::env::temp_dir().join(format!("ck-same-content-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (source, copy) = (folder.join("source"), folder.join("copy"));
        fs::write(&source, b"four").unwrap();
        fs::write(&copy, b"four").unwrap();
        assert!(same_content(&source, &copy, 4).unwrap(), "unchanged");
        // The source grew after it was measured, onto a copy that is as long.
        fs::write(&copy, b"fourfour").unwrap();
        fs::write(&source, b"fourfour").unwrap();
        assert!(
            !same_content(&source, &copy, 4).unwrap(),
            "grown past the measured length"
        );
        fs::write(&copy, b"fouR").unwrap();
        assert!(!same_content(&source, &copy, 4).unwrap());
        let _ = fs::remove_dir_all(&folder);
    }
}
