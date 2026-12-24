//! The watcher on the roots: the launch pass and the watcher built off
//! the window's thread, the network mounts and the timer over them.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use greycard_library::Roots;
#[cfg(not(test))]
use slint::ComponentHandle;

#[cfg(not(test))]
use super::show;
#[cfg(test)]
use super::tests;
use super::{ROOT_WAIT, answer_of, offline_of};
use crate::{App, State};

/// Whether a root is there to be read: a drive unplugged takes its
/// mount point with it, or leaves it empty and unreadable.
pub(crate) fn online(root: &Path) -> bool {
    std::fs::read_dir(root).is_ok()
}

/// Start the roots on launch: the launch pass asked for, the open
/// folder's root first, and the watcher on them. A root that is not
/// there is left out of both; a watcher that cannot start is said and
/// left, the launch pass the fallback. A batch run (an export, a
/// capture) starts neither, unless it is a capture of the view, which
/// gets the pass and no watcher.
///
/// All of it is found off the window's thread ([`Plan::build`]) and
/// asked for when it lands: which roots answer, the open folder's
/// canonical form, and the watcher. A capture of the view does it in
/// place, since it waits for the pass anyway.
pub(crate) fn start(st: &mut State, app: &App) {
    let Some(indexer) = &st.views.index else {
        return;
    };
    if st.window.batch && st.views.library.wanted.is_none() {
        return;
    }
    if st.views.library.roots.is_empty() {
        return;
    }
    st.views.library.watch_token += 1;
    let plan = Plan {
        token: st.views.library.watch_token,
        roots: st.views.library.roots.clone(),
        launch: Some(
            st.files
                .first()
                .and_then(|f| f.parent())
                .map(Path::to_path_buf),
        ),
        asker: (!st.window.batch).then(|| indexer.asker()),
        keep_poll: false,
    };
    if st.window.batch {
        build_in_place(st, plan);
    } else {
        // Not when no thread could be had: nothing will land to end it.
        st.views.library.starting = send_build(app, plan);
    }
}

/// The watcher on the roots as they are now, asked for off the
/// window's thread. The one there is kept until the new one is ready,
/// so the roots it watches are not left unwatched meanwhile, a root
/// just taken out among them: a pass over that one costs a folder's
/// walk at most, and its rows are left out of the view either way.
pub(crate) fn watch(st: &mut State, app: &App) {
    watch_keeping(st, app, false);
}

/// [`watch`] for a root back after its disk went (`Told::Back`): the
/// timer over the network roots is kept as it is, not started over, when
/// the build finds the same roots on it.
pub(crate) fn watch_again(st: &mut State, app: &App) {
    watch_keeping(st, app, true);
}

/// Roots added to the library: walked at once, watched, and walked again
/// once the watcher over them is up ([`take_built`]). A file written
/// under one after its first walk had passed its folder and before its
/// watch began (an import still running into it) was seen by neither
/// until the next launch (issue 398); the second walk, after the watch
/// began, finds it, and costs a stat a file for the rest. The first walk
/// never waits on the build, which watches every root again: a large
/// archive's watch, or a root whose watch hangs, would hold it.
pub(crate) fn watch_then_walk(st: &mut State, app: &App, roots: Vec<PathBuf>) {
    if let Some(indexer) = &st.views.index {
        indexer.added(roots.clone());
        for root in roots {
            if !st.views.library.walk_after_watch.contains(&root) {
                st.views.library.walk_after_watch.push(root);
            }
        }
    }
    watch(st, app);
}

/// Roots that were offline and answer again (a share mounted again, a
/// disk plugged back in): the watcher built again, which finds what each
/// is on now, so a share is on the timer as a share and a disk is
/// watched; with `walk`, each walked once that is up, for what changed
/// while it was away. Not on a batch run.
pub(crate) fn came_back(st: &mut State, app: &App, roots: &[PathBuf], walk: bool) {
    if st.window.batch || roots.is_empty() {
        return;
    }
    tracing::info!("library: {roots:?} answer again; watched or put on the timer anew");
    if walk {
        walk_once_watched(st, roots);
    }
    watch_again(st, app);
}

/// Roots back, to be walked when the watcher over them is up
/// ([`walk_waiting`]).
fn walk_once_watched(st: &mut State, roots: &[PathBuf]) {
    let now = Instant::now();
    let waiting = &mut st.views.library.back_after_watch;
    for root in roots {
        if !waiting.iter().any(|(r, _)| r == root) {
            waiting.push((root.clone(), now));
        }
    }
}

