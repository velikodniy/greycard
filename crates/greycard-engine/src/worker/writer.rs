//! An export's file written on a thread of its own while the worker
//! develops the set's next frame (§761): the encode is one core's work
//! and the GPU sat idle through it, a frame at a time.
//!
//! One frame at most waits on the writer beside the one the worker
//! develops: a frame is handed over only once the one before it is
//! written and said, so the frames are said in order, each after its
//! file is on the disk, and the frame after next is not begun until
//! then. A frame that writes nothing (canceled, skipped, failed in its
//! develop) is said after the one being written, as it would have been
//! a frame at a time.

use super::*;
use crate::queue::Done;
use std::sync::mpsc;

/// A frame of a set, developed or given up: what its line says once
/// its file is written, or at once when there is none to write.
pub(super) struct Owed {
    pub set: Arc<crate::queue::Set>,
    pub index: usize,
    /// The frame as the set's lines name it ([`crate::queue::label`]).
    pub label: String,
    pub source: PathBuf,
    /// The edit the file is written under.
    pub edit: Edit,
    pub version: Option<String>,
}

impl Owed {
    /// What came of the frame said and counted, and the set said to be
    /// done after its last frame. A deliver that panics on the frame's
    /// line has it said again as the frame's failure, in a panic's
    /// words, and counted so; the set's line is said whatever came of
    /// the frame's, so the window never stays exporting.
    fn settle(self, done: Done, deliver: &Deliver) {
        let say = |done: Done| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                deliver(Outcome::SetFrameDone {
                    set: self.set.clone(),
                    index: self.index,
                    source: self.source.clone(),
                    edit: self.edit.clone(),
                    version: self.version.clone(),
                    done,
                })
            }))
        };
        let done = match say(done.clone()) {
            Ok(()) => done,
            Err(payload) => {
                let message = panic_message(payload.as_ref());
                tracing::warn!("export: saying {} done panicked: {message}", self.label);
                let failed = Done::Failed {
                    message: format!("the worker panicked: {message}"),
                };
                if say(failed.clone()).is_err() {
                    tracing::warn!("export: saying {} failed panicked too", self.label);
                }
                failed
            }
        };
        self.set.record(&self.label, &done);
        if self.set.is_last(self.index) {
            let tally = self.set.tally();
            let said = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                deliver(Outcome::SetDone {
                    set: self.set.clone(),
                    tally,
                })
            }));
            if said.is_err() {
                tracing::warn!("export: saying the set done panicked");
            }
        }
    }
}

/// A frame's file made: what came of it.
pub(super) type Work = Box<dyn FnOnce() -> Done + Send>;

/// One frame on its way to the writer.
struct Task {
    owed: Owed,
    work: Work,
    deliver: Deliver,
}

impl Task {
    /// The file made and the frame said: a panic in the making is the
    /// frame's failure, in the words a panic in its develop has.
    fn run(self) {
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(self.work))
            .unwrap_or_else(|payload| {
                let message = panic_message(payload.as_ref());
                tracing::warn!(
                    "export: the writer panicked on {}: {message}",
                    self.owed.label
                );
                Done::Failed {
                    message: format!("the worker panicked: {message}"),
                }
            });
        self.owed.settle(done, &self.deliver);
    }
}

/// The writer's thread: the frames handed to it, one at a time, each
/// answered once written and said.
struct Thread {
    tasks: mpsc::Sender<Task>,
    written: mpsc::Receiver<()>,
    handle: std::thread::JoinHandle<()>,
}

impl Thread {
    fn spawn() -> Option<Self> {
        let (tasks, rx) = mpsc::channel::<Task>();
        let (tx, written) = mpsc::channel();
        let handle = std::thread::Builder::new()
            .name("export writer".into())
            .spawn(move || {
                for task in rx {
                    task.run();
                    if tx.send(()).is_err() {
                        break;
                    }
                }
            })
            .inspect_err(|e| tracing::warn!("export: no writer thread ({e}); written in turn"))
            .ok()?;
        Some(Self {
            tasks,
            written,
            handle,
        })
    }
}

/// Where the worker hands a set's frames to be written.
#[derive(Default)]
pub(super) struct Writer {
    thread: Option<Thread>,
    /// The set of the frame handed to the thread and not yet said.
    held: Option<Arc<crate::queue::Set>>,
}

