//! `greycard library`: the index brought up to date, listed by filter,
//! and a Lightroom catalog brought across.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Subcommand;
use greycard_engine::settings::Shared;
use greycard_library::lightroom_catalog::Pace;

#[derive(Subcommand)]
pub(crate) enum LibraryAction {
    /// Index folders: a file the index knows by size and mtime is not
    /// read, a changed sidecar refreshes only its meta, a file found
    /// under a new path by its content hash is a move, a folder gone
    /// marks its files missing. Prints what was done and how long it
    /// took
    Index {
        /// The folders to index
        dirs: Vec<PathBuf>,
        /// Their subfolders too, hidden ones left alone and links to
        /// folders not followed
        #[arg(long)]
        tree: bool,
        /// Then forget every file in the library that is still missing.
        /// Files in a folder that is gone or empty are kept unless no
        /// folder is given, since a drive may only be unplugged. Files in
        /// a library folder that is gone or empty, and files that cannot
        /// be checked, are always kept
        #[arg(long)]
        prune: bool,
    },
    /// List the files that pass a filter. Each argument is one term,
    /// so quote a term with a space or a shell character in it:
    /// `list camera:R6 'iso>=3200' 'rating>=3' flag:pick
    /// keyword:wedding date:2026-09 'lens:RF 24'`. A bare word tests
    /// the name and the keywords; `:` on a text field is contains,
    /// `=` and `!=` the whole value; numbers take `< <= > >=`; a date
    /// is a prefix, `2026-09`; `kind:raw` or `kind!=jpeg` tests what
    /// the file is; `missing:yes` lists what is gone. A camera's JPEG
    /// beside its raw is the raw's and not listed, unless the editor's
    /// settings list such JPEGs apart
    List {
        /// The filter's terms, one an argument
        filter: Vec<String>,
        /// Only the paths, one a line
        #[arg(long)]
        paths: bool,
        /// Only how many
        #[arg(long)]
        count: bool,
        /// A stack shows its top alone, `collapsed`, as the editor's
        /// grid shows a closed one, or every frame of it, `expanded`;
        /// either way its top says how many it holds
        #[arg(long, value_name = "SHOWN", default_value = "collapsed",
              value_parser = ["collapsed", "expanded"])]
        stacks: String,
        /// The order, as the editor's grid has it over every root: by
        /// `capture` time, `name`, `rating`, date `edited`, or `focus`
        /// score, and `-desc` after it for the other way up
        /// (`capture-desc` is the newest first, `focus-desc` the
        /// sharpest). Ties go by name, then path; a frame with no
        /// capture time, no develop for `edited`, or no score for
        /// `focus` comes last
        #[arg(long, value_name = "ORDER", default_value = "capture",
              value_parser = clap::builder::PossibleValuesParser::new(SORT_KEYS))]
        sort: String,
    },
    /// Bring a Lightroom Classic catalog across: the ratings, flags,
    /// labels, keywords, titles and captions exactly, the develop
    /// settings as an approximation in one named state with the crop,
    /// virtual copies as versions, the collections and the smart
    /// collections that translate, the stacks, the root folders as
    /// roots (a root not mapped is looked for where the catalog says,
    /// then in a folder of its name beside the catalog or under the
    /// library's roots). Without --write it
    /// only reports what it would do. Work on a copy of the catalog,
    /// made after Lightroom quit or with the -wal beside it: without
    /// its -wal, a catalog copied while Lightroom ran lacks the newest
    /// changes
    ImportLightroom {
        /// The .lrcat
        catalog: PathBuf,
        /// Where a root folder of the catalog is now: its path as the
        /// catalog has it (or a folder above it, or its name), `=`,
        /// and the folder here. With none, each root is looked for
        /// where the catalog says, then beside the catalog and under
        /// the library's roots by its name
        #[arg(long = "root", value_name = "CATALOG=HERE", value_parser = root_mapping)]
        roots: Vec<(String, PathBuf)>,
        /// Write the sidecars, the collections and the roots
        #[arg(long)]
        write: bool,
        /// Write over sidecars that have history, versions or meta
        #[arg(long, requires = "write")]
        force: bool,
        /// The set the collections go under; the catalog's name when
        /// not given, none when empty
        #[arg(long, value_name = "NAME")]
        set: Option<String>,
        /// Leave out the books, prints, slideshows and web pages, which
        /// otherwise come as collections of their frames
        #[arg(long)]
        no_creations: bool,
    },
}

/// A `--root` as typed: the catalog's side up to the first `=`, the
/// folder here after it.
fn root_mapping(text: &str) -> Result<(String, PathBuf), String> {
    match text.split_once('=') {
        Some((from, to)) if !from.trim().is_empty() && !to.trim().is_empty() => {
            Ok((from.trim().to_string(), PathBuf::from(to.trim())))
        }
        _ => Err(format!(
            "want <catalog path>=<folder here>, as A:/Photos=/photos, not {text}"
        )),
    }
}

