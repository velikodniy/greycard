//! What happens when a file is written where one is already: the
//! policy, and the name it picks.
//!
//! Every path the editor and the command line write to comes through
//! [`OnExists::resolve`], so nothing is ever replaced without either
//! the user's word for it or a line saying so.

use std::path::{Path, PathBuf};

/// What to do when the file asked for is already there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnExists {
    /// Write beside it under the first free `-1`, `-2`... name.
    #[default]
    Increment,
    /// Write over it.
    Overwrite,
    /// Write over it when the destination file does not match what this
    /// export would write; leave it when it already matches.
    OverwriteIfChanged,
    /// Leave it and write nothing.
    Skip,
}

impl OnExists {
    pub const ALL: [OnExists; 4] = [
        OnExists::Increment,
        OnExists::Overwrite,
        OnExists::OverwriteIfChanged,
        OnExists::Skip,
    ];

    /// The name the panel shows and the settings file keeps.
    pub fn name(self) -> &'static str {
        match self {
            OnExists::Increment => "Increment",
            OnExists::Overwrite => "Overwrite",
            OnExists::OverwriteIfChanged => "Overwrite if changed",
            OnExists::Skip => "Skip",
        }
    }

    /// A name from the panel, the settings file or the command line;
    /// how it is capitalized is no matter.
    pub fn from_name(name: &str) -> Option<Self> {
        let trimmed = name.trim();
        let normalized: String = trimmed
            .chars()
            .map(|c| if c == '-' || c == '_' { ' ' } else { c })
            .collect();
        Self::ALL
            .into_iter()
            .find(|p| p.name().eq_ignore_ascii_case(&normalized))
    }

    /// Where a write to `path` should go under this policy, and what
    /// that says about what was there. For [`OnExists::OverwriteIfChanged`],
    /// callers that know whether the destination file already matches
    /// what this export would write should call [`Self::resolve_for`];
    /// this assumes changed.
    pub fn resolve(self, path: &Path) -> Resolved {
        self.resolve_for(path, false)
    }

    /// Like [`Self::resolve`], with `unchanged` saying whether the
    /// destination file already matches what this export would write.
    pub fn resolve_for(self, path: &Path, unchanged: bool) -> Resolved {
        if !occupied(path) {
            return Resolved::Free(path.to_path_buf());
        }
        // A link is no file an export made, whatever it leads to.
        let policy = match self {
            OnExists::OverwriteIfChanged if path.is_symlink() => OnExists::Increment,
            policy => policy,
        };
        match policy {
            OnExists::Overwrite => Resolved::Replaced(path.to_path_buf()),
            OnExists::OverwriteIfChanged => {
                if unchanged {
                    Resolved::Skipped(path.to_path_buf())
                } else {
                    Resolved::Replaced(path.to_path_buf())
                }
            }
            OnExists::Skip => Resolved::Skipped(path.to_path_buf()),
            // No free name in ten thousand is not a reason to write
            // over the picture that is there; it is a reason to say so.
            OnExists::Increment => match free_name(path) {
                Some(free) => Resolved::Renamed {
                    path: free,
                    asked: path.to_path_buf(),
                },
                None => Resolved::Skipped(path.to_path_buf()),
            },
        }
    }
}

/// Whether anything is at `path`: a link counts whatever it leads to,
/// nothing included, since a write to its name would go there.
pub fn occupied(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// What the policy decided for one path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// Nothing was there: the path as asked for.
    Free(PathBuf),
    /// Something was there: this name beside it instead.
    Renamed { path: PathBuf, asked: PathBuf },
    /// Something was there: written over.
    Replaced(PathBuf),
    /// Something was there: nothing written.
    Skipped(PathBuf),
}