/// The roots added since the last watcher build, walked again: those
/// still in the library. A tree pass, not a launch's, so the window
/// counts no launch pass done for it.
fn walk_waiting(st: &mut State) {
    let back: Vec<(PathBuf, Instant)> = std::mem::take(&mut st.views.library.back_after_watch)
        .into_iter()
        .filter(|(r, _)| st.views.library.roots.list().contains(r))
        .collect();
    if !back.is_empty()
        && let Some(indexer) = &st.views.index
    {
        tracing::info!(
            "library: {} root(s) back, walked now they are watched unless a walk has read them since",
            back.len()
        );
        indexer.asker().back(back);
    }
    let waiting = std::mem::take(&mut st.views.library.walk_after_watch);
    let changes: Vec<greycard_library::Change> = waiting
        .into_iter()
        .filter(|r| st.views.library.roots.list().contains(r))
        .map(greycard_library::Change::Tree)
        .collect();
    if changes.is_empty() {
        return;
    }
    if let Some(indexer) = &st.views.index {
        tracing::info!(
            "library: {} root(s) added, walked again now they are watched",
            changes.len()
        );
        indexer.asker().changes(changes);
    }
}

/// A watcher build asked for, to land in [`take_built`]; when none can
/// be sent, the roots added since the last are walked again now, there
/// being no build to wait for.
fn watch_keeping(st: &mut State, app: &App, keep_poll: bool) {
    st.views.library.watch_token += 1;
    let Some(indexer) = &st.views.index else {
        return;
    };
    let plan = Plan {
        token: st.views.library.watch_token,
        roots: st.views.library.roots.clone(),
        launch: None,
        asker: Some(indexer.asker()),
        keep_poll,
    };
    if !send_build(app, plan) {
        walk_waiting(st);
    }
}

/// What a watcher's build is asked, taken from the window's state when
/// it is asked for.
pub(crate) struct Plan {
    token: u64,
    roots: Roots,
    /// At launch: the open folder, as the browser has it, whose root is
    /// passed over first. None for a build that asks for no pass.
    launch: Option<Option<PathBuf>>,
    /// The watcher's way to the indexer; none for no watcher.
    asker: Option<crate::library::Asker>,
    /// The timer kept when it would pass over the same roots ([`watch_again`]).
    keep_poll: bool,
}

/// The launch's look at the roots, handed over as soon as it is done
/// so the launch pass does not wait for the watcher.
pub(crate) struct Launch {
    /// The build's number: what it saw of the roots is kept only when
    /// no build has been asked for since.
    token: u64,
    /// The roots that answered, in the order to pass over them.
    order: Vec<PathBuf>,
    /// The roots that did not.
    offline: HashSet<PathBuf>,
    /// The network mounts below the local roots, which their walks leave
    /// out: told to the indexer before the launch pass.
    left_out: Vec<PathBuf>,
}

/// A watcher's build done, off the window's thread.
pub(crate) struct Built {
    token: u64,
    /// The roots that did not answer.
    offline: HashSet<PathBuf>,
    /// The roots that answered and are on a network mount, with its
    /// type: not watched.
    remote: Vec<(PathBuf, String)>,
    /// The network mounts below the local roots, left out of the watch
    /// and of the local roots' walks.
    left_out: Vec<PathBuf>,
    watcher: Option<greycard_library::Watcher>,
    keep_poll: bool,
}