impl Writer {
    /// Until the frame handed last is written and said.
    pub fn wait(&mut self) {
        if self.held.take().is_none() {
            return;
        }
        let gone = self
            .thread
            .as_ref()
            .is_some_and(|t| t.written.recv().is_err());
        if gone {
            // Its work's and its delivers' panics are caught; whatever
            // ended it anyway, the next frame makes another.
            tracing::warn!("export: the writer's thread ended");
            self.thread = None;
        }
    }

    /// Until no frame of another set waits to be written: a frame of
    /// `set` about to take its name (`OnExists::resolve`) then sees on
    /// the disk every file a set before it wrote, as a frame at a time
    /// did. A frame of the same set holds no name another of the set
    /// takes (`queue::named_as`, `Set::plan`), so it is not waited for.
    pub fn wait_for_names(&mut self, set: &Arc<crate::queue::Set>) {
        if self.held.as_ref().is_some_and(|h| !Arc::ptr_eq(h, set)) {
            self.wait();
        }
    }

    /// Whether a frame is with the writer's thread, not yet said.
    #[cfg(test)]
    pub fn holds(&self) -> bool {
        self.held.is_some()
    }

    /// A frame with no file to write, said after the one being written.
    pub fn settle(&mut self, owed: Owed, done: Done, deliver: &Deliver) {
        self.wait();
        owed.settle(done, deliver);
    }

    /// A frame's file to be made by `work` and the frame then said,
    /// once the one before it is: on the writer's thread when
    /// `beside`, the worker going on to its next job meanwhile, and
    /// here otherwise.
    pub fn hand(&mut self, owed: Owed, work: Work, deliver: &Deliver, beside: bool) {
        self.wait();
        let set = owed.set.clone();
        let task = Task {
            owed,
            work,
            deliver: deliver.clone(),
        };
        if !beside {
            task.run();
            return;
        }
        if self.thread.is_none() {
            self.thread = Thread::spawn();
        }
        let Some(thread) = &self.thread else {
            task.run();
            return;
        };
        match thread.tasks.send(task) {
            Ok(()) => self.held = Some(set),
            Err(mpsc::SendError(task)) => {
                self.thread = None;
                task.run();
            }
        }
    }
}

impl Drop for Writer {
    /// The frame in hand written and said before the worker goes: the
    /// set's last file is on the disk before the editor or the command
    /// line ends.
    fn drop(&mut self) {
        self.wait();
        if let Some(Thread { tasks, handle, .. }) = self.thread.take() {
            drop(tasks);
            if handle.join().is_err() {
                tracing::warn!("export: the writer's thread panicked");
            }
        }
    }
}

/// Whether a frame holding `held` bytes may wait on the writer while
/// the next is developed, with `available` bytes free on the machine
/// (none when the system will not say): only when what is free covers
/// it and `reserve`, what the next frame's develop is reckoned to take
/// beside it. Short of that the frame is written before the next is
/// begun, as a frame at a time.
pub(super) fn room_beside(available: Option<u64>, held: u64, reserve: u64) -> bool {
    available.is_some_and(|free| free >= held.saturating_add(reserve))
}