/// The library subcommand: the index brought up to date, or listed.
pub(crate) fn library(db: Option<PathBuf>, action: LibraryAction) -> Result<()> {
    use greycard_library::{Filter, Library};
    let given = db.clone();
    let path = match db {
        Some(path) => path,
        None => Library::user_path().context("no data directory for the library")?,
    };
    // The editor's switches, so the command line does what the window
    // would: where a new sidecar goes, and whether a camera's JPEG
    // beside its raw is a frame of its own.
    let editor = Shared::load();
    // The import needs no index: it writes sidecars, the collections
    // and the roots beside the library, and its dry run writes nothing,
    // the library itself included.
    if let LibraryAction::ImportLightroom {
        catalog,
        roots,
        write,
        force,
        set,
        no_creations,
    } = action
    {
        let options = greycard_library::lightroom_catalog::Options {
            roots,
            write,
            force,
            set,
            library: path,
            sidecars_in_folder: editor.sidecars_in_folder,
            no_creations,
        };
        let mut said = Pace::default();
        // With `-v` the import's own log lines say the same on stderr.
        let logged = tracing::enabled!(
            target: "greycard_library::lightroom_catalog",
            tracing::Level::INFO
        );
        let report =
            greycard_library::lightroom_catalog::import_with(&catalog, &options, &mut |p| {
                if !logged && said.due(p, std::time::Instant::now()) {
                    eprintln!("{}", p.line());
                }
            })
            .with_context(|| format!("importing {}", catalog.display()))?;
        print!("{report}");
        return Ok(());
    }
    // A listing reads only, so it opens read-only and never waits
    // for an index that is running; a library not there yet is made,
    // so the first listing says "0 of 0" rather than "no such file".
    let reading = matches!(action, LibraryAction::List { .. }) && path.is_file();
    let mut lib = if reading {
        Library::open_read_only(&path)
    } else {
        Library::open(&path)
    }
    .with_context(|| format!("opening the library at {}", path.display()))?;
    lib.set_jpegs_apart(editor.jpegs_apart);
    // A pass takes a Lightroom develop beside a raw as the window's
    // does, the sidecar written where the editor's setting puts it.
    lib.set_lightroom_takes(Some(if editor.sidecars_in_folder {
        greycard_edit::Placement::Folder
    } else {
        greycard_edit::Placement::Beside
    }));
    match action {
        LibraryAction::Index { dirs, tree, prune } => {
            if dirs.is_empty() && !prune {
                anyhow::bail!("say which folders to index");
            }
            // Before the pass, which would mark the frames of a folder
            // not there missing.
            if prune {
                all_there(&dirs, &path, given.as_deref())?;
            }
            for dir in &dirs {
                let start = std::time::Instant::now();
                let report = if tree {
                    lib.index_tree(dir, &mut |_| {})
                } else {
                    lib.index_folder(dir, &mut |_| {})
                }
                .with_context(|| format!("indexing {}", dir.display()))?;
                let took = start.elapsed();
                println!(
                    "{:<13} {} files in {:.2} s: {} added, {} moved, {} changed, {} meta \
                     refreshed, {} unchanged, {} returned, {} missing",
                    "indexed",
                    report.seen(),
                    took.as_secs_f32(),
                    report.added,
                    report.moved,
                    report.changed,
                    report.meta_refreshed,
                    report.unchanged,
                    report.returned,
                    report.missing
                );
                for (path, why) in &report.errors {
                    println!("{:<13} {}: {why}", "not read", path.display());
                }
                if !report.unavailable.is_empty() {
                    println!(
                        "{:<13} {} folders empty on disk, left as they were:",
                        "unavailable",
                        report.unavailable.len()
                    );
                    for folder in &report.unavailable {
                        println!("              {}", folder.display());
                    }
                }
                for link in &report.skipped {
                    println!(
                        "{:<13} {} is a link; not followed",
                        "skipped",
                        link.display()
                    );
                }
            }
            if prune {
                let named = !dirs.is_empty();
                println!("{}", prune_away(&mut lib, &path, given.as_deref(), named)?);
            }
            lib.checkpoint().ok();
            println!(
                "{:<13} {} ({} files, {} bytes)",
                "library",
                lib.path().display(),
                lib.len()?,
                lib.size_on_disk().unwrap_or(0)
            );
            Ok(())
        }
        LibraryAction::List {
            filter,
            paths,
            count,
            stacks,
            sort,
        } => {
            let filter = Filter::from_terms(&filter)?;
            let order = greycard_library::Order::from_key(&sort)
                .with_context(|| format!("--sort {sort}: not an order"))?;
            let stacked = stacks_over(&lib, &path, stacks == "expanded");
            if count && stacked.hidden.is_empty() {
                println!("{}", lib.count(&filter)?);
                return Ok(());
            }
            let entries = listed(&lib, &filter, order, &stacked)?;
            if count {
                println!("{}", entries.len());
                return Ok(());
            }
            for e in &entries {
                if paths {
                    print_path(&e.path)?;
                    continue;
                }
                let summary = e.exif.shot().summary(&e.exif.make, &e.exif.model);
                let mut marks = Vec::new();
                if e.meta.rating > 0 {
                    marks.push(format!("{}*", e.meta.rating));
                }
                if e.meta.flag != greycard_edit::meta::Flag::None {
                    marks.push(e.meta.flag.name().to_lowercase());
                }
                if e.meta.label != greycard_edit::meta::Label::None {
                    marks.push(e.meta.label.name().to_lowercase());
                }
                if !e.meta.keywords.is_empty() {
                    marks.push(format!("[{}]", e.meta.keywords.join(", ")));
                }
                if e.missing {
                    marks.push("missing".into());
                }
                if let Some(n) = stacked.tops.get(&e.path) {
                    marks.push(format!("stack of {n}"));
                }
                println!("{}", e.path.display());
                let line: Vec<String> = [
                    e.exif.taken.clone().unwrap_or_default(),
                    summary.camera,
                    summary.exposure,
                    marks.join(" "),
                ]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect();
                if !line.is_empty() {
                    println!("              {}", line.join("  "));
                }
            }
            if !paths {
                println!("{:<13} {} of {}", "listed", entries.len(), lib.len()?);
            }
            Ok(())
        }
        LibraryAction::ImportLightroom { .. } => unreachable!("taken before the library opens"),
    }
}

