use super::*;
use crate::ai::test_support::patch_at;

/// A stand-in for the model that reads the picture: an answer at the
/// model's input size whose depth grows with the luma, so two pictures
/// that differ give two maps.
fn from_luma(rgb: &Rgb8) -> da3::Raw {
    let luma = rgb.luma();
    let most = luma.iter().cloned().fold(1e-6f32, f32::max);
    let (w, h) = da3::input_size(rgb.width, rgb.height);
    let at = |x: usize, y: usize| {
        let (sx, sy) = (x * rgb.width / w, y * rgb.height / h);
        luma[sy * rgb.width + sx] / most
    };
    da3::Raw {
        width: w,
        height: h,
        depth: (0..w * h)
            .map(|i| (1.0 + 3.0 * at(i % w, i / w)).exp())
            .collect(),
        sky: vec![0.0; w * h],
    }
}

/// A frame of our own writing, in a scratch folder, and its size.
fn frame(what: &str) -> (crate::testing::Scratch, PathBuf, (usize, usize)) {
    let dir = crate::testing::scratch_dir(what);
    let file = dir.join("frame.dng");
    crate::testing::linear_dng(&file, 192, 128, "Greycard", "Depth Test");
    (dir, file, (192, 128))
}

fn ai_on(dir: &Path) -> Ai {
    let mut ai = Ai::for_test_on_disk(Store::at(dir.join("models")));
    ai.depth_by_test = Some(from_luma);
    ai
}

fn transient_on(dir: &Path, file: &Path) -> Ai {
    let input = crate::reduced::open_for_editor(file).unwrap();
    let mut ai = Ai::transient(file, input);
    ai.set_store_by_test(Store::at(dir.join("models")));
    ai.depth_by_test = Some(from_luma);
    ai
}

fn picture(w: usize, h: usize) -> WorkingImage {
    let mut image = WorkingImage::new(w, h);
    let c = WorkingImage::CHANNELS;
    for y in 0..h {
        for x in 0..w {
            for k in 0..3 {
                image.data[(y * w + x) * c + k] = 0.05 + 0.4 * x as f32 / w as f32;
            }
        }
    }
    image
}

/// The map is the stand-in's, snapped and brought to the raster's
/// size, in sixteen bits.
#[test]
fn the_map_is_sixteen_bits_at_the_rasters_size() {
    let (dir, file, size) = frame("depth-size");
    let mut ai = ai_on(&dir);
    let made = ai
        .depth_map(&file, size, &Edit::default(), 0, None)
        .unwrap();
    let (w, h, _) = depth_size(size);
    assert_eq!((made.map.width, made.map.height), (w, h));
    assert_eq!(w, RASTER_WIDTH);
    assert!(made.map.data().iter().any(|&v| v > 30000));
    crate::testing::remove_dir_retry(&dir);
}

/// What the model's picture does not depend on reruns nothing: the
/// tone, the white balance, the profile, the Detail section, a crop,
/// and a straighten all read the kept map; the lens correction, which
/// moves pixels, makes it again, from its own picture.
#[test]
fn only_the_lens_and_the_turns_rerun_the_model() {
    let (dir, file, size) = frame("depth-rerun");
    let mut ai = ai_on(&dir);
    let plain = Edit::default();
    let first = ai.depth_map(&file, size, &plain, 0, None).unwrap();
    let moved: Vec<(&str, Edit)> = vec![
        ("the tone", {
            let mut e = plain.clone();
            e.light.exposure = 1.3;
            e.light.tone.contrast = 0.4;
            e
        }),
        ("the white balance", {
            let mut e = plain.clone();
            e.white_balance = greycard_edit::WhiteBalance::Offset {
                mired: 30.0,
                tint: 5.0,
            };
            e
        }),
        ("the profile", {
            let mut e = plain.clone();
            e.camera.profile = greycard_edit::camera::ProfileChoice::Named("Another".into());
            e
        }),
        ("the Detail section", {
            let mut e = plain.clone();
            e.detail.enabled = true;
            e.detail.texture = 0.5;
            e
        }),
        ("a crop", {
            let mut e = plain.clone();
            e.geometry.crop = Some(greycard_edit::geometry::Crop::of([0.1, 0.1, 0.5, 0.5]));
            e
        }),
        ("a straighten", {
            let mut e = plain.clone();
            e.geometry.angle = 4.0;
            e
        }),
    ];
    for (what, edit) in &moved {
        let made = ai.depth_map(&file, size, edit, 0, None).unwrap();
        assert!(made.provider.is_none(), "{what} reran the model");
        assert!(Arc::ptr_eq(&made.map, &first.map), "{what}");
    }
    assert_eq!(ai.depth_runs(), 1);
    let mut lens = plain.clone();
    lens.lens.enabled = true;
    lens.lens.profile = false;
    lens.lens.manual = 0.4;
    let bent = ai.depth_map(&file, size, &lens, 0, None).unwrap();
    assert_eq!(ai.depth_runs(), 2, "the lens moves pixels");
    assert_ne!(bent.map.data(), first.map.data(), "from its own picture");
    let turned = ai.depth_map(&file, (128, 192), &plain, 1, None).unwrap();
    assert_eq!(ai.depth_runs(), 3, "a quarter turn");
    assert!(turned.provider.is_some());
    crate::testing::remove_dir_retry(&dir);
}