impl Resolved {
    /// Where to write, or none when nothing is to be written.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Resolved::Free(p) | Resolved::Renamed { path: p, .. } | Resolved::Replaced(p) => {
                Some(p)
            }
            Resolved::Skipped(_) => None,
        }
    }

    /// The path the write was asked for, whatever came of it.
    pub fn asked(&self) -> &Path {
        match self {
            Resolved::Free(p)
            | Resolved::Renamed { asked: p, .. }
            | Resolved::Replaced(p)
            | Resolved::Skipped(p) => p,
        }
    }

    /// What became of the file that was there, in words, for a status
    /// line or a terminal; none when nothing was there to say.
    pub fn note(&self) -> Option<String> {
        let name = |p: &Path| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string())
        };
        match self {
            Resolved::Free(_) => None,
            Resolved::Renamed { path, asked } => Some(format!(
                "{} was there already: wrote {}",
                name(asked),
                name(path)
            )),
            Resolved::Replaced(p) => Some(format!("wrote over {}", name(p))),
            Resolved::Skipped(p) => Some(format!("skipped {}: it is there already", name(p))),
        }
    }
}

/// The first free `-1`, `-2`... beside `path`, before its extension:
/// `photo.jpg` is `photo-1.jpg`, then `photo-2.jpg`. The name is taken
/// as it is: a stem that ends in a dash and a number (`DSC-0042`,
/// `photo-1`) is never read as a counter, since the next number could
/// be another frame's real name; `DSC-0042.jpg` is `DSC-0042-1.jpg`.
pub fn free_name(path: &Path) -> Option<PathBuf> {
    free_name_but(path, |_| false)
}

/// [`free_name`], passing over the names `taken` says are spoken for
/// though nothing is there yet.
pub fn free_name_but(path: &Path, taken: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    path.file_stem()?;
    (1..=9999u32)
        .map(|n| numbered(path, n))
        .find(|candidate| !occupied(candidate) && !taken(candidate))
}

/// The longest a file name goes on the file systems we write to, in
/// bytes.
pub const NAME_MAX: usize = 255;

/// `path` with `-n` before its extension. A stem too long to take the
/// suffix within [`NAME_MAX`] bytes loses the end of itself, on a
/// character's edge, so the name still writes.
pub fn numbered(path: &Path, n: u32) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default();
    let suffix = format!("-{n}");
    let tail = path.extension().map_or(0, |e| e.len() + 1);
    let mut name = match stem.to_str() {
        Some(text) => {
            let room = NAME_MAX.saturating_sub(suffix.len() + tail).max(1);
            let mut cut = room.min(text.len());
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            std::ffi::OsString::from(&text[..cut])
        }
        None => stem.to_os_string(),
    };
    name.push(suffix);
    if let Some(e) = path.extension() {
        name.push(".");
        name.push(e);
    }
    path.with_file_name(name)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A link at the name, to a file or to nothing, is something there
    /// that no export made: another name, passed over, or, under plain
    /// Overwrite, itself replaced.
    #[test]
    fn a_link_at_the_name_is_a_file_we_did_not_make() {
        let dir = crate::testing::Scratch::new("output-link");
        let real = dir.join("real");
        std::fs::write(&real, b"theirs").unwrap();
        for target in [real, dir.join("nothing")] {
            let link = dir.join("a.jpg");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            let beside = Resolved::Renamed {
                path: dir.join("a-1.jpg"),
                asked: link.clone(),
            };
            assert_eq!(OnExists::Increment.resolve(&link), beside);
            for unchanged in [false, true] {
                let changed = OnExists::OverwriteIfChanged;
                assert_eq!(changed.resolve_for(&link, unchanged), beside);
            }
            assert_eq!(
                OnExists::Skip.resolve(&link),
                Resolved::Skipped(link.clone())
            );
            assert_eq!(
                OnExists::Overwrite.resolve(&link),
                Resolved::Replaced(link.clone())
            );
            // A link at a numbered name takes it too.
            assert_eq!(free_name(&dir.join("a.jpg")), Some(dir.join("a-1.jpg")));
            let numbered = dir.join("a-1.jpg");
            std::os::unix::fs::symlink(&target, &numbered).unwrap();
            assert_eq!(free_name(&link), Some(dir.join("a-2.jpg")));
            std::fs::remove_file(numbered).unwrap();
            std::fs::remove_file(link).unwrap();
        }
        crate::testing::remove_dir_retry(&dir);
    }
}