/// An error for the first of `dirs` that is no folder to be listed: a
/// prune would forget its frames, and an unplugged drive's folder looks
/// as a deleted one does. For one not there it says how to forget it if
/// it is deleted, by the topmost folder gone, since a pass over one whose
/// parent is gone too is an error; a drive's own root gone has no parent
/// to be told by, and no such way. `path` is the library's, and `db` as
/// the command line gave it.
fn all_there(dirs: &[PathBuf], path: &Path, db: Option<&Path>) -> Result<()> {
    let Some((dir, e)) = dirs
        .iter()
        .find_map(|d| std::fs::read_dir(d).err().map(|e| (d, e)))
    else {
        return Ok(());
    };
    let shown = dir.display();
    if dir.metadata().is_ok_and(|m| !m.is_dir()) {
        anyhow::bail!("nothing forgotten: {shown} is not a folder");
    }
    if !greycard_edit::looked_not_there(&e) {
        anyhow::bail!("nothing forgotten: cannot read {shown}: {e}");
    }
    let gone = dir
        .ancestors()
        .take_while(|d| !d.as_os_str().is_empty() && !d.is_dir())
        .last()
        .unwrap_or(dir);
    if gone.parent().is_none() {
        anyhow::bail!("nothing forgotten: {shown} is not there; connect its drive and try again");
    }
    let whole = std::path::absolute(gone).unwrap_or_else(|_| gone.to_path_buf());
    let mut away = folders(path)?;
    away.retain(|r| (r.starts_with(&whole) || whole.starts_with(r)) && !there(r));
    let run = match removed_first(&away) {
        first if first.is_empty() => "Run".to_string(),
        first => first.replacen("remove", "Remove", 1) + "run",
    };
    anyhow::bail!(
        "nothing forgotten: {shown} is not there. Unplugged? Connect it. Deleted? {run}: {}, \
         then {}",
        command(db, &format!("index --tree {}", quoted(gone))),
        command(db, "index --prune")
    )
}

/// Whether `dir` is there with something in it: a folder not there, or
/// left empty, is what an unplugged drive leaves.
fn there(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_some())
}

/// Whether `dir` cannot be read, which says nothing of its files.
fn unread(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_err_and(|e| !greycard_edit::looked_not_there(&e))
}

/// The folders of the library at `path`. A list that will not read, or
/// that the editor or an export has set aside for that, says nothing of
/// what they are, and is an error.
fn folders(path: &Path) -> Result<Vec<PathBuf>> {
    let list = greycard_library::Roots::path_beside(path);
    if let Some(aside) = greycard_library::Roots::set_aside(&list) {
        anyhow::bail!("{UNREAD}: {}", aside.display());
    }
    let roots = match greycard_library::Roots::look(&list) {
        Ok(Some(roots)) => roots,
        Ok(None) => anyhow::bail!("{UNREAD}: {}", list.display()),
        Err(e) => return Err(e).context(format!("{UNREAD}: {}", list.display())),
    };
    Ok(roots.list().to_vec())
}

const UNREAD: &str = "nothing forgotten: cannot read the library's folder list";

/// What comes before a prune that is to forget the frames of `roots`,
/// folders of the library whose frames it keeps; nothing for none.
fn removed_first(roots: &[PathBuf]) -> String {
    if roots.is_empty() {
        return String::new();
    }
    let roots: Vec<_> = roots.iter().map(|r| r.display().to_string()).collect();
    format!(
        "remove {} from the library in the editor, then ",
        roots.join(" and ")
    )
}

/// `greycard library` with `rest`, on the library this run was given.
fn command(db: Option<&Path>, rest: &str) -> String {
    match db {
        Some(db) => format!("greycard library --db {} {rest}", quoted(db)),
        None => format!("greycard library {rest}"),
    }
}

/// `path` for a command to be pasted into a terminal.
fn quoted(path: &Path) -> String {
    quoted_for(&path.to_string_lossy(), cfg!(windows))
}