impl Plan {
    /// The roots looked at (each on a thread of its own, one that does
    /// not answer in 3 s taken for offline), the launch's order handed
    /// to `launched` at a launch, the ones on a network mount set
    /// aside, and the rest watched. Asks the disk, so never on the
    /// window's thread but for a capture.
    pub(crate) fn build(self, launched: impl FnOnce(Launch)) -> Built {
        let Plan {
            token,
            roots,
            launch,
            asker,
            keep_poll,
        } = self;
        let list = roots.list().to_vec();
        super::checks::set_roots(&list);
        let offline = offline_of(&list, ROOT_WAIT);
        let online: Vec<PathBuf> = list
            .iter()
            .filter(|r| !offline.contains(*r))
            .cloned()
            .collect();
        let (mut remote, mut local) = (Vec::new(), Vec::new());
        // The network mounts below a local root (a share at
        // `~/Pictures/NAS` under `~/Pictures`): left out of the watch,
        // which would walk the share a round trip a folder and see only
        // this machine's changes there, and passed over on the timer
        // as a network root is. Found before the launch's order is
        // handed over, so the local roots' launch passes leave them out
        // of their walks too.
        let mut except: Vec<PathBuf> = Vec::new();
        for root in online.iter().cloned() {
            match remote_fs(&root) {
                Some(fs) => {
                    if WATCH_REMOTE {
                        local.push(root.clone());
                    }
                    remote.push((root, fs));
                }
                None => {
                    if !WATCH_REMOTE {
                        for (point, fs) in remote_under_fs(&root) {
                            match fs
                                .map(Mount::Network)
                                .unwrap_or_else(|| mount_on_purpose(&root, &point))
                            {
                                Mount::Network(fs) => {
                                    except.push(point.clone());
                                    remote.push((point, fs));
                                }
                                // Mounted a local disk: watched and
                                // walked with its root, as any folder.
                                Mount::Local => {}
                                Mount::Unknown => except.push(point),
                            }
                        }
                    }
                    local.push(root);
                }
            }
        }
        if let Some(open) = launch {
            for root in list.iter().filter(|r| offline.contains(*r)) {
                tracing::info!(
                    "library: {} is offline; left as the index has it",
                    root.display()
                );
            }
            let mut order = online.clone();
            if let Some(first) = open
                .and_then(|d| dunce::canonicalize(d).ok())
                .and_then(|d| roots.root_of(&d).map(Path::to_path_buf))
                .filter(|r| order.contains(r))
            {
                order.retain(|r| *r != first);
                order.insert(0, first);
            }
            launched(Launch {
                token,
                order,
                offline: offline.clone(),
                left_out: except.clone(),
            });
        }
        let watcher = match asker {
            Some(asker) if !local.is_empty() => {
                let started = Instant::now();
                let (watcher, failed) = greycard_library::Watcher::start_except(
                    &local,
                    &except,
                    greycard_library::roots::QUIET,
                    greycard_library::roots::LONGEST,
                    move |changes| {
                        tracing::debug!("watch: {changes:?}");
                        asker.changes(changes);
                    },
                );
                for (path, why) in &failed {
                    tracing::warn!(
                        "library: not watching {} ({why}); it is brought up to date when the editor starts",
                        path.display()
                    );
                }
                if let Some(w) = &watcher {
                    tracing::info!(
                        "library: watching {} root(s), set up in {:.0} ms",
                        w.watched.len(),
                        started.elapsed().as_secs_f64() * 1e3
                    );
                }
                watcher
            }
            _ => None,
        };
        Built {
            token,
            offline,
            remote,
            left_out: except,
            watcher,
            keep_poll,
        }
    }
}

/// Whether a root on a network mount is watched all the same. On
/// Windows it is: ReadDirectoryChangesW over SMB is one call a root,
/// not one a folder, and the server sends its own changes back
/// (CHANGE_NOTIFY). inotify and FSEvents see only this machine's.
pub(super) const WATCH_REMOTE: bool = cfg!(windows);

/// The network filesystem a root is on, if it is on one.
#[cfg(not(test))]
fn remote_fs(root: &Path) -> Option<String> {
    greycard_ui::mounts::remote(root)
}

/// In a test, a root is on the mount the test says, so a temporary
/// directory on NFS cannot change what a test sees.
#[cfg(test)]
fn remote_fs(root: &Path) -> Option<String> {
    tests::REMOTE
        .with(|r| r.borrow().get(root).cloned())
        .unwrap_or_else(|| panic!("the test says nothing of what {} is on", root.display()))
}

/// What an automount below a root turned out to mount.
enum Mount {
    Network(String),
    Local,
    /// It did not answer, or is still only an automount: left out of the
    /// watch and the walks, and not polled.
    Unknown,
}

/// An automount below a local root not mounted yet (`autofs` alone in
/// the table, a systemd `x-systemd.automount` before its first use):
/// mounted on purpose, by the roots' look into it on this thread (a
/// listing, which is what mounts it), then classified by the table as it
/// is after. Left alone, nothing in the editor would ever look into it,
/// since it is left out of the watch and the walks: it would never mount,
/// and an archive mounted that way would drop out of the library.
fn mount_on_purpose(root: &Path, point: &Path) -> Mount {
    if answer_of(point, ROOT_WAIT).is_none() {
        tracing::info!(
            "library: not watching {}: an automount below the root {} that did not answer \
             when looked into; looked at again when the roots change or the editor starts",
            point.display(),
            root.display()
        );
        return Mount::Unknown;
    }
    match remote_under_fs(root)
        .into_iter()
        .find(|(p, _)| p == point)
        .map(|(_, fs)| fs)
    {
        Some(Some(fs)) => Mount::Network(fs),
        Some(None) => {
            tracing::info!(
                "library: not watching {}: an automount below the root {} that mounted \
                 nothing when looked into",
                point.display(),
                root.display()
            );
            Mount::Unknown
        }
        // Not among the network mounts or the automounts any more: a
        // local disk mounted there.
        None => Mount::Local,
    }
}

