//! Tests of the watcher, the timer and the network mounts.

use super::*;

/// The review's repro: a read out while `d` is briefly unreadable,
/// then a pass over `d` (readable again, nothing changed) landing
/// before the read. `d`'s frames come back with the read the pass
/// has sent after it, not only at some later pass.
#[cfg(unix)]
#[test]
fn a_pass_during_a_read_that_saw_a_blip_brings_the_folder_back() {
    use std::os::unix::fs::PermissionsExt;
    let mut s = Shoot::new("rv-epoch");
    folders_passed(&mut s.state.borrow_mut(), &s.d);
    let look = s.copy_into_e("e2.tif");
    std::fs::set_permissions(&s.d, std::fs::Permissions::from_mode(0o000)).unwrap();
    let found = look.run();
    std::fs::set_permissions(&s.d, std::fs::Permissions::from_mode(0o755)).unwrap();
    let report = s.writer.index_folder(&s.d, &mut |_| {}).unwrap();
    assert!(report.errors.is_empty());
    folders_passed(&mut s.state.borrow_mut(), &s.d);
    background_done(&s.state, &s.app, &s.d, &report, false, false);
    land(&s.state, &s.app, &s.worker, found);
    land_all(&s.state, &s.app, &s.worker);
    assert_eq!(s.in_d(), 2, "d is readable");
    let look = s.copy_into_e("e3.tif");
    land(&s.state, &s.app, &s.worker, look.run());
    land_all(&s.state, &s.app, &s.worker);
    assert_eq!(s.in_d(), 2);
    s.done();
}

/// The review's repro: a read that finds `d` unreadable for a moment,
/// with no pass over `d` at all. The next read looks at it again,
/// and its frames are back.
#[cfg(unix)]
#[test]
fn a_folder_unreadable_for_a_moment_is_back_at_the_next_read() {
    use std::os::unix::fs::PermissionsExt;
    let mut s = Shoot::new("rv-blip");
    folders_passed(&mut s.state.borrow_mut(), &s.d);
    let look = s.copy_into_e("e2.tif");
    std::fs::set_permissions(&s.d, std::fs::Permissions::from_mode(0o000)).unwrap();
    let found = look.run();
    std::fs::set_permissions(&s.d, std::fs::Permissions::from_mode(0o755)).unwrap();
    land(&s.state, &s.app, &s.worker, found);
    land_all(&s.state, &s.app, &s.worker);
    for k in 3..5 {
        let look = s.copy_into_e(&format!("e{k}.tif"));
        land(&s.state, &s.app, &s.worker, look.run());
        land_all(&s.state, &s.app, &s.worker);
    }
    assert_eq!(s.in_d(), 2, "d is readable again, and its frames are back");
    s.done();
}

/// The review's check: a rating made in memory while a read is out
/// survives the read's landing, and the frame on screen stays.
#[test]
fn an_edit_made_while_a_read_is_out_survives_its_landing() {
    let mut s = Shoot::new("rv-edit");
    s.state.borrow_mut().window.write_sidecars = true;
    let d1 = s.d.join("d1.tif");
    let mut on_disk = Sidecar::default();
    on_disk.meta.rating = 1;
    on_disk.save(&d1).unwrap();
    let found = s.copy_into_e("e2.tif").run();
    {
        let mut st = s.state.borrow_mut();
        let i = st.files.iter().position(|f| *f == d1).unwrap();
        st.current = Some(i);
        st.sidecars[i].meta.rating = 5;
    }
    land(&s.state, &s.app, &s.worker, found);
    land_all(&s.state, &s.app, &s.worker);
    {
        let st = s.state.borrow();
        let i = st.files.iter().position(|f| *f == d1).unwrap();
        assert_eq!(st.files.len(), 4);
        assert_eq!(st.sidecars[i].meta.rating, 5, "the edit in memory");
        assert_eq!(st.current.map(|c| st.files[c].clone()), Some(d1));
    }
    s.done();
}

/// The review's check: the frame on screen deleted while a read that
/// saw it there is out. The landing keeps it; the pass over its
/// folder that the deletion brings lets it go.
#[test]
fn the_frame_on_screen_deleted_while_a_read_is_out_goes_at_the_next() {
    let mut s = Shoot::new("rv-del");
    let d1 = s.d.join("d1.tif");
    {
        let mut st = s.state.borrow_mut();
        let i = st.files.iter().position(|f| *f == d1).unwrap();
        st.current = Some(i);
    }
    let found = s.copy_into_e("e2.tif").run();
    std::fs::remove_file(&d1).unwrap();
    land(&s.state, &s.app, &s.worker, found);
    assert!(s.state.borrow().files.contains(&d1), "as the read saw it");
    let report = s.writer.index_folder(&s.d, &mut |_| {}).unwrap();
    folders_passed(&mut s.state.borrow_mut(), &s.d);
    background_done(&s.state, &s.app, &s.d, &report, false, false);
    land_all(&s.state, &s.app, &s.worker);
    {
        let st = s.state.borrow();
        assert!(!st.files.contains(&d1));
        assert_ne!(st.current.map(|c| st.files[c].clone()), Some(d1));
    }
    s.done();
}

/// The watchers asked for, taken out of the queue.
pub(super) fn builds() -> Vec<Plan> {
    BUILDS.with(|b| b.borrow_mut().drain(..).collect())
}

/// Say what a root is on: a network mount's type, or none for a
/// local disk, whatever the temporary directory is really on.
pub(super) fn on(root: &Path, fs: Option<&str>) {
    REMOTE.with(|r| {
        r.borrow_mut()
            .insert(root.to_path_buf(), fs.map(str::to_owned))
    });
}

/// A window with an indexer of its own over a library in `dir`, and
/// `roots` as its roots, kept in memory alone, each on a local disk.
fn watched_window(dir: &Path, roots: &[PathBuf]) -> (App, Rc<Shared>, Rc<Worker>) {
    for root in roots {
        on(root, None);
    }
    let app = window(3);
    let (state, worker) = state_for(&app, Vec::new());
    let db = dir.join("data").join("library.sqlite");
    let indexer = crate::library::Indexer::start(db, |_| {}).expect("the indexer starts");
    {
        let mut st = state.borrow_mut();
        st.views.index = Some(indexer);
        st.views.library.roots = Roots::from_list(roots.to_vec());
    }
    (app, state, worker)
}

fn leave(state: &Rc<Shared>, dir: &Path) {
    let mut st = state.borrow_mut();
    st.views.library.watcher = None;
    st.views.library.poll = None;
    if let Some(indexer) = st.views.index.take() {
        indexer.stop(Duration::from_secs(20));
    }
    drop(st);
    crate::testing::remove_dir_retry(dir);
}

fn watched(st: &State) -> Vec<PathBuf> {
    st.views
        .library
        .watcher
        .as_ref()
        .map(|w| w.watched.clone())
        .unwrap_or_default()
}

/// The prefetch's check of what a folder is on is the mounts' own,
/// handed to the worker as the window is wired, and again with each
/// watcher build that lands.
#[test]
fn the_prefetch_s_mount_check_is_handed_over_at_start_and_with_each_build() {
    let dir = scratch("remote-check");
    let a = dir.join("a");
    std::fs::create_dir_all(&a).unwrap();
    let (app, state, worker) = watched_window(&dir, std::slice::from_ref(&a));
    let (handed, check) = worker.remote_checks();
    assert_eq!(handed, 1, "handed over as the window is wired");
    let check = check.expect("a check");
    for folder in [Path::new("/"), Path::new("."), a.as_path()] {
        assert_eq!(
            check(folder),
            greycard_ui::mounts::not_to_peek(folder),
            "the mounts' own: {}",
            folder.display()
        );
    }
    watch(&mut state.borrow_mut(), &app);
    let plan = builds().pop().expect("a build asked for");
    assert!(build_in_place(&mut state.borrow_mut(), plan));
    assert_eq!(worker.remote_checks().0, 2, "handed over again");
    leave(&state, &dir);
}