/// Two copies of one frame, their lens settings apart, made in turn by
/// one session (an export of both): each map is made from its own
/// picture and kept under its own key, whatever stamp the base had.
#[test]
fn two_copies_with_their_own_lens_get_their_own_maps() {
    let (dir, file, size) = frame("depth-copies");
    let mut ai = ai_on(&dir);
    let plain = Edit::default();
    let mut lens = plain.clone();
    lens.lens.enabled = true;
    lens.lens.profile = false;
    lens.lens.manual = 0.4;
    let a = ai.depth_map(&file, size, &plain, 0, None).unwrap();
    let b = ai.depth_map(&file, size, &lens, 0, None).unwrap();
    assert_ne!(a.map.data(), b.map.data());
    // Read back cold, each from its own slot.
    let mut cold = Ai::for_test_on_disk(Store::at(dir.join("models")));
    let ra = cold.depth_cached(&file, size, &plain, 0, None).unwrap();
    let rb = cold.depth_cached(&file, size, &lens, 0, None).unwrap();
    assert_eq!(ra.data(), a.map.data());
    assert_eq!(rb.data(), b.map.data());
    crate::testing::remove_dir_retry(&dir);
}

/// The key: the version names the slot, as the size and a fill's print
/// do; the key itself is the lens and the turns.
#[test]
fn the_maps_slot_is_the_version_the_size_and_the_fills() {
    let file = Path::new("/a/frame.dng");
    let slot = depth_slot(file, 0, (2048, 1365), None, DEPTH_VERSION);
    assert_ne!(depth_slot(file, 0, (2048, 1365), None, "depth-0"), slot);
    assert_ne!(depth_slot(file, 0, (2048, 1366), None, DEPTH_VERSION), slot);
    assert_ne!(
        depth_slot(file, 0, (2048, 1365), Some(7), DEPTH_VERSION),
        slot
    );
    assert_ne!(depth_slot(file, 1, (2048, 1365), None, DEPTH_VERSION), slot);
    let plain = Edit::default();
    let mut white = plain.clone();
    white.white_balance = greycard_edit::WhiteBalance::Offset {
        mired: 30.0,
        tint: 0.0,
    };
    white.noise.enabled = !white.noise.enabled;
    white.demosaic = Default::default();
    assert_eq!(
        Ai::depth_key(file, &plain, 0),
        Ai::depth_key(file, &white, 0)
    );
    let mut lens = plain.clone();
    lens.lens.enabled = !lens.lens.enabled;
    assert_ne!(
        Ai::depth_key(file, &plain, 0),
        Ai::depth_key(file, &lens, 0)
    );
}

/// A map made is a 16-bit grey PNG beside the rasters, read back by
/// the next session with no model, to the bit.
#[test]
fn a_map_comes_back_from_disk() {
    let (dir, file, size) = frame("depth-disk");
    let mut ai = ai_on(&dir);
    let edit = Edit::default();
    let made = ai.depth_map(&file, size, &edit, 0, None).unwrap();
    assert!(ai.depth_path_of(&file, &edit, 0, size).unwrap().is_file());
    let mut again = Ai::for_test_on_disk(Store::at(dir.join("models")));
    assert_eq!(
        again.depth_ready(&file, &edit, 0, Some(size)),
        Ready::Cached
    );
    assert_eq!(again.depth_ready(&file, &edit, 0, None), Ready::Cached);
    let read = again.depth_cached(&file, size, &edit, 0, None).unwrap();
    assert_eq!(read.data(), made.map.data());
    assert_eq!(again.depth_runs(), 0);
    crate::testing::remove_dir_retry(&dir);
}