/// The network mounts below a local root, with each one's type.
#[cfg(not(test))]
fn remote_under_fs(root: &Path) -> Vec<(PathBuf, Option<String>)> {
    greycard_ui::mounts::remote_under(root)
}

/// In a test, the mounts the test says are below a root; none when it
/// says nothing. Once an automount has been looked into, what the test
/// says it mounted (`tests::AFTER_LOOK`) in its place.
#[cfg(test)]
fn remote_under_fs(root: &Path) -> Vec<(PathBuf, Option<String>)> {
    let said = tests::REMOTE_UNDER.with(|r| r.borrow().get(root).cloned().unwrap_or_default());
    said.into_iter()
        .filter_map(|(point, fs)| {
            let looked = tests::LOOKED.with(|l| l.borrow().contains(&point));
            match tests::AFTER_LOOK.with(|a| a.borrow().get(&point).cloned()) {
                Some(after) if looked => after.map(|fs| (point, fs)),
                _ => Some((point, fs)),
            }
        })
        .collect()
}

/// A build done in place, on the window's thread: for a capture, and
/// for the tests.
pub(super) fn build_in_place(st: &mut State, plan: Plan) -> bool {
    let mut launch = None;
    let built = plan.build(|l| launch = Some(l));
    if let Some(launch) = launch {
        take_launch(st, launch);
    }
    take_built(st, built)
}

/// The launch's look landed, on the window's thread: the roots that
/// did not answer said offline, and the launch pass asked for over the
/// roots still in the list.
fn take_launch(st: &mut State, launch: Launch) {
    let Launch {
        token,
        mut order,
        offline,
        left_out,
    } = launch;
    st.views.library.starting = false;
    // Only from the build asked for last: a newer one's look at the
    // roots is not put back by an older one's.
    if token == st.views.library.watch_token {
        st.views.library.offline = offline;
        look_while_offline(st);
        // An archive that answered runs its queued moves once there is
        // a window to run them on (`send_build`).
        let offline = st.views.library.offline.clone();
        crate::panel::archive::rejects::heard_at_launch(st, &offline);
    }
    // A root taken out meanwhile is not passed over; one added
    // meanwhile asked for its own pass.
    order.retain(|r| st.views.library.roots.list().contains(r));
    // Every root, the offline among them, ahead of the launch's ask: a
    // library from before the walked marks has its roots with rows
    // marked so, once, and keeps its order.
    if let Some(indexer) = &st.views.index {
        indexer.seed_walked(st.views.library.roots.list().to_vec());
    }
    // With the mounts below the local roots that the same look found, in
    // one ask, so the launch passes leave them out.
    if !order.is_empty()
        && let Some(indexer) = &st.views.index
    {
        tracing::info!(
            "library: {} root(s), a pass over each on the indexer's thread",
            order.len()
        );
        st.views.library.launch_left = order.len();
        indexer.launch(order.clone(), left_out);
        for root in &order {
            crate::jobs::index_root_queued(st, root);
        }
    }
}