/// The watcher is built off the window's thread, and a build for a
/// set of roots that has changed since it was asked for is dropped
/// when it lands, not put over the newer one.
#[test]
fn a_watcher_built_for_roots_since_changed_is_dropped() {
    let dir = scratch("stale-watch");
    let (a, b) = (dir.join("a"), dir.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let (app, state, _worker) = watched_window(&dir, std::slice::from_ref(&a));
    on(&b, None);
    watch(&mut state.borrow_mut(), &app);
    // Nothing is watched until the build lands.
    assert!(state.borrow().views.library.watcher.is_none());
    state.borrow_mut().views.library.roots = Roots::from_list(vec![a.clone(), b.clone()]);
    watch(&mut state.borrow_mut(), &app);
    let plans = builds();
    assert_eq!(plans.len(), 2);
    let mut plans = plans.into_iter();
    let (first, second) = (plans.next().unwrap(), plans.next().unwrap());
    // The newer lands first, then the older, late.
    assert!(build_in_place(&mut state.borrow_mut(), second));
    assert_eq!(watched(&state.borrow()), vec![a.clone(), b.clone()]);
    assert!(!build_in_place(&mut state.borrow_mut(), first));
    assert_eq!(
        watched(&state.borrow()),
        vec![a, b],
        "the older build is not put over the newer"
    );
    leave(&state, &dir);
}

/// A root taken out while the watcher is being built: the build
/// asked for before is not put in place when it lands. The watcher
/// there is kept until the new one lands, so the roots that stay
/// are watched all along, and the new one watches only them.
#[test]
fn a_root_taken_out_during_a_build_is_not_watched_after() {
    let dir = scratch("remove-watch");
    let (a, b) = (dir.join("a"), dir.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let (app, state, worker) = watched_window(&dir, &[a.clone(), b.clone()]);
    watch(&mut state.borrow_mut(), &app);
    let before = builds();
    assert!(build_in_place(
        &mut state.borrow_mut(),
        before.into_iter().next().unwrap()
    ));
    assert_eq!(watched(&state.borrow()), vec![a.clone(), b.clone()]);
    // A new build out (the roots changed), then `b` taken out
    // before it lands.
    watch(&mut state.borrow_mut(), &app);
    remove(&state, &app, &worker, &b);
    assert_eq!(
        watched(&state.borrow()),
        vec![a.clone(), b.clone()],
        "the old watcher stays until the new one is ready"
    );
    let plans = builds();
    assert_eq!(plans.len(), 2);
    let mut plans = plans.into_iter();
    let (stale, now) = (plans.next().unwrap(), plans.next().unwrap());
    assert!(!build_in_place(&mut state.borrow_mut(), stale));
    assert_eq!(watched(&state.borrow()), vec![a.clone(), b.clone()]);
    assert!(build_in_place(&mut state.borrow_mut(), now));
    assert_eq!(watched(&state.borrow()), vec![a]);
    leave(&state, &dir);
}

/// The launch's look at the roots, landing after a newer build's,
/// still asks for the launch pass over the roots still there, but
/// does not put its offline roots over the newer build's.
#[test]
fn a_late_launch_look_does_not_undo_a_newer_one() {
    let dir = scratch("late-launch");
    let (a, gone) = (dir.join("a"), dir.join("gone"));
    std::fs::create_dir_all(&a).unwrap();
    let (app, state, _worker) = watched_window(&dir, &[a.clone(), gone.clone()]);
    start(&mut state.borrow_mut(), &app);
    assert!(state.borrow().views.library.starting);
    state.borrow_mut().views.library.roots = Roots::from_list(vec![a.clone()]);
    watch(&mut state.borrow_mut(), &app);
    let mut plans = builds().into_iter();
    let (launch, newer) = (plans.next().unwrap(), plans.next().unwrap());
    assert!(build_in_place(&mut state.borrow_mut(), newer));
    assert!(state.borrow().views.library.offline.is_empty());
    assert!(!build_in_place(&mut state.borrow_mut(), launch));
    let st = state.borrow();
    assert!(!st.views.library.starting);
    assert!(
        st.views.library.offline.is_empty(),
        "{:?}",
        st.views.library.offline
    );
    assert_eq!(st.views.library.launch_left, 1, "the pass over a, not gone");
    drop(st);
    leave(&state, &dir);
}

/// A root added: made canonical and looked at before it is kept
/// (in place in a test), then its pass asked for and its watcher
/// built off the window's thread.
#[test]
fn a_root_added_is_watched_when_its_build_lands() {
    let dir = scratch("add-watch");
    let a = dir.join("a");
    std::fs::create_dir_all(a.join("day")).unwrap();
    let (app, state, worker) = watched_window(&dir, &[]);
    on(&a, None);
    // Through a path that is not canonical.
    add(&state, &app, &worker, &a.join("day").join(".."));
    assert_eq!(
        state.borrow().views.library.roots.list(),
        std::slice::from_ref(&a)
    );
    assert!(state.borrow().views.library.watcher.is_none());
    let plans = builds();
    assert_eq!(plans.len(), 1);
    assert!(build_in_place(
        &mut state.borrow_mut(),
        plans.into_iter().next().unwrap()
    ));
    assert_eq!(watched(&state.borrow()), vec![a]);
    // A folder that is not there is refused, and nothing is built.
    add(&state, &app, &worker, &dir.join("nowhere"));
    assert!(app.get_status().starts_with("not added"));
    assert!(builds().is_empty());
    leave(&state, &dir);
}

/// A root taken out by a path the list does not have as it is (a
/// link to it): the window's thread only sends the path off, and
/// the root goes when the look made off it lands. A path that does
/// not answer is said, and nothing is taken out.
#[cfg(unix)]
#[test]
fn a_remove_by_an_unseen_path_is_made_canonical_off_the_window_s_thread() {
    let dir = scratch("remove-unseen");
    let (a, b) = (dir.join("a"), dir.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let link = dir.join("to-a");
    std::os::unix::fs::symlink(&a, &link).unwrap();
    let (app, state, worker) = watched_window(&dir, &[a.clone(), b.clone()]);
    HOLD_CHECKS.with(|h| *h.borrow_mut() = true);
    remove(&state, &app, &worker, &link);
    assert_eq!(
        state.borrow().views.library.roots.list(),
        [a.clone(), b.clone()],
        "nothing changed on the window's thread"
    );
    assert_eq!(
        CHECKS_SENT.with(|c| c.borrow().clone()),
        vec![(link.clone(), Check::Remove)]
    );
    assert!(builds().is_empty());
    assert_eq!(run_checks(&state, &app, &worker), 1);
    assert_eq!(
        state.borrow().views.library.roots.list(),
        std::slice::from_ref(&b)
    );
    assert!(app.get_status().contains("is out of the library"));
    // A path that does not answer: said, b kept.
    builds();
    NOT_ANSWERING.with(|n| n.borrow_mut().push(dir.join("share")));
    remove(&state, &app, &worker, &dir.join("share").join("b"));
    assert_eq!(run_checks(&state, &app, &worker), 1);
    assert_eq!(
        state.borrow().views.library.roots.list(),
        std::slice::from_ref(&b)
    );
    assert!(
        app.get_status().contains("timed out after 3 s"),
        "{}",
        app.get_status()
    );
    // The list's own spelling goes at once, nothing sent.
    remove(&state, &app, &worker, &b);
    assert!(state.borrow().views.library.roots.is_empty());
    assert_eq!(run_checks(&state, &app, &worker), 0);
    HOLD_CHECKS.with(|h| *h.borrow_mut() = false);
    NOT_ANSWERING.with(|n| n.borrow_mut().clear());
    builds();
    leave(&state, &dir);
}

/// "Add this folder" over a folder no read has made canonical (here,
/// reached through a link): offered from the path as listed, with no
/// look on the window's thread, and added canonical once the look
/// made off it lands. Through a link into a root it is said to be
/// covered. A folder that does not answer is said, and not added.
#[cfg(unix)]
#[test]
fn add_this_folder_on_an_unseen_folder_looks_off_the_window_s_thread() {
    let dir = scratch("add-unseen");
    let real = dir.join("real");
    std::fs::create_dir_all(&real).unwrap();
    let link = dir.join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let (app, state, worker) = watched_window(&dir, &[]);
    on(&real, None);
    {
        let mut st = state.borrow_mut();
        st.files = vec![link.join("x.tif")];
        assert!(st.views.library.canonical.is_empty(), "no read has seen it");
    }
    show(&state.borrow(), &app);
    assert!(app.get_library_can_add_open());
    HOLD_CHECKS.with(|h| *h.borrow_mut() = true);
    app.invoke_library_root_add_open();
    assert!(state.borrow().views.library.roots.is_empty());
    assert_eq!(
        CHECKS_SENT.with(|c| c.borrow().clone()),
        vec![(link.clone(), Check::Add)]
    );
    assert_eq!(run_checks(&state, &app, &worker), 1);
    assert_eq!(
        state.borrow().views.library.roots.list(),
        std::slice::from_ref(&real)
    );
    builds();
    // Now under a root, through the same unseen link: still offered
    // (the window does not know where the link goes), and the add
    // says it is covered.
    show(&state.borrow(), &app);
    assert!(app.get_library_can_add_open());
    app.invoke_library_root_add_open();
    assert_eq!(run_checks(&state, &app, &worker), 1);
    assert!(
        app.get_status().starts_with("already in the library"),
        "{}",
        app.get_status()
    );
    // A read that made it canonical: not offered.
    state
        .borrow_mut()
        .views
        .library
        .canonical
        .insert(link.clone(), real.clone());
    show(&state.borrow(), &app);
    assert!(!app.get_library_can_add_open());
    // A folder that does not answer.
    NOT_ANSWERING.with(|n| n.borrow_mut().push(dir.join("share")));
    add(&state, &app, &worker, &dir.join("share"));
    assert_eq!(run_checks(&state, &app, &worker), 1);
    assert!(
        app.get_status().starts_with("not added") && app.get_status().contains("3 s"),
        "{}",
        app.get_status()
    );
    assert_eq!(
        state.borrow().views.library.roots.list(),
        std::slice::from_ref(&real)
    );
    HOLD_CHECKS.with(|h| *h.borrow_mut() = false);
    NOT_ANSWERING.with(|n| n.borrow_mut().clear());
    builds();
    leave(&state, &dir);
}

/// A root on a network mount is not watched: it is said once, and
/// passed over on the timer when there is one. The others are
/// watched as ever. On Windows it is watched, and not polled.
#[test]
fn a_root_on_a_network_mount_is_not_watched_but_polled() {
    let dir = scratch("remote-watch");
    let (a, b) = (dir.join("a"), dir.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let (app, state, worker) = watched_window(&dir, &[a.clone(), b.clone()]);
    on(&b, Some("nfs4"));
    state.borrow_mut().views.library.poll_every = Some(Duration::from_secs(600));
    watch(&mut state.borrow_mut(), &app);
    let plan = builds().into_iter().next().unwrap();
    assert!(build_in_place(&mut state.borrow_mut(), plan));
    {
        let st = state.borrow();
        if WATCH_REMOTE {
            assert_eq!(watched(&st), vec![a.clone(), b.clone()]);
            assert!(st.views.library.poll.is_none());
        } else {
            assert_eq!(watched(&st), vec![a.clone()]);
            assert!(st.views.library.poll.is_some());
        }
        assert_eq!(
            st.views.library.remote,
            vec![(b.clone(), "nfs4".to_string())]
        );
        assert!(st.views.library.said_remote.contains(&b));
    }
    // The network root taken out: its timer goes at once, before
    // the new watcher lands. Put back for the rest.
    remove(&state, &app, &worker, &b);
    assert!(state.borrow().views.library.poll.is_none());
    assert!(state.borrow().views.library.remote.is_empty());
    builds();
    state.borrow_mut().views.library.roots = Roots::from_list(vec![a.clone(), b.clone()]);
    // With the timer off, none; and with no root on a network
    // mount, none either.
    state.borrow_mut().views.library.poll_every = None;
    watch(&mut state.borrow_mut(), &app);
    let plan = builds().into_iter().next().unwrap();
    assert!(build_in_place(&mut state.borrow_mut(), plan));
    assert!(state.borrow().views.library.poll.is_none());
    on(&b, None);
    state.borrow_mut().views.library.poll_every = Some(Duration::from_secs(600));
    watch(&mut state.borrow_mut(), &app);
    let plan = builds().into_iter().next().unwrap();
    assert!(build_in_place(&mut state.borrow_mut(), plan));
    {
        let st = state.borrow();
        assert_eq!(watched(&st), vec![a, b]);
        assert!(st.views.library.remote.is_empty());
        assert!(
            st.views.library.poll.is_none(),
            "a local root is never polled"
        );
    }
    leave(&state, &dir);
}

/// A share mounted below a local root is left out of the root's
/// watch and passed over on the timer, as a network root is; the
/// rest of the root is watched. Taking the root out takes the mount
/// off the timer at once.
#[test]
fn a_network_mount_below_a_local_root_is_not_watched_but_polled() {
    let dir = scratch("remote-below");
    let (a, b) = (dir.join("a"), dir.join("b"));
    let nas = a.join("NAS");
    std::fs::create_dir_all(nas.join("2026")).unwrap();
    std::fs::create_dir_all(a.join("day")).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let (app, state, worker) = watched_window(&dir, &[a.clone(), b.clone()]);
    let auto = a.join("Later");
    std::fs::create_dir_all(&auto).unwrap();
    REMOTE_UNDER.with(|r| {
        r.borrow_mut().insert(
            a.clone(),
            vec![
                (nas.clone(), Some("cifs".to_string())),
                (auto.clone(), None),
            ],
        )
    });
    state.borrow_mut().views.library.poll_every = Some(Duration::from_secs(600));
    watch(&mut state.borrow_mut(), &app);
    let plan = builds().into_iter().next().unwrap();
    assert!(build_in_place(&mut state.borrow_mut(), plan));
    {
        let st = state.borrow();
        let watcher = st.views.library.watcher.as_ref().expect("a watcher");
        if WATCH_REMOTE {
            assert!(watcher.except.is_empty());
            assert!(st.views.library.poll.is_none());
        } else {
            assert_eq!(watcher.watched, vec![a.clone(), b.clone()]);
            // The automount not mounted yet left out of the watch
            // too, and not polled: what it mounts is not known.
            assert_eq!(watcher.except, vec![nas.clone(), auto.clone()]);
            assert_eq!(
                st.views.library.remote,
                vec![(nas.clone(), "cifs".to_string())]
            );
            let poll = st.views.library.poll.as_ref().expect("the mount is polled");
            assert_eq!(poll.roots(), std::slice::from_ref(&nas));
            assert!(st.views.library.said_remote.contains(&nas));
        }
    }
    // The root taken out: the mount below it goes off the timer at
    // once, before the new watcher lands.
    remove(&state, &app, &worker, &a);
    assert!(state.borrow().views.library.poll.is_none());
    assert!(state.borrow().views.library.remote.is_empty());
    builds();
    REMOTE_UNDER.with(|r| r.borrow_mut().clear());
    leave(&state, &dir);
}

/// An automount below a local root not mounted yet is looked into by
/// the build, which mounts it, and classified by what it mounted: a
/// share is left out and polled, a local disk is watched with its
/// root, and one that does not answer is left out and not polled.
#[test]
fn an_automount_below_a_root_is_mounted_on_purpose_and_classified() {
    if WATCH_REMOTE {
        return;
    }
    let dir = scratch("automount");
    let a = dir.join("a");
    let (share, disk, dead) = (a.join("Archive"), a.join("Card"), a.join("Gone"));
    for d in [&share, &disk, &dead] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (app, state, _worker) = watched_window(&dir, std::slice::from_ref(&a));
    REMOTE_UNDER.with(|r| {
        r.borrow_mut().insert(
            a.clone(),
            vec![
                (share.clone(), None),
                (disk.clone(), None),
                (dead.clone(), None),
            ],
        )
    });
    AFTER_LOOK.with(|l| {
        let mut l = l.borrow_mut();
        l.insert(share.clone(), Some(Some("nfs4".to_string())));
        l.insert(disk.clone(), None);
    });
    NOT_ANSWERING.with(|n| n.borrow_mut().push(dead.clone()));
    LOOKED.with(|l| l.borrow_mut().clear());
    state.borrow_mut().views.library.poll_every = Some(Duration::from_secs(600));
    watch(&mut state.borrow_mut(), &app);
    let plan = builds().into_iter().next().unwrap();
    assert!(build_in_place(&mut state.borrow_mut(), plan));
    {
        let st = state.borrow();
        let looked = LOOKED.with(|l| l.borrow().clone());
        for d in [&share, &disk, &dead] {
            assert!(looked.contains(d), "{} looked into", d.display());
        }
        let watcher = st.views.library.watcher.as_ref().expect("a watcher");
        assert_eq!(watcher.except, vec![share.clone(), dead.clone()]);
        assert_eq!(
            st.views.library.remote,
            vec![(share.clone(), "nfs4".to_string())]
        );
        let poll = st.views.library.poll.as_ref().expect("the share is polled");
        assert_eq!(poll.roots(), std::slice::from_ref(&share));
    }
    REMOTE_UNDER.with(|r| r.borrow_mut().clear());
    AFTER_LOOK.with(|l| l.borrow_mut().clear());
    NOT_ANSWERING.with(|n| n.borrow_mut().clear());
    leave(&state, &dir);
}

/// A root offline when the watcher is built (a share away at launch) is
/// on the timer, which looks at it each tick and passes over it once it
/// answers: the first cut left it off, and no tick, nor turning the timer
/// off and on, ever looked at it again in the session. Taken out, it goes
/// off the timer at once.
#[test]
fn a_root_offline_at_the_build_is_on_the_timer() {
    let dir = scratch("offline-polled");
    let (a, b) = (dir.join("a"), dir.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let (app, state, worker) = watched_window(&dir, &[a.clone(), b.clone()]);
    NOT_ANSWERING.with(|n| n.borrow_mut().push(b.clone()));
    state.borrow_mut().views.library.poll_every = Some(Duration::from_secs(600));
    watch(&mut state.borrow_mut(), &app);
    let plan = builds().into_iter().next().unwrap();
    assert!(build_in_place(&mut state.borrow_mut(), plan));
    {
        let st = state.borrow();
        assert!(st.views.library.offline.contains(&b));
        assert_eq!(watched(&st), vec![a.clone()]);
        let poll = st
            .views
            .library
            .poll
            .as_ref()
            .expect("the root away is polled");
        assert_eq!(poll.roots(), std::slice::from_ref(&b));
    }
    // The timer turned off and on, as the settings do: still on it.
    restart_poll(&mut state.borrow_mut());
    assert_eq!(
        state
            .borrow()
            .views
            .library
            .poll
            .as_ref()
            .map(|p| p.roots()),
        Some(vec![b.clone()])
    );
    remove(&state, &app, &worker, &b);
    assert!(state.borrow().views.library.poll.is_none());
    builds();
    NOT_ANSWERING.with(|n| n.borrow_mut().clear());
    leave(&state, &dir);
}

/// A pass landing over a root offline has the watcher built again, so a
/// share back is on the timer as a share and a disk back is watched.
#[test]
fn a_pass_over_a_root_offline_has_the_watcher_built_again() {
    let dir = scratch("offline-back");
    let (a, b) = (dir.join("a"), dir.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let (app, state, _worker) = watched_window(&dir, &[a.clone(), b.clone()]);
    crate::STATE.with(|s| *s.borrow_mut() = Some(state.clone()));
    state.borrow_mut().views.library.offline = [b.clone()].into();
    crate::library::told(
        &app,
        crate::library::Told::Background {
            path: b.clone(),
            launch: false,
            report: greycard_library::Report::default(),
            seconds: 0.0,
            error: None,
        },
    );
    assert!(state.borrow().views.library.offline.is_empty());
    let plan = builds()
        .into_iter()
        .next()
        .expect("the watcher built again");
    assert!(build_in_place(&mut state.borrow_mut(), plan));
    assert_eq!(watched(&state.borrow()), vec![a, b]);
    crate::STATE.with(|s| *s.borrow_mut() = None);
    leave(&state, &dir);
}

/// The timer's body, its clock a counter: a tree pass over each
/// network root that answers at each tick, and none over one that
/// does not; it stops when told.
#[test]
fn the_timer_passes_over_the_network_roots_that_answer() {
    let (a, b) = (PathBuf::from("/mnt/nas/a"), PathBuf::from("/mnt/nas/b"));
    let mut ticks = 0;
    let wait = || {
        ticks += 1;
        ticks <= 3
    };
    let away: HashSet<PathBuf> = [b.clone()].into();
    let asked = RefCell::new(Vec::new());
    let n = poll(
        || vec![a.clone(), b.clone()],
        wait,
        |_| away.clone(),
        &|changes| asked.borrow_mut().push(changes),
    );
    assert_eq!(n, 3);
    let asked = asked.into_inner();
    assert_eq!(asked.len(), 3);
    for batch in asked {
        assert_eq!(batch, vec![a.clone()]);
    }
    // All of them away: nothing asked.
    let mut once = true;
    let n = poll(
        || vec![b.clone()],
        || std::mem::replace(&mut once, false),
        |_| away.clone(),
        &|_| panic!("nothing to pass over"),
    );
    assert_eq!(n, 0);
}

/// The look at the roots offline takes one tick, as its thread and the
/// event loop would: the roots it is on now looked at if due, those that
/// answer landed. The roots it is on; none when it is stopped.
fn look_tick(state: &Rc<Shared>, app: &App) -> Vec<PathBuf> {
    let looked = looking(state);
    let aways = state.borrow().views.library.aways.clone();
    let mut once = !looked.is_empty();
    poll(
        || looked.clone(),
        || std::mem::replace(&mut once, false),
        |r| look_at_due(&aways, r),
        &|back| answered(&mut state.borrow_mut(), app, &back),
    );
    looked
}

/// The roots the look is on; none when it is stopped.
fn looking(state: &Rc<Shared>) -> Vec<PathBuf> {
    let st = state.borrow();
    let look = st.views.library.back_look.as_ref();
    look.map(Poll::roots).unwrap_or_default()
}

/// Issue 877: a root whose drive is not there at the launch comes back
/// once it is mounted, with no click, and is watched and walked, whether
/// the network folders' rescan is on or off. The root beside it, online,
/// is not looked at or walked again, and the look stops with the last
/// root offline back.
#[test]
fn a_drive_mounted_after_the_launch_is_back_without_a_click() {
    for every in [Some(Duration::from_secs(600)), None] {
        let dir = scratch("mounted-later");
        let (a, b, c) = (dir.join("a"), dir.join("b"), dir.join("c"));
        std::fs::create_dir_all(&a).unwrap();
        for root in [&a, &b, &c] {
            on(root, None);
        }
        let (app, state, worker, rx) = indexed_window(&dir);
        {
            let mut st = state.borrow_mut();
            st.views.library.roots = Roots::from_list(vec![a.clone(), b.clone(), c.clone()]);
            st.views.library.poll_every = every;
            start(&mut st, &app);
            let plan = builds().into_iter().next().unwrap();
            assert!(build_in_place(&mut st, plan));
        }
        settle(&state, &app, &worker, &rx);
        assert_eq!(state.borrow().views.library.poll.is_some(), every.is_some());
        assert_eq!(look_tick(&state, &app), [b.clone(), c.clone()]);
        assert!(builds().is_empty(), "still away");

        // The first drive mounted: back, the other still looked for.
        std::fs::create_dir_all(&b).unwrap();
        frames(&b, &["x.tif"]);
        look_tick(&state, &app);
        {
            let mut st = state.borrow_mut();
            assert_eq!(st.views.library.offline, HashSet::from([c.clone()]));
            let walks: Vec<_> = st.views.library.back_after_watch.iter().collect();
            assert!(matches!(walks[..], [(root, _)] if *root == b), "{walks:?}");
            let plan = builds().into_iter().next().expect("watched again");
            assert!(build_in_place(&mut st, plan));
            assert_eq!(watched(&st), [a.clone(), b.clone()]);
        }
        let mut landed = Vec::new();
        settle_noting(&state, &app, &worker, &rx, &mut landed);
        assert!(landed.contains(&b) && !landed.contains(&a), "{landed:?}");
        let count = |root: &Path| {
            let st = state.borrow();
            let index = st.views.index_reader.as_ref().unwrap();
            index.count_under_canonical(root).unwrap()
        };
        assert_eq!(count(&b), 1, "walked");
        assert_eq!(looking(&state), std::slice::from_ref(&c));

        // The last one back: nothing looked for any more.
        std::fs::create_dir_all(&c).unwrap();
        look_tick(&state, &app);
        assert!(state.borrow().views.library.back_look.is_none());
        let plan = builds().into_iter().next().expect("watched again");
        assert!(build_in_place(&mut state.borrow_mut(), plan));
        assert!(state.borrow().views.library.back_look.is_none());
        settle(&state, &app, &worker, &rx);
        leave_indexed(state, worker, &dir);
    }
}

/// A root that goes offline while the editor runs is looked for from the
/// read that finds it so, and not once it is back or out of the library.
#[test]
fn a_root_a_read_finds_offline_is_looked_for() {
    let (dir, writer, app, state, worker) = three_under_a_root("gone-mid-session");
    let a = dir.join("a");
    open_view(&state, &app, &worker, View::Roots(None));
    land_all(&state, &app, &worker);
    assert!(state.borrow().views.library.back_look.is_none());
    for taken_out in [false, true] {
        NOT_ANSWERING.with(|n| n.borrow_mut().push(a.clone()));
        open_view(&state, &app, &worker, View::Roots(None));
        land_all(&state, &app, &worker);
        assert_eq!(look_tick(&state, &app), std::slice::from_ref(&a));
        assert!(state.borrow().views.library.offline.contains(&a));
        NOT_ANSWERING.with(|n| n.borrow_mut().clear());
        if taken_out {
            remove(&state, &app, &worker, &a);
        } else {
            look_tick(&state, &app);
            assert!(state.borrow().views.library.offline.is_empty());
        }
        assert!(state.borrow().views.library.back_look.is_none());
    }
    land_all(&state, &app, &worker);
    state.borrow_mut().views.index_reader = None;
    drop(writer);
    drop(worker);
    crate::testing::remove_scratch(state, &dir);
}

/// The offline roots' clock moved on by `secs`.
fn later(secs: u64) {
    LATER.with(|l| *l.borrow_mut() += Duration::from_secs(secs));
}

/// A root offline is looked at at every tick for three minutes, then
/// every 30 s. One that comes back for a moment, over and over, stays on
/// the slow looks; one that stayed online a minute starts over.
#[test]
fn an_offline_root_is_looked_at_less_often_after_a_while() {
    let dir = scratch("backoff");
    let a = dir.join("a");
    std::fs::create_dir_all(&a).unwrap();
    let (app, state, _worker) = watched_window(&dir, std::slice::from_ref(&a));
    // Built with the root there or not, as a build after it went would.
    let build = |there: bool| {
        NOT_ANSWERING.with(|n| {
            n.borrow_mut().clear();
            if !there {
                n.borrow_mut().push(a.clone());
            }
        });
        watch(&mut state.borrow_mut(), &app);
        let plan = builds().pop().unwrap();
        assert!(build_in_place(&mut state.borrow_mut(), plan));
    };
    // The looks made in `ticks` ticks of 4 s.
    let looks = |ticks: usize| {
        let aways = state.borrow().views.library.aways.clone();
        let mut looks = 0;
        for _ in 0..ticks {
            later(4);
            let due = aways.lock().unwrap().due(std::slice::from_ref(&a), clock());
            looks += due.len();
        }
        looks
    };
    build(false);
    assert_eq!(looks(44), 44, "every tick, to 176 s");
    // Every eighth tick, 32 s, the first that is 30 s on.
    assert_eq!(looks(80), 10, "then the slow looks");
    for _ in 0..5 {
        // Back at the tick that is due, and gone again soon after.
        NOT_ANSWERING.with(|n| n.borrow_mut().clear());
        later(32);
        look_tick(&state, &app);
        assert!(looking(&state).is_empty(), "back");
        later(20);
        build(false);
        assert_eq!(looks(16), 2, "still slow");
    }
    // Online for a minute, then gone: the quick looks again.
    build(true);
    assert!(looking(&state).is_empty());
    later(60);
    build(false);
    assert_eq!(looks(44), 44);
    NOT_ANSWERING.with(|n| n.borrow_mut().clear());
    LATER.with(|l| *l.borrow_mut() = Duration::ZERO);
    leave(&state, &dir);
}

/// A watcher's build that is the first to see a root back, its drive
/// mounted since the look's last tick, brings it back whole: its tiles
/// undimmed, and one walk of it, with no other build asked for.
#[test]
fn a_build_that_sees_a_root_back_first_brings_it_back_whole() {
    let dir = scratch("build-sees-back");
    let (a, b) = (dir.join("a"), dir.join("b"));
    for root in [&a, &b] {
        std::fs::create_dir_all(root).unwrap();
        on(root, None);
    }
    frames(&b, &["x.tif"]);
    let (app, state, worker, rx) = indexed_window(&dir);
    let build = || {
        let plan = builds().pop().expect("a build");
        assert!(build_in_place(&mut state.borrow_mut(), plan));
        settle(&state, &app, &worker, &rx);
    };
    state.borrow_mut().views.library.roots = Roots::from_list(vec![a.clone(), b.clone()]);
    start(&mut state.borrow_mut(), &app);
    build();
    // The drive goes, its watches with it (a rename would keep them, and
    // see the frames written below), found so by the view's read, which
    // dims its frame.
    state.borrow_mut().views.library.watcher = None;
    let aside = dir.join("aside");
    greycard_core::testing::rename_retry(&b, &aside);
    {
        let mut st = state.borrow_mut();
        st.views.index_path = Some(dir.join("data").join("library.sqlite"));
    }
    open_view(&state, &app, &worker, View::Roots(None));
    land_all(&state, &app, &worker);
    let dimmed = || {
        use slint::Model;
        let tiles = app.get_thumbs();
        tiles.iter().map(|t| t.offline).collect::<Vec<_>>()
    };
    assert_eq!(dimmed(), [true]);
    assert_eq!(looking(&state), std::slice::from_ref(&b));
    // Mounted, and a build asked for something else sees it first.
    greycard_core::testing::rename_retry(&aside, &b);
    frames(&b, &["x.tif", "y.tif"]);
    watch(&mut state.borrow_mut(), &app);
    let plan = builds().pop().unwrap();
    assert!(build_in_place(&mut state.borrow_mut(), plan));
    assert_eq!(dimmed(), [false]);
    assert!(state.borrow().views.library.offline.is_empty());
    assert!(looking(&state).is_empty(), "nothing left to look for");
    assert!(builds().is_empty(), "this build watches it");
    // The look's tick, had it been out meanwhile, brings nothing more.
    answered(&mut state.borrow_mut(), &app, std::slice::from_ref(&b));
    assert!(builds().is_empty());
    let mut landed = Vec::new();
    settle_noting(&state, &app, &worker, &rx, &mut landed);
    assert_eq!(landed, std::slice::from_ref(&b), "walked once");
    assert_eq!(state.borrow().files.len(), 2);
    leave_indexed(state, worker, &dir);
}

/// The look's own thread, by the real look: nothing for a root that is
/// not there, and the root handed over once it is.
#[test]
fn the_looks_thread_hands_over_a_root_once_it_is_there() {
    let dir = scratch("look-thread");
    let root = dir.join("drive");
    let away = vec![root.clone()];
    let aways = Arc::new(Mutex::new(Aways::default()));
    aways.lock().unwrap().set(&away, &away, Instant::now());
    let (tx, rx) = std::sync::mpsc::channel();
    let look = back_look(away.clone(), aways, Duration::from_millis(10), move |r| {
        let _ = tx.send(r);
    })
    .expect("a thread");
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    std::fs::create_dir_all(&root).unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), away);
    drop(look);
    crate::testing::remove_dir_retry(&dir);
}

/// Lets the look `hangs` holds go.
static BACK_LET_GO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn hangs(_: &Path) -> bool {
    while !BACK_LET_GO.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

/// A root whose look has not answered is not looked at a second time,
/// however many ticks go by; when it answers, it is handed over.
#[test]
fn a_look_still_out_is_not_started_again() {
    let checks = std::sync::Arc::new(Checks::new(hangs));
    let (ticked, ticks) = std::sync::mpsc::channel();
    let (tx, rx) = std::sync::mpsc::channel();
    let held = checks.clone();
    let hung = PathBuf::from("/hung/back");
    let look = Poll::start_with(
        "greycard roots back",
        vec![hung.clone()],
        Duration::from_millis(5),
        move |r| {
            let away = held.offline(r, Duration::from_millis(20));
            let _ = ticked.send(());
            away
        },
        move |back| {
            let _ = tx.send(back);
        },
    )
    .expect("a thread");
    for _ in 0..6 {
        ticks.recv_timeout(Duration::from_secs(10)).expect("a tick");
    }
    let started = checks.started.load(Ordering::Relaxed);
    let early = rx.try_recv();
    BACK_LET_GO.store(true, Ordering::SeqCst);
    assert_eq!(started, 1, "one look out");
    assert!(early.is_err());
    let back = rx.recv_timeout(Duration::from_secs(10)).expect("back");
    assert_eq!(back, [hung]);
    drop(look);
}

/// The timer on its own thread: it asks, and it stops when dropped.
#[test]
fn the_timer_asks_and_stops_when_dropped() {
    let dir = scratch("poll");
    let (tx, rx) = std::sync::mpsc::channel();
    let poll = Poll::start(
        vec![dir.to_path_buf()],
        Duration::from_millis(20),
        move |c| {
            let _ = tx.send(c);
        },
    )
    .expect("a thread");
    let first = rx.recv_timeout(Duration::from_secs(10)).expect("a pass");
    assert_eq!(first, vec![dir.to_path_buf()]);
    drop(poll);
    // The thread goes, and its end of the channel with it.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            _ => assert!(Instant::now() < deadline, "the timer still runs"),
        }
    }
    crate::testing::remove_dir_retry(&dir);
}

/// A watcher asked for again for a root back after its disk went keeps
/// the network roots' timer running, rather than starting it over, even
/// as the roots it passes over change with a disk come back (`c`, away at
/// the first build, on the timer until then); a watcher asked for as the
/// roots change starts it over.
#[test]
fn a_root_back_keeps_the_network_roots_timer() {
    if WATCH_REMOTE {
        return;
    }
    let dir = scratch("back-keeps-poll");
    let (a, b, c) = (dir.join("a"), dir.join("b"), dir.join("c"));
    for d in [&a, &b, &c] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (app, state, _worker) = watched_window(&dir, &[a.clone(), b.clone(), c.clone()]);
    NOT_ANSWERING.with(|n| n.borrow_mut().push(c.clone()));
    on(&b, Some("nfs4"));
    state.borrow_mut().views.library.poll_every = Some(Duration::from_secs(600));
    watch(&mut state.borrow_mut(), &app);
    let plan = builds().into_iter().next().unwrap();
    assert!(build_in_place(&mut state.borrow_mut(), plan));
    let started = |state: &Rc<Shared>| {
        state
            .borrow()
            .views
            .library
            .poll
            .as_ref()
            .map(|p| p.started)
            .expect("the share is polled")
    };
    let first = started(&state);
    let polled = |state: &Rc<Shared>| {
        state
            .borrow()
            .views
            .library
            .poll
            .as_ref()
            .map(|p| p.roots())
    };
    assert_eq!(polled(&state), Some(vec![b.clone(), c.clone()]));
    NOT_ANSWERING.with(|n| n.borrow_mut().clear());
    crate::roots::watch_again(&mut state.borrow_mut(), &app);
    let plan = builds().into_iter().next().unwrap();
    assert!(build_in_place(&mut state.borrow_mut(), plan));
    assert_eq!(started(&state), first, "kept");
    assert_eq!(
        polled(&state),
        Some(vec![b.clone()]),
        "the disk back off it"
    );
    watch(&mut state.borrow_mut(), &app);
    let plan = builds().into_iter().next().unwrap();
    assert!(build_in_place(&mut state.borrow_mut(), plan));
    assert_ne!(started(&state), first, "started over");
    leave(&state, &dir);
}

/// The indexer's words handed to the window as the event loop would
/// (its first, `Opened`, only taken: the tests' window reads the index
/// in place), until it has nothing in hand or owed.
pub(super) fn settle(
    state: &Rc<Shared>,
    app: &App,
    worker: &Rc<Worker>,
    rx: &std::sync::mpsc::Receiver<crate::library::Told>,
) {
    settle_noting(state, app, worker, rx, &mut Vec::new());
}

/// [`settle`], with the paths of the passes in the background noted in
/// the order their reports landed.
fn settle_noting(
    state: &Rc<Shared>,
    app: &App,
    worker: &Rc<Worker>,
    rx: &std::sync::mpsc::Receiver<crate::library::Told>,
    landed: &mut Vec<PathBuf>,
) {
    let until = Instant::now() + Duration::from_secs(20);
    let mut hand = |told: crate::library::Told| {
        if let crate::library::Told::Background { path, .. } = &told {
            landed.push(path.clone());
        }
        if !matches!(told, crate::library::Told::Opened(_)) {
            crate::library::told(app, told);
        }
    };
    loop {
        while let Ok(told) = rx.try_recv() {
            hand(told);
        }
        land_sent(state, app, worker);
        let busy = state
            .borrow()
            .views
            .index
            .as_ref()
            .is_some_and(|i| i.busy(&HashSet::new(), &[]));
        if !busy {
            // A word said as it went idle.
            if let Ok(told) = rx.recv_timeout(Duration::from_millis(100)) {
                hand(told);
                continue;
            }
            return;
        }
        assert!(Instant::now() < until, "the indexer settles");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A window over no folder with an indexer of its own on a library in
/// `dir`, its words on the channel and handed over by [`settle`], the
/// index read in place.
pub(super) fn indexed_window(dir: &Path) -> IndexedWindow {
    indexed_window_with(dir, crate::library::Guard::default())
}

pub(super) type IndexedWindow = (
    App,
    Rc<Shared>,
    Rc<Worker>,
    std::sync::mpsc::Receiver<crate::library::Told>,
);

/// [`indexed_window`] with the indexer's passes under `guard`.
fn indexed_window_with(dir: &Path, guard: crate::library::Guard) -> IndexedWindow {
    let db = dir.join("data").join("library.sqlite");
    let (tx, rx) = std::sync::mpsc::channel();
    let indexer = crate::library::Indexer::start_with(
        db.clone(),
        move |told| {
            let _ = tx.send(told);
        },
        guard,
    )
    .expect("the indexer starts");
    let app = window(0);
    let (state, worker) = state_for(&app, Vec::new());
    crate::STATE.with(|s| *s.borrow_mut() = Some(state.clone()));
    state.borrow_mut().views.index = Some(indexer);
    settle(&state, &app, &worker, &rx);
    {
        let mut st = state.borrow_mut();
        st.views.index_reader = Some(greycard_library::Library::open_read_only(&db).unwrap());
        st.views.sort = crate::sort::Kept::by_name();
    }
    (app, state, worker, rx)
}

/// [`indexed_window`]'s window let go, its scratch folder with it.
pub(super) fn leave_indexed(state: Rc<Shared>, worker: Rc<Worker>, dir: &Path) {
    {
        let mut st = state.borrow_mut();
        st.views.library.watcher = None;
        st.views.library.poll = None;
        if let Some(indexer) = st.views.index.take() {
            indexer.stop(Duration::from_secs(20));
        }
    }
    crate::STATE.with(|s| *s.borrow_mut() = None);
    drop(worker);
    crate::testing::remove_scratch(state, dir);
}

fn tree_names(app: &App) -> Vec<String> {
    use slint::Model;
    app.get_folder_tree()
        .iter()
        .map(|r| r.name.to_string())
        .collect()
}

/// Issue 398's gap: a root added while files still arrive under it (an
/// import running into it). Its watcher is built off the window's
/// thread, and a folder written after the root's walk had passed and
/// before the watcher was up was seen by neither, until the next launch.
/// The root is walked again once the watcher is up, so whatever landed
/// before then is walked, and whatever lands after is the watcher's.
#[test]
fn a_folder_written_before_an_added_roots_watcher_is_up_is_indexed() {
    let dir = scratch("added-then-written");
    let root = dir.join("photos");
    std::fs::create_dir_all(&root).unwrap();
    frames(&root, &["a.tif"]);
    on(&root, None);
    let (app, state, worker, rx) = indexed_window(&dir);
    add(&state, &app, &worker, &root);
    land_sent(&state, &app, &worker);
    // Whatever the indexer was asked meanwhile is done: the watcher's
    // build is still out.
    settle(&state, &app, &worker, &rx);
    let later = root.join("later");
    std::fs::create_dir_all(&later).unwrap();
    frames(&later, &["b.tif", "c.tif"]);
    let plan = builds().pop().expect("a watcher asked for");
    assert!(build_in_place(&mut state.borrow_mut(), plan));
    assert_eq!(watched(&state.borrow()), std::slice::from_ref(&root));
    settle(&state, &app, &worker, &rx);
    assert_eq!(state.borrow().views.library.counts, [3]);
    open_view(&state, &app, &worker, View::Roots(Some(root.clone())));
    land_sent(&state, &app, &worker);
    assert_eq!(tree_names(&app), ["photos", "later"]);
    leave_indexed(state, worker, &dir);
}

/// An import into folders under a root with no watcher over it (a share,
/// passed over by its timer minutes later, or a root whose watch could
/// not start): every folder it wrote to is passed over when it ends,
/// whether the user stayed, and the main one is opened, or went to
/// another folder while it ran, and none is.
#[test]
fn an_import_under_a_root_with_no_watcher_has_its_frames_indexed() {
    let dir = scratch("import-unwatched");
    let root = dir.join("photos");
    std::fs::create_dir_all(&root).unwrap();
    let (app, state, worker, rx) = indexed_window(&dir);
    state.borrow_mut().views.library.roots.add(&root).unwrap();
    let opts = crate::import::Options {
        source: dir.join("card"),
        destination: root.clone(),
        subfolder: "{folder}".into(),
        name: "{name}".into(),
        preset: None,
        backup: None,
        library: None,
        verify: false,
        placement: None,
        profiles: Vec::new(),
    };
    let import = |folders: &[(&str, &[&str])], stayed: bool| {
        let mut report = crate::import::Report::default();
        for (folder, names) in folders {
            let at = root.join(folder);
            std::fs::create_dir_all(&at).unwrap();
            frames(&at, names);
            report.frames += names.len();
            report.folders.push((at, names.len()));
        }
        let landed: Vec<PathBuf> = report.folders.iter().map(|(f, _)| f.clone()).collect();
        // Where the browser was when it began: here, or not.
        state.borrow_mut().import.folder_at_start = (!stayed).then(|| dir.join("elsewhere"));
        crate::panel::import::finished(&state, &app, &opts, report, &landed);
        land_sent(&state, &app, &worker);
        settle(&state, &app, &worker, &rx);
    };
    let under = |folder: &str| {
        let st = state.borrow();
        let reader = st.views.index_reader.as_ref().unwrap();
        reader.count_under(&root.join(folder)).unwrap()
    };
    import(&[("day", &["a.tif", "b.tif"]), ("more", &["c.tif"])], false);
    assert_eq!((under("day"), under("more")), (2, 1), "went elsewhere");
    import(&[("next", &["d.tif", "e.tif"]), ("last", &["f.tif"])], true);
    assert_eq!(
        state.borrow().files.first().and_then(|f| f.parent()),
        Some(root.join("next").as_path()),
        "the main folder opened"
    );
    assert_eq!((under("next"), under("last")), (2, 1), "stayed");
    leave_indexed(state, worker, &dir);
}

/// A folder added that a root covers already (the root itself, or a
/// folder under it) has its subtree walked now, as the launch pass walks
/// a root: a frame written there unseen is indexed, one gone is marked
/// missing. The roots stay as they were, and the status line says it is
/// in the library. Under a root offline, nothing is walked.
#[test]
fn a_folder_added_under_a_root_is_walked_again() {
    let dir = scratch("added-again");
    let root = dir.join("photos");
    let day = root.join("day");
    std::fs::create_dir_all(&day).unwrap();
    frames(&day, &["a.tif", "b.tif"]);
    on(&root, None);
    let (app, state, worker, rx) = indexed_window(&dir);
    add(&state, &app, &worker, &root);
    land_sent(&state, &app, &worker);
    settle(&state, &app, &worker, &rx);
    // No watcher over it: what changes now is seen by no one.
    builds();
    assert_eq!(state.borrow().views.library.counts, [2]);
    write_frame(&day.join("c.tif"), &R5, 31);
    write_frame(&day.join("d.tif"), &R6, 32);
    std::fs::remove_file(day.join("a.tif")).unwrap();
    // Offline, nothing.
    state
        .borrow_mut()
        .views
        .library
        .offline
        .insert(root.clone());
    add(&state, &app, &worker, &day);
    land_sent(&state, &app, &worker);
    settle(&state, &app, &worker, &rx);
    recount(&mut state.borrow_mut());
    assert_eq!(state.borrow().views.library.counts, [2], "offline");
    state.borrow_mut().views.library.offline.clear();
    add(&state, &app, &worker, &day);
    assert!(
        app.get_status().starts_with("already in the library"),
        "{}",
        app.get_status()
    );
    land_sent(&state, &app, &worker);
    settle(&state, &app, &worker, &rx);
    recount(&mut state.borrow_mut());
    assert_eq!(state.borrow().views.library.counts, [3]);
    assert_eq!(
        state.borrow().views.library.roots.list(),
        std::slice::from_ref(&root)
    );
    assert!(builds().is_empty(), "the roots did not change");
    leave_indexed(state, worker, &dir);
}

/// A root taken out and added back is walked at once, whole: a frame
/// written while it was out is indexed.
#[test]
fn a_root_taken_out_and_added_back_is_walked_at_once() {
    let dir = scratch("out-and-back");
    let root = dir.join("photos");
    std::fs::create_dir_all(root.join("day")).unwrap();
    frames(&root.join("day"), &["a.tif"]);
    on(&root, None);
    let (app, state, worker, rx) = indexed_window(&dir);
    add(&state, &app, &worker, &root);
    land_sent(&state, &app, &worker);
    settle(&state, &app, &worker, &rx);
    builds();
    remove(&state, &app, &worker, &root);
    land_sent(&state, &app, &worker);
    settle(&state, &app, &worker, &rx);
    builds();
    write_frame(&root.join("day").join("b.tif"), &R6, 33);
    add(&state, &app, &worker, &root);
    land_sent(&state, &app, &worker);
    settle(&state, &app, &worker, &rx);
    assert_eq!(state.borrow().views.library.counts, [2]);
    leave_indexed(state, worker, &dir);
}

/// An added root is walked whether or not its watcher's build ever
/// lands: the build watches every root again, and one whose watch hangs
/// would hold a walk that waited on it for the session.
#[test]
fn an_added_root_is_walked_when_its_watcher_never_lands() {
    let dir = scratch("added-unbuilt");
    let root = dir.join("photos");
    std::fs::create_dir_all(root.join("day")).unwrap();
    frames(&root, &["a.tif"]);
    frames(&root.join("day"), &["b.tif", "c.tif"]);
    let (app, state, worker, rx) = indexed_window(&dir);
    add(&state, &app, &worker, &root);
    land_sent(&state, &app, &worker);
    settle(&state, &app, &worker, &rx);
    assert_eq!(builds().len(), 1, "the build still out");
    assert_eq!(state.borrow().views.library.counts, [3]);
    leave_indexed(state, worker, &dir);
}

/// A root added, and then no thread to be had for the next watcher's
/// build (a remove's): the added root is walked again at once, not left
/// waiting on a build that will never land.
#[test]
fn an_added_roots_second_walk_is_not_lost_with_a_build_never_sent() {
    let dir = scratch("added-no-thread");
    let (root, other) = (dir.join("photos"), dir.join("other"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    frames(&root, &["a.tif"]);
    let (app, state, worker, rx) = indexed_window(&dir);
    state.borrow_mut().views.library.roots.add(&other).unwrap();
    add(&state, &app, &worker, &root);
    land_sent(&state, &app, &worker);
    settle(&state, &app, &worker, &rx);
    builds();
    let later = root.join("later");
    std::fs::create_dir_all(&later).unwrap();
    frames(&later, &["b.tif"]);
    NO_BUILD_THREAD.with(|n| *n.borrow_mut() = true);
    remove(&state, &app, &worker, &other);
    NO_BUILD_THREAD.with(|n| *n.borrow_mut() = false);
    assert!(builds().is_empty());
    assert!(state.borrow().views.library.walk_after_watch.is_empty());
    settle(&state, &app, &worker, &rx);
    assert_eq!(state.borrow().views.library.counts, [2]);
    leave_indexed(state, worker, &dir);
}

/// The folder an import opens, left while the window's pass over it is
/// still reading: that pass is dropped with the folder, and the import's
/// own pass over every folder it wrote to has the frames indexed.
#[test]
fn an_imports_folder_left_mid_pass_has_its_frames_indexed() {
    use std::sync::atomic::AtomicBool;
    let dir = scratch("import-left");
    let root = dir.join("photos");
    let next = root.join("next");
    std::fs::create_dir_all(&next).unwrap();
    // More than the library's batch of 50, so the window's pass stops
    // with some unread.
    let names: Vec<String> = (0..52).map(|i| format!("f{i:03}.tif")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    frames(&next, &names);
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    frames(&elsewhere, &["x.tif"]);
    // The window's pass held at its first file in `next` until the user
    // has left the folder.
    let (reached, at) = std::sync::mpsc::channel::<()>();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let (reached, released) = (Mutex::new(reached), Mutex::new(released));
    let held = AtomicBool::new(false);
    let in_next = next.clone();
    let guard = crate::library::Guard {
        each_file: Some(Arc::new(move |file: &Path| {
            if file.starts_with(&in_next) && !held.swap(true, Ordering::SeqCst) {
                let _ = reached.lock().unwrap().send(());
                let _ = released
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(20));
            }
        })),
        ..crate::library::Guard::default()
    };
    let (app, state, worker, rx) = indexed_window_with(&dir, guard);
    state.borrow_mut().views.library.roots.add(&root).unwrap();
    let opts = crate::import::Options {
        source: dir.join("card"),
        destination: root.clone(),
        subfolder: "{folder}".into(),
        name: "{name}".into(),
        preset: None,
        backup: None,
        library: None,
        verify: false,
        placement: None,
        profiles: Vec::new(),
    };
    let report = crate::import::Report {
        frames: names.len(),
        folders: vec![(next.clone(), names.len())],
        ..Default::default()
    };
    state.borrow_mut().import.folder_at_start = None;
    crate::panel::import::finished(&state, &app, &opts, report, std::slice::from_ref(&next));
    land_sent(&state, &app, &worker);
    at.recv_timeout(Duration::from_secs(20))
        .expect("the window's pass under way");
    crate::panel::browser::open_folder(&state, &app, &worker, &elsewhere);
    land_sent(&state, &app, &worker);
    release.send(()).unwrap();
    settle(&state, &app, &worker, &rx);
    let count = {
        let st = state.borrow();
        let reader = st.views.index_reader.as_ref().unwrap();
        reader.count_under(&next).unwrap()
    };
    assert_eq!(count, names.len());
    leave_indexed(state, worker, &dir);
}

/// Three roots launched, each of two folders of more than a batch (so a
/// walk under way has a batch's end to give way at), the first's walk
/// held at its first file until `release`; every file that walk looks
/// at noted in `seen`.
struct HeldLaunch {
    pictures: PathBuf,
    launched: Vec<PathBuf>,
    app: App,
    state: Rc<Shared>,
    worker: Rc<Worker>,
    rx: std::sync::mpsc::Receiver<crate::library::Told>,
    release: std::sync::mpsc::Sender<()>,
    seen: Arc<Mutex<Vec<PathBuf>>>,
    dir: crate::testing::Scratch,
}

fn held_launch(what: &str) -> HeldLaunch {
    use std::sync::atomic::AtomicBool;
    let dir = scratch(what);
    let pictures = dir.join("Pictures");
    let launched: Vec<PathBuf> = (0..3).map(|i| pictures.join(format!("r{i}"))).collect();
    for (i, root) in launched.iter().enumerate() {
        for (j, folder) in [root.clone(), root.join("a")].iter().enumerate() {
            std::fs::create_dir_all(folder).unwrap();
            for k in 0..60u16 {
                let seed = 1000 + 200 * i as u16 + 100 * j as u16 + k;
                write_frame(&folder.join(format!("f{k:03}.tif")), &R6, seed);
            }
        }
        on(root, None);
    }
    let (reached, at) = std::sync::mpsc::channel::<()>();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let (reached, released) = (Mutex::new(reached), Mutex::new(released));
    let held = AtomicBool::new(false);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (first, noted) = (launched[0].clone(), seen.clone());
    let guard = crate::library::Guard {
        each_file: Some(Arc::new(move |file: &Path| {
            if !file.starts_with(&first) {
                return;
            }
            noted.lock().unwrap().push(file.to_path_buf());
            if !held.swap(true, Ordering::SeqCst) {
                let _ = reached.lock().unwrap().send(());
                let _ = released
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(20));
            }
        })),
        ..crate::library::Guard::default()
    };
    let (app, state, worker, rx) = indexed_window_with(&dir, guard);
    for root in &launched {
        state.borrow_mut().views.library.roots.add(root).unwrap();
    }
    if let Some(indexer) = &state.borrow().views.index {
        indexer.launch(launched.clone(), Vec::new());
    }
    at.recv_timeout(Duration::from_secs(20))
        .expect("the first launch walk under way");
    HeldLaunch {
        dir,
        pictures,
        launched,
        app,
        state,
        worker,
        rx,
        release,
        seen,
    }
}

/// A folder of one frame with three folders of one frame each under it,
/// on a local disk, as the reporter's: the folders under it to look for.
fn folder_with_folders(at: &Path, seed: u16) -> Vec<PathBuf> {
    std::fs::create_dir_all(at).unwrap();
    write_frame(&at.join("a.tif"), &R5, seed);
    let subs: Vec<PathBuf> = ["2019", "birds", "garden"]
        .iter()
        .map(|s| at.join(s))
        .collect();
    for (i, sub) in subs.iter().enumerate() {
        std::fs::create_dir_all(sub).unwrap();
        write_frame(&sub.join("b.tif"), &R5, seed + 1 + i as u16);
    }
    on(at, None);
    subs
}

impl HeldLaunch {
    /// `folder` added from the pane; with `watched`, its watcher up a
    /// moment later, as a local disk's is, which walks it again; else
    /// that build still out.
    fn add(&self, folder: &Path, watched: bool) {
        add(&self.state, &self.app, &self.worker, folder);
        land_sent(&self.state, &self.app, &self.worker);
        for plan in builds() {
            if watched {
                build_in_place(&mut self.state.borrow_mut(), plan);
            }
        }
    }

    /// The held walk let go, and the passes' reports in the order they
    /// landed once the indexer is idle.
    fn release(&self) -> Vec<PathBuf> {
        self.release.send(()).unwrap();
        let mut landed = Vec::new();
        settle_noting(&self.state, &self.app, &self.worker, &self.rx, &mut landed);
        landed
    }

    fn count_under(&self, folder: &Path) -> usize {
        let st = self.state.borrow();
        let reader = st.views.index_reader.as_ref().unwrap();
        reader.count_under(folder).unwrap()
    }

    fn leave(self) {
        builds();
        leave_indexed(self.state, self.worker, &self.dir);
    }
}

/// Whether each of `added` landed before every launch walk.
fn added_first(landed: &[PathBuf], added: &[&Path], launched: &[PathBuf]) -> bool {
    let first_of = |p: &Path| landed.iter().position(|l| l == p);
    added.iter().all(|a| {
        first_of(a).is_some_and(|a| launched.iter().all(|r| first_of(r).is_some_and(|r| a < r)))
    })
}

/// Issue 398 as reported: a folder added while the launch's walks are
/// still going, on a library whose walks take minutes on their disk. Its
/// walk, folders under it and all, goes before the launch walks still
/// waiting, and the walk under way gives way to it; behind them, the
/// folders under it were missing from the tree for minutes. Whether or
/// not its watcher is up by then, which walks it again.
#[test]
fn a_root_added_while_the_launch_walks_is_walked_first() {
    for watched in [false, true] {
        let held = held_launch("added-during-launch");
        let added = held.pictures.join("yard");
        let subs = folder_with_folders(&added, 90);
        held.add(&added, watched);
        let landed = held.release();
        let under: Vec<usize> = subs.iter().map(|s| held.count_under(s)).collect();
        let first = added_first(&landed, &[&added], &held.launched);
        held.leave();
        assert_eq!(under, [1, 1, 1], "watched {watched}");
        assert!(first, "watched {watched}: {landed:?}");
    }
}

/// Two folders added a moment apart while a launch walk is under way:
/// each counted until the indexer takes it up, so the walk under way
/// gives way to both, and both are walked before the launch's.
#[test]
fn two_roots_added_together_are_both_walked_first() {
    let held = held_launch("two-added");
    let (yard, pond) = (held.pictures.join("yard"), held.pictures.join("pond"));
    folder_with_folders(&yard, 90);
    folder_with_folders(&pond, 95);
    held.add(&yard, false);
    held.add(&pond, false);
    let waiting = held
        .state
        .borrow()
        .views
        .index
        .as_ref()
        .unwrap()
        .adds_waiting();
    let landed = held.release();
    let after = held
        .state
        .borrow()
        .views
        .index
        .as_ref()
        .unwrap()
        .adds_waiting();
    let first = added_first(&landed, &[&yard, &pond], &held.launched);
    let under = (held.count_under(&yard), held.count_under(&pond));
    held.leave();
    assert_eq!((waiting, after), (2, 0));
    assert!(first, "{landed:?}");
    assert_eq!(under, (4, 4));
}

/// A launch walk stopped partway for a root added, its own root then
/// taken out: dropped with its kept walk, not walked again from its root
/// and dropped only after.
#[test]
fn a_launch_walk_stopped_for_an_add_goes_with_its_root() {
    let held = held_launch("stopped-then-removed");
    let added = held.pictures.join("yard");
    folder_with_folders(&added, 90);
    held.add(&added, false);
    remove(&held.state, &held.app, &held.worker, &held.launched[0]);
    let landed = held.release();
    let seen = held.seen.lock().unwrap().clone();
    let gone = held.launched[0].clone();
    held.leave();
    let mut once = seen.clone();
    once.sort();
    once.dedup();
    assert_eq!(
        once.len(),
        seen.len(),
        "a file of the root taken out looked at twice"
    );
    assert!(seen.len() < 120, "the stopped walk went on: {}", seen.len());
    assert!(!landed.contains(&gone), "{landed:?}");
}
