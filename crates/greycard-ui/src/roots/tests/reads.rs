//! Tests of the reads: folders locked or reached through links, views
//! read from the rows, and folder opens.

use greycard_edit::meta::Meta;
use slint::Model;

use super::*;

/// The review's round trip: a folder under a root locked, and the
/// watcher's pass over that folder fails outright (an error, and a
/// report that says nothing); then unlocked, and the pass over it
/// finds nothing changed. Each has the list read, with no other
/// report needed: the frames leave, and come back.
#[cfg(unix)]
#[test]
fn a_folder_locked_and_unlocked_leaves_and_comes_back_by_its_own_passes() {
    use std::os::unix::fs::PermissionsExt;
    let mut s = Shoot::new("rv-chmod");
    std::fs::set_permissions(&s.d, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read_dir(&s.d).is_ok() {
        std::fs::set_permissions(&s.d, std::fs::Permissions::from_mode(0o755)).unwrap();
        s.done();
        return;
    }
    let passed = s.writer.index_folder(&s.d, &mut |_| {});
    assert!(passed.is_err(), "the pass over the locked folder fails");
    folders_passed(&mut s.state.borrow_mut(), &s.d);
    let nothing = greycard_library::Report::default();
    assert!(background_done(
        &s.state, &s.app, &s.d, &nothing, false, true
    ));
    land_all(&s.state, &s.app, &s.worker);
    assert_eq!(s.in_d(), 0, "its frames leave");

    std::fs::set_permissions(&s.d, std::fs::Permissions::from_mode(0o755)).unwrap();
    let report = s.writer.index_folder(&s.d, &mut |_| {}).unwrap();
    assert_eq!(report.added + report.changed + report.missing, 0);
    folders_passed(&mut s.state.borrow_mut(), &s.d);
    assert!(background_done(
        &s.state, &s.app, &s.d, &report, false, false
    ));
    land_all(&s.state, &s.app, &s.worker);
    assert_eq!(s.in_d(), 2, "and come back");
    s.done();
}

/// A folder's view through a link, the link pointed elsewhere
/// meanwhile: the next read makes the folder canonical again, so
/// the rows, the passes and "Add this folder" go by where it points
/// now.
#[cfg(unix)]
#[test]
fn a_folder_through_a_link_retargeted_is_followed_by_the_next_read() {
    let dir = scratch("link");
    let (a, b, link) = (dir.join("a"), dir.join("b"), dir.join("link"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    frames(&a, &["x.tif"]);
    frames(&b, &["x.tif", "y.tif"]);
    std::os::unix::fs::symlink(&a, &link).unwrap();
    let app = window(0);
    let (state, worker) = state_for(&app, vec![link.join("x.tif")]);
    assert!(refresh_view(&state, &app, &worker));
    land_all(&state, &app, &worker);
    assert_eq!(state.borrow().views.library.canonical.get(&link), Some(&a));
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&b, &link).unwrap();
    assert!(refresh_view(&state, &app, &worker));
    land_all(&state, &app, &worker);
    let st = state.borrow();
    assert_eq!(st.views.library.canonical.get(&link), Some(&b));
    assert_eq!(st.files.len(), 2);
    drop(st);
    drop(state);
    crate::testing::remove_dir_retry(&dir);
}

/// A read of the list out while the lens switch for new edits was
/// turned off lands with its new frame started at the switch as it was;
/// the merge starts it as the switch says now (issue 327), untouched.
#[test]
fn a_list_read_out_across_the_lens_switch_lands_as_it_says_now() {
    let app = window(2);
    let files = crate::testing::folder(2);
    let (state, worker) = state_for(&app, files[..1].to_vec());
    let read: HashMap<PathBuf, Held> = [(
        files[1].clone(),
        Held {
            sidecar: greycard_edit_io::on_disk::fresh_sidecar(
                &files[1],
                greycard_edit_io::on_disk::Fresh { lens: true },
            ),
            from_row: rows::FromRow::read(),
            id: None,
            trouble: None,
            gone: false,
        },
    )]
    .into();
    state.borrow_mut().window.lens_on_new = false;
    merge(
        &mut state.borrow_mut(),
        &app,
        &worker,
        files.clone(),
        Brought {
            read,
            ..Brought::default()
        },
    );
    let st = state.borrow();
    assert_eq!(st.files, files);
    let line = &st.sidecars[1].line;
    assert!(!line.current().lens.enabled);
    assert!(!line.recorded());
}

/// A frame edited while a move holds it, its list left, comes back in a
/// list merged before the move lands: with the edit, which is not on
/// disk yet, and not as its file has it.
#[test]
fn a_frame_a_move_holds_comes_back_in_a_merge_with_its_edit() {
    let dir = scratch("move-held");
    let (from, to) = (dir.join("from"), dir.join("to"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::create_dir_all(&to).unwrap();
    frames(&from, &["x.tif"]);
    let files = vec![from.join("x.tif")];
    let app = window(0);
    let (state, worker) = state_for(&app, files.clone());
    {
        let mut st = state.borrow_mut();
        st.window.write_sidecars = true;
        crate::panel::move_frames::start_move(&mut st, &app, &worker, files.clone(), to);
        st.sidecars[0].meta.rating = 4;
        crate::sidecars::write_file(&mut st, 0);
    }
    merge_read(&state, &app, &worker, Vec::new(), None);
    assert!(state.borrow().files.is_empty());
    merge_read(&state, &app, &worker, files.clone(), None);
    let st = state.borrow();
    assert_eq!(st.files, files);
    assert_eq!(st.sidecars[0].meta.rating, 4);
    drop(st);
    drop(state);
    crate::testing::remove_dir_retry(&dir);
}

/// The merge asks the disk nothing: a list whose folders are all
/// gone merges as given, and a read landed after its folder went
/// merges what the read saw.
#[test]
fn a_merge_over_folders_all_gone_completes() {
    let app = window(0);
    let (state, worker) = state_for(&app, Vec::new());
    let nowhere = crate::testing::folder(4);
    let read: HashMap<PathBuf, Held> = nowhere
        .iter()
        .map(|p| {
            (
                p.clone(),
                Held {
                    sidecar: Sidecar::default(),
                    from_row: rows::FromRow::read(),
                    id: None,
                    trouble: None,
                    gone: false,
                },
            )
        })
        .collect();
    merge(
        &mut state.borrow_mut(),
        &app,
        &worker,
        nowhere.clone(),
        Brought {
            read,
            ..Brought::default()
        },
    );
    assert_eq!(state.borrow().files, nowhere);

    // A read of a folder, then the folder deleted before it lands.
    let dir = scratch("all-gone");
    let files = frames(&dir, &["a.tif", "b.tif"]);
    let (state, worker) = state_for(&app, files[..1].to_vec());
    assert!(refresh_view(&state, &app, &worker));
    let look = SENT.with(|s| s.borrow_mut().pop()).unwrap();
    let found = look.run();
    crate::testing::remove_dir_retry(&dir);
    land(&state, &app, &worker, found);
    assert_eq!(state.borrow().files, files);
    assert!(!state.borrow().views.library.merging);
}

/// A view of the roots is built from the index's rows: each frame's
/// meta, whether it has a develop and how its picture turns come
/// from its row, and no sidecar is read. Opening a frame reads its
/// own, and only its own.
#[test]
fn a_view_of_the_roots_reads_no_sidecar() {
    let (dir, files, writer, app, state, worker) = rated_under_a_root("rows-view");
    open_view(&state, &app, &worker, View::Roots(None));
    assert_eq!(land_all(&state, &app, &worker), 1);
    {
        let st = state.borrow();
        assert_eq!(st.files, files);
        assert_eq!(disk_reads_under(&dir), 0, "no sidecar read for the view");
        assert!(st.from_row.iter().all(|r| !r.read), "every frame stands in");
        assert_eq!(st.sidecars[0].meta.rating, 3);
        assert_eq!(st.sidecars[0].meta.flag, meta::Flag::Pick);
        assert_eq!(st.sidecars[1].meta.keywords, ["Harbor"]);
        assert_eq!(st.sidecars[2].meta, Meta::default());
        assert_eq!(
            crate::panel::browser::thumb_turns(&st, &app, 1),
            (1, false),
            "the edit's quarter turn, from the row"
        );
        assert_eq!(crate::panel::browser::thumb_turns(&st, &app, 0), (0, false));
        let thumbs = app.get_thumbs();
        let x = thumbs.row_data(0).unwrap();
        assert_eq!((x.rating, x.flag, x.offline), (3, 1, false));
        assert!(!st.views.library.loading);
    }
    // Opening y reads its sidecar, off the window's thread, and
    // nothing else's: y is current from the pick, its panel the
    // stand-in's, and opened when the read lands.
    {
        let mut st = state.borrow_mut();
        crate::panel::browser::open_row(&mut st, &app, &worker, 1, false);
        assert_eq!(st.current, Some(1));
        assert!(!st.from_row[1].read, "on its way");
        assert_eq!(st.views.pick_pending, Some(files[1].clone()));
        assert!(app.get_status().contains("reading"), "{}", app.get_status());
    }
    assert_eq!(crate::rows::land_pending(&state, &app, &worker), 1);
    {
        let st = state.borrow();
        assert_eq!(st.current, Some(1));
        assert!(st.views.pick_pending.is_none());
        assert!(st.from_row[1].read);
        assert!(!st.from_row[0].read && !st.from_row[2].read);
        assert_eq!(disk_reads_under(&dir), 1);
        assert_eq!(st.sidecars[1].current().geometry.turns, 1);
        assert_eq!(st.sidecars[1].history.len(), 1);
        assert_eq!(st.sidecars[1].meta.keywords, ["Harbor"]);
    }
    state.borrow_mut().views.index_reader = None;
    drop(state);
    drop(writer);
    crate::testing::remove_dir_retry(&dir);
}

/// The sidecar stays the truth: a sidecar changed on disk is read by
/// the next pass over its folder, and the pass's word has the list
/// read again, so every frame still standing in takes its row's new
/// meta, even when the list itself did not change. A frame already
/// loaded keeps what memory holds.
#[test]
fn a_frame_s_meta_follows_the_pass_while_its_sidecar_stands_in() {
    let (dir, files, mut writer, app, state, worker) = rated_under_a_root("rows-refresh");
    let a = dir.join("a");
    open_view(&state, &app, &worker, View::Roots(None));
    assert_eq!(land_all(&state, &app, &worker), 1);
    // z loaded and edited in memory, unsaved.
    {
        let mut st = state.borrow_mut();
        assert!(rows::load_frame(&mut st, &app, 2));
        st.sidecars[2].meta.rating = 1;
    }
    // Another tool rates x five, gives y a label, and z four.
    let mut s = Sidecar::load_as_file(&files[0]).unwrap().unwrap();
    s.meta.rating = 5;
    s.save(&files[0]).unwrap();
    let mut s = Sidecar::load_as_file(&files[1]).unwrap().unwrap();
    s.meta.label = meta::Label::Red;
    s.save(&files[1]).unwrap();
    let mut s = Sidecar::default();
    s.meta.rating = 4;
    s.save(&files[2]).unwrap();
    let report = writer.index_folder(&a, &mut |_| {}).unwrap();
    assert_eq!(report.meta_refreshed, 3, "{report:?}");
    assert!(background_done(&state, &app, &a, &report, false, false));
    assert_eq!(land_all(&state, &app, &worker), 1);
    {
        let st = state.borrow();
        assert_eq!(st.files, files, "the same list");
        assert_eq!(st.sidecars[0].meta.rating, 5, "x's row, refreshed");
        assert!(!st.from_row[0].read);
        assert_eq!(st.sidecars[1].meta.label, meta::Label::Red);
        assert_eq!(st.sidecars[2].meta.rating, 1, "z as edited in memory");
        let thumbs = app.get_thumbs();
        assert_eq!(thumbs.row_data(0).unwrap().rating, 5, "the badge followed");
        assert_eq!(thumbs.row_data(1).unwrap().label, meta::Label::Red.code());
        assert_eq!(disk_reads_under(&dir), 1, "only z's sidecar was read");
    }
    state.borrow_mut().views.index_reader = None;
    drop(state);
    drop(writer);
    crate::testing::remove_dir_retry(&dir);
}

/// A rating key on a frame standing in reads its whole sidecar first,
/// changes it, and writes it; the save's pass over the file then
/// brings the row up to what was written.
#[test]
fn a_key_on_a_view_frame_reads_its_sidecar_then_writes_it() {
    let (dir, files, mut writer, app, state, worker) = rated_under_a_root("rows-key");
    open_view(&state, &app, &worker, View::Roots(None));
    assert_eq!(land_all(&state, &app, &worker), 1);
    {
        let mut st = state.borrow_mut();
        let (settled, next) =
            crate::panel::browser::set_meta(&mut st, &app, &[1], meta::Change::Rating(4));
        assert_eq!(settled, meta::Change::Rating(4));
        assert_eq!(next, None);
        assert!(st.from_row[1].read, "read for the key");
        assert!(!st.from_row[0].read);
        assert_eq!(disk_reads_under(&dir), 1);
        assert_eq!(st.sidecars[1].meta.rating, 4);
        assert_eq!(st.sidecars[1].history.len(), 1, "the develop kept");
    }
    let on_disk = Sidecar::load_as_file(&files[1]).unwrap().unwrap();
    assert_eq!(on_disk.meta.rating, 4);
    assert_eq!(on_disk.meta.keywords, ["Harbor"]);
    assert_eq!(on_disk.history.len(), 1, "the develop written back whole");
    // As the save's index_file would: the row follows.
    writer.index_file(&files[1]).unwrap();
    let row = writer
        .rows_of_with(&files[1..2], &mut |d| d.to_path_buf())
        .unwrap()
        .remove(0)
        .unwrap();
    assert_eq!((row.meta.rating, row.edited), (4, true));
    state.borrow_mut().views.index_reader = None;
    drop(state);
    drop(writer);
    crate::testing::remove_dir_retry(&dir);
}

/// A folder's own open reads nothing on the window's thread: the
/// read is queued (here) and the list lands with it. A folder the
/// index does not know has every sidecar read off the window's
/// thread; one it knows stands in from its rows. An empty folder is
/// said, and the list left alone.
#[test]
fn a_folder_open_reads_off_the_window_s_thread_or_from_the_rows() {
    let dir = scratch("folder-open");
    let files = frames(&dir, &["a.tif", "b.tif", "c.tif"]);
    let mut s = Sidecar::default();
    s.meta.rating = 2;
    s.save(&files[0]).unwrap();
    let mut s = Sidecar::default();
    s.meta.rating = 4;
    s.save(&files[1]).unwrap();
    let app = window(0);
    let (state, worker) = state_for(&app, Vec::new());
    state.borrow_mut().window.write_sidecars = true;
    open_listing(
        &state,
        &app,
        &worker,
        Listing::Folder(dir.to_path_buf()),
        Select::Last(Some(files[1].clone())),
    );
    assert_eq!(sent(), 1);
    {
        let st = state.borrow();
        assert!(st.files.is_empty(), "nothing until the read lands");
        assert!(
            st.views.library.loading,
            "and the bar's timer runs meanwhile"
        );
        assert_eq!(disk_reads_under(&dir), 0);
    }
    assert_eq!(land_all(&state, &app, &worker), 1);
    {
        let st = state.borrow();
        assert_eq!(st.files, files);
        assert_eq!(st.views.view, View::Folder);
        assert!(!st.views.library.loading);
        assert!(
            st.from_row.iter().all(|r| r.read),
            "no index: every sidecar read"
        );
        assert_eq!(disk_reads_under(&dir), 3);
        let ratings: Vec<u8> = st.sidecars.iter().map(|s| s.meta.rating).collect();
        assert_eq!(ratings, [2, 4, 0]);
        // Opened from the rendering setup, which no test runs.
        assert_eq!(
            st.launch.select_at_start,
            Some(1),
            "the last file open, matched off the thread"
        );
    }
    // Indexed: the rows stand in, and nothing is read.
    let db = dir.join("index").join("library.sqlite");
    let mut writer = greycard_library::Library::open(&db).unwrap();
    writer.index_folder(&dir, &mut |_| {}).unwrap();
    let (state, worker) = state_for(&app, Vec::new());
    {
        let mut st = state.borrow_mut();
        st.window.write_sidecars = true;
        st.views.index_path = Some(db.clone());
    }
    open_listing(
        &state,
        &app,
        &worker,
        Listing::Files(files.clone()),
        Select::Row(2),
    );
    assert_eq!(land_all(&state, &app, &worker), 1);
    {
        let st = state.borrow();
        assert_eq!(st.files, files);
        assert!(st.from_row.iter().all(|r| !r.read), "the rows stand in");
        assert_eq!(disk_reads_under(&dir), 3, "nothing more read");
        let ratings: Vec<u8> = st.sidecars.iter().map(|s| s.meta.rating).collect();
        assert_eq!(ratings, [2, 4, 0]);
        assert_eq!(st.launch.select_at_start, Some(2));
    }
    // An empty folder: said, the list as it was.
    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    crate::panel::browser::open_folder(&state, &app, &worker, &empty);
    assert_eq!(land_all(&state, &app, &worker), 1);
    {
        let st = state.borrow();
        assert_eq!(st.files, files, "left alone");
        assert!(!st.views.library.loading);
        assert!(
            app.get_status().contains("no frames in"),
            "{}",
            app.get_status()
        );
    }
    drop(state);
    drop(writer);
    crate::testing::remove_dir_retry(&dir);
}

/// A folder on a share that does not answer: its open is looked at
/// with the roots' wait, off the window's thread, and said; the list,
/// the view and the bar are as they were, and no sidecar or listing
/// under it is read. An open sent after it overtakes it, and the
/// hung one's word does not land over the new list. Recently opened
/// says the same of it.
#[test]
fn a_folder_that_does_not_answer_is_said_and_overtaken() {
    let dir = scratch("hung-folder");
    let here = dir.join("here");
    let gone = dir.join("share").join("day");
    let next = dir.join("next");
    for d in [&here, &gone, &next] {
        std::fs::create_dir_all(d).unwrap();
    }
    let files = frames(&here, &["a.tif", "b.tif"]);
    let next_files = frames(&next, &["c.tif"]);
    frames(&gone, &["d.tif"]);
    let app = window(0);
    let (state, worker) = state_for(&app, Vec::new());
    state.borrow_mut().window.write_sidecars = true;
    crate::panel::browser::open_folder(&state, &app, &worker, &here);
    land_all(&state, &app, &worker);
    assert_eq!(state.borrow().files, files);
    tests::NOT_ANSWERING.with(|n| n.borrow_mut().push(dir.join("share")));
    crate::panel::browser::open_folder(&state, &app, &worker, &gone);
    assert!(
        state.borrow().views.library.loading,
        "the card is up meanwhile"
    );
    assert_eq!(land_all(&state, &app, &worker), 1);
    {
        let st = state.borrow();
        assert_eq!(st.files, files, "the list is as it was");
        assert_eq!(st.views.view, View::Folder);
        assert!(!st.views.library.loading);
        assert_eq!(disk_reads_under(&gone), 0);
        assert!(!st.views.library.canonical.contains_key(&gone));
    }
    assert!(
        app.get_status().contains("is offline"),
        "{}",
        app.get_status()
    );
    // Overtaken: the hung folder's open, then another before it
    // lands. The second's list is what stays, and nothing of the
    // first is said over it.
    crate::panel::browser::open_folder(&state, &app, &worker, &gone);
    crate::panel::browser::open_folder(&state, &app, &worker, &next);
    assert_eq!(land_all(&state, &app, &worker), 2);
    assert_eq!(state.borrow().files, next_files);
    assert!(
        !app.get_status().contains("is offline"),
        "{}",
        app.get_status()
    );
    // Recently opened: the same look, the same words.
    crate::panel::recent::choose_for_test(&state, &app, &worker, &gone);
    assert!(
        app.get_status().contains("is offline"),
        "{}",
        app.get_status()
    );
    assert_eq!(state.borrow().files, next_files);
    tests::NOT_ANSWERING.with(|n| n.borrow_mut().clear());
    drop(state);
    crate::testing::remove_dir_retry(&dir);
}

/// Issue 615: a folder under a root that answers, whose own listing does
/// not (a share answering its root while a folder hangs), holds no read
/// of the roots' view: the list lands with that folder's frames kept from
/// their rows, without its listing, and the other root's frames with
/// them. The folder is neither readable nor unreadable, so the next read
/// looks again, and the frame on screen in it is not taken for gone. A
/// folder that answers that it is not there loses its frames, as before.
#[test]
fn a_folder_that_does_not_answer_keeps_its_frames_and_holds_no_read() {
    let dir = scratch("quiet-folder");
    let (root, other) = (dir.join("root"), dir.join("other"));
    let (d, e, f) = (root.join("d"), root.join("e"), other.join("f"));
    for x in [&d, &e, &f] {
        std::fs::create_dir_all(x).unwrap();
    }
    let in_d = frames(&d, &["d1.tif", "d2.tif"]);
    let in_e = frames(&e, &["e1.tif"]);
    let in_f = frames(&f, &["f1.tif"]);
    let db = dir.join("index").join("library.sqlite");
    let mut writer = greycard_library::Library::open(&db).unwrap();
    writer.index_tree(&root, &mut |_| {}).unwrap();
    writer.index_tree(&other, &mut |_| {}).unwrap();
    let app = window(0);
    let (state, worker) = state_for(&app, Vec::new());
    {
        let mut st = state.borrow_mut();
        st.views.index_reader = Some(greycard_library::Library::open_read_only(&db).unwrap());
        st.views.sort = crate::sort::Kept::by_name();
        st.views.index_path = Some(db.clone());
        st.views.library.roots.add(&root).unwrap();
        st.views.library.roots.add(&other).unwrap();
    }
    // d stops answering and e is deleted; d is deleted as well, so a
    // listing of it would have dropped its frames.
    tests::NOT_ANSWERING.with(|n| n.borrow_mut().push(d.clone()));
    crate::testing::remove_dir_retry(&d);
    crate::testing::remove_dir_retry(&e);
    open_view(&state, &app, &worker, View::Roots(None));
    assert_eq!(land_all(&state, &app, &worker), 1);
    let has = |st: &State, p: &PathBuf| st.files.contains(p);
    {
        let st = state.borrow();
        assert!(in_d.iter().all(|p| has(&st, p)), "{:?}", st.files);
        assert!(has(&st, &in_f[0]), "the other root's frame");
        assert!(!has(&st, &in_e[0]), "the folder that answered gone");
        assert_eq!(st.files.len(), 3);
        let lib = &st.views.library;
        assert!(lib.offline.is_empty(), "no root is offline");
        assert!(!lib.readable.contains(&d) && !lib.unreadable.contains(&d));
        assert!(lib.unreadable.contains(&e));
        assert!(!lib.loading);
    }
    // The frame on screen in d, and a merge read: still listed.
    {
        let mut st = state.borrow_mut();
        let at = st.files.iter().position(|p| *p == in_d[0]).unwrap();
        st.current = Some(at);
    }
    assert!(refresh_view(&state, &app, &worker));
    let look = SENT.with(|s| s.borrow_mut().pop()).unwrap();
    assert!(!look.known.contains(&d), "looked at again");
    land(&state, &app, &worker, look.run());
    {
        let st = state.borrow();
        assert!(in_d.iter().all(|p| has(&st, p)), "{:?}", st.files);
        assert_eq!(st.files.len(), 3);
        assert!(!st.views.library.merging);
    }
    tests::NOT_ANSWERING.with(|n| n.borrow_mut().clear());
    state.borrow_mut().views.index_reader = None;
    drop(state);
    drop(writer);
    crate::testing::remove_dir_retry(&dir);
}

/// The share of `hangs_in_one_folder`, its folder that never answers,
/// and when to let that folder's looks go (the test is done).
static SHARE: std::sync::Mutex<Option<(PathBuf, PathBuf)>> = std::sync::Mutex::new(None);
static SHARE_LET_GO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct LetShareGo;

impl Drop for LetShareGo {
    fn drop(&mut self) {
        SHARE_LET_GO.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A folder's real look, except that the share's stuck folder never
/// answers until the test is done.
fn hangs_in_one_folder(path: &Path) -> bool {
    let stuck = SHARE.lock().unwrap().as_ref().map(|(_, s)| s.clone());
    if stuck.as_deref() == Some(path) {
        while !SHARE_LET_GO.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    checks::there(path)
}

/// The share for a path under it, else one local disk.
fn share_or_disk(path: &Path) -> PathBuf {
    match SHARE.lock().unwrap().as_ref() {
        Some((share, _)) if path.starts_with(share) => share.clone(),
        _ => PathBuf::from("/"),
    }
}

/// Issue 615, through the read's real looks: a folder on a share that
/// never answers stops only that share's later folders. A folder on a
/// local disk listed after it, deleted, is looked at and its frame
/// dropped on that read; a folder deleted on the share after the stuck
/// one is not looked at, and keeps its frame.
#[test]
fn a_stuck_share_folder_holds_back_no_other_disk_s_folders() {
    let _go = LetShareGo;
    let dir = scratch("stuck-share");
    let (share, disk) = (dir.join("a-share"), dir.join("b-local"));
    let names: Vec<String> = (0..16).map(|i| format!("a{i:02}")).collect();
    let mut on_share = Vec::new();
    for n in &names {
        let d = share.join(n);
        std::fs::create_dir_all(&d).unwrap();
        on_share.extend(frames(&d, &[&format!("{n}.tif")]));
    }
    let (b, y, z) = (share.join("b"), disk.join("y"), disk.join("z"));
    for x in [&b, &y, &z] {
        std::fs::create_dir_all(x).unwrap();
    }
    let in_b = frames(&b, &["b1.tif"]);
    let in_y = frames(&y, &["y1.tif"]);
    let in_z = frames(&z, &["z1.tif"]);
    let db = dir.join("index").join("library.sqlite");
    let mut writer = greycard_library::Library::open(&db).unwrap();
    writer.index_tree(&share, &mut |_| {}).unwrap();
    writer.index_tree(&disk, &mut |_| {}).unwrap();
    let app = window(0);
    let (state, worker) = state_for(&app, Vec::new());
    {
        let mut st = state.borrow_mut();
        st.views.index_reader = Some(greycard_library::Library::open_read_only(&db).unwrap());
        st.views.sort = crate::sort::Kept::by_name();
        st.views.index_path = Some(db.clone());
        st.views.library.roots.add(&share).unwrap();
        st.views.library.roots.add(&disk).unwrap();
    }
    *SHARE.lock().unwrap() = Some((share.clone(), share.join("a00")));
    let checks: &'static Checks = Box::leak(Box::new(Checks::with(
        hangs_in_one_folder,
        Duration::from_secs(60),
        Instant::now,
        share_or_disk,
    )));
    let wait = Duration::from_millis(500);
    tests::PATH_CHECKS.with(|c| *c.borrow_mut() = Some((checks, wait, Duration::from_secs(30))));
    crate::testing::remove_dir_retry(&b);
    crate::testing::remove_dir_retry(&z);
    let started = Instant::now();
    open_view(&state, &app, &worker, View::Roots(None));
    assert_eq!(land_all(&state, &app, &worker), 1);
    assert!(started.elapsed() < Duration::from_secs(20), "one wait");
    {
        let st = state.borrow();
        assert!(
            on_share.iter().all(|p| st.files.contains(p)),
            "{:?}",
            st.files
        );
        assert!(st.files.contains(&in_b[0]), "the share's later folder kept");
        assert!(st.files.contains(&in_y[0]));
        assert!(
            !st.files.contains(&in_z[0]),
            "the local disk's deleted folder"
        );
        assert_eq!(st.files.len(), 18);
        let lib = &st.views.library;
        assert!(lib.unreadable.contains(&z));
        assert!(!lib.readable.contains(&b) && !lib.unreadable.contains(&b));
        assert!(!lib.readable.contains(&share.join("a00")));
    }
    // Asked again: the stuck look still out, no thread more for it.
    let threads = checks.started.load(Ordering::Relaxed);
    open_view(&state, &app, &worker, View::Roots(None));
    assert_eq!(land_all(&state, &app, &worker), 1);
    assert_eq!(state.borrow().files.len(), 18);
    // 15 share folders, y, and z looked at afresh; a00 and b not.
    assert_eq!(checks.started.load(Ordering::Relaxed), threads + 15 + 2);
    tests::PATH_CHECKS.with(|c| *c.borrow_mut() = None);
    *SHARE.lock().unwrap() = None;
    state.borrow_mut().views.index_reader = None;
    drop(state);
    drop(writer);
    crate::testing::remove_dir_retry(&dir);
}

/// A folder opened through a link is made canonical by the read, off
/// the window's thread, and Recently opened records the folder it
/// points to from that, not from a look of its own.
#[cfg(unix)]
#[test]
fn a_folder_opened_through_a_link_is_recorded_as_the_read_made_it() {
    let dir = scratch("link-open");
    let real = dir.join("real");
    std::fs::create_dir_all(&real).unwrap();
    frames(&real, &["a.tif"]);
    let link = dir.join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let app = window(0);
    let (state, worker) = state_for(&app, Vec::new());
    crate::panel::browser::open_folder(&state, &app, &worker, &link);
    land_all(&state, &app, &worker);
    let st = state.borrow();
    assert_eq!(st.files, vec![link.join("a.tif")]);
    assert_eq!(st.views.library.canonical.get(&link), Some(&real));
    assert_eq!(st.views.recent.open.as_deref(), Some(real.as_path()));
    drop(st);
    drop(state);
    crate::testing::remove_dir_retry(&dir);
}

/// A folder the index does not know, two of whose `.gcd`s will not
/// read: one a later build wrote (its edit's schema past this
/// build's), one damaged. Each is listed and held as a frame standing
/// in from its row is when its read fails: nothing the window does
/// writes over it. A rating, an edit, a preset, and a sync over the
/// three each land on the third alone. Before, each was listed with
/// the default edit as its own, and the first save wrote that over
/// the file.
#[test]
fn a_folder_s_sidecar_that_will_not_read_is_held_and_never_written_over() {
    let dir = scratch("unreadable");
    let files = frames(&dir, &["a.tif", "b.tif", "c.tif"]);
    let gcd = |f: &PathBuf| Sidecar::path_for(f);
    let newer = format!(
        r#"{{"current": {{"version": {}}}}}"#,
        greycard_edit::VERSION + 1
    );
    let damaged = "{ not json".to_string();
    std::fs::write(gcd(&files[0]), &newer).unwrap();
    std::fs::write(gcd(&files[1]), &damaged).unwrap();
    assert!(matches!(
        Sidecar::load_as_file(&files[0]),
        Err(greycard_edit::Error::Newer(_))
    ));
    assert!(Sidecar::load_as_file(&files[1]).is_err());
    let untouched = |what: &str| {
        let on_disk = |f: &PathBuf| std::fs::read_to_string(gcd(f)).unwrap();
        assert_eq!(on_disk(&files[0]), newer, "{what}");
        assert_eq!(on_disk(&files[1]), damaged, "{what}");
    };

    let app = window(0);
    let (state, worker) = state_for(&app, Vec::new());
    state.borrow_mut().window.write_sidecars = true;
    open_listing(
        &state,
        &app,
        &worker,
        Listing::Folder(dir.to_path_buf()),
        Select::Row(2),
    );
    assert_eq!(land_all(&state, &app, &worker), 1);
    {
        let st = state.borrow();
        assert_eq!(st.files, files, "every frame listed");
        for f in [0, 1] {
            assert!(!st.from_row[f].read, "{f} held");
            assert!(st.from_row[f].unread.is_some(), "{f} held");
            assert!(!crate::sidecars::file_writable(&st, f), "{f}");
        }
        assert!(st.from_row[2].read);
        assert!(crate::sidecars::file_writable(&st, 2));
    }

    // A rating over the three.
    crate::panel::browser::set_meta(
        &mut state.borrow_mut(),
        &app,
        &[0, 1, 2],
        meta::Change::Rating(4),
    );
    untouched("a rating");
    assert_eq!(
        Sidecar::load_as_file(&files[2])
            .unwrap()
            .unwrap()
            .meta
            .rating,
        4
    );
    let status = app.get_status().to_string();
    assert!(status.contains("could not be read"), "{status}");

    // An edit: each held frame opened, its read tried again and held,
    // and the panel's save refused.
    for f in [0, 1] {
        crate::panel::browser::open_row(&mut state.borrow_mut(), &app, &worker, f as i32, false);
        crate::rows::land_pending(&state, &app, &worker);
        let mut st = state.borrow_mut();
        assert_eq!(st.current, Some(f));
        assert!(!st.from_row[f].read, "{f} still held");
        let mut edit = greycard_edit::Edit::default();
        edit.light.exposure = 1.0;
        crate::panel::edit::save_edit(&mut st, edit);
    }
    untouched("an edit");

    // A preset onto the three, the third on screen.
    crate::panel::browser::open_row(&mut state.borrow_mut(), &app, &worker, 2, false);
    crate::rows::land_pending(&state, &app, &worker);
    state.borrow_mut().views.picked = vec![0, 1, 2];
    let mut edit = greycard_edit::Edit::default();
    edit.light.exposure = 0.4;
    let preset =
        greycard_edit::Preset::from_edit("Bright", &edit, &[greycard_edit::Section::Light]);
    crate::panel::sync::apply_preset(
        &mut state.borrow_mut(),
        &app,
        &worker,
        &preset,
        &[],
        |_, _| None,
    );
    untouched("a preset");
    let third = Sidecar::load_as_file(&files[2]).unwrap().unwrap();
    assert_eq!(third.current().light.exposure, 0.4, "the third took it");

    // A sync from the third onto the other two.
    let synced = crate::panel::sync::sync_selection(
        &mut state.borrow_mut(),
        &app,
        &[greycard_edit::Section::Light],
        &[],
        |_, _| None,
    );
    assert!(synced.moved.is_empty(), "{:?}", synced.moved);
    untouched("a sync");

    drop(state);
    crate::testing::remove_dir_retry(&dir);
}

/// A folder of a camera's `.HIF` files, each its own frame, opened and
/// landed, its cells built twice: no HEIF's head is read on the window's
/// thread, and the passes off it (the index's, the open's listing)
/// read each at most once. Before, every name asked whether it was a
/// picture opened its file, a hundred times a cell.
#[test]
fn a_folder_of_heifs_reads_no_head_on_the_window_s_thread() {
    use greycard_core::picture::{heif_heads_read_under, read_heif_under};
    const K: usize = 12;
    let dir = scratch("heif-open");
    read_heif_under(&dir);
    let sdr = greycard_core::testing::heif::head(Some((1, 13, 5)));
    let files: Vec<PathBuf> = (0..K)
        .map(|i| {
            let p = dir.join(format!("DSCF{i:04}.HIF"));
            std::fs::write(&p, &sdr).unwrap();
            p
        })
        .collect();
    let heads = || heif_heads_read_under(&dir);
    // The index's pass, on its own thread.
    let db = dir.join("index").join("library.sqlite");
    let mut writer = greycard_library::Library::open(&db).unwrap();
    writer.index_folder(&dir, &mut |_| {}).unwrap();
    let indexed = heads();
    let app = window(0);
    let (state, worker) = state_for(&app, Vec::new());
    state.borrow_mut().views.index_path = Some(db.clone());
    open_listing(
        &state,
        &app,
        &worker,
        Listing::Folder(dir.to_path_buf()),
        Select::Last(None),
    );
    let opened = heads() - indexed;
    // The read, as its thread runs it, then landed on the window's.
    let looks: Vec<Look> = SENT.with(|s| s.borrow_mut().drain(..).collect());
    assert_eq!(looks.len(), 1);
    let mut listed = 0;
    for look in looks {
        let before = heads();
        let found = look.run();
        listed += heads() - before;
        let before = heads();
        land(&state, &app, &worker, found);
        assert_eq!(heads() - before, 0, "the landing reads no head");
    }
    let before = heads();
    for _ in 0..2 {
        let mut st = state.borrow_mut();
        crate::panel::browser::rebuild_browser(&mut st, &app);
        for c in (0..st.files.len()).flat_map(|f| st.cells_of_file(f)) {
            crate::panel::browser::show_picture_marks(&st, &app, c);
        }
    }
    let rebuilt = heads() - before;
    let shown = state.borrow().files.clone();
    drop(state);
    drop(writer);
    crate::testing::remove_dir_retry(&dir);
    assert_eq!(shown, files, "every .HIF a frame");
    assert_eq!((opened, rebuilt), (0, 0), "nothing on the window's thread");
    assert!(indexed <= K, "the index's pass: {indexed}");
    assert!(listed <= K, "the open's listing: {listed}");
}
