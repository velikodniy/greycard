//! A rename that never replaces a file: what an import, a move, and an
//! export under a name of its own land by.

use std::path::Path;

/// Rename `from` to `to` only when nothing is at `to`: an error of kind
/// `AlreadyExists` otherwise, and `to` untouched. `std::fs::rename`
/// replaces on every platform, so a check before it leaves a moment in
/// which a file could appear and be written over; this has none where
/// the platform can say it at once: `renameat2(RENAME_NOREPLACE)` on
/// Linux, `renamex_np(RENAME_EXCL)` on macOS, `MoveFileExW` without
/// `MOVEFILE_REPLACE_EXISTING` on Windows. Where the file system refuses
/// the flag (a FUSE mount without rename2, a macOS volume that refuses
/// RENAME_EXCL), a hard link then an unlink, which also cannot replace;
/// and where it has no hard links either, the check and the rename, the
/// moment and all. Says which it took, for the log.
pub fn rename_noreplace(from: &Path, to: &Path) -> std::io::Result<&'static str> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
        let (f, t) = (verbatim(from)?, verbatim(to)?);
        // SAFETY: both are null-terminated UTF-16 paths that outlive
        // the call, which only reads them. No flags: no replacing and
        // no copying across volumes.
        let moved = unsafe { MoveFileExW(f.as_ptr(), t.as_ptr(), 0) };
        if moved != 0 {
            Ok("MoveFileExW")
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(not(windows))]
    greycard_core::fs::rename_noreplace(from, to)
}

/// A path as MoveFileExW wants it, null-terminated: absolute, and
/// with the `\\?\` prefix a path over 260 characters needs. The
/// standard library puts the prefix on for its own calls and not for
/// one made by hand, so without this a long import name got "cannot
/// find the path" at the rename after the copy was made.
#[cfg(windows)]
fn verbatim(p: &Path) -> std::io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    // Absolute resolves `.` and `..` and turns every slash, which a
    // verbatim path requires since nothing is parsed after the prefix.
    let p = std::path::absolute(p)?;
    let prefix = match p.components().next() {
        Some(Component::Prefix(c)) => c.kind(),
        _ => return Err(std::io::Error::other("no prefix on an absolute path")),
    };
    let mut wide: Vec<u16> = match prefix {
        Prefix::Verbatim(_)
        | Prefix::VerbatimUNC(..)
        | Prefix::VerbatimDisk(_)
        | Prefix::DeviceNS(_) => p.as_os_str().encode_wide().collect(),
        Prefix::UNC(..) => {
            // `\\server\share\...` is `\\?\UNC\server\share\...`.
            let rest: Vec<u16> = p.as_os_str().encode_wide().skip(2).collect();
            r"\\?\UNC\".encode_utf16().chain(rest).collect()
        }
        Prefix::Disk(_) => r"\\?\"
            .encode_utf16()
            .chain(p.as_os_str().encode_wide())
            .collect(),
    };
    wide.push(0);
    Ok(wide)
}
