//! Reading text and writing files safely. Paths must already be resolved by
//! [`crate::Context`].

use std::{
    ffi::CString,
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, fs::PermissionsExt},
    },
    path::Path,
};

use crate::{Error, ErrorCode, Result, contract::LineEnding};

pub(crate) const BOM: &str = "\u{feff}";
/// Largest file that text operations load.
pub const MAX_TEXT_BYTES: u64 = 50 * 1024 * 1024;
/// From `sys/clonefile.h`; the `libc` crate lacks it.
const CLONE_NOFOLLOW: u32 = 0x0001;
/// Hashes are shown at this length and compared by prefix.
pub const SHORT_HASH: usize = 16;

#[derive(Debug, Clone)]
pub struct TextFile {
    /// Contents without the byte order mark. Line endings are untouched.
    pub text: String,
    pub bom: bool,
    pub line_ending: LineEnding,
    /// Full hash of the bytes on disk.
    pub hash: String,
}

impl TextFile {
    /// Bytes to write back for new text, with the byte order mark restored.
    pub fn encode(&self, text: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len() + 3);
        if self.bom {
            out.extend_from_slice(BOM.as_bytes());
        }
        out.extend_from_slice(text.as_bytes());
        out
    }

    /// Converts text from a caller, who writes `\n`, to this file's style.
    pub fn adapt(&self, text: &str) -> String {
        if self.line_ending == LineEnding::Crlf {
            text.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            text.to_owned()
        }
    }
}

pub fn hash_bytes(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

pub fn hash_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).map_err(|e| Error::io(path, &e))?;
    let mut hasher = blake3::Hasher::new();
    io::copy(&mut file, &mut hasher).map_err(|e| Error::io(path, &e))?;
    Ok(hasher.finalize().to_hex().to_string())
}

pub fn short_hash(hash: &str) -> &str {
    hash.get(..SHORT_HASH).unwrap_or(hash)
}

/// Compares with what a caller passed as `expect_hash`.
pub fn check_hash(path: &Path, actual: &str, expected: Option<&str>) -> Result<()> {
    let Some(expected) = expected else {
        return Ok(());
    };
    if expected.len() < 8 {
        return Err(Error::invalid("`expect_hash` needs at least 8 characters"));
    }
    if actual.starts_with(&expected.to_ascii_lowercase()) {
        return Ok(());
    }
    Err(Error::new(
        ErrorCode::StaleFile,
        format!("{} changed since it was read", path.display()),
    )
    .hint(format!(
        "View the file again. Its hash is now {}.",
        short_hash(actual)
    )))
}

pub fn looks_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(8192)].contains(&0)
}

pub fn line_ending(text: &str) -> LineEnding {
    let total = text.matches('\n').count();
    let crlf = text.matches("\r\n").count();
    match (total, crlf) {
        (0, _) => LineEnding::None,
        (_, 0) => LineEnding::Lf,
        (t, c) if t == c => LineEnding::Crlf,
        _ => LineEnding::Mixed,
    }
}

pub fn read_text(path: &Path) -> Result<TextFile> {
    decode(path, read_bytes(path)?)
}

/// Contents of a file that is small enough for text operations.
pub fn read_bytes(path: &Path) -> Result<Vec<u8>> {
    let meta = fs::metadata(path).map_err(|e| Error::io(path, &e))?;
    if !meta.is_file() {
        return Err(Error::new(
            ErrorCode::WrongKind,
            format!("{} is not a file", path.display()),
        ));
    }
    let too_large = || {
        Error::new(
            ErrorCode::TooLarge,
            format!("{} is larger than 50 MB", path.display()),
        )
    };
    if meta.len() > MAX_TEXT_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|f| f.take(MAX_TEXT_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| Error::io(path, &e))?;
    if bytes.len() as u64 > MAX_TEXT_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

/// A rough reading of text that [`decode`] refused for not being UTF-8, only
/// good for searching. `None` for binary contents. Without the mark of UTF-16,
/// every byte becomes one character, as in Latin-1: that is right for ASCII in
/// nearly all encodings, but other characters may be wrong.
pub fn guess_text(bytes: &[u8]) -> Option<String> {
    let utf16 = |unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..]
            .as_chunks()
            .0
            .iter()
            .map(|&pair| unit(pair))
            .collect();
        String::from_utf16_lossy(&units)
    };
    let text = match bytes {
        [0xff, 0xfe, ..] => utf16(u16::from_le_bytes),
        [0xfe, 0xff, ..] => utf16(u16::from_be_bytes),
        _ => bytes.iter().copied().map(char::from).collect(),
    };
    (!text.contains('\0')).then_some(text)
}