/// A watcher's build landed, on the window's thread: the watcher, the
/// offline roots and the network ones taken, when no build has been
/// asked for since. False when it was dropped for that.
pub(crate) fn take_built(st: &mut State, built: Built) -> bool {
    let Built {
        token,
        offline,
        remote,
        left_out,
        watcher,
        keep_poll,
    } = built;
    if token != st.views.library.watch_token {
        tracing::debug!("library: a watcher built for roots that have changed since, dropped");
        return false;
    }
    if let Some(indexer) = &st.views.index {
        indexer.left_out(left_out);
    }
    // A root this build was the first to see back (its drive mounted since
    // the look's last tick) is brought back below, once what the build
    // found is in place. Taken off here alone, it was neither walked nor
    // its tiles undimmed until the next read.
    let was = std::mem::replace(&mut st.views.library.offline, offline);
    let mut back: Vec<PathBuf> = Vec::new();
    if !st.window.batch {
        let library = &st.views.library;
        back.extend(library.roots.list().iter().cloned());
        back.retain(|r| was.contains(r) && !library.offline.contains(r));
    }
    for (root, fs) in &remote {
        if !st.views.library.said_remote.insert(root.clone()) {
            continue;
        }
        if WATCH_REMOTE {
            tracing::info!(
                "library: {} is on a network drive ({fs}); watched, since Windows forwards the server's changes",
                root.display()
            );
        } else {
            let under = st
                .views
                .library
                .roots
                .list()
                .iter()
                .find(|r| root.starts_with(r) && *r != root)
                .map(|r| format!(", a mount below the root {}", r.display()))
                .unwrap_or_default();
            tracing::info!(
                "library: not watching {}{under}: it is on {fs}, a network filesystem, where a watch sees only this machine's changes; it is passed over at launch{}",
                root.display(),
                match st.views.library.poll_every {
                    Some(every) => format!(" and every {} min", every.as_secs().div_ceil(60)),
                    None => String::new(),
                }
            );
        }
    }
    st.views.library.remote = remote;
    st.views.library.watcher = watcher;
    // The reduced develop of a frame under one of these runs alone.
    if let Some(worker) = crate::WORKER.with(|w| w.borrow().clone()) {
        // The mounts looked at again: the prefetch's check handed over
        // anew, so the folders it said it passed over are said again.
        worker.set_remote_check(greycard_ui::mounts::not_to_peek);
        worker.set_network_roots(
            st.views
                .library
                .remote
                .iter()
                .map(|(r, _)| r.clone())
                .collect(),
        );
    }
    // Watched by this build already, so no other is asked for; walked with
    // the roots added, below.
    if !back.is_empty()
        && let Some(app) = st.window.app.upgrade()
    {
        st.views.library.offline.extend(back.iter().cloned());
        bring_back(st, &app, &back);
        walk_once_watched(st, &back);
    }
    look_while_offline(st);
    // A root back after its disk went leaves the network roots' timer
    // running: started over, a disk that comes and goes would put off
    // every pass over the shares.
    // Which roots are offline, or a disk come and gone, changes the
    // roots it passes over and not when: a disk flapping across the look
    // would otherwise put off the shares' pass at every turn.
    let far = polled(st);
    let kept = keep_poll
        && !far.is_empty()
        && st
            .views
            .library
            .poll
            .as_ref()
            .is_some_and(|p| Some(p.every) == st.views.library.poll_every);
    if kept {
        if let Some(poll) = &st.views.library.poll {
            poll.set_roots(far);
        }
    } else {
        restart_poll(st);
    }
    // Watched now: the roots added since the last build walked again.
    walk_waiting(st);
    true
}

/// What the timer passes over: the roots on a network mount, as
/// `library.remote` has them now (none on Windows, where they are
/// watched), and the roots offline when they were last looked at. A
/// share away when the watcher was built is in neither `remote` nor the
/// watch, and the first cut left it there for the session: no tick
/// looked at it, turning the timer off and on did not either, and its
/// frames came back only at the next launch. The tick looks at it, as
/// at every root, and passes over it once it answers; that pass landing
/// has the watcher built again ([`crate::library::told`]), which finds
/// what it is on now.
fn polled(st: &State) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = if WATCH_REMOTE {
        Vec::new()
    } else {
        st.views
            .library
            .remote
            .iter()
            .map(|(r, _)| r.clone())
            .collect()
    };
    for root in st.views.library.roots.list() {
        if st.views.library.offline.contains(root) && !roots.contains(root) {
            roots.push(root.clone());
        }
    }
    roots
}

/// The timer over [`polled`]: none when there is nothing to pass over,
/// when it is off, and on a batch run.
pub(crate) fn restart_poll(st: &mut State) {
    let far = polled(st);
    st.views.library.poll = match (st.views.library.poll_every, &st.views.index) {
        (Some(every), Some(indexer)) if !far.is_empty() && !st.window.batch => {
            let asker = indexer.asker();
            Poll::start(far, every, move |roots| asker.poll(roots))
        }
        _ => None,
    };
    if let (Some(poll), Some(every)) = (&st.views.library.poll, st.views.library.poll_every) {
        tracing::debug!(
            "library: {} network or offline folder(s) passed over every {} min: {:?}",
            poll.roots().len(),
            every.as_secs().div_ceil(60),
            poll.roots()
        );
    }
}