/// [`quoted`], for Windows or not. A name on Windows holds no `"`, and a
/// backslash before the closing one would take it for part of the path;
/// elsewhere a name may hold anything, and single quotes keep it all.
fn quoted_for(path: &str, windows: bool) -> String {
    if windows {
        format!("\"{}\"", path.trim_end_matches('\\'))
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// Forget the missing files, and say how many went and how many were
/// kept: always one that is there again. After a pass over folders
/// (`named`), a file goes only when its own folder is [`there`], since
/// nothing on the disk tells an unplugged drive from a folder deleted.
/// With no folder given the user asks for those too, and only the
/// library's own folders that are not there keep theirs, as the editor
/// takes such a one for offline. `path` is the library's, and `db` as the
/// command line gave it.
fn prune_away(
    lib: &mut greycard_library::Library,
    path: &Path,
    db: Option<&Path>,
    named: bool,
) -> Result<String> {
    let folders = folders(path)?;
    // Whether each library folder with files missing is there: the others
    // are not looked at, so one that hangs holds up only its own.
    let looked = std::cell::RefCell::new(std::collections::HashMap::new());
    let away = |root: &PathBuf| {
        let mut looked = looked.borrow_mut();
        *looked.entry(root.clone()).or_insert_with(|| !there(root))
    };
    // The library folders away whose removal would let a file kept go.
    let holding = std::cell::RefCell::new(std::collections::BTreeSet::new());
    let pruned = lib
        .prune_missing_but(|folder| {
            let root = folders.iter().find(|r| folder.starts_with(r) && away(r));
            let held = root.filter(|_| !unread(folder));
            holding.borrow_mut().extend(held.cloned());
            root.is_some() || (named && !there(folder))
        })
        .context("pruning")?;
    let mut said = format!(
        "{:<13} {} missing files forgotten",
        "pruned", pruned.forgotten
    );
    if pruned.back > 0 {
        said.push_str(&format!(
            "\n{:<13} {} missing files that are back or unreadable",
            "kept", pruned.back
        ));
    }
    if pruned.kept > 0 {
        let holding: Vec<PathBuf> = holding.into_inner().into_iter().collect();
        said.push_str(&format!(
            "\n{:<13} {} missing files in folders that are gone, empty, or unreadable; connect \
             the drive and index it, or {}run {} to forget those in gone or empty folders",
            "kept",
            pruned.kept,
            removed_first(&holding),
            command(db, "index --prune")
        ));
    }
    Ok(said)
}

/// The orders `library list --sort` takes: each of the grid's, and
/// each the other way up.
const SORT_KEYS: [&str; 10] = [
    "capture",
    "capture-desc",
    "name",
    "name-desc",
    "rating",
    "rating-desc",
    "edited",
    "edited-desc",
    "focus",
    "focus-desc",
];

/// The files that pass `filter`, in `order`, as the editor's grid lists
/// them: a closed stack's members behind its top (a stack passes the
/// filter when its top does), an open one's gathered behind its top in
/// the stack's own order, the stack standing where its top sorts. As in
/// the window, the stacks are laid over the whole list before the
/// filter is asked (the grid's cells are made, then filtered), so an
/// open stack's members that pass stand at their top's place even when
/// the top does not.
fn listed(
    lib: &greycard_library::Library,
    filter: &greycard_library::Filter,
    order: greycard_library::Order,
    stacked: &greycard_library::stacks::Collapsed,
) -> Result<Vec<greycard_library::Entry>> {
    use greycard_library::filter::{Filter, Term};
    let passing: std::collections::HashSet<PathBuf> = lib
        .query_sorted(filter, order)?
        .into_iter()
        .map(|e| e.path)
        .collect();
    // The whole list under the same rule for missing files as the
    // filter's, so every frame that passes is in it.
    let whole = Filter {
        terms: filter
            .terms
            .iter()
            .filter(|t| matches!(t, Term::Missing(_)))
            .cloned()
            .collect(),
    };
    let mut entries = lib.query_sorted(&whole, order)?;
    entries.retain(|e| !stacked.hidden.contains(&e.path));
    let mut entries =
        greycard_library::stacks::gather(entries, |e| e.path.as_path(), &stacked.open);
    entries.retain(|e| passing.contains(&e.path));
    Ok(entries)
}

/// The stacks kept beside the library at `library` over its rows, by
/// the editor's rule (`stacks::shown`): a member is there when the
/// index has a row at its path that is not missing and, for a version,
/// when that row's sidecar keeps it. With `open`, every stack is taken
/// as open.
fn stacks_over(
    lib: &greycard_library::Library,
    library: &std::path::Path,
    open: bool,
) -> greycard_library::stacks::Collapsed {
    let dir = greycard_library::stacks::dir_in(&greycard_library::collections::dir_beside(library));
    let folder = greycard_library::stacks::read_folder(&dir, greycard_library::stacks::VERSION);
    if folder.list.is_empty() {
        return Default::default();
    }
    // Each member's folder read from the index once: its files there
    // and the versions each sidecar keeps.
    let folders: std::collections::BTreeSet<PathBuf> = folder
        .list
        .iter()
        .flat_map(|s| s.refs.iter())
        .filter_map(|r| std::path::Path::new(&r.hint).parent().map(PathBuf::from))
        .collect();
    let mut kept: std::collections::HashMap<String, Vec<String>> = Default::default();
    for dir in &folders {
        for (path, row) in lib
            .rows_in_canonical(dir, greycard_library::Order::NAME)
            .unwrap_or_default()
        {
            let ids = row.versions.into_iter().map(|v| v.id).collect();
            kept.insert(greycard_library::collections::hint_of(&path), ids);
        }
    }
    let versions = |hint: &str| kept.get(hint).cloned();
    greycard_library::stacks::collapsed(&folder.list, open, &versions)
}

/// A path on its own line, byte for byte on Unix so that a name that
/// is not UTF-8 comes out as the name and not as a replacement
/// character: `--paths` is for feeding to another tool. Windows
/// paths are Unicode and print as they display.
fn print_path(path: &std::path::Path) -> Result<()> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        out.write_all(path.as_os_str().as_bytes())?;
    }
    #[cfg(not(unix))]
    {
        out.write_all(path.display().to_string().as_bytes())?;
    }
    out.write_all(b"\n")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The import's steps on stderr: every folder, a step's first count
    /// and its last, the finish, and between them a line a second.
    #[test]
    fn the_import_says_a_line_a_second() {
        use greycard_library::lightroom_catalog::Progress;
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut said = Pace::default();
        let mut lines = Vec::new();
        let steps = [
            (0, Progress::Mapping { done: 1, of: 2 }),
            (10, Progress::Mapping { done: 2, of: 2 }),
            (20, Progress::Looking { done: 25, of: 100 }),
            (30, Progress::Looking { done: 50, of: 100 }),
            (40, Progress::Looking { done: 100, of: 100 }),
            (50, Progress::Writing { done: 0, of: 400 }),
            (60, Progress::Writing { done: 1, of: 400 }),
            (1_049, Progress::Writing { done: 120, of: 400 }),
            (1_050, Progress::Writing { done: 121, of: 400 }),
            (1_500, Progress::Writing { done: 200, of: 400 }),
            (1_600, Progress::Writing { done: 400, of: 400 }),
            (1_610, Progress::Finishing),
        ];
        for (ms, p) in steps {
            if said.due(p, at(ms)) {
                lines.push(p.line());
            }
        }
        assert_eq!(
            lines,
            [
                "importing the catalog: looking for the catalog's folders, 1 of 2",
                "importing the catalog: looking for the catalog's folders, 2 of 2",
                "importing the catalog: looking for the catalog's files, 25 of 100",
                "importing the catalog: looking for the catalog's files, 100 of 100",
                "importing the catalog: writing 0 of 400 frames",
                "importing the catalog: writing 121 of 400 frames",
                "importing the catalog: writing 400 of 400 frames",
                "importing the catalog: the collections, the stacks and the roots",
            ]
        );
    }

    /// `library list` shows a closed stack's top alone, saying how many
    /// it holds, and every frame with `--stacks expanded`; a member the
    /// index has no file for is not counted, and the first member there
    /// is the top.
    #[test]
    fn a_stack_lists_its_top_alone() {
        use greycard_library::collections::{Reference, dir_beside, hint_of};
        use greycard_library::stacks::{Stack, dir_in};
        let d = std::env::temp_dir().join(format!("greycard-cli-stacks-{}", std::process::id()));
        greycard_core::testing::remove_dir_retry(&d);
        let shoot = d.join("shoot");
        std::fs::create_dir_all(&shoot).unwrap();
        for (i, n) in ["a.jpg", "b.jpg", "c.jpg"].iter().enumerate() {
            std::fs::write(shoot.join(n), vec![i as u8; 64]).unwrap();
        }
        let db = d.join("index").join("library.sqlite");
        let mut lib = greycard_library::Library::open(&db).unwrap();
        lib.index_folder(&shoot, &mut |_| {}).unwrap();
        let key = |n: &str| lib.by_path(&shoot.join(n)).unwrap().unwrap().path;
        // One hash for all: members are told apart by their paths, as
        // two identical copies in one folder are two frames.
        let r = |path: std::path::PathBuf| Reference {
            hash: "h".into(),
            hint: hint_of(&path),
            version: None,
        };
        Stack::new(vec![
            r(shoot.join("gone.jpg")),
            r(key("b.jpg")),
            r(key("a.jpg")),
        ])
        .write(&dir_in(&dir_beside(&db)))
        .unwrap();
        let shown = super::stacks_over(&lib, &db, false);
        assert_eq!(shown.hidden, [key("a.jpg")].into());
        assert_eq!(shown.tops, [(key("b.jpg"), 2)].into());
        let all = super::stacks_over(&lib, &db, true);
        assert!(all.hidden.is_empty());
        assert_eq!(all.tops, shown.tops);
        // A later stack claiming a, as another editor's file might: a is
        // the first's, and the second, left with c alone, is none, as the
        // window has it, so nothing more is hidden.
        let mut later = Stack::new(vec![r(key("a.jpg")), r(key("c.jpg"))]);
        later.made = u64::MAX;
        later.write(&dir_in(&dir_beside(&db))).unwrap();
        assert_eq!(super::stacks_over(&lib, &db, false), shown);
        drop(lib);
        greycard_core::testing::remove_dir_retry(&d);
    }

    /// `library list --sort` takes every order the grid has, by the
    /// names the editor's settings keep it by, capture time the
    /// default; the listing is the grid's order, an open stack's
    /// members gathered behind its top in the stack's own order.
    #[test]
    fn the_listing_sorts_as_the_grid_does() {
        use clap::Parser;
        use greycard_library::collections::{Reference, dir_beside, hint_of};
        use greycard_library::fixture::{A7, Frame, R5, write_frame};
        use greycard_library::stacks::{Stack, dir_in};
        use greycard_library::{Order, SortBy};
        for by in SortBy::ALL {
            for descending in [false, true] {
                let o = Order::new(by, descending);
                assert!(super::SORT_KEYS.contains(&o.key().as_str()), "{o:?}");
            }
        }
        for key in super::SORT_KEYS {
            assert!(Order::from_key(key).is_some(), "{key}");
        }
        let sort_of = |args: &[&str]| -> String {
            let cli = crate::Cli::try_parse_from(args).unwrap();
            match cli.command {
                crate::Command::Library {
                    action: super::LibraryAction::List { sort, .. },
                    ..
                } => sort,
                _ => panic!("not a listing"),
            }
        };
        assert_eq!(sort_of(&["greycard", "library", "list"]), "capture");
        assert_eq!(
            sort_of(&["greycard", "library", "list", "--sort", "rating-desc"]),
            "rating-desc"
        );
        assert!(
            crate::Cli::try_parse_from(["greycard", "library", "list", "--sort", "size"]).is_err()
        );

        // Two folders, two bodies, the times interleaved.
        let d = std::env::temp_dir().join(format!("greycard-cli-sort-{}", std::process::id()));
        greycard_core::testing::remove_dir_retry(&d);
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let shots = [
            (a.join("IMG_0001.tif"), "2026:05:01 10:00:01", &R5),
            (a.join("IMG_0002.tif"), "2026:05:01 10:00:03", &R5),
            (b.join("_DSC0001.tif"), "2026:05:01 10:00:00", &A7),
            (b.join("_DSC0002.tif"), "2026:05:01 10:00:02", &A7),
        ];
        for (i, (path, taken, body)) in shots.iter().enumerate() {
            write_frame(path, &Frame { taken, ..**body }, i as u16);
        }
        let db = d.join("index").join("library.sqlite");
        let mut lib = greycard_library::Library::open(&db).unwrap();
        lib.index_tree(&d, &mut |_| {}).unwrap();
        let filtered = |terms: &[&str], order: Order, expanded: bool| -> Vec<String> {
            let stacked = super::stacks_over(&lib, &db, expanded);
            let filter = greycard_library::Filter::from_terms(terms).unwrap();
            super::listed(&lib, &filter, order, &stacked)
                .unwrap()
                .iter()
                .map(|e| e.name())
                .collect::<Vec<_>>()
        };
        let names = |order: Order, expanded: bool| -> Vec<String> {
            let stacked = super::stacks_over(&lib, &db, expanded);
            super::listed(&lib, &greycard_library::Filter::default(), order, &stacked)
                .unwrap()
                .iter()
                .map(|e| e.name())
                .collect()
        };
        let by_time = [
            "_DSC0001.tif",
            "IMG_0001.tif",
            "_DSC0002.tif",
            "IMG_0002.tif",
        ];
        assert_eq!(names(Order::TAKEN, false), by_time);
        assert_eq!(
            names(Order::new(SortBy::Taken, true), false),
            [
                "IMG_0002.tif",
                "_DSC0002.tif",
                "IMG_0001.tif",
                "_DSC0001.tif"
            ]
        );
        assert_eq!(
            names(Order::NAME, false),
            [
                "IMG_0001.tif",
                "IMG_0002.tif",
                "_DSC0001.tif",
                "_DSC0002.tif"
            ]
        );
        // A stack in b, its top _DSC0002: closed, the top alone where
        // it sorts; open, its member behind it.
        let key = |p: &std::path::Path| lib.by_path(p).unwrap().unwrap();
        let r = |p: &std::path::Path| Reference {
            hash: key(p).hash,
            hint: hint_of(&key(p).path),
            version: None,
        };
        Stack::new(vec![r(&b.join("_DSC0002.tif")), r(&b.join("_DSC0001.tif"))])
            .write(&dir_in(&dir_beside(&db)))
            .unwrap();
        assert_eq!(
            names(Order::TAKEN, false),
            ["IMG_0001.tif", "_DSC0002.tif", "IMG_0002.tif"]
        );
        assert_eq!(
            names(Order::TAKEN, true),
            [
                "IMG_0001.tif",
                "_DSC0002.tif",
                "_DSC0001.tif",
                "IMG_0002.tif"
            ]
        );
        // The top filtered out of an open stack: its member stands at
        // the top's place, as the window's grid lays it, not at the end.
        let desc = Order::new(SortBy::Name, true);
        assert_eq!(
            filtered(&["name!=_DSC0002.tif"], desc, true),
            ["_DSC0001.tif", "IMG_0002.tif", "IMG_0001.tif"]
        );
        // Closed, the stack passes with its top or not at all.
        assert_eq!(
            filtered(&["name!=_DSC0002.tif"], desc, false),
            ["IMG_0002.tif", "IMG_0001.tif"]
        );
        drop(lib);
        greycard_core::testing::remove_dir_retry(&d);
    }

    /// `library index --tree <folder> --prune` with the folder not there,
    /// as a drive's is once it is unplugged, forgets none of its frames:
    /// they are away, and a drive's worth would have to be read again.
    #[test]
    fn a_prune_of_a_folder_that_is_not_there_forgets_nothing() {
        use greycard_library::{Library, fixture};
        let dir = greycard_engine::testing::scratch_dir("cli-prune-away");
        let drive = dir.join("drive");
        std::fs::create_dir_all(&drive).unwrap();
        fixture::write_frame(&drive.join("a.tif"), &fixture::R5, 1);
        let db = dir.join("library.sqlite");
        let index = |prune| {
            library(
                Some(db.clone()),
                LibraryAction::Index {
                    dirs: vec![drive.clone()],
                    tree: true,
                    prune,
                },
            )
        };
        index(false).unwrap();
        let held = || Library::open(&db).unwrap().len().unwrap();
        assert_eq!(held(), 1);
        greycard_core::testing::rename_retry(&drive, dir.join("unplugged"));
        let why = index(true).unwrap_err().to_string();
        assert!(why.starts_with("nothing forgotten: "), "{why}");
        assert_eq!(held(), 1);
        // Nor marked missing, for a later prune of another folder.
        let lib = Library::open(&db).unwrap();
        let listed = lib.query(&greycard_library::Filter::default()).unwrap();
        assert_eq!(listed.len(), 1);
        drop(lib);
        greycard_core::testing::remove_dir_retry(&dir);
    }

    /// `library index` over `dirs`, then the paths left in the library,
    /// missing or not, by name.
    fn indexed(db: &Path, dirs: &[&Path], tree: bool, prune: bool) -> (Result<()>, Vec<String>) {
        let done = library(
            Some(db.to_path_buf()),
            LibraryAction::Index {
                dirs: dirs.iter().map(|d| d.to_path_buf()).collect(),
                tree,
                prune,
            },
        );
        let lib = greycard_library::Library::open(db).unwrap();
        let mut names = Vec::new();
        for filter in ["", "missing:yes"] {
            let filter = greycard_library::Filter::parse(filter).unwrap();
            for e in lib.query(&filter).unwrap() {
                names.push(e.path.file_name().unwrap().to_string_lossy().into_owned());
            }
        }
        names.sort();
        (done, names)
    }

    /// A prune over the parent of several drives keeps the frames of one
    /// unplugged, and forgets a file deleted from a folder that is there.
    /// Only a prune with no folder given forgets the first.
    #[test]
    fn a_prune_over_a_parent_keeps_a_drive_that_is_not_there() {
        use greycard_library::fixture;
        let dir = greycard_engine::testing::scratch_dir("cli-prune-parent");
        let drives = dir.join("drives");
        let (one, two) = (drives.join("one"), drives.join("two"));
        std::fs::create_dir_all(one.join("shoot")).unwrap();
        std::fs::create_dir_all(&two).unwrap();
        fixture::write_frame(&one.join("shoot").join("a.tif"), &fixture::R5, 1);
        fixture::write_frame(&two.join("b.tif"), &fixture::R5, 2);
        fixture::write_frame(&two.join("c.tif"), &fixture::R5, 3);
        let db = dir.join("library.sqlite");
        let (done, names) = indexed(&db, &[&drives], true, false);
        done.unwrap();
        assert_eq!(names, ["a.tif", "b.tif", "c.tif"]);
        greycard_core::testing::rename_retry(&one, dir.join("unplugged"));
        std::fs::remove_file(two.join("c.tif")).unwrap();
        let (done, names) = indexed(&db, &[&drives], true, true);
        done.unwrap();
        assert_eq!(names, ["a.tif", "b.tif"], "the drive's is kept");
        let (done, names) = indexed(&db, &[], false, true);
        done.unwrap();
        assert_eq!(names, ["b.tif"], "asked for with no folder given");
        greycard_core::testing::remove_dir_retry(&dir);
    }

    /// What the refusal says to do for a deleted folder does it, one
    /// whose parent went with it included.
    #[test]
    fn a_deleted_folder_is_forgotten_as_the_refusal_says() {
        use greycard_library::fixture;
        let dir = greycard_engine::testing::scratch_dir("cli-prune-deleted");
        let year = dir.join("photos").join("2024");
        let shoot = year.join("shoot");
        std::fs::create_dir_all(&shoot).unwrap();
        fixture::write_frame(&shoot.join("a.tif"), &fixture::R5, 1);
        let db = dir.join("library.sqlite");
        indexed(&db, &[&shoot], false, false).0.unwrap();
        greycard_core::testing::remove_dir_retry(&year);
        let (refused, names) = indexed(&db, &[&shoot], false, true);
        let why = refused.unwrap_err().to_string();
        assert!(
            why.contains(&command(
                Some(&db),
                &format!("index --tree {}, then", quoted(&year))
            )),
            "{why}"
        );
        assert!(why.ends_with(&command(Some(&db), "index --prune")), "{why}");
        assert_eq!(names, ["a.tif"]);
        indexed(&db, &[&year], true, false).0.unwrap();
        let (done, names) = indexed(&db, &[], false, true);
        done.unwrap();
        assert!(names.is_empty(), "{names:?}");
        greycard_core::testing::remove_dir_retry(&dir);
    }

    /// A folder of the library that is not there keeps its frames
    /// through a prune with no folder given, until it is taken out.
    #[test]
    fn a_prune_with_no_folder_keeps_a_library_folder_not_there() {
        use greycard_library::{Roots, fixture};
        let dir = greycard_engine::testing::scratch_dir("cli-prune-root");
        let drive = dir.join("drive");
        std::fs::create_dir_all(&drive).unwrap();
        fixture::write_frame(&drive.join("a.tif"), &fixture::R5, 1);
        let db = dir.join("library.sqlite");
        let roots = Roots::path_beside(&db);
        Roots::from_list(vec![drive.clone()]).save(&roots).unwrap();
        indexed(&db, &[&drive], true, false).0.unwrap();
        greycard_core::testing::rename_retry(&drive, dir.join("unplugged"));
        // Marked missing by a pass that names it.
        indexed(&db, &[&drive], true, false).0.unwrap();
        let (done, names) = indexed(&db, &[], false, true);
        done.unwrap();
        assert_eq!(names, ["a.tif"]);
        Roots::default().save(&roots).unwrap();
        let (done, names) = indexed(&db, &[], false, true);
        done.unwrap();
        assert!(names.is_empty(), "{names:?}");
        greycard_core::testing::remove_dir_retry(&dir);
    }

    /// Missing files whose folder is left empty, as a mount point is, are
    /// kept by a prune over it, which names this run's library in what it
    /// says to do; with no folder given they go, unless the empty folder
    /// is the library's own.
    #[test]
    fn a_prune_keeps_the_missing_files_of_an_empty_folder() {
        use greycard_library::{Library, Roots, fixture};
        let dir = greycard_engine::testing::scratch_dir("cli-prune-empty");
        let folder = dir.join("drive");
        std::fs::create_dir_all(&folder).unwrap();
        let (a, b) = (folder.join("a.tif"), folder.join("b.tif"));
        fixture::write_frame(&a, &fixture::R5, 1);
        fixture::write_frame(&b, &fixture::R5, 2);
        let db = dir.join("library.sqlite");
        indexed(&db, &[&folder], false, false).0.unwrap();
        std::fs::remove_file(&a).unwrap();
        indexed(&db, &[&folder], false, false).0.unwrap();
        std::fs::remove_file(&b).unwrap();
        let (done, names) = indexed(&db, &[&folder], false, true);
        done.unwrap();
        assert_eq!(names, ["a.tif", "b.tif"]);
        let mut lib = Library::open(&db).unwrap();
        let said = prune_away(&mut lib, &db, Some(&db), true).unwrap();
        assert!(said.contains("1 missing files in folders"), "{said}");
        let run = format!("or run {} to forget", command(Some(&db), "index --prune"));
        assert!(said.contains(&run), "{said}");
        let roots = Roots::path_beside(&db);
        Roots::from_list(vec![folder.clone()]).save(&roots).unwrap();
        let said = prune_away(&mut lib, &db, None, false).unwrap();
        assert!(said.contains(" 0 missing files forgotten"), "{said}");
        let first = format!(
            "remove {} from the library in the editor, then run",
            folder.display()
        );
        assert!(said.contains(&first), "{said}");
        Roots::default().save(&roots).unwrap();
        let said = prune_away(&mut lib, &db, None, false).unwrap();
        assert!(said.contains(" 1 missing files forgotten"), "{said}");
        assert_eq!(lib.len().unwrap(), 1, "b's row, never marked");
        drop(lib);
        greycard_core::testing::remove_dir_retry(&dir);
    }

    /// A printed command names the library it was run on, and only when
    /// one was given; its paths can be pasted on each platform.
    #[test]
    fn a_printed_command_can_be_pasted() {
        assert_eq!(
            command(None, "index --prune"),
            "greycard library index --prune"
        );
        let given = command(Some(Path::new("test.sqlite")), "index --prune");
        assert!(given.starts_with("greycard library --db ") && given.contains("test.sqlite"));
        assert_eq!(quoted_for(r"E:\shoot\", true), r#""E:\shoot""#);
        assert_eq!(quoted_for("/a b/$c", false), "'/a b/$c'");
        assert_eq!(quoted_for("/it's", false), r"'/it'\''s'");
    }

    /// A folder that cannot be read, or is a file, is refused as what it
    /// is, with no way given to forget it.
    #[test]
    fn a_refusal_says_what_is_true_of_the_folder() {
        let dir = greycard_engine::testing::scratch_dir("cli-prune-true");
        let file = dir.join("a.txt");
        std::fs::write(&file, b"").unwrap();
        let db = dir.join("library.sqlite");
        let why = |d: &Path| {
            let given = [dir.to_path_buf(), d.to_path_buf()];
            all_there(&given, &db, None).unwrap_err().to_string()
        };
        assert!(why(&file).ends_with("is not a folder"));
        let gone = why(&dir.join("gone"));
        assert!(gone.contains("is not there. Unplugged?"), "{gone}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let shut = dir.join("shut");
            std::fs::create_dir_all(shut.join("in")).unwrap();
            let mode = |m| {
                std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(m)).unwrap();
            };
            mode(0o000);
            let said = std::fs::metadata(shut.join("in"))
                .is_err()
                .then(|| [why(&shut.join("in")), why(&shut)]);
            mode(0o755);
            // Run as root, the mode stops nothing.
            for said in said.into_iter().flatten() {
                assert!(said.contains("forgotten: cannot read "), "{said}");
                assert!(!said.contains("greycard library"), "{said}");
            }
        }
        greycard_core::testing::remove_dir_retry(&dir);
    }

    /// Rows marked missing whose files are back, their drive connected
    /// again and no pass over it yet, are kept by either prune, and are
    /// listed again after a pass.
    #[test]
    fn a_prune_keeps_the_files_of_a_drive_connected_again() {
        use greycard_library::{Library, fixture};
        let dir = greycard_engine::testing::scratch_dir("cli-prune-back");
        let (drive, other) = (dir.join("drive"), dir.join("other"));
        std::fs::create_dir_all(&drive).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        fixture::write_frame(&drive.join("a.tif"), &fixture::R5, 1);
        fixture::write_frame(&drive.join("b.tif"), &fixture::R5, 2);
        fixture::write_frame(&other.join("c.tif"), &fixture::R5, 3);
        let db = dir.join("library.sqlite");
        indexed(&db, &[&drive], true, false).0.unwrap();
        let away = dir.join("unplugged");
        greycard_core::testing::rename_retry(&drive, &away);
        indexed(&db, &[&drive], true, false).0.unwrap();
        greycard_core::testing::rename_retry(&away, &drive);
        std::fs::remove_file(drive.join("b.tif")).unwrap();
        let mut lib = Library::open(&db).unwrap();
        let said = prune_away(&mut lib, &db, None, false).unwrap();
        assert!(said.contains(" 1 missing files forgotten"), "{said}");
        assert!(said.contains(" 1 missing files that are back"), "{said}");
        drop(lib);
        let (done, names) = indexed(&db, &[&other], true, true);
        done.unwrap();
        assert_eq!(names, ["a.tif", "c.tif"]);
        indexed(&db, &[&drive], true, false).0.unwrap();
        let lib = Library::open(&db).unwrap();
        let listed = lib.query(&greycard_library::Filter::default()).unwrap();
        assert_eq!(listed.len(), 2, "none missing");
        drop(lib);
        greycard_core::testing::remove_dir_retry(&dir);
    }

    /// A list of the library's folders that will not parse is not taken
    /// for none: the prune is refused, and the file left where it is. It is
    /// refused still once the editor or an export has set the file aside,
    /// until a list is saved again.
    #[test]
    fn a_prune_is_refused_over_a_damaged_list_of_folders() {
        use greycard_library::{Roots, fixture};
        let dir = greycard_engine::testing::scratch_dir("cli-prune-list");
        let folder = dir.join("drive");
        std::fs::create_dir_all(&folder).unwrap();
        fixture::write_frame(&folder.join("a.tif"), &fixture::R5, 1);
        let db = dir.join("library.sqlite");
        indexed(&db, &[&folder], true, false).0.unwrap();
        greycard_core::testing::rename_retry(&folder, dir.join("unplugged"));
        indexed(&db, &[&folder], true, false).0.unwrap();
        let list = Roots::path_beside(&db);
        std::fs::write(&list, b"{\"roots\": [").unwrap();
        let (refused, names) = indexed(&db, &[], false, true);
        let why = refused.unwrap_err().to_string();
        assert!(why.starts_with(UNREAD), "{why}");
        assert_eq!(names, ["a.tif"]);
        assert_eq!(std::fs::read(&list).unwrap(), b"{\"roots\": [");
        assert_eq!(Roots::load(&list).unwrap(), Roots::default());
        assert!(!list.exists(), "set aside");
        let (refused, names) = indexed(&db, &[], false, true);
        let why = refused.unwrap_err().to_string();
        assert!(why.starts_with(UNREAD), "{why}");
        assert!(why.ends_with("roots.json.unreadable"), "{why}");
        assert_eq!(names, ["a.tif"]);
        Roots::default().save(&list).unwrap();
        let (done, names) = indexed(&db, &[], false, true);
        done.unwrap();
        assert!(names.is_empty(), "{names:?}");
        greycard_core::testing::remove_dir_retry(&dir);
    }

    /// Missing files whose folder cannot be read are kept by every prune,
    /// and nothing said offers a way to forget them: not removing the
    /// library's folder, which would change nothing.
    #[cfg(unix)]
    #[test]
    fn a_prune_keeps_the_files_of_a_folder_that_cannot_be_read() {
        use greycard_library::{Library, Roots, fixture};
        use std::os::unix::fs::PermissionsExt;
        let dir = greycard_engine::testing::scratch_dir("cli-prune-shut");
        let shut = dir.join("shut");
        std::fs::create_dir_all(&shut).unwrap();
        fixture::write_frame(&shut.join("a.tif"), &fixture::R5, 1);
        fixture::write_frame(&shut.join("b.tif"), &fixture::R5, 2);
        let db = dir.join("library.sqlite");
        indexed(&db, &[&shut], true, false).0.unwrap();
        std::fs::remove_file(shut.join("a.tif")).unwrap();
        indexed(&db, &[&shut], true, false).0.unwrap();
        let mode = |m| {
            std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(m)).unwrap();
        };
        let mut lib = Library::open(&db).unwrap();
        let mut said = Vec::new();
        mode(0o000);
        // Run as root, the mode stops nothing.
        if std::fs::read_dir(&shut).is_err() {
            said.push(prune_away(&mut lib, &db, None, true).unwrap());
            said.push(prune_away(&mut lib, &db, None, false).unwrap());
            Roots::from_list(vec![shut.clone()])
                .save(&Roots::path_beside(&db))
                .unwrap();
            said.push(prune_away(&mut lib, &db, None, false).unwrap());
        }
        mode(0o755);
        for said in said {
            assert!(said.contains(" 0 missing files forgotten"), "{said}");
            assert!(said.contains("unreadable"), "{said}");
            assert!(!said.contains("in the editor"), "{said}");
        }
        drop(lib);
        greycard_core::testing::remove_dir_retry(&dir);
    }

    /// The refusal of a folder of the library deleted says to remove it
    /// in the editor first, without which the commands would keep it.
    #[test]
    fn a_deleted_library_folder_is_removed_first() {
        use greycard_library::Roots;
        let dir = greycard_engine::testing::scratch_dir("cli-prune-first");
        let db = dir.join("library.sqlite");
        let gone = dir.join("gone");
        let why = || {
            let given = [gone.join("under")];
            all_there(&given, &db, None).unwrap_err().to_string()
        };
        let plain = "Deleted? Run: greycard library index --tree";
        assert!(why().contains(plain), "{}", why());
        Roots::from_list(vec![gone.clone()])
            .save(&Roots::path_beside(&db))
            .unwrap();
        let first = format!(
            "Deleted? Remove {} from the library in the editor, then run: greycard library index",
            gone.display()
        );
        assert!(why().contains(&first), "{}", why());
        greycard_core::testing::remove_dir_retry(&dir);
    }
}