/// Without the model in the store a map is not made and says so, and
/// the engine fetches nothing for it (the window offers the fetch):
/// the store is left as it was, its folder not even made. The shape
/// is offered, its model listed.
#[test]
fn without_the_model_the_map_is_said_missing_and_never_fetched() {
    let (dir, file, size) = frame("depth-missing");
    let models = dir.join("models");
    let store = Store::at(&models);
    assert!(depth_offered(Some(&store)) && depth_offered(None));
    let mut ai = Ai::for_test_on_disk(store.clone());
    let edit = Edit::default();
    assert_eq!(
        ai.depth_ready(&file, &edit, 0, Some(size)),
        Ready::NoModel(greycard_ai::DEPTH.name)
    );
    let why = ai.depth_map(&file, size, &edit, 0, None).err().unwrap();
    // Where ONNX Runtime is not to be had, that is the word, as for
    // every learned mask.
    assert!(
        why.contains("not downloaded") || greycard_ai::runtime::status().is_err(),
        "{why}"
    );
    assert!(!store.have(&greycard_ai::DEPTH));
    assert!(store.core_ml_path(&greycard_ai::DEPTH).is_none());
    assert!(!models.exists(), "nothing written to the store");
    crate::testing::remove_dir_retry(&dir);
}

/// `file` of `model` in `store` at its published length, which is all
/// `have` and `core_ml_path` go by.
fn place(store: &Store, model: &greycard_ai::Model, file: &greycard_ai::registry::File) {
    let path = store.path(model, file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::File::create(&path)
        .unwrap()
        .set_len(file.bytes)
        .unwrap();
}

/// A store holding the model's file has the map to make: ready to
/// make, not waiting on a model.
#[test]
fn a_store_holding_the_model_has_the_map_to_make() {
    let (dir, file, size) = frame("depth-to-make");
    let store = Store::at(dir.join("models"));
    place(&store, &greycard_ai::DEPTH, &greycard_ai::DEPTH.files[0]);
    assert!(store.have(&greycard_ai::DEPTH));
    let mut ai = Ai::for_test_on_disk(store);
    assert_eq!(
        ai.depth_ready(&file, &Edit::default(), 0, Some(size)),
        Ready::ToMake
    );
    crate::testing::remove_dir_retry(&dir);
}

/// A session loaded for Core ML before its fp16 file came (on a Mac
/// the file follows the model on a thread of its own) is held while
/// the file is awaited, and let go once it is here, so the next run
/// loads it on that file; once, as a denoiser tier is. On the CPU the
/// load never awaits the file, so the wait is set as a Core ML load
/// would set it.
#[test]
fn a_session_awaiting_its_fp16_file_loads_again_once_it_is_here() {
    let (dir, _, size) = frame("depth-fp16");
    let mut ai = ai_on(&dir);
    let store = ai.store.clone().unwrap();
    let made = |ai: &mut Ai, i: usize| {
        let file = dir.join(format!("frame-{i}.dng"));
        crate::testing::linear_dng(&file, 192, 128, "Greycard", "Depth Test");
        ai.depth_map(&file, size, &Edit::default(), 0, None)
            .unwrap();
    };
    ai.keep_depth(true);
    made(&mut ai, 0);
    assert_eq!(ai.depth_loads(), 1);
    assert!(!ai.depth_awaiting_fp16, "the CPU awaits nothing");
    ai.depth_awaiting_fp16 = true;
    made(&mut ai, 1);
    assert_eq!(ai.depth_loads(), 1, "still awaited: held");
    let fp16 = greycard_ai::registry::core_ml_file(&greycard_ai::DEPTH).unwrap();
    place(&store, &greycard_ai::DEPTH, fp16);
    assert!(store.core_ml_path(&greycard_ai::DEPTH).is_some());
    made(&mut ai, 2);
    assert_eq!(ai.depth_loads(), 2, "loaded again on it");
    assert!(!ai.depth_awaiting_fp16);
    made(&mut ai, 3);
    assert_eq!(ai.depth_loads(), 2, "once");
    crate::testing::remove_dir_retry(&dir);
}

/// The fills' print: what changes a fill's pixels moves it, nothing
/// else of the patch (its id); a fill not made yet, or none, gives
/// none.
#[test]
fn the_fills_print_is_what_changes_their_pixels() {
    let image = picture(8, 4);
    let print = |patches: Vec<Patch>, unmade: &[u64]| {
        let retouch = Retouch {
            enabled: true,
            patches,
        };
        fills_print(Retouched {
            retouch: &retouch,
            image: &image,
            unmade,
        })
        .map(|p| p.0)
    };
    let at = patch_at(1, 0.4, 0);
    let base = print(vec![at.clone()], &[]).unwrap();
    let renamed = Patch {
        id: 9,
        ..at.clone()
    };
    assert_eq!(print(vec![renamed], &[]), Some(base), "its id");
    assert_ne!(print(vec![patch_at(1, 0.5, 0)], &[]), Some(base), "moved");
    assert_ne!(
        print(vec![patch_at(1, 0.4, 2)], &[]),
        Some(base),
        "its seed"
    );
    assert_eq!(print(vec![at.clone()], &[1]), None, "not made");
    let heal = Patch {
        method: greycard_edit::retouch::Method::Heal,
        ..at
    };
    assert_eq!(print(vec![heal], &[]), None, "no fill");
}

/// Under made fills the map is made again once, with the fills'
/// pixels laid into the picture, and kept under their print; the
/// same fills read it again.
#[test]
fn a_map_is_made_again_under_its_fills() {
    let (dir, file, size) = frame("depth-fills");
    let mut ai = ai_on(&dir);
    let edit = Edit::default();
    let base = picture(96, 64);
    let mut patched = base.clone();
    for v in patched
        .data
        .iter_mut()
        .take(96 * 20 * WorkingImage::CHANNELS)
    {
        *v = 0.9;
    }
    let retouch = Retouch {
        enabled: true,
        patches: vec![patch_at(1, 0.4, 0)],
    };
    let fills = Fills {
        retouched: Retouched {
            retouch: &retouch,
            image: &patched,
            unmade: &[],
        },
        base: &base,
        edit: &edit,
        kind: greycard_render::finish::Source::default(),
    };
    let plain = ai.depth_map(&file, size, &edit, 0, None).unwrap();
    let under = ai.depth_map(&file, size, &edit, 0, Some(fills)).unwrap();
    assert_eq!(ai.depth_runs(), 2);
    assert_ne!(plain.map.data(), under.map.data(), "the fill laid in");
    ai.depth_map(&file, size, &edit, 0, Some(fills)).unwrap();
    assert_eq!(ai.depth_runs(), 2, "read again");

    // The transient render has its own cold cache. The mask sees the
    // fill, but lens blur must still see the original pixels.
    let answer = ai.develop_depth_cached(&file, &edit, 0).unwrap();
    let mut transient = transient_on(&dir.join("cold"), &file);
    std::fs::remove_file(&file).unwrap();
    let filled = transient
        .depth_map(&file, size, &edit, 0, Some(fills))
        .unwrap();
    assert_eq!(filled.map.data(), under.map.data());
    assert!(transient.develop_depth_cached(&file, &edit, 0).is_none());
    let unfilled = transient.develop_depth(&file, &edit, 0).unwrap();
    assert_eq!(*unfilled.map, *answer.map);
    assert_eq!(written(&dir.join("cold")), (0, 0));
    crate::testing::remove_dir_retry(&dir);
}

/// The reduced develop names the model a map wants while it has none,
/// is ready once the map is in the cache, and reads the window's own
/// map: a crop, a straighten, or a Detail change reads it still.
#[test]
fn the_thumbnails_read_the_windows_map() {
    let (dir, file, size) = frame("depth-reduced");
    let mut edit = Edit::default();
    let mut a = greycard_edit::Adjustment {
        id: 1,
        ..Default::default()
    };
    a.mask.components.push(greycard_edit::mask::Component {
        shape: greycard_edit::mask::Shape::DEPTH,
        ..Default::default()
    });
    edit.adjustments.push(a);
    assert!(crate::reduced::draws_learned(&edit));
    let mut reader = Ai::for_test_on_disk(Store::at(dir.join("models")));
    assert!(matches!(
        crate::reduced::masks_ready(&mut reader, &file, &edit, 0),
        Err(crate::reduced::Why::NoModel(_))
    ));
    let mut ai = ai_on(&dir);
    let made = ai.depth_map(&file, size, &edit, 0, None).unwrap();
    edit.geometry.angle = 3.0;
    edit.geometry.crop = Some(greycard_edit::geometry::Crop::of([0.1, 0.1, 0.6, 0.6]));
    edit.detail.enabled = true;
    edit.detail.clarity = 0.4;
    let mut reader = Ai::for_test_on_disk(Store::at(dir.join("models")));
    assert!(crate::reduced::masks_ready(&mut reader, &file, &edit, 0).is_ok());
    let full = (size.0 as u32, size.1 as u32);
    let rasters = crate::reduced::rasters(&mut reader, &file, &edit, 0, full).unwrap();
    assert_eq!(rasters.depth.unwrap().data(), made.map.data());
    crate::testing::remove_dir_retry(&dir);
}

/// What has a develop ask for the map again (through the masks'
/// settling, `worker::masks::to_ask_again`): the map the window holds
/// against the copy now open, a lens moved or new made fills; a white
/// balance or a crop does not, nor a map never given. A map made since
/// for another copy (an export's) changes nothing.
#[test]
fn a_map_is_stale_by_the_lens_and_the_fills_alone() {
    let (dir, file, size) = frame("depth-stale");
    let mut ai = ai_on(&dir);
    let plain = Edit::default();
    assert!(!ai.depth_stale(&file, &plain, 0, None), "none given");
    ai.depth_map(&file, size, &plain, 0, None).unwrap();
    ai.gave_depth(&file, &plain, 0, None);
    let mut white = plain.clone();
    white.white_balance = greycard_edit::WhiteBalance::Offset {
        mired: 30.0,
        tint: 0.0,
    };
    white.geometry.crop = Some(greycard_edit::geometry::Crop::of([0.1, 0.1, 0.5, 0.5]));
    assert!(!ai.depth_stale(&file, &white, 0, None));
    let mut lens = plain.clone();
    lens.lens.enabled = !lens.lens.enabled;
    assert!(ai.depth_stale(&file, &lens, 0, None));
    assert!(ai.depth_stale(&file, &plain, 0, Some(7)), "new fills");
    // Another copy's map made (an export): the window still holds the
    // plain one, and the lens copy still wants its own.
    ai.depth_map(&file, size, &lens, 0, None).unwrap();
    assert!(!ai.depth_stale(&file, &plain, 0, None));
    assert!(ai.depth_stale(&file, &lens, 0, None));
    crate::testing::remove_dir_retry(&dir);
}

/// With the model not in the store the map says so before anything is
/// read of the frame: a file that is not there is not opened.
#[test]
fn without_the_model_nothing_is_decoded() {
    let dir = crate::testing::scratch_dir("depth-no-decode");
    let mut ai = Ai::for_test_on_disk(Store::at(dir.join("models")));
    let gone = dir.join("not-there.dng");
    let why = ai
        .depth_map(&gone, (192, 128), &Edit::default(), 0, None)
        .err()
        .unwrap();
    assert!(!why.contains("picture"), "decoded: {why}");
    assert!(
        why.contains("not downloaded") || greycard_ai::runtime::status().is_err(),
        "{why}"
    );
    crate::testing::remove_dir_retry(&dir);
}

/// The thumbnails' masks of many frames (a paste) hold one session
/// while they are made, and let it go when they end.
#[test]
fn many_frames_kept_load_the_model_once() {
    let (dir, _, size) = frame("depth-many");
    let mut ai = ai_on(&dir);
    ai.keep_depth(true);
    for i in 0..3 {
        let file = dir.join(format!("frame-{i}.dng"));
        crate::testing::linear_dng(&file, 192, 128, "Greycard", "Depth Test");
        ai.depth_map(&file, size, &Edit::default(), 0, None)
            .unwrap();
    }
    assert_eq!((ai.depth_runs(), ai.depth_loads()), (3, 1));
    ai.keep_depth(false);
    let file = dir.join("frame-3.dng");
    crate::testing::linear_dng(&file, 192, 128, "Greycard", "Depth Test");
    ai.depth_map(&file, size, &Edit::default(), 0, None)
        .unwrap();
    assert_eq!(ai.depth_loads(), 2, "let go when they ended");
    crate::testing::remove_dir_retry(&dir);
}

/// The fills' print is the fill's own identity, not the picture's: a
/// base of other pixels (a white balance or a profile moved, or the
/// window's GPU base beside the export's CPU one) prints the same, so
/// none of them makes the map again; a fill made again with another
/// seed or by the other engine (`fast`) prints anew.
#[test]
fn the_fills_print_is_the_fills_own_identity() {
    let window = picture(64, 32);
    let mut export = window.clone();
    for v in export.data.iter_mut() {
        *v *= 1.07;
    }
    let print = |patch: Patch, image: &WorkingImage| {
        let retouch = Retouch {
            enabled: true,
            patches: vec![patch],
        };
        fills_print(Retouched {
            retouch: &retouch,
            image,
            unmade: &[],
        })
        .map(|p| p.0)
    };
    let made = patch_at(1, 0.4, 0);
    let base = print(made.clone(), &window);
    assert_eq!(print(made.clone(), &export), base, "the picture under it");
    assert_ne!(print(patch_at(1, 0.4, 1), &window), base, "another seed");
    let other_engine = Patch {
        fast: !made.fast,
        ..made
    };
    assert_ne!(print(other_engine, &window), base, "the other engine");
}

/// Two frames made, the queue then giving way to the editor (let go),
/// and the rest after: one load more, and the rest on it. A give-back
/// of the card (§421) lets a held session go as well.
#[test]
fn a_give_way_lets_the_session_go_and_the_rest_load_once() {
    let (dir, _, size) = frame("depth-give-way");
    let mut ai = ai_on(&dir);
    let made = |ai: &mut Ai, i: usize| {
        let file = dir.join(format!("frame-{i}.dng"));
        crate::testing::linear_dng(&file, 192, 128, "Greycard", "Depth Test");
        ai.depth_map(&file, size, &Edit::default(), 0, None)
            .unwrap();
    };
    ai.keep_depth(true);
    made(&mut ai, 0);
    made(&mut ai, 1);
    ai.keep_depth(false);
    assert_eq!(ai.depth_loads(), 1);
    ai.keep_depth(true);
    for i in 2..5 {
        made(&mut ai, i);
    }
    assert_eq!(ai.depth_loads(), 2, "one more for the rest");
    ai.drop_sessions();
    made(&mut ai, 5);
    assert_eq!(ai.depth_loads(), 3, "given back, loaded again");
    crate::testing::remove_dir_retry(&dir);
}

/// The map a Depth mask draws is the one the model's answer as given
/// makes, to the bit, whether or not its answer is kept beside it:
/// keeping the answer changes nothing the mask reads.
#[test]
fn keeping_the_answer_leaves_the_masks_map_as_it_was() {
    let (dir, file, size) = frame("depth-answer-mask");
    let mut ai = ai_on(&dir);
    let edit = Edit::default();
    let made = ai.depth_map(&file, size, &edit, 0, None).unwrap();
    let picture = ai.depth_picture(&file, &edit, 0).unwrap();
    let (w, h, _) = depth_size(size);
    let by_hand = map_of(&from_luma(&picture), &picture, w, h).unwrap();
    assert_eq!(made.map.data(), &by_hand[..]);
    // Not the map of the answer through half floats, which would move
    // a mask's edge by a few levels.
    let rounded = map_of(&from_luma(&picture).through_f16(), &picture, w, h).unwrap();
    assert_ne!(by_hand, rounded, "the stand-in's answer is not f16 already");
    crate::testing::remove_dir_retry(&dir);
}

/// The files under the mask cache: each depth map and each answer.
fn written(dir: &Path) -> (usize, usize) {
    let names: Vec<String> = std::fs::read_dir(dir.join("masks"))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    let answers = names.iter().filter(|n| n.ends_with(".answer.png")).count();
    let maps = names.iter().filter(|n| n.ends_with(".png")).count() - answers;
    (maps, answers)
}

#[test]
fn transient_depth_reads_hits_and_keeps_misses_in_memory() {
    let (dir, file, size) = frame("transient-depth");
    let edit = Edit::default();
    let mut normal = ai_on(&dir);
    let original = normal.depth_map(&file, size, &edit, 0, None).unwrap();
    let answer = normal.develop_depth_cached(&file, &edit, 0).unwrap();

    let mut ai = transient_on(&dir, &file);
    let hit = ai.depth_map(&file, size, &edit, 0, None).unwrap();
    assert_eq!(hit.map.data(), original.map.data());
    let hit = ai.develop_depth_cached(&file, &edit, 0).unwrap();
    assert_eq!(*hit.map, *answer.map);
    assert_eq!(ai.depth_runs(), 0);

    let made = ai.depth_map(&file, size, &edit, 2, None).unwrap();
    assert!(made.map.data().iter().any(|&v| v > 30000));
    let answer = ai.develop_depth_cached(&file, &edit, 2).unwrap();
    assert_eq!(*ai.develop_depth(&file, &edit, 2).unwrap().map, *answer.map);
    assert_eq!(ai.depth_runs(), 1);
    assert_eq!(written(&dir), (1, 1), "only the original map and answer");

    let other = dir.join("other.dng");
    std::fs::copy(&file, &other).unwrap();
    assert!(ai.depth_map(&other, size, &edit, 0, None).is_err());
    ai.forget(Some(file.clone()));
    assert!(ai.depth_map(&file, size, &edit, 2, None).is_err());
    assert_eq!(ai.depth_runs(), 1, "no stale input or fallback decode");
    assert_eq!(written(&dir), (1, 1));
}

/// A Depth mask's run writes its map alone: the answer it held in
/// memory goes to disk only once a develop asks for it, and never one
/// made under fills.
#[test]
fn a_masks_run_writes_no_answer_until_a_develop_asks() {
    let (dir, file, size) = frame("depth-answer-asked");
    let mut ai = ai_on(&dir);
    let edit = Edit::default();
    ai.depth_map(&file, size, &edit, 0, None).unwrap();
    assert_eq!(written(&dir), (1, 0), "the map alone");
    let given = ai.develop_depth_cached(&file, &edit, 0).expect("held");
    assert_eq!(ai.depth_runs(), 1, "no run for it");
    assert_eq!(written(&dir), (1, 1), "written at the develop's ask");
    ai.develop_depth_cached(&file, &edit, 0).unwrap();
    assert_eq!(written(&dir), (1, 1), "once");
    let seen = ai.depth_picture(&file, &edit, 0).unwrap();
    let mut cold = Ai::for_test_on_disk(Store::at(dir.join("models")));
    let read = cold.depth_answer_cached(&file, &edit, 0).unwrap();
    assert_eq!(*read.1, from_luma(&seen).through_f16());
    assert_eq!(*read.2, *given.map);
    assert_eq!(cold.depth_runs(), 0);
    // Its own slot: the map's scan by key is not fooled by it.
    std::fs::remove_file(ai.depth_path_of(&file, &edit, 0, size).unwrap()).unwrap();
    assert_ne!(cold.depth_ready(&file, &edit, 0, None), Ready::Cached);
    // A map made under fills holds no answer: the develop's is the
    // unfilled picture's.
    let base = picture(96, 64);
    let mut patched = base.clone();
    for v in patched
        .data
        .iter_mut()
        .take(96 * 20 * WorkingImage::CHANNELS)
    {
        *v = 0.9;
    }
    let retouch = Retouch {
        enabled: true,
        patches: vec![patch_at(1, 0.4, 0)],
    };
    let fills = Fills {
        retouched: Retouched {
            retouch: &retouch,
            image: &patched,
            unmade: &[],
        },
        base: &base,
        edit: &edit,
        kind: greycard_render::finish::Source::default(),
    };
    let (dir2, file2, _) = frame("depth-answer-filled");
    let mut ai = ai_on(&dir2);
    ai.depth_map(&file2, size, &edit, 0, Some(fills)).unwrap();
    assert!(ai.develop_depth_cached(&file2, &edit, 0).is_none());
    assert_eq!(written(&dir2), (1, 0));
    crate::testing::remove_dir_retry(&dir);
    crate::testing::remove_dir_retry(&dir2);
}

/// A develop's run on a frame with no Depth mask writes the answer and
/// makes no map.
#[test]
fn a_develops_run_makes_no_map() {
    let (dir, file, _) = frame("depth-answer-no-map");
    let mut ai = ai_on(&dir);
    ai.develop_depth(&file, &Edit::default(), 0).unwrap();
    assert_eq!(written(&dir), (0, 1));
    crate::testing::remove_dir_retry(&dir);
}

/// A cache from before the answer was kept: the map there, no answer
/// beside it. The mask reads its map as before, no run; a develop that
/// wants the answer runs the model once for it, leaves the map's file
/// as it was, and is read from then on.
#[test]
fn a_cache_without_the_answer_runs_the_model_once_for_it() {
    let (dir, file, size) = frame("depth-answer-old");
    let edit = Edit::default();
    let mut ai = ai_on(&dir);
    ai.depth_map(&file, size, &edit, 0, None).unwrap();
    let map_path = ai.depth_path_of(&file, &edit, 0, size).unwrap();
    let map_bytes = std::fs::read(&map_path).unwrap();
    let mut old = ai_on(&dir);
    assert!(old.depth_map(&file, size, &edit, 0, None).is_ok());
    assert_eq!(old.depth_runs(), 0, "the mask reads its map");
    assert!(old.depth_answer_cached(&file, &edit, 0).is_none());
    assert!(old.develop_depth_cached(&file, &edit, 0).is_none());
    let given = old.develop_depth(&file, &edit, 0).unwrap();
    assert_eq!(old.depth_runs(), 1, "once, for the answer");
    assert_eq!(std::fs::read(&map_path).unwrap(), map_bytes, "the map kept");
    assert_eq!(written(&dir), (1, 1));
    let again = old.develop_depth(&file, &edit, 0).unwrap();
    assert_eq!(old.depth_runs(), 1, "read from then on");
    assert!(Arc::ptr_eq(&given.map, &again.map));
    let mut cold = ai_on(&dir);
    assert_eq!(cold.develop_depth_cached(&file, &edit, 0), Some(given));
    crate::testing::remove_dir_retry(&dir);
}

/// A corrupt or misshapen answer on disk reads as none, never a panic,
/// and the develop runs the model for it again.
#[test]
fn a_bad_answer_on_disk_is_none() {
    let (dir, file, _) = frame("depth-answer-bad");
    let edit = Edit::default();
    let mut ai = ai_on(&dir);
    ai.develop_depth(&file, &edit, 0).unwrap();
    let path = ai.answer_path_of(&file, &edit, 0).unwrap();
    // Three rows: not two whole planes.
    write_raster16(&path, 3, &[0u16; 3 * 7]);
    let mut cold = ai_on(&dir);
    assert!(cold.depth_answer_cached(&file, &edit, 0).is_none());
    std::fs::write(&path, b"not a png").unwrap();
    assert!(cold.depth_answer_cached(&file, &edit, 0).is_none());
    cold.develop_depth(&file, &edit, 0).unwrap();
    assert_eq!(cold.depth_runs(), 1);
    crate::testing::remove_dir_retry(&dir);
}

/// The develop's depth is the disparity of the answer, keyed as the
/// map is: what moves the map (the lens, the turns) gives another;
/// what does not (a tone, a crop, a straighten) the same.
#[test]
fn the_develops_depth_is_keyed_as_the_map_is() {
    let (dir, file, _) = frame("depth-develop-key");
    let mut ai = ai_on(&dir);
    let plain = Edit::default();
    let given = ai.develop_depth(&file, &plain, 0).unwrap();
    let kept = ai.depth_answer_cached(&file, &plain, 0).unwrap();
    assert_eq!(*given.map, kept.1.disparity());
    let mut moved = plain.clone();
    moved.light.exposure = 1.0;
    moved.geometry.angle = 3.0;
    moved.geometry.crop = Some(greycard_edit::geometry::Crop::of([0.1, 0.1, 0.5, 0.5]));
    assert_eq!(
        ai.develop_depth_cached(&file, &moved, 0),
        Some(given.clone())
    );
    let mut lens = plain.clone();
    lens.lens.enabled = true;
    lens.lens.profile = false;
    lens.lens.manual = 0.4;
    assert!(ai.develop_depth_cached(&file, &lens, 0).is_none());
    let turned = ai.develop_depth(&file, &plain, 1).unwrap();
    assert_ne!(turned, given);
    assert!(
        turned.map.height > turned.map.width,
        "turned with the frame"
    );
    assert_eq!(ai.depth_runs(), 2);
    crate::testing::remove_dir_retry(&dir);
}

/// Without the model the develop's depth says why, in the Depth mask's
/// words, and fetches nothing. An answer the model cannot give is kept
/// as failed until the key moves; a run refused for the card's room is
/// not, and runs again when asked.
#[test]
fn the_develops_depth_keeps_only_failures_that_would_come_again() {
    let (dir, file, _) = frame("depth-develop-missing");
    let models = dir.join("models");
    let mut ai = Ai::for_test_on_disk(Store::at(&models));
    let edit = Edit::default();
    let why = ai.develop_depth_missing(&file, &edit, 0).expect("missing");
    assert!(
        why.contains("not downloaded") || greycard_ai::runtime::status().is_err(),
        "{why}"
    );
    let err = ai.develop_depth(&file, &edit, 0).unwrap_err();
    assert_eq!(err, why);
    assert!(!models.exists(), "nothing fetched");
    // Refused for the card: not kept, and made when asked again.
    let mut ai = ai_on(&dir);
    assert_eq!(ai.develop_depth_missing(&file, &edit, 0), None);
    ai.depth_short_by_test = 1;
    assert!(ai.develop_depth(&file, &edit, 0).is_err());
    assert_eq!(ai.develop_depth_missing(&file, &edit, 0), None, "not kept");
    ai.take_short();
    ai.take_mask_short();
    assert!(ai.develop_depth(&file, &edit, 0).is_ok(), "asked again");
    // An answer the model cannot give: kept, not run again, until the
    // key moves.
    let mut bad = ai_on(&dir);
    bad.depth_by_test = Some(|rgb| {
        let mut raw = from_luma(rgb);
        raw.depth[0] = f32::NAN;
        raw
    });
    let mut lens = edit.clone();
    lens.lens.enabled = true;
    lens.lens.profile = false;
    lens.lens.manual = 0.3;
    let why = bad.develop_depth(&file, &lens, 0).unwrap_err();
    assert_eq!(bad.develop_depth_missing(&file, &lens, 0), Some(why));
    let mut other = lens.clone();
    other.lens.manual = 0.2;
    assert_eq!(bad.develop_depth_missing(&file, &other, 0), None);
    crate::testing::remove_dir_retry(&dir);
}

/// The AF area is read once a file, turn, and map's shape: a map of
/// another aspect over the same file and turn reads it again, against
/// that aspect.
#[test]
fn the_af_area_is_kept_by_the_maps_shape() {
    let (dir, file, _) = frame("depth-af-aspect");
    let mut ai = ai_on(&dir);
    let wide = greycard_ai::Mask::new(6, 4, vec![0.5; 24]);
    let tall = greycard_ai::Mask::new(4, 6, vec![0.5; 24]);
    let kept = |ai: &Ai| {
        ai.depth_af
            .as_ref()
            .map(|(_, t, a, _)| (*t, f32::from_bits(*a)))
    };
    ai.af_of(&file, 0, &wide);
    assert_eq!(kept(&ai), Some((0, 1.5)));
    ai.af_of(&file, 0, &tall);
    assert_eq!(
        kept(&ai),
        Some((0, 4.0 / 6.0)),
        "read again for the other shape"
    );
    crate::testing::remove_dir_retry(&dir);
}