/// How often a root just gone offline is looked at: soon enough that a
/// drive plugged in is back by itself before anyone goes looking for why,
/// and longer than [`ROOT_WAIT`], the most one look holds its thread.
const BACK_EVERY: Duration = Duration::from_secs(4);

/// How long a root is looked at that often: time to see it is offline,
/// find the drive, plug it in, and unlock it.
const BACK_SOON: Duration = Duration::from_secs(3 * 60);

/// How often after that. A look can start an automount, or keep a failing
/// disk awake, so it does not go on every few seconds for good.
const BACK_LATER: Duration = Duration::from_secs(30);

/// How long a root is online before going offline again starts its
/// [`BACK_SOON`] over: two of the slow looks, so a share that hovers around
/// the look's wait, up for one look and away at the next, stays on them.
const BACK_STEADY: Duration = Duration::from_secs(60);

/// The roots that are or were offline, for how often each is looked at.
#[derive(Default)]
pub(crate) struct Aways(HashMap<PathBuf, Away>);

struct Away {
    /// When it went offline, short spells online since not counted.
    since: Instant,
    /// When it was last back online; none while it is offline.
    back: Option<Instant>,
    /// When it was last looked at.
    looked: Option<Instant>,
}

impl Aways {
    /// The roots offline are now `away`, of the library's `roots`.
    pub(super) fn set(&mut self, away: &[PathBuf], roots: &[PathBuf], now: Instant) {
        self.0.retain(|r, _| roots.contains(r));
        for (root, a) in &mut self.0 {
            if !away.contains(root) {
                a.back.get_or_insert(now);
            }
        }
        for root in away {
            let a = self.0.entry(root.clone()).or_insert(Away {
                since: now,
                back: None,
                looked: None,
            });
            if let Some(back) = a.back.take()
                && now.saturating_duration_since(back) >= BACK_STEADY
            {
                a.since = now;
            }
        }
    }

    /// Those of `roots` to look at now, taken as looked at.
    pub(super) fn due(&mut self, roots: &[PathBuf], now: Instant) -> Vec<PathBuf> {
        let mut due = Vec::new();
        for root in roots {
            let Some(a) = self.0.get_mut(root) else {
                continue;
            };
            let soon = now.saturating_duration_since(a.since) < BACK_SOON;
            if soon
                || a.looked
                    .is_none_or(|l| now.saturating_duration_since(l) >= BACK_LATER)
            {
                a.looked = Some(now);
                due.push(root.clone());
            }
        }
        due
    }
}

/// One tick of the look: which of `roots` are offline, those not due a
/// look among them.
pub(super) fn look_at_due(aways: &Mutex<Aways>, roots: &[PathBuf]) -> HashSet<PathBuf> {
    let due = aways
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .due(roots, clock());
    let mut away: HashSet<PathBuf> = roots.iter().cloned().collect();
    if !due.is_empty() {
        let off = offline_of(&due, ROOT_WAIT);
        away.retain(|r| off.contains(r) || !due.contains(r));
    }
    away
}

/// The time the looks go by; a test's is moved on by the test.
pub(super) fn clock() -> Instant {
    #[cfg(test)]
    return Instant::now() + tests::LATER.with(|l| *l.borrow());
    #[cfg(not(test))]
    Instant::now()
}

/// The look at the roots offline kept to those offline now: started when
/// one is, its clock kept as which ones changes, and stopped when none is
/// or on a batch run. Asked wherever `library.offline` changes. Apart from
/// the network roots' timer ([`restart_poll`]) and its setting: a disk
/// plugged in after the launch waited ten minutes for that one, or for a
/// click with it off (issue 877). A root that goes offline while the
/// editor runs is looked at from when a read or a build finds it so.
pub(crate) fn look_while_offline(st: &mut State) {
    let away: Vec<PathBuf> = st
        .views
        .library
        .roots
        .list()
        .iter()
        .filter(|r| st.views.library.offline.contains(*r))
        .cloned()
        .collect();
    st.views
        .library
        .aways
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .set(&away, st.views.library.roots.list(), clock());
    if away.is_empty() || st.window.batch {
        if st.views.library.back_look.take().is_some() {
            tracing::debug!("library: no root offline; no longer looked for");
        }
        return;
    }
    if let Some(look) = &st.views.library.back_look {
        look.set_roots(away);
        return;
    }
    tracing::debug!(
        "library: {away:?} offline; looked for every {} s, and every {} s after {} s",
        BACK_EVERY.as_secs(),
        BACK_LATER.as_secs(),
        BACK_SOON.as_secs()
    );
    let aways = st.views.library.aways.clone();
    st.views.library.back_look = start_back_look(st.window.app.clone(), away, aways);
}