/// Turns bytes into text, refusing binary and anything that is not UTF-8.
pub fn decode(path: &Path, bytes: Vec<u8>) -> Result<TextFile> {
    let not_text =
        |why: &str| Error::new(ErrorCode::NotText, format!("{} is {why}", path.display()));
    if looks_binary(&bytes) {
        return Err(not_text("a binary file"));
    }
    let hash = hash_bytes(&bytes);
    let mut text = String::from_utf8(bytes).map_err(|_| not_text("not UTF-8 text"))?;
    let bom = text.starts_with(BOM);
    if bom {
        text.drain(..BOM.len());
    }
    Ok(TextFile {
        line_ending: line_ending(&text),
        text,
        bom,
        hash,
    })
}

/// Replaces or creates a file in one step: readers see the old contents or the
/// new, never a mixture. Keeps permissions, access lists and extended
/// attributes of a file that exists. `mode` applies to new files.
pub fn write_atomic(path: &Path, bytes: &[u8], mode: Option<u32>) -> Result<()> {
    let fail = |e: &io::Error| Error::io(path, e);
    // Follow a link rather than replace it.
    let target = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_symlink() => fs::canonicalize(path).map_err(|e| fail(&e))?,
        _ => path.to_owned(),
    };
    let existing = match fs::metadata(&target) {
        Ok(meta) if meta.is_file() => true,
        Ok(_) => {
            return Err(Error::new(
                ErrorCode::WrongKind,
                format!("{} is not a file", path.display()),
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(fail(&e)),
    };
    if existing && !writable(&target) {
        return Err(Error::new(
            ErrorCode::PermissionDenied,
            format!("{} is read-only", path.display()),
        ));
    }
    let parent = target.parent().unwrap_or(Path::new("/"));
    let mut temp = tempfile::Builder::new()
        .prefix(".fennio-")
        .tempfile_in(parent)
        .map_err(|e| fail(&e))?;
    if existing {
        // Before the contents, so that the modification time is new.
        copy_metadata(&target, temp.as_file()).map_err(|e| fail(&e))?;
    } else {
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(mode.unwrap_or(0o666 & !umask())))
            .map_err(|e| fail(&e))?;
    }
    temp.write_all(bytes)
        .and_then(|()| write_barrier(temp.as_file()))
        .map_err(|e| fail(&e))?;
    if existing {
        temp.persist(&target).map_err(|e| fail(&e.error))?;
    } else {
        // Refuses if someone else created the file in the meantime.
        match temp.persist_noclobber(&target) {
            // Some disks, such as exFAT, cannot do that in one step. Checking
            // first leaves a tiny window, which is the best they allow.
            Err(e)
                if e.error.raw_os_error() == Some(libc::ENOTSUP)
                    && fs::symlink_metadata(&target)
                        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound) =>
            {
                e.file.persist(&target).map_err(|e| fail(&e.error))?;
            }
            result => {
                result.map_err(|e| fail(&e.error))?;
            }
        }
    }
    Ok(())
}

/// Makes the contents reach the disk before anything written later, such as the
/// new name. After a power cut the file is then the old one or the new one, but
/// never empty. `File::sync_all` also empties the disk's own cache, which is
/// many times slower and adds nothing to that.
fn write_barrier(file: &File) -> io::Result<()> {
    // SAFETY: the descriptor is open for as long as `file` is borrowed.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_BARRIERFSYNC) } != -1 {
        return Ok(());
    }
    // Not every kind of disk can do that.
    file.sync_all()
}

