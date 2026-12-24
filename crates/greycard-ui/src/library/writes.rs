//! The window's own moves and deletes on their way into the rows. Each is
//! of the rows as the ones before it left them, so they go in one queue,
//! in the order they were asked, and one the library's lock keeps out
//! holds those behind it.

use super::*;

/// One of them.
#[derive(Debug)]
enum Write {
    /// A file's row from the first path to the second.
    Moved(PathBuf, PathBuf),
    /// These files' rows gone.
    Forget(Vec<PathBuf>),
}

impl Write {
    /// The folders it is in.
    fn folders(&self) -> impl Iterator<Item = &Path> {
        let (from, to, gone) = match self {
            Write::Moved(from, to) => (Some(from), Some(to), &[][..]),
            Write::Forget(paths) => (None, None, &paths[..]),
        };
        from.into_iter()
            .chain(to)
            .chain(gone)
            .filter_map(|p| p.parent())
    }
}

/// Put `write`'s folders among `folders`, each once.
fn note(folders: &mut Vec<PathBuf>, write: &Write) {
    for dir in write.folders() {
        if !folders.iter().any(|d| d == dir) {
            folders.push(dir.to_path_buf());
        }
    }
}

/// The queue. None is dropped for a held lock: one held past
/// [`Guard::writes_for`] has each answered ([`Told::NotWritten`]), and
/// they are tried from then on every [`Guard::writes_again`], and
/// whenever more is asked, until they are in or the session ends.
#[derive(Debug, Default)]
pub(super) struct Writes {
    queue: VecDeque<Write>,
    /// How many from the front have been answered as not in yet.
    answered: usize,
    /// Since when the lock has kept the first out.
    kept_out: Option<Instant>,
    /// When it was last tried.
    tried: Option<Instant>,
}

impl Writes {
    /// The moves or the delete of `ask`, behind the rest; nothing for
    /// any other.
    pub(super) fn take(&mut self, ask: Ask) {
        match ask {
            Ask::Moved(moves) => {
                let moves = moves.into_iter();
                self.queue
                    .extend(moves.map(|(from, to)| Write::Moved(from, to)));
            }
            Ask::Forget(paths) => self.queue.push_back(Write::Forget(paths)),
            _ => {}
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Whether one is not answered yet: nothing else is written before
    /// it is, or it is in.
    pub(super) fn unanswered(&self) -> bool {
        self.queue.len() > self.answered
    }

    /// Whether to try them now, `more` when a save's row, the window's
    /// pass, or one in the background is about to be written, which are
    /// better after them.
    pub(super) fn due(&self, more: bool, guard: &Guard) -> bool {
        !self.is_empty()
            && (more
                || self.unanswered()
                || self.tried.is_none_or(|t| t.elapsed() >= guard.writes_again))
    }

    /// Write what the lock lets in, and say what went and what waited too
    /// long. The files to read again go among `files`: those moved, where
    /// they are, and, for a write the lock had kept out, any there since
    /// at a path it took the row of (a file put back, a name used again).
    pub(super) fn run(
        &mut self,
        lib: &mut Library,
        writes_for: Duration,
        files: &mut Vec<PathBuf>,
        told: &dyn Fn(Told),
    ) {
        let (mut moved, mut forgotten, mut refused) = (Vec::new(), Vec::new(), Vec::new());
        let mut gone = None;
        let late = self.kept_out.is_some();
        let mut again = |path: &PathBuf| {
            if !files.contains(path) {
                files.push(path.clone());
            }
        };
        while let Some(write) = self.queue.front() {
            let done = match write {
                Write::Moved(from, to) => lib.file_moved(from, to).map(|_| {
                    again(to);
                    if late && from.is_file() {
                        again(from);
                    }
                    note(&mut moved, write);
                }),
                Write::Forget(paths) => lib.forget(paths).map(|n| {
                    *gone.get_or_insert(0) += n;
                    if late {
                        paths.iter().filter(|p| p.is_file()).for_each(&mut again);
                    }
                    note(&mut forgotten, write);
                }),
            };
            self.tried = Some(Instant::now());
            match done {
                Ok(()) => {}
                Err(e) if e.is_locked() => {
                    let since = *self.kept_out.get_or_insert_with(Instant::now);
                    if since.elapsed() >= writes_for && self.unanswered() {
                        tracing::warn!(
                            "index: {} move(s) or delete(s) not in the rows yet, and tried again: {e}",
                            self.queue.len()
                        );
                        for write in self.queue.iter().skip(self.answered) {
                            note(&mut refused, write);
                        }
                        self.answered = self.queue.len();
                    }
                    break;
                }
                Err(e) => {
                    tracing::warn!("index: not in the rows: {write:?}: {e}");
                    note(&mut refused, write);
                }
            }
            self.kept_out = None;
            self.queue.pop_front();
            self.answered = self.answered.saturating_sub(1);
        }
        if !moved.is_empty() {
            told(Told::Moved(moved));
        }
        if let Some(n) = gone {
            told(Told::Forgotten(n, forgotten));
        }
        if !refused.is_empty() {
            told(Told::NotWritten(refused));
        }
    }
}

/// How long the last try waits for the lock: well inside what the quit
/// gives the indexer ([`crate::worker::LEAVING`]).
const LEAVE_WAIT: Duration = Duration::from_millis(500);

impl Writes {
    /// One try of what is left as the thread leaves, those still in the
    /// channel with it. The files are not read again: the next launch's
    /// walk reads them.
    pub(super) fn leave(
        &mut self,
        lib: &mut Library,
        waiting: &mpsc::Receiver<Ask>,
        told: &dyn Fn(Told),
    ) {
        for ask in waiting.try_iter() {
            self.take(ask);
        }
        if self.is_empty() {
            return;
        }
        if let Err(e) = lib.set_busy_timeout(LEAVE_WAIT) {
            tracing::warn!("index: the wait for the library's lock: {e}");
        }
        self.run(lib, Duration::MAX, &mut Vec::new(), told);
    }
}

/// The indexer's thread is leaving, however it leaves.
impl Drop for Writes {
    fn drop(&mut self) {
        if !self.is_empty() {
            tracing::warn!(
                "index: left with {} move(s) or delete(s) not in the rows",
                self.queue.len()
            );
        }
    }
}