/// The look's thread, a tick every `every`: each root's look is the
/// editor's own ([`offline_of`]), so one still out is not asked again. The
/// roots that answer are handed to `land`, on this thread.
pub(super) fn back_look(
    away: Vec<PathBuf>,
    aways: Arc<Mutex<Aways>>,
    every: Duration,
    land: impl Fn(Vec<PathBuf>) + Send + 'static,
) -> Option<Poll> {
    let look = move |r: &[PathBuf]| look_at_due(&aways, r);
    Poll::start_with("greycard roots back", away, every, look, land)
}

/// The look started, what answers landed on the window's thread
/// ([`answered`]).
#[cfg(not(test))]
fn start_back_look(
    app: slint::Weak<App>,
    away: Vec<PathBuf>,
    aways: Arc<Mutex<Aways>>,
) -> Option<Poll> {
    back_look(away, aways, BACK_EVERY, move |roots| {
        let app = app.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let (Some(app), Some(state)) =
                (app.upgrade(), crate::STATE.with(|s| s.borrow().clone()))
            {
                answered(&mut state.borrow_mut(), &app, &roots);
            }
        });
    })
}

/// In a test no thread looks: the test takes each tick itself.
#[cfg(test)]
fn start_back_look(
    _app: slint::Weak<App>,
    away: Vec<PathBuf>,
    _aways: Arc<Mutex<Aways>>,
) -> Option<Poll> {
    Some(Poll::held(away, BACK_EVERY))
}

/// Roots the look found there, on the window's thread: those still in the
/// library and offline brought back, and each walked once it is watched.
pub(super) fn answered(st: &mut State, app: &App, roots: &[PathBuf]) {
    let library = &st.views.library;
    let mut back = library.roots.list().to_vec();
    back.retain(|r| roots.contains(r) && library.offline.contains(r));
    if back.is_empty() {
        return;
    }
    bring_back(st, app, &back);
    came_back(st, app, &back, true);
}

/// The roots `back`, offline until now, brought back in the window as a
/// read of the list that finds them answering does, their archives'
/// waiting work taken up. Watching and walking them is the caller's.
fn bring_back(st: &mut State, app: &App, back: &[PathBuf]) {
    for root in back {
        crate::panel::archive::rejects::heard_from(st, app, root, true);
        crate::sync::heard_from(st, app, root, true);
    }
    // Only these were looked at: the rest are not said to answer.
    let mut rest: HashSet<PathBuf> = st.views.library.roots.list().iter().cloned().collect();
    rest.retain(|r| !back.contains(r));
    crate::sync::bring_home_followed(st, &rest);
    crate::library::roots_online(st, app, back);
}

/// The timer's every for `minutes` from the settings: none for zero,
/// and a number of minutes past what a clock holds saturated.
pub(crate) fn poll_every(minutes: u64) -> Option<Duration> {
    (minutes > 0).then(|| Duration::from_secs(minutes.saturating_mul(60)))
}

/// Build a watcher off the window's thread, and take it on the
/// window's thread when it is done. The thread is left to itself: the
/// editor does not wait for it on the way out. False when no thread
/// could be had.
#[cfg(not(test))]
fn send_build(app: &App, plan: Plan) -> bool {
    let app_weak = app.as_weak();
    let spawned = std::thread::Builder::new()
        .name("greycard roots watch".into())
        .spawn(move || {
            // Each landing, then the roots' row shown again.
            let on_window = |f: Box<dyn FnOnce(&mut State) + Send>| {
                let app_weak = app_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    let (Some(app), Some(state)) = (
                        app_weak.upgrade(),
                        crate::STATE.with(|s| s.borrow().clone()),
                    ) else {
                        return;
                    };
                    let mut st = state.borrow_mut();
                    f(&mut st);
                    show(&st, &app);
                    st.work.jobs.show(&app);
                    crate::panel::archive::rejects::run_due(&mut st, &app);
                });
            };
            let built = plan.build(|launch| on_window(Box::new(move |st| take_launch(st, launch))));
            on_window(Box::new(move |st| {
                take_built(st, built);
            }));
        });
    match spawned {
        Ok(_) => true,
        Err(e) => {
            tracing::warn!("library: no thread to watch the roots on: {e}");
            false
        }
    }
}