/// What a develop of a frame of `pixels` is reckoned to take beside a
/// frame waiting on the writer, its device stages where `gpu` says,
/// under an edit that `uses` so much: the window's figures for an open
/// frame and one in the making ([`crate::memory::COST`]), and what the
/// editor holds beside its pictures ([`crate::memory::BESIDE`]), its
/// models among it.
pub(super) fn reserve(pixels: u64, gpu: crate::memory::Gpu, uses: crate::memory::Uses) -> u64 {
    let (held, making) = crate::memory::COST.charged(pixels, gpu, uses);
    held.saturating_add(making)
        .saturating_add(crate::memory::BESIDE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::Mutex;

    fn set(total: usize) -> Arc<crate::queue::Set> {
        Arc::new(crate::queue::Set::new(
            total,
            None,
            greycard_render::export::Settings::default(),
            greycard_render::export::OnExists::Overwrite,
        ))
    }

    fn owed(set: &Arc<crate::queue::Set>, index: usize) -> Owed {
        Owed {
            set: set.clone(),
            index,
            label: format!("IMG_{index:04}.CR3"),
            source: PathBuf::from(format!("IMG_{index:04}.CR3")),
            edit: Edit::default(),
            version: None,
        }
    }

    fn exported(path: &Path) -> Done {
        Done::Exported {
            path: path.to_path_buf(),
            seconds: 0.0,
            note: None,
            left_out: Vec::new(),
            proof: Default::default(),
        }
    }

    /// What the frames' lines said, in the order said, and what the
    /// set's last said of it.
    #[derive(Debug, PartialEq)]
    enum Said {
        Frame(usize, Done),
        Set(crate::queue::Tally),
    }

    fn listening() -> (Deliver, Arc<Mutex<Vec<Said>>>) {
        let said = Arc::new(Mutex::new(Vec::new()));
        let into = said.clone();
        let deliver: Deliver = Arc::new(move |o| match o {
            Outcome::SetFrameDone { index, done, .. } => {
                into.lock().unwrap().push(Said::Frame(index, done))
            }
            Outcome::SetDone { tally, .. } => into.lock().unwrap().push(Said::Set(tally)),
            _ => {}
        });
        (deliver, said)
    }

    /// Frames handed one after another are said in order, each once its
    /// work has ended; a frame is handed only once the one before it is
    /// written, so no more than one waits beside the worker; and the
    /// set is said done once, after its last frame.
    #[test]
    fn frames_are_said_in_order_and_one_waits_at_most() {
        let s = set(4);
        let (deliver, said) = listening();
        // Each frame's work is let go by the test, one at a time.
        let (go, gates): (Vec<_>, Vec<_>) = (0..4).map(|_| mpsc::channel::<()>()).unzip();
        let events = Arc::new(Mutex::new(Vec::<String>::new()));
        let (started_tx, started) = mpsc::channel();
        let worker = {
            let s = s.clone();
            let events = events.clone();
            std::thread::spawn(move || {
                let mut writer = Writer::default();
                for (i, gate) in gates.into_iter().enumerate() {
                    let events_in = events.clone();
                    let started_tx = started_tx.clone();
                    let work: Work = Box::new(move || {
                        started_tx.send(i).unwrap();
                        gate.recv().unwrap();
                        events_in.lock().unwrap().push(format!("written {i}"));
                        exported(Path::new(&format!("{i}.jpg")))
                    });
                    writer.hand(owed(&s, i), work, &deliver, true);
                    events.lock().unwrap().push(format!("handed {i}"));
                }
            })
        };
        for (i, go) in go.iter().enumerate() {
            assert_eq!(started.recv().unwrap(), i);
            go.send(()).unwrap();
        }
        worker.join().unwrap();
        let events = events.lock().unwrap().clone();
        // Frame i + 1 is handed only after frame i was written.
        for i in 0..3 {
            let written = events.iter().position(|e| *e == format!("written {i}"));
            let next = events
                .iter()
                .position(|e| *e == format!("handed {}", i + 1));
            assert!(written < next, "{events:?}");
        }
        let said = said.lock().unwrap();
        let frames: Vec<usize> = said
            .iter()
            .filter_map(|s| match s {
                Said::Frame(i, _) => Some(*i),
                Said::Set(_) => None,
            })
            .collect();
        assert_eq!(frames, vec![0, 1, 2, 3]);
        assert!(matches!(said.last(), Some(Said::Set(t)) if t.exported == 4));
        assert_eq!(said.len(), 5);
    }

    /// A frame whose write fails is said failed, as itself and with its
    /// own words; the next frame is written and said as its own; and a
    /// frame given up before its write (a failed develop) is said after
    /// the one in hand, never ahead of it.
    #[test]
    fn a_failed_write_is_its_own_frame_s_and_the_next_goes_on() {
        let s = set(3);
        let (deliver, said) = listening();
        let mut writer = Writer::default();
        writer.hand(
            owed(&s, 0),
            Box::new(|| Done::Failed {
                message: "writing out/0.jpg: No space left on device".into(),
            }),
            &deliver,
            true,
        );
        writer.hand(
            owed(&s, 1),
            Box::new(|| exported(Path::new("1.jpg"))),
            &deliver,
            true,
        );
        writer.settle(
            owed(&s, 2),
            Done::Failed {
                message: "not a raw".into(),
            },
            &deliver,
        );
        drop(writer);
        let said = said.lock().unwrap();
        assert_eq!(
            said[0],
            Said::Frame(
                0,
                Done::Failed {
                    message: "writing out/0.jpg: No space left on device".into()
                }
            )
        );
        assert_eq!(said[1], Said::Frame(1, exported(Path::new("1.jpg"))));
        assert!(matches!(&said[2], Said::Frame(2, Done::Failed { .. })));
        let Said::Set(tally) = &said[3] else {
            panic!("{said:?}")
        };
        assert_eq!(tally.exported, 1);
        assert_eq!(
            tally.failed,
            vec![
                (
                    "IMG_0000.CR3".to_string(),
                    "writing out/0.jpg: No space left on device".to_string()
                ),
                ("IMG_0002.CR3".to_string(), "not a raw".to_string()),
            ]
        );
    }

    /// A panic in the writer is that frame's failure, said in a panic's
    /// words: nothing hangs, and the frames after it are written.
    #[test]
    fn a_panic_in_the_writer_fails_its_frame_alone() {
        let s = set(3);
        let (deliver, said) = listening();
        let mut writer = Writer::default();
        writer.hand(
            owed(&s, 0),
            Box::new(|| exported(Path::new("0.jpg"))),
            &deliver,
            true,
        );
        writer.hand(
            owed(&s, 1),
            Box::new(|| panic!("an encoder out of bounds")),
            &deliver,
            true,
        );
        writer.hand(
            owed(&s, 2),
            Box::new(|| exported(Path::new("2.jpg"))),
            &deliver,
            true,
        );
        drop(writer);
        let said = said.lock().unwrap();
        assert_eq!(said[0], Said::Frame(0, exported(Path::new("0.jpg"))));
        assert_eq!(
            said[1],
            Said::Frame(
                1,
                Done::Failed {
                    message: "the worker panicked: an encoder out of bounds".into()
                }
            )
        );
        assert_eq!(said[2], Said::Frame(2, exported(Path::new("2.jpg"))));
        assert!(matches!(&said[3], Said::Set(t) if t.exported == 2 && t.failed.len() == 1));
    }

    /// A stop pressed while a frame is being written and the next
    /// developed: the two in hand are written whole and said, the rest
    /// passed over as canceled, and every frame said written has its
    /// whole file on the disk as it is said, none said that was not.
    #[test]
    fn a_stop_writes_the_frames_in_hand_whole_and_passes_over_the_rest() {
        let dir = crate::testing::scratch_dir("writer-stop");
        let s = set(5);
        let on_disk = Arc::new(Mutex::new(Vec::new()));
        let deliver: Deliver = {
            let on_disk = on_disk.clone();
            Arc::new(move |o| {
                if let Outcome::SetFrameDone { index, done, .. } = o {
                    let file = match &done {
                        Done::Exported { path, .. } => std::fs::read(path).ok(),
                        _ => None,
                    };
                    on_disk.lock().unwrap().push((index, done, file));
                }
            })
        };
        let bytes = vec![7u8; 1 << 20];
        let mut writer = Writer::default();
        let (go, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(Some(gate));
        for i in 0..5 {
            // As the worker: a frame not begun when the stop is pressed
            // is passed over.
            if s.is_canceled() {
                writer.settle(owed(&s, i), Done::Canceled, &deliver);
                continue;
            }
            if i == 1 {
                // Pressed while frame 0 is written and frame 1, the one
                // in hand, developed: frame 1 is handed after it.
                s.cancel();
                go.send(()).unwrap();
            }
            let path = dir.join(format!("{i}.jpg"));
            let bytes = bytes.clone();
            let gate = gate.lock().unwrap().take();
            let work: Work = Box::new(move || {
                // The first frame's write waits for the stop.
                if let Some(gate) = gate {
                    gate.recv().unwrap();
                }
                std::fs::write(&path, &bytes).unwrap();
                exported(&path)
            });
            writer.hand(owed(&s, i), work, &deliver, true);
        }
        drop(writer);
        let said = on_disk.lock().unwrap();
        assert_eq!(said.len(), 5);
        for (i, (index, done, file)) in said.iter().enumerate() {
            assert_eq!(*index, i);
            if i < 2 {
                assert!(matches!(done, Done::Exported { .. }), "{i}: {done:?}");
                assert_eq!(file.as_deref(), Some(bytes.as_slice()), "{i} whole");
            } else {
                assert_eq!(*done, Done::Canceled);
                assert!(!dir.join(format!("{i}.jpg")).exists());
            }
        }
        let t = s.tally();
        assert_eq!((t.exported, t.canceled), (2, 3));
        crate::testing::remove_dir_retry(&dir);
    }

    /// A deliver that panics on a frame's line on the writer's thread:
    /// the frame is said again as failed, in a panic's words, and counted
    /// so; the frames after it are written and said, and the set is said
    /// done, so the window never stays exporting.
    #[test]
    fn a_deliver_that_panics_still_says_its_frame_and_the_set() {
        let s = set(3);
        let said = Arc::new(Mutex::new(Vec::new()));
        let deliver: Deliver = {
            let said = said.clone();
            Arc::new(move |o| match o {
                Outcome::SetFrameDone {
                    index: 1,
                    done: Done::Exported { .. },
                    ..
                } => panic!("the window's handler"),
                Outcome::SetFrameDone { index, done, .. } => {
                    said.lock().unwrap().push(Said::Frame(index, done))
                }
                Outcome::SetDone { tally, .. } => said.lock().unwrap().push(Said::Set(tally)),
                _ => {}
            })
        };
        let mut writer = Writer::default();
        for i in 0..3 {
            let path = PathBuf::from(format!("{i}.jpg"));
            writer.hand(
                owed(&s, i),
                Box::new(move || exported(&path)),
                &deliver,
                true,
            );
        }
        drop(writer);
        let said = said.lock().unwrap();
        assert_eq!(said[0], Said::Frame(0, exported(Path::new("0.jpg"))));
        assert_eq!(
            said[1],
            Said::Frame(
                1,
                Done::Failed {
                    message: "the worker panicked: the window's handler".into()
                }
            )
        );
        assert_eq!(said[2], Said::Frame(2, exported(Path::new("2.jpg"))));
        assert!(
            matches!(&said[3], Said::Set(t) if t.exported == 2 && t.failed.len() == 1),
            "{said:?}"
        );
        assert_eq!(said.len(), 4);
    }

    /// A frame of another set on the writer is waited for before a
    /// frame takes its name, so the set after sees the set before's file
    /// on the disk; a frame of the same set is not, and stays beside.
    #[test]
    fn a_name_is_taken_after_another_set_s_frame_is_written() {
        let (a, b) = (set(2), set(1));
        let (deliver, said) = listening();
        let mut writer = Writer::default();
        let (go, gate) = mpsc::channel::<()>();
        writer.hand(
            owed(&a, 0),
            Box::new(move || {
                gate.recv().unwrap();
                exported(Path::new("a0.jpg"))
            }),
            &deliver,
            true,
        );
        // The same set: no wait, the frame still with the writer.
        writer.wait_for_names(&a);
        assert!(writer.holds());
        assert!(said.lock().unwrap().is_empty());
        go.send(()).unwrap();
        writer.hand(
            owed(&a, 1),
            Box::new(|| exported(Path::new("a1.jpg"))),
            &deliver,
            true,
        );
        // Another set: waited for, its frame and its set said first.
        writer.wait_for_names(&b);
        assert!(!writer.holds());
        let said = said.lock().unwrap();
        assert_eq!(said.len(), 3, "{said:?}");
        assert!(matches!(&said[2], Said::Set(t) if t.exported == 2));
    }

    /// Written in turn, the work runs on the worker's own thread and
    /// the frame is said before the hand-off returns.
    #[test]
    fn a_frame_written_in_turn_is_said_before_the_next_is_begun() {
        let s = set(2);
        let (deliver, said) = listening();
        let mut writer = Writer::default();
        let here = std::thread::current().id();
        writer.hand(
            owed(&s, 0),
            Box::new(move || {
                assert_eq!(std::thread::current().id(), here);
                exported(Path::new("0.jpg"))
            }),
            &deliver,
            false,
        );
        assert_eq!(said.lock().unwrap().len(), 1);
        assert!(writer.thread.is_none());
    }

    /// A frame waits beside the next develop only where what is free
    /// covers it and the develop's reckoning; where the system will not
    /// say, never.
    #[test]
    fn a_frame_waits_beside_only_with_room_for_it_and_the_next() {
        const G: u64 = 1 << 30;
        assert!(room_beside(Some(8 * G), G / 4, 4 * G));
        assert!(room_beside(Some(4 * G + G / 4), G / 4, 4 * G));
        assert!(!room_beside(Some(4 * G), G / 4, 4 * G));
        assert!(!room_beside(None, 1, 0));
        // A 45 MP frame on a discrete card under the default edit: the
        // frame's figures and the editor's two gigabytes beside them.
        let px = 45_000_000;
        let r = reserve(px, crate::memory::Gpu::Discrete, crate::memory::Uses::NONE);
        assert!(r > crate::memory::BESIDE && r < 4 * G, "{r}");
    }
}