/// Copies one file, sharing its storage when the volume allows. Returns the
/// bytes that really had to be copied. `to` must not exist. A symlink is
/// copied as a symlink.
pub fn clone_or_copy(from: &Path, to: &Path) -> Result<u64> {
    let (source, target) = (c_path(from)?, c_path(to)?);
    // SAFETY: both are valid NUL-terminated strings that outlive the call.
    let cloned = unsafe { libc::clonefile(source.as_ptr(), target.as_ptr(), CLONE_NOFOLLOW) };
    if cloned == 0 {
        return Ok(0);
    }
    let error = io::Error::last_os_error();
    if !matches!(
        error.raw_os_error(),
        Some(libc::ENOTSUP | libc::EXDEV | libc::EINVAL)
    ) {
        let blamed = if error.kind() == io::ErrorKind::AlreadyExists {
            to
        } else {
            from
        };
        return Err(Error::io(blamed, &error));
    }
    let meta = fs::symlink_metadata(from).map_err(|e| Error::io(from, &e))?;
    if meta.is_symlink() {
        let link = fs::read_link(from).map_err(|e| Error::io(from, &e))?;
        std::os::unix::fs::symlink(link, to).map_err(|e| Error::io(to, &e))?;
        return Ok(0);
    }
    if !meta.is_file() {
        return Err(Error::new(
            ErrorCode::WrongKind,
            format!("{} is not a file", from.display()),
        ));
    }
    if fs::symlink_metadata(to).is_ok() {
        return Err(Error::io(to, &io::ErrorKind::AlreadyExists.into()));
    }
    fs::copy(from, to).map_err(|e| Error::io(from, &e))
}

fn writable(path: &Path) -> bool {
    c_path(path).is_ok_and(|p| {
        // SAFETY: `p` is a valid NUL-terminated string that outlives the call.
        unsafe { libc::access(p.as_ptr(), libc::W_OK) == 0 }
    })
}