/// In a test a build is queued, and the test runs and takes it: there
/// is no event loop to land it on. None is, as no thread could be had,
/// while the test says so (`tests::NO_BUILD_THREAD`).
#[cfg(test)]
fn send_build(_app: &App, plan: Plan) -> bool {
    if tests::NO_BUILD_THREAD.with(|n| *n.borrow()) {
        return false;
    }
    tests::BUILDS.with(|b| b.borrow_mut().push(plan));
    true
}

/// A pass over the roots no watcher can see (those on a network mount,
/// and those offline when it was started), every so often, on a thread of its own, for as long as it is held.
/// A root that does not answer is left for the next time, and the
/// indexer skips a tick for a root whose pass is still waiting or under
/// way ([`crate::library::Asker::poll`]).
pub(crate) struct Poll {
    _stop: std::sync::mpsc::Sender<()>,
    /// The roots it passes over, swapped in place when only they change.
    roots: std::sync::Arc<std::sync::Mutex<Vec<PathBuf>>>,
    /// How often.
    every: Duration,
    /// When it was started, for the tests.
    #[cfg(test)]
    pub(crate) started: Instant,
}

impl Poll {
    /// The roots it passes over now.
    pub(crate) fn roots(&self) -> Vec<PathBuf> {
        self.roots.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The roots it passes over from its next tick, its clock kept.
    fn set_roots(&self, roots: Vec<PathBuf>) {
        *self.roots.lock().unwrap_or_else(|e| e.into_inner()) = roots;
    }

    pub(crate) fn start(
        roots: Vec<PathBuf>,
        every: Duration,
        pass: impl Fn(Vec<PathBuf>) + Send + 'static,
    ) -> Option<Poll> {
        let look = |r: &[PathBuf]| {
            let away = offline_of(r, ROOT_WAIT);
            // Said at info only when a root is away; a walk it starts, or
            // a tick the indexer skips, is said there.
            let there = r.iter().filter(|r| !away.contains(*r)).count();
            if away.is_empty() {
                tracing::debug!("library: the timer's tick: {there} root(s) passed over");
            } else {
                tracing::info!(
                    "library: the timer's tick: {there} root(s) passed over, {} away: {away:?}",
                    away.len()
                );
            }
            away
        };
        Poll::start_with("greycard roots poll", roots, every, look, pass)
    }

    /// A timer with no thread, for a test that takes its ticks itself.
    #[cfg(test)]
    fn held(roots: Vec<PathBuf>, every: Duration) -> Poll {
        Poll {
            _stop: std::sync::mpsc::channel().0,
            roots: std::sync::Arc::new(std::sync::Mutex::new(roots)),
            every,
            started: Instant::now(),
        }
    }

    /// [`Poll::start`] on a thread named `name`, by a look of the
    /// caller's: which of the roots are offline.
    pub(super) fn start_with(
        name: &str,
        roots: Vec<PathBuf>,
        every: Duration,
        look: impl Fn(&[PathBuf]) -> HashSet<PathBuf> + Send + 'static,
        pass: impl Fn(Vec<PathBuf>) + Send + 'static,
    ) -> Option<Poll> {
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let kept = std::sync::Arc::new(std::sync::Mutex::new(roots));
        let held = kept.clone();
        let wait = move || {
            matches!(
                stopped.recv_timeout(every),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            )
        };
        let spawned = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                poll(
                    || held.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                    wait,
                    look,
                    &pass,
                );
            });
        match spawned {
            Ok(_) => Some(Poll {
                _stop: stop,
                roots: kept,
                every,
                #[cfg(test)]
                started: Instant::now(),
            }),
            Err(e) => {
                tracing::warn!("library: no thread for {name}: {e}");
                None
            }
        }
    }
}

/// The timer's body: at each `wait` that says it is time, a tree pass
/// over each of `roots` that answers; until `wait` says to stop. How
/// many times it asked.
pub(super) fn poll(
    roots: impl Fn() -> Vec<PathBuf>,
    mut wait: impl FnMut() -> bool,
    offline: impl Fn(&[PathBuf]) -> HashSet<PathBuf>,
    pass: &dyn Fn(Vec<PathBuf>),
) -> usize {
    let mut asked = 0;
    while wait() {
        let roots = roots();
        let away = offline(&roots);
        let changes: Vec<PathBuf> = roots
            .iter()
            .filter(|r| !away.contains(*r))
            .cloned()
            .collect();
        if !changes.is_empty() {
            pass(changes);
            asked += 1;
        }
    }
    asked
}
