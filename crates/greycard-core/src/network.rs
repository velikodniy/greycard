//! Whether a path leads to another machine, told by its text alone.
//!
//! On Windows, asking the disk about `\\server\share\a.CR3` opens a
//! connection to that server and may offer it the account's login hash.
//! A path the user chose may do that; one only named inside a file (a
//! carried set's hint) is somebody else's word, and is asked about only
//! under a folder the user chose ([`Trusted`]).

use std::collections::HashSet;
use std::path::Path;

/// What a path that leads off this machine's drives is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `\\server\share\...`.
    Unc,
    /// `\\?\UNC\server\share\...`, as Windows gives a share's canonical
    /// path, or `\\.\UNC\...`.
    VerbatimUnc,
    /// `\\.\...` or `\\?\...` naming no drive letter or volume: a pipe,
    /// or a way round to the network's own device.
    Device,
}

/// The parts of `path`, either slash, with no empty one and no `.`.
fn parts(path: &str) -> impl Iterator<Item = &str> {
    path.split(['/', '\\'])
        .filter(|p| !p.is_empty() && *p != ".")
}

/// What kind of network or device path `path` is, read as Windows reads
/// it, on every platform; none for a path on a drive or a relative one.
pub fn kind(path: &str) -> Option<Kind> {
    let b = path.as_bytes();
    let sep = |i: usize| matches!(b.get(i), Some(b'/' | b'\\'));
    let mark = |i: usize| matches!(b.get(i), Some(b'?' | b'.'));
    let device = sep(0) && sep(1) && mark(2) && sep(3);
    // The object manager's own prefix, which some calls take as `\\?\`.
    let object = sep(0) && b.get(1..3) == Some(b"??") && sep(3);
    if !device && !object {
        return (sep(0) && sep(1)).then_some(Kind::Unc);
    }
    let mut rest = parts(&path[4..]);
    let first = rest.next().unwrap_or_default();
    // `\\.\C:\..\UNC\server` climbs out of its drive.
    if first == ".." || rest.any(|p| p == "..") {
        return Some(Kind::Device);
    }
    if first.eq_ignore_ascii_case("UNC") {
        return Some(Kind::VerbatimUnc);
    }
    let drive = matches!(first.as_bytes(), [l, b':'] if l.is_ascii_alphabetic());
    let volume = first
        .get(..7)
        .is_some_and(|v| v.eq_ignore_ascii_case("Volume{"));
    (!drive && !volume).then_some(Kind::Device)
}

/// A share's path as its server, its share, and what is under it, the
/// case folded as Windows folds it: `\\Server\Share\a` and
/// `\\?\UNC\server\share\a` are one. None for any other path, and for
/// one with a `..` in it, which may name another place than it says.
fn on_share(path: &str) -> Option<Vec<String>> {
    let rest = match kind(path)? {
        Kind::Unc => path,
        Kind::VerbatimUnc => &path[4..],
        Kind::Device => return None,
    };
    let skip = usize::from(kind(path) == Some(Kind::VerbatimUnc));
    let parts: Vec<String> = parts(rest).skip(skip).map(str::to_lowercase).collect();
    (parts.len() >= 2 && !parts.iter().any(|p| p == "..")).then_some(parts)
}

/// Whether `path`, read from a file's contents, is one to be careful of:
/// this is Windows, and it leads to another machine or a device.
pub fn leads_off(path: &Path) -> bool {
    on_windows() && kind(&path.to_string_lossy()).is_some()
}

/// The folders on shares the user chose, each read once: a path is
/// looked up by the folders it is under, however many there are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trusted(HashSet<Vec<String>>);

impl Trusted {
    /// The folders among `folders` that are on a share: no other can
    /// have a share's path under it.
    pub fn new<P: AsRef<Path>>(folders: impl IntoIterator<Item = P>) -> Trusted {
        let mut trusted = Trusted::default();
        trusted.add(folders);
        trusted
    }

    pub fn add<P: AsRef<Path>>(&mut self, folders: impl IntoIterator<Item = P>) {
        for folder in folders {
            // One under a folder held already adds nothing.
            if let Some(f) = on_share(&folder.as_ref().to_string_lossy())
                && !self.holds(&f)
            {
                self.0.insert(f);
            }
        }
    }