fn copy_metadata(from: &Path, to: &File) -> io::Result<()> {
    let source = File::open(from)?;
    // SAFETY: both descriptors are open for the whole call, and a null state
    // is allowed.
    let result = unsafe {
        libc::fcopyfile(
            source.as_raw_fd(),
            to.as_raw_fd(),
            std::ptr::null_mut(),
            libc::COPYFILE_METADATA,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn umask() -> u32 {
    use std::sync::OnceLock;
    static UMASK: OnceLock<u32> = OnceLock::new();
    // Reading the mask means setting it, so do it once.
    *UMASK.get_or_init(|| {
        // SAFETY: `umask` has no preconditions and cannot fail.
        unsafe {
            let mask = libc::umask(0o077);
            libc::umask(mask);
            u32::from(mask)
        }
    })
}

fn c_path(path: &Path) -> Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| Error::invalid("a path cannot contain a NUL byte"))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn writes_keep_mode_and_attributes() {
        let d = dir();
        let file = d.path().join("run.sh");
        fs::write(&file, "old").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o750)).unwrap();
        let set = std::process::Command::new("xattr")
            .args(["-w", "dev.fennio.test", "kept"])
            .arg(&file)
            .status()
            .unwrap();
        assert!(set.success());

        write_atomic(&file, b"new", None).unwrap();

        assert_eq!(fs::read(&file).unwrap(), b"new");
        assert_eq!(mode(&file), 0o750);
        let got = std::process::Command::new("xattr")
            .args(["-p", "dev.fennio.test"])
            .arg(&file)
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&got.stdout).trim(), "kept");
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1, "no temp left");
    }

    #[test]
    fn writing_updates_the_modification_time() {
        let d = dir();
        let file = d.path().join("a");
        fs::write(&file, "old").unwrap();
        let past = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(past)
            .unwrap();
        write_atomic(&file, b"new", None).unwrap();
        assert!(fs::metadata(&file).unwrap().modified().unwrap() > past);
    }

    #[test]
    fn new_files_get_the_requested_mode() {
        let d = dir();
        let file = d.path().join("secret");
        write_atomic(&file, b"x", Some(0o600)).unwrap();
        assert_eq!(mode(&file), 0o600);
        let plain = d.path().join("plain");
        write_atomic(&plain, b"x", None).unwrap();
        assert_eq!(mode(&plain), 0o666 & !umask());
    }

    /// An exFAT disk in a file, as on a USB stick.
    struct ExFat {
        dir: tempfile::TempDir,
    }

    impl ExFat {
        fn mount() -> Self {
            let disk = Self { dir: dir() };
            let image = disk.dir.path().join("disk.dmg");
            Self::hdiutil(
                &[
                    "create", "-size", "8m", "-fs", "ExFAT", "-volname", "FENNIO",
                ],
                &image,
            );
            fs::create_dir(disk.path()).unwrap();
            let point = disk.path();
            Self::hdiutil(
                &[
                    "attach",
                    "-nobrowse",
                    "-mountpoint",
                    point.to_str().unwrap(),
                ],
                &image,
            );
            disk
        }

        fn path(&self) -> std::path::PathBuf {
            self.dir.path().join("mount")
        }

        fn hdiutil(args: &[&str], last: &Path) {
            let output = std::process::Command::new("hdiutil")
                .args(args)
                .arg(last)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }
    }

    impl Drop for ExFat {
        fn drop(&mut self) {
            let _ = std::process::Command::new("hdiutil")
                .args(["detach", "-force"])
                .arg(self.path())
                .output();
        }
    }

    #[test]
    #[ignore = "mounts a disk image"]
    fn works_on_exfat() {
        let disk = ExFat::mount();
        let file = disk.path().join("a.txt");
        write_atomic(&file, b"one", None).unwrap();
        write_atomic(&file, b"two", None).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"two");
        let copy = disk.path().join("b.txt");
        assert_eq!(clone_or_copy(&file, &copy).unwrap(), 3);
        assert_eq!(fs::read(&copy).unwrap(), b"two");
    }

    #[test]
    fn links_are_followed_not_replaced() {
        let d = dir();
        let (file, link) = (d.path().join("real"), d.path().join("link"));
        fs::write(&file, "old").unwrap();
        symlink("real", &link).unwrap();
        write_atomic(&link, b"new", None).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read(&file).unwrap(), b"new");
    }

    #[test]
    fn read_only_files_and_folders_are_refused() {
        let d = dir();
        let file = d.path().join("a");
        fs::write(&file, "old").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
        let error = write_atomic(&file, b"new", None).unwrap_err();
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        assert_eq!(fs::read(&file).unwrap(), b"old");
        assert_eq!(
            write_atomic(d.path(), b"x", None).unwrap_err().code,
            ErrorCode::WrongKind
        );
    }

    #[test]
    fn text_round_trips_exactly() {
        let d = dir();
        let file = d.path().join("a");
        let bytes = "\u{feff}one\r\ntwo\r\n".as_bytes();
        fs::write(&file, bytes).unwrap();
        let read = read_text(&file).unwrap();
        assert!(read.bom);
        assert_eq!(read.line_ending, LineEnding::Crlf);
        assert_eq!(read.text, "one\r\ntwo\r\n");
        assert_eq!(read.encode(&read.text), bytes);
        assert_eq!(read.adapt("x\ny\r\n"), "x\r\ny\r\n");
        assert_eq!(read.hash, hash_file(&file).unwrap());
    }

    #[test]
    fn binary_and_other_encodings_are_refused() {
        for bytes in [vec![b'a', 0, b'b'], vec![b'c', 0xe9, b'a']] {
            let error = decode(Path::new("x"), bytes).unwrap_err();
            assert_eq!(error.code, ErrorCode::NotText);
        }
    }

    #[test]
    fn hashes_compare_by_prefix() {
        let hash = hash_bytes(b"x");
        let path = Path::new("x");
        assert!(check_hash(path, &hash, None).is_ok());
        assert!(check_hash(path, &hash, Some(short_hash(&hash))).is_ok());
        assert_eq!(
            check_hash(path, &hash, Some("0000000000"))
                .unwrap_err()
                .code,
            ErrorCode::StaleFile
        );
        assert_eq!(
            check_hash(path, &hash, Some(&hash[..4])).unwrap_err().code,
            ErrorCode::InvalidInput
        );
    }

    #[test]
    fn cloning_copies_files_and_links() {
        let d = dir();
        let file = d.path().join("a");
        fs::write(&file, "data").unwrap();
        let copy = d.path().join("b");
        clone_or_copy(&file, &copy).unwrap();
        fs::write(&file, "changed").unwrap();
        assert_eq!(fs::read(&copy).unwrap(), b"data");
        assert_eq!(
            clone_or_copy(&file, &copy).unwrap_err().code,
            ErrorCode::AlreadyExists
        );
        symlink("nowhere", d.path().join("l")).unwrap();
        clone_or_copy(&d.path().join("l"), &d.path().join("l2")).unwrap();
        assert_eq!(
            fs::read_link(d.path().join("l2")).unwrap(),
            Path::new("nowhere")
        );
    }
}