    /// Whether `path`, read from a file's contents, must not reach the
    /// disk: it [`leads_off`], and to none of these folders. Told by the
    /// text; nothing is asked of the disk.
    pub fn refuses(&self, path: &Path) -> bool {
        leads_off(path) && !on_share(&path.to_string_lossy()).is_some_and(|p| self.holds(&p))
    }

    fn holds(&self, path: &[String]) -> bool {
        (2..=path.len()).any(|n| self.0.contains(&path[..n]))
    }
}

/// Whether paths mean here what they mean on Windows: elsewhere `//a/b`
/// is a folder of this machine's.
pub fn on_windows() -> bool {
    #[cfg(any(test, feature = "testing"))]
    if AS_WINDOWS.get() {
        return true;
    }
    cfg!(windows)
}

#[cfg(any(test, feature = "testing"))]
thread_local! {
    static AS_WINDOWS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `work` with this thread's paths judged as on Windows, so a test
/// anywhere can see that a path was refused before the disk was asked.
#[cfg(any(test, feature = "testing"))]
pub fn as_windows<T>(work: impl FnOnce() -> T) -> T {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            AS_WINDOWS.set(self.0);
        }
    }
    let _back = Back(AS_WINDOWS.replace(true));
    work()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_told_by_its_text() {
        for (path, want) in [
            (r"\\server\share\a.CR3", Some(Kind::Unc)),
            ("//server/share/a.CR3", Some(Kind::Unc)),
            (r"\/server\share", Some(Kind::Unc)),
            (r"\\10.0.0.1@8080\share", Some(Kind::Unc)),
            (r"\\?\UNC\server\share\a.CR3", Some(Kind::VerbatimUnc)),
            (r"\\?\unc\server\share", Some(Kind::VerbatimUnc)),
            ("//?/UNC/server/share", Some(Kind::VerbatimUnc)),
            (r"\\.\UNC\server\share", Some(Kind::VerbatimUnc)),
            (r"\??\UNC\server\share", Some(Kind::VerbatimUnc)),
            (r"\\.\pipe\greycard", Some(Kind::Device)),
            (
                r"\\?\GLOBALROOT\Device\Mup\server\share",
                Some(Kind::Device),
            ),
            (r"\\.\C:\..\UNC\server\share", Some(Kind::Device)),
            (r"\\?\", Some(Kind::Device)),
            (r"\\?\C:\Photos\a.CR3", None),
            (r"\\.\c:\Photos", None),
            (r"\\?\Volume{0a1b}\Photos", None),
            (r"C:\Photos\a.CR3", None),
            ("C:/Photos/a.CR3", None),
            ("/home/me/a.CR3", None),
            (r"\Photos\a.CR3", None),
            (r"Photos\a.CR3", None),
            ("a.CR3", None),
            ("", None),
            ("é", None),
        ] {
            assert_eq!(kind(path), want, "{path}");
        }
    }

    #[test]
    fn a_share_is_the_same_however_it_is_spelled() {
        let root = Trusted::new([r"\\?\UNC\nas\Photos"]);
        let under = |p: &str| as_windows(|| !root.refuses(Path::new(p)));
        for path in [
            r"\\nas\photos",
            r"\\NAS\Photos\2026\a.CR3",
            "//nas/Photos/2026/a.CR3",
            r"\\?\UNC\nas\Photos\2026\.\a.CR3",
        ] {
            assert!(under(path), "{path}");
        }
        for path in [
            r"\\nas\photos-two\a.CR3",
            r"\\nas",
            r"\\nas2\photos\a.CR3",
            r"\\nas\photos\..\private\a.CR3",
            r"\\.\C:\..\UNC\nas\photos",
        ] {
            assert!(!under(path), "{path}");
        }
        let none = Trusted::new([r"\\nas", "", r"C:\nas\photos"]);
        assert_eq!(none, Trusted::default(), "a server alone, or a drive");
    }

    #[test]
    fn only_a_share_the_user_added_is_asked_about() {
        let roots = Trusted::new([r"\\?\UNC\nas\photos", r"D:\Photos"]);
        let refused = |p: &str| roots.refuses(Path::new(p));
        as_windows(|| {
            assert!(refused(r"\\sender\share\a.CR3"));
            assert!(refused(r"\\.\pipe\a"));
            assert!(!refused(r"\\nas\photos\a.CR3"));
            assert!(!refused(r"E:\a.CR3"));
        });
        assert_eq!(refused("//sender/share/a.CR3"), cfg!(windows));
    }
}
