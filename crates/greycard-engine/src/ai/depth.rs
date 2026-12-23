//! The frame's depth map, which every Depth shape on the frame reads
//! (and a lens blur will): one per frame, made by greycard-ai's DA3
//! wrapper and kept, in memory and on disk, as the learned rasters
//! are, at sixteen bits.
//!
//! **What the model sees.** Depth hardly depends on color, so the map
//! is made on a picture of the frame that no color or tone setting
//! moves ([`depth_edit`]): the reduced develop at the camera's white
//! balance, its default profile, the default demosaic and noise, no
//! highlight fill, under the default tone, with the edit's lens
//! correction alone (it moves pixels), at the frame's quarter turns
//! and in the masks' geometry, no more than the models' 2048 on its
//! long side. That one picture is the model's input and the guide its
//! map's edge is snapped to. Made again under the frame's made fills
//! ([`Fills`]): their pixels laid into it.
//!
//! **What it is kept by** ([`Ai::depth_key`]): the file, the lens
//! correction (with the lens database's identity where profiles are
//! read), the quarter turns, the raster's size, [`DEPTH_VERSION`], and
//! the made fills' print. Not the white balance, the profile, the
//! noise, the demosaic, the highlight fill, the geometry, the crop,
//! the Detail section, or any look: none of them reruns the model, and
//! the window and an export read one map (the thumbnails' is made
//! without the fills, [`fills_print`]).
//!
//! **The run.** Asked for the card's room first as every learned mask
//! is ([`MaskModel::Depth`]), and only once the model and the runtime
//! are known to be here, before making the model's picture. The window's map
//! loads the model, runs it once, and lets it go (1.3 GB on the card).
//! An export set, and the thumbnails' masks made frame after frame,
//! keep the session for their frames (a load a frame, and a Core ML
//! compile a frame on a Mac, is too much) and let it go when they end
//! ([`Ai::set_patience`], [`Ai::keep_depth`]); a frame of another input size loads it
//! again where the session is fixed to one ([`greycard_ai::Depth::takes`]).

use greycard_ai::depth as da3;
use greycard_edit::brush::Raster16;
use greycard_edit::key::DEPTH_VERSION;

use super::*;

/// A depth map made, and how.
pub struct DepthMade {
    pub map: Arc<Raster16>,
    /// None when it came from the cache.
    pub provider: Option<Provider>,
    pub seconds: f64,
}

/// The map of one frame kept in memory: its key, the fills' print it
/// was made under, its size, and the map.
pub(super) type KeptDepth = (Print, Option<u64>, (usize, usize), Arc<Raster16>);

/// The model's answer for one frame kept in memory: its key, the answer
/// through half floats ([`da3::Raw::through_f16`]), and its disparity
/// ([`da3::Raw::disparity`]), made once. Always the picture's without
/// the frame's Fill patches laid in.
pub(super) type KeptAnswer = (Print, Arc<da3::Raw>, Arc<greycard_ai::Mask>);

/// The made fills a map is made again under: the frame's base with
/// its retouch applied, and the base it was applied to, both under the
/// edit they were developed by, so the patches' pixels can be found
/// and laid into the picture the model sees.
#[derive(Clone, Copy)]
pub struct Fills<'a> {
    pub retouched: Retouched<'a>,
    pub base: &'a WorkingImage,
    pub edit: &'a Edit,
    pub kind: greycard_render::finish::Source,
}

/// What of an edit and a turn a map was made for, as the window can
/// tell it of the copy open: the copy (the version of the file, none
/// for the file's own line), the lens correction, and the quarter
/// turns. The fills and the lens database the worker answers for,
/// asking again when they move ([`Ai::depth_stale`]).
#[derive(Debug, Clone, PartialEq)]
pub struct DepthFor {
    pub copy: Option<Arc<str>>,
    pub lens: greycard_edit::Lens,
    pub turn: u8,
}

impl DepthFor {
    pub fn of(copy: Option<Arc<str>>, edit: &Edit, turn: u8) -> Self {
        Self {
            copy,
            lens: edit.lens.clone(),
            turn: turn % 4,
        }
    }
}

/// The edit the model's picture is developed under: the default but
/// for the lens correction, which moves pixels.
pub fn depth_edit(edit: &Edit) -> Edit {
    Edit {
        lens: edit.lens.clone(),
        ..Edit::default()
    }
}

/// The map in sixteen bits at `width` by `height` from the model's
/// answer `raw` on `picture` (its luma the guide): normalized
/// ([`da3::Raw::normalized`]), brought to the picture's size and
/// snapped to its edges ([`da3::upsample`]), then to the raster's.
pub fn map_of(
    raw: &da3::Raw,
    picture: &Rgb8,
    width: usize,
    height: usize,
) -> Result<Vec<u16>, String> {
    let map = raw.normalized();
    let luma = picture.luma();
    let edged =
        da3::upsample(&map, &luma, picture.width, picture.height).map_err(|e| e.to_string())?;
    let sized = if (edged.width, edged.height) == (width, height) {
        edged
    } else {
        edged.resampled(width, height)
    };
    Ok(da3::to_u16(&sized))
}

/// The print of the Fill patches of `retouched` and how many, when
/// there are some and each is made: what each patch asks of its fill
/// (its strokes, size, edge, seed, and engine choice), its opacity,
/// the fill models, and the fills' version. Not its id, and nothing of
/// the picture, so the window's and the export's prints agree. It is
/// less than the fill cache keys a made fill by, which takes the
/// region, the window, the picture's size, the crop's hidden pixels,
/// and the headroom too, and a print of the picture under the fill
/// (`fill_disk::fill_slot`, `Ai::fill_in_memory`): a white balance, a
/// crop, or a headroom moved makes the fill again with new pixels, and
/// the map keeps the old fill's until something else makes it again.
/// That is the trade we accept: depth hardly reads the fill's pixels,
/// and a rerun of the model for each is not worth it. The thumbnails
/// make and read their map with no fills at all (`masks_for`,
/// `reduced::rasters`), so a frame with fills has a map without
/// them there. One still unmade leaves the map as it was: the picture
/// there is the base's.
pub fn fills_print(r: Retouched<'_>) -> Option<(u64, usize)> {
    if !r.retouch.enabled {
        return None;
    }
    let fills: Vec<&Patch> = r
        .retouch
        .patches
        .iter()
        .filter(|p| p.method == greycard_edit::retouch::Method::Fill)
        .collect();
    if fills.is_empty() || fills.iter().any(|p| r.unmade.contains(&p.id)) {
        return None;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (
        super::fill_disk::FILL_VERSION,
        greycard_ai::FILL.id,
        greycard_ai::REMOVE.id,
        greycard_ai::REMOVE_FAST.id,
    )
        .hash(&mut h);
    for p in &fills {
        let text = serde_json::to_string(&(
            &p.points, p.radius, p.feather, p.opacity, p.seed, p.remove, p.fast, &p.more,
        ))
        .unwrap_or_default();
        text.hash(&mut h);
    }
    Some((h.finish(), fills.len()))
}

/// `picture` with the pixels the made fills changed laid in: where the
/// retouched base, finished as the base is under its own edit, differs
/// from the base, its pixel, brought to the picture's size by nearest
/// texel. The fill's color is the edit's white balance, not the
/// camera's; depth hardly reads color, and the place is what matters.
fn laid_in(picture: &mut Rgb8, fills: Fills<'_>) {
    let trimmed = crate::mask_base::base_edit(fills.edit, crate::mask_base::Size::Full);
    let base = preview(fills.base, &trimmed, fills.kind);
    let patched = preview(fills.retouched.image, &trimmed, fills.kind);
    if (base.width, base.height) != (patched.width, patched.height) {
        return;
    }
    let (w, h) = (picture.width, picture.height);
    for y in 0..h {
        let sy = (y * patched.height / h).min(patched.height - 1);
        for x in 0..w {
            let sx = (x * patched.width / w).min(patched.width - 1);
            let s = (sy * patched.width + sx) * 3;
            if base.data[s..s + 3] != patched.data[s..s + 3] {
                let d = (y * w + x) * 3;
                picture.data[d..d + 3].copy_from_slice(&patched.data[s..s + 3]);
            }
        }
    }
}

impl Ai {
    /// What the map of the frame at `file` under `edit` at `turn` is
    /// kept by, but its size and fills: the reduced develop's print of
    /// [`depth_edit`], which takes the file, the lens correction (and
    /// the lens database where profiles are read), and the turns, and
    /// nothing else of the edit.
    pub fn depth_key(file: &Path, edit: &Edit, turn: u8) -> Print {
        crate::mask_base::print(
            Some(file),
            &depth_edit(edit),
            turn,
            crate::mask_base::Size::Reduced,
        )
    }

    /// Where the map lives on disk: beside the learned rasters, in a
    /// slot named by the file, the model, [`DEPTH_VERSION`], the turns,
    /// the size, and the fills, its key in its name.
    fn depth_path(
        &self,
        file: &Path,
        key: Print,
        turn: u8,
        size: (usize, usize),
        under: Option<u64>,
    ) -> Option<PathBuf> {
        if !self.disk {
            return None;
        }
        let root = self.masks_root.clone()?;
        let file = crate::mask_base::canonical(file);
        let slot = depth_slot(&file, turn, size, under, DEPTH_VERSION);
        Some(root.join(format!("{slot:016x}-{:016x}.png", key.hash)))
    }

    /// Where the map of `file` under `edit` is kept: for a test.
    #[cfg(any(test, feature = "testing"))]
    pub fn depth_path_of(
        &self,
        file: &Path,
        edit: &Edit,
        turn: u8,
        frame: (usize, usize),
    ) -> Option<PathBuf> {
        let (w, h, _) = depth_size(frame);
        self.depth_path(file, Self::depth_key(file, edit, turn), turn, (w, h), None)
    }

    /// Whether the map of the frame at `file` under `edit` at `turn`
    /// can be had, asked before anything is decoded: on disk (at
    /// `frame`'s raster size, or any where the frame is not known), or
    /// to make with the model in the store, or not until it is there.
    pub fn depth_ready(
        &mut self,
        file: &Path,
        edit: &Edit,
        turn: u8,
        frame: Option<(usize, usize)>,
    ) -> Ready {
        let key = Self::depth_key(file, edit, turn);
        let there = match frame {
            Some(frame) => {
                let (w, h, _) = depth_size(frame);
                self.depth_path(file, key, turn, (w, h), None)
                    .is_some_and(|p| p.is_file())
            }
            None => self.depth_on_disk(file, key, turn),
        };
        if there {
            Ready::Cached
        } else if self
            .store
            .as_ref()
            .is_some_and(|s| s.have(&greycard_ai::DEPTH))
        {
            Ready::ToMake
        } else {
            Ready::NoModel(greycard_ai::DEPTH.name)
        }
    }

    /// Whether any map of `key` is on disk, whatever its size: the
    /// file's name ends in the key.
    fn depth_on_disk(&self, file: &Path, key: Print, turn: u8) -> bool {
        let Some(probe) = self.depth_path(file, key, turn, (RASTER_WIDTH, 1), None) else {
            return false;
        };
        let (Some(dir), tail) = (probe.parent(), format!("-{:016x}.png", key.hash)) else {
            return false;
        };
        std::fs::read_dir(dir).is_ok_and(|entries| {
            entries
                .flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with(&tail))
        })
    }

    /// The map of `file` under `edit` at `turn` and fills `under` was
    /// given to the window: what [`Ai::depth_stale`] goes by.
    pub fn gave_depth(&mut self, file: &Path, edit: &Edit, turn: u8, under: Option<u64>) {
        self.depth_given = Some((Self::depth_key(file, edit, turn), under));
    }

    /// Whether the map the window was given is not the one of the frame
    /// at `file` under `edit` at `turn` and fills `under`: none given,
    /// nothing to make again. Not the map last made, which an export
    /// of another copy may have made since.
    pub fn depth_stale(&self, file: &Path, edit: &Edit, turn: u8, under: Option<u64>) -> bool {
        self.depth_given
            .as_ref()
            .is_some_and(|(k, u)| *k != Self::depth_key(file, edit, turn) || *u != under)
    }

    /// Whether the model can run here, asked before making its picture:
    /// its file in the store and the runtime to run it.
    fn depth_runs_here(&self) -> Result<(), String> {
        #[cfg(any(test, feature = "testing"))]
        if self.depth_by_test.is_some() {
            return Ok(());
        }
        if !self
            .store
            .as_ref()
            .is_some_and(|s| s.have(&greycard_ai::DEPTH))
        {
            return Err(format!(
                "the {} model is not downloaded",
                greycard_ai::DEPTH.name
            ));
        }
        greycard_ai::runtime::status()
            .map(|_| ())
            .map_err(|why| why.to_string())
    }

    /// The map from the cache alone: in memory, else its slot on disk
    /// (and kept). No model loads or runs.
    pub fn depth_cached(
        &mut self,
        file: &Path,
        frame: (usize, usize),
        edit: &Edit,
        turn: u8,
        under: Option<u64>,
    ) -> Option<Arc<Raster16>> {
        let key = Self::depth_key(file, edit, turn);
        let (width, height, aspect) = depth_size(frame);
        if let Some((k, u, size, map)) = &self.depth
            && *k == key
            && *u == under
            && *size == (width, height)
        {
            return Some(map.clone());
        }
        let path = self.depth_path(file, key, turn, (width, height), under)?;
        let data = read_raster16(&path, width, height)?;
        let map = Arc::new(Raster16::from_data(aspect, width, data));
        self.depth = Some((key, under, (width, height), map.clone()));
        Some(map)
    }

    /// The frame's depth map: from the cache when it was made for this
    /// key, else made, the model on the frame's picture as the module
    /// says, then kept. `frame` is the full develop's size, turned,
    /// which the raster's size follows; `fills`, the frame's made
    /// fills, which it is made again under. A run on the picture without
    /// fills holds the model's answer in memory too, for a develop that
    /// asks next ([`Ai::develop_depth_cached`]), but writes it nowhere:
    /// only a develop's ask puts it on disk.
    pub fn depth_map(
        &mut self,
        file: &Path,
        frame: (usize, usize),
        edit: &Edit,
        turn: u8,
        fills: Option<Fills<'_>>,
    ) -> Result<DepthMade, String> {
        let under = fills.and_then(|f| fills_print(f.retouched)).map(|p| p.0);
        if let Some(map) = self.depth_cached(file, frame, edit, turn, under) {
            return Ok(DepthMade {
                map,
                provider: None,
                seconds: 0.0,
            });
        }
        self.depth_runs_here()?;
        let start = Instant::now();
        let mut picture = self.depth_picture(file, edit, turn)?;
        if let Some(f) = fills.filter(|_| under.is_some()) {
            laid_in(&mut picture, f);
        }
        let (width, height, aspect) = depth_size(frame);
        let (raw, provider) = self.depth_run(&picture)?;
        // The map from the answer as the model gave it, not through half
        // floats: the Depth mask's as before.
        let data = map_of(&raw, &picture, width, height)?;
        let key = Self::depth_key(file, edit, turn);
        if !self.transient
            && let Some(path) = self.depth_path(file, key, turn, (width, height), under)
        {
            write_raster16(&path, height, &data);
        }
        let map = Arc::new(Raster16::from_data(aspect, width, data));
        self.depth = Some((key, under, (width, height), map.clone()));
        if under.is_none() {
            self.hold_answer(file, key, turn, raw, false);
        }
        Ok(DepthMade {
            map,
            provider: Some(provider),
            seconds: start.elapsed().as_secs_f64(),
        })
    }

    /// The model's `raw` answer of the frame at `file` (its `key`, at
    /// `turn`) held in memory through half floats, with its disparity,
    /// and written to its own slot on disk when `write`: a develop
    /// asked for it.
    fn hold_answer(
        &mut self,
        file: &Path,
        key: Print,
        turn: u8,
        raw: da3::Raw,
        write: bool,
    ) -> KeptAnswer {
        let raw = raw.through_f16();
        let disparity = Arc::new(raw.disparity());
        let kept = (key, Arc::new(raw), disparity);
        self.depth_answer = Some((kept.clone(), false));
        if write {
            self.write_answer(file, turn);
        }
        kept
    }

    /// The answer held in memory, of the frame at `file` at `turn`,
    /// written to its slot, once.
    fn write_answer(&mut self, file: &Path, turn: u8) {
        if self.transient {
            return;
        }
        let Some(((key, raw, _), written)) = &self.depth_answer else {
            return;
        };
        if *written {
            return;
        }
        let (key, raw) = (*key, raw.clone());
        if let Some(path) = self.answer_path(file, key, turn)
            && let Some(bits) = raw.to_f16_bits()
        {
            write_raster16(&path, 2 * raw.height, &bits);
        }
        if let Some((_, written)) = &mut self.depth_answer {
            *written = true;
        }
    }

    /// The model's answer of the frame at `file` under `edit` at
    /// `turn`, from the cache alone: in memory, else its slot on disk
    /// (and kept). None where it was never kept, a cache from before it
    /// was among them. No model loads or runs.
    pub fn depth_answer_cached(
        &mut self,
        file: &Path,
        edit: &Edit,
        turn: u8,
    ) -> Option<KeptAnswer> {
        let key = Self::depth_key(file, edit, turn);
        if let Some((kept, _)) = &self.depth_answer
            && kept.0 == key
        {
            return Some(kept.clone());
        }
        let path = self.answer_path(file, key, turn)?;
        let raw = read_answer(&path)?;
        let disparity = Arc::new(raw.disparity());
        let kept = (key, Arc::new(raw), disparity);
        self.depth_answer = Some((kept.clone(), true));
        Some(kept)
    }

    /// The frame's depth for a develop stage ([`crate::stages::DepthRef`]),
    /// from the cache alone: the disparity of the model's answer kept in
    /// memory or on disk for the frame at `file` under `edit` at `turn`.
    /// One a Depth mask's run held in memory is written now, the
    /// develop's ask being what it is kept on disk for. No model runs.
    ///
    /// It is the frame's without its Fill patches laid in: the window's
    /// first round asks before its retouch has run. Decided for L3: the
    /// develop's depth is to be keyed on the fills' print, as the mask's
    /// map is, with the unfilled answer standing in for the first
    /// picture until the filled one is made.
    pub fn develop_depth_cached(
        &mut self,
        file: &Path,
        edit: &Edit,
        turn: u8,
    ) -> Option<crate::stages::DepthRef> {
        let kept = self.depth_answer_cached(file, edit, turn)?;
        self.write_answer(file, turn);
        let af = self.af_of(file, turn, &kept.2);
        Some(depth_ref(&kept, af))
    }

    /// The AF area of the file at `file` at `turn` over its depth map
    /// `map`, read once a file, turn, and map's shape ([`af_area`]).
    fn af_of(&mut self, file: &Path, turn: u8, map: &greycard_ai::Mask) -> Option<[f32; 4]> {
        let aspect = map.width as f32 / map.height.max(1) as f32;
        if let Some((f, t, a, af)) = &self.depth_af
            && f == file
            && *t == turn % 4
            && *a == aspect.to_bits()
        {
            return *af;
        }
        let af = af_area(file, turn, aspect);
        self.depth_af = Some((file.to_path_buf(), turn % 4, aspect.to_bits(), af));
        af
    }

    /// [`Ai::develop_depth_cached`], made where it is not: the model run
    /// on the frame's picture as for the Depth mask's map, the answer
    /// alone kept (no map is made for a frame that may have no Depth
    /// mask). A failure that would come again (no model or runtime, a
    /// picture that will not develop, an answer the model cannot give)
    /// is kept by the key, and said by [`Ai::develop_depth_missing`]
    /// until the key moves; a run refused for the card's room is not,
    /// and is asked again once the card is given back.
    pub fn develop_depth(
        &mut self,
        file: &Path,
        edit: &Edit,
        turn: u8,
    ) -> Result<crate::stages::DepthRef, String> {
        if let Some(d) = self.develop_depth_cached(file, edit, turn) {
            return Ok(d);
        }
        let key = Self::depth_key(file, edit, turn);
        let mut run = || -> Result<KeptAnswer, String> {
            self.depth_runs_here()?;
            let picture = self.depth_picture(file, edit, turn)?;
            let (raw, _) = self.depth_run(&picture)?;
            Ok(self.hold_answer(file, key, turn, raw, true))
        };
        match run() {
            Ok(kept) => {
                let af = self.af_of(file, turn, &kept.2);
                Ok(depth_ref(&kept, af))
            }
            Err(why) => {
                if self.mask_short || self.short.is_some() {
                    tracing::info!("the depth map: {why}; asked again once the card is given back");
                } else {
                    self.depth_failed = Some((key, why.clone(), false));
                }
                Err(why)
            }
        }
    }

    /// The develop's depth of the frame at `file` under `edit` at `turn`
    /// refused for the card's room twice in one round, the card given
    /// back between: kept as failed with `why`, so a develop after it
    /// says so and asks no round (each would load the model twice
    /// again), until the frame is opened again or a later give-back
    /// frees the card ([`Ai::depth_card_freed`]).
    pub fn depth_stayed_short(&mut self, file: &Path, edit: &Edit, turn: u8, why: String) {
        self.depth_failed = Some((Self::depth_key(file, edit, turn), why, true));
    }

    /// A give-back freed the card: a depth kept as failed for its room
    /// is asked again.
    pub fn depth_card_freed(&mut self) {
        if self.depth_failed.as_ref().is_some_and(|f| f.2) {
            self.depth_failed = None;
        }
    }

    /// Why the develop's depth of the frame at `file` under `edit` at
    /// `turn` cannot be made now, in the Depth mask's words: the model
    /// not downloaded, the runtime not to be had, or its run for this
    /// key failed in a way that would fail again. None where the model
    /// could make it. Asked before anything is decoded, and fetches
    /// nothing.
    pub fn develop_depth_missing(&self, file: &Path, edit: &Edit, turn: u8) -> Option<String> {
        if let Some((key, why, _)) = &self.depth_failed
            && *key == Self::depth_key(file, edit, turn)
        {
            return Some(why.clone());
        }
        self.depth_runs_here().err()
    }

    /// Where the model's answer lives on disk: beside the map, in a slot
    /// of its own named by the file, the model, [`DEPTH_VERSION`], and
    /// the turns, not the raster's size (the answer is at the model's)
    /// nor any fills (it is the picture's without them), its key in its
    /// name. Its own suffix, so a scan for the map by its key
    /// ([`Ai::depth_on_disk`]) never takes it for one.
    fn answer_path(&self, file: &Path, key: Print, turn: u8) -> Option<PathBuf> {
        if !self.disk {
            return None;
        }
        let root = self.masks_root.clone()?;
        let file = crate::mask_base::canonical(file);
        let slot = answer_slot(&file, turn, DEPTH_VERSION);
        Some(root.join(format!("{slot:016x}-{:016x}.answer.png", key.hash)))
    }

    /// The file the develop's depth of the frame at `file` under `edit`
    /// at `turn` is kept in once made ([`Ai::develop_depth_cached`] reads
    /// it), whether or not it is there; none where nothing is kept on
    /// disk. What a picture made without it waits on.
    pub fn develop_depth_file(&self, file: &Path, edit: &Edit, turn: u8) -> Option<PathBuf> {
        self.answer_path(file, Self::depth_key(file, edit, turn), turn)
    }

    /// Where the answer of `file` under `edit` is kept: for a test.
    #[cfg(any(test, feature = "testing"))]
    pub fn answer_path_of(&self, file: &Path, edit: &Edit, turn: u8) -> Option<PathBuf> {
        self.answer_path(file, Self::depth_key(file, edit, turn), turn)
    }

    /// The picture the model sees of the frame at `file`: the reduced
    /// develop of [`depth_edit`], finished at the default tone.
    fn depth_picture(&mut self, file: &Path, edit: &Edit, turn: u8) -> Result<Rgb8, String> {
        let plain = depth_edit(edit);
        let lenses = self.lens_database();
        let view = |input: &crate::walk::Input| {
            crate::reduced::model_view(input, &plain, turn, lenses.as_deref())
        };
        let (image, kind) = if self.transient {
            self.depth_input
                .as_ref()
                .filter(|_| self.open_file() == Some(file))
                .ok_or_else(|| crate::reduced::Why::Failed("no matching open photo".into()))
                .and_then(view)
        } else {
            crate::reduced::open_for_editor(file).and_then(|input| view(&input))
        }
        .map_err(|why| format!("the frame's picture for its depth: {why}"))?;
        Ok(preview(&image, &plain, kind))
    }

    /// A transient render and its depth model share one snapshot, including
    /// a missing database. A long-lived worker checks for updates between maps.
    pub(crate) fn lens_database(&mut self) -> Option<Arc<greycard_lens::Database>> {
        let named = if self.transient {
            None
        } else {
            crate::edited_pictures::lens_database()
        };
        if self.depth_lenses.as_ref().is_none_or(|(n, _)| *n != named) {
            let db = greycard_lens::Store::user()
                .ok()
                .and_then(|s| s.load())
                .map(|(db, _)| Arc::new(db));
            self.depth_lenses = Some((named, db));
        }
        self.depth_lenses.as_ref().and_then(|(_, db)| db.clone())
    }

    /// Hold the depth model's session from run to run while `keep`
    /// (the thumbnails' masks made frame after frame), and let it go
    /// when that ends, as an export set's.
    pub fn keep_depth(&mut self, keep: bool) {
        self.depth_kept = keep;
        if !keep && self.patience.is_none() {
            self.drop_depth_session();
        }
    }

    /// The depth model's session let go, and the heap given back.
    pub(super) fn drop_depth_session(&mut self) {
        #[cfg(any(test, feature = "testing"))]
        {
            self.depth_test_loaded = false;
        }
        if self.depth_session.take().is_some() {
            greycard_ai::runtime::trim_heap();
        }
    }

    /// The model run on `picture`: its answer, and where it ran. The
    /// session is let go after the run unless an export set or the
    /// thumbnails' masks hold it, and the heap given back, whether the
    /// run succeeded or not.
    fn depth_run(&mut self, picture: &Rgb8) -> Result<(da3::Raw, Provider), String> {
        self.depth_fp16_arrived();
        #[cfg(any(test, feature = "testing"))]
        if let Some(made) = self.depth_by_test {
            // The stand-in loads as the model does: once a session.
            if !self.depth_test_loaded {
                self.depth_test_loaded = true;
                self.depth_loads += 1;
            }
            self.depth_runs += 1;
            // A run refused for the card's room, as `mask_room` refuses.
            if self.depth_short_by_test > 0 {
                self.depth_short_by_test -= 1;
                self.mask_short = true;
                self.short = Some("the card is short, as a test has it".into());
                self.after_depth_run();
                return Err("the card had not the room, as a test has it".into());
            }
            let raw = made(picture).plausible().map_err(|e| e.to_string());
            self.after_depth_run();
            return Ok((raw?, Provider::Cpu));
        }
        let ran = self.depth_raw(picture);
        self.after_depth_run();
        ran
    }

    /// A session loaded for Core ML without its fp16 file, which has
    /// come since (from the fetch that follows the model's, or the
    /// background one): let go, so the next run loads it on that file,
    /// as a denoiser tier is loaded again ([`Ai::denoiser`]). Else, the
    /// file still awaited, its background fetch asked for, which starts
    /// at most one and gives up for the process once one has failed.
    fn depth_fp16_arrived(&mut self) {
        if !self.depth_awaiting_fp16 {
            return;
        }
        let Some(store) = self.store.clone() else {
            return;
        };
        if store.core_ml_path(&greycard_ai::DEPTH).is_some() {
            tracing::info!(
                "{}: its file for Core ML is here; loading it",
                greycard_ai::DEPTH.name
            );
            self.depth_awaiting_fp16 = false;
            self.drop_depth_session();
        } else if self.quiet_fetch {
            super::models::fetch_core_ml_quietly(&store, &greycard_ai::DEPTH);
        }
    }

    /// After a run: the session let go unless held, the heap given back.
    fn after_depth_run(&mut self) {
        if self.patience.is_none() && !self.depth_kept {
            self.drop_depth_session();
        }
        greycard_ai::runtime::trim_heap();
    }

    /// The model's answer on `picture`, on the session kept for the
    /// export set where it takes the input's size, else one loaded.
    fn depth_raw(&mut self, picture: &Rgb8) -> Result<(da3::Raw, Provider), String> {
        let store = self
            .store
            .clone()
            .ok_or("no cache directory for the models")?;
        if !store.have(&greycard_ai::DEPTH) {
            return Err(format!(
                "the {} model is not downloaded",
                greycard_ai::DEPTH.name
            ));
        }
        if self.providers.is_empty() {
            self.providers = Provider::available();
        }
        let size = da3::input_size(picture.width, picture.height);
        if self.depth_session.as_ref().is_none_or(|s| !s.takes(size)) {
            self.depth_session = None;
            self.mask_room(MaskModel::Depth)?;
            let on = self.mask_providers();
            // Asked before the load: a file that lands while it loads
            // is then still awaited, and loaded at the next run.
            let had = store.core_ml_path(&greycard_ai::DEPTH).is_some();
            self.depth_session =
                Some(greycard_ai::Depth::load(&store, &on, size).map_err(|e| e.to_string())?);
            self.depth_awaiting_fp16 = !had
                && on.contains(&Provider::CoreMl)
                && greycard_ai::registry::core_ml_file(&greycard_ai::DEPTH).is_some()
                && !greycard_ai::denoise::fp32_refused();
            #[cfg(any(test, feature = "testing"))]
            {
                self.depth_loads += 1;
            }
        }
        let session = self.depth_session.as_mut().expect("just loaded");
        let provider = session.provider();
        let raw = session.raw(picture).map_err(|e| e.to_string())?;
        #[cfg(any(test, feature = "testing"))]
        {
            self.depth_runs += 1;
        }
        Ok((raw, provider))
    }

    /// How many times the depth model (or a test's stand-in) has run.
    #[cfg(any(test, feature = "testing"))]
    pub fn depth_runs(&self) -> usize {
        self.depth_runs
    }

    /// How many times the depth model has been loaded.
    #[cfg(any(test, feature = "testing"))]
    pub fn depth_loads(&self) -> usize {
        self.depth_loads
    }
}

/// The depth map's slot on disk: the file, the model, the map's
/// `version` ([`DEPTH_VERSION`]), the quarter turns, the raster's
/// size, and the fills' print when made again under them.
fn depth_slot(
    file: &Path,
    turn: u8,
    size: (usize, usize),
    under: Option<u64>,
    version: &str,
) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    "depth map".hash(&mut h);
    file.hash(&mut h);
    greycard_ai::DEPTH.id.hash(&mut h);
    version.hash(&mut h);
    (turn % 4).hash(&mut h);
    size.hash(&mut h);
    if let Some(print) = under {
        ("retouched", print).hash(&mut h);
    }
    h.finish()
}

/// The model's answer's slot on disk: the depth map's ([`depth_slot`])
/// but the raster's size and the fills, under a name of its own.
fn answer_slot(file: &Path, turn: u8, version: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    "depth answer".hash(&mut h);
    file.hash(&mut h);
    greycard_ai::DEPTH.id.hash(&mut h);
    version.hash(&mut h);
    (turn % 4).hash(&mut h);
    h.finish()
}

/// The develop's depth of a kept answer: its disparity, by its key.
fn depth_ref(kept: &KeptAnswer, af: Option<[f32; 4]>) -> crate::stages::DepthRef {
    crate::stages::DepthRef {
        key: kept.0.hash,
        map: kept.2.clone(),
        af,
    }
}

/// Where the camera at `file` focused, `[x, y, w, h]` as fractions of
/// the develop's frame at the frame's quarter `turn`s (on the camera's
/// tag), read from the file's head with no decode; none where the file
/// does not say, or says it of a picture not of the frame's `aspect`
/// (width over height, as turned) within 2%.
pub fn af_area(file: &Path, turn: u8, aspect: f32) -> Option<[f32; 4]> {
    let (point, tag) = greycard_core::decode::focus_point_path(file).ok()??;
    let shown = tag.turned(i32::from(turn % 4));
    let said = point.oriented_aspect(shown);
    if !(said.is_finite() && aspect.is_finite()) || (said / aspect - 1.0).abs() > 0.02 {
        tracing::info!(
            "the AF point of {}: of another shape; not read",
            file.display()
        );
        return None;
    }
    Some(point.oriented(shown))
}

/// A kept answer, if the file is there and is two whole planes of half
/// floats ([`da3::Raw::from_f16_bits`]).
fn read_answer(path: &Path) -> Option<da3::Raw> {
    let img = image::open(path).ok()?.into_luma16();
    let (width, rows) = (img.width() as usize, img.height() as usize);
    da3::Raw::from_f16_bits(width, rows, &img.into_raw())
}

/// Whether the Depth shape is offered: its model is in `store`, or
/// listed (fetchable), as it is. A shape placed without the file has
/// its fetch offered, as any learned mask's model is. Were it unlisted
/// (`greycard_ai::UNLISTED`), only a store that holds the file by
/// hand would offer it, so no one is shown a mask they cannot have.
pub fn depth_offered(store: Option<&Store>) -> bool {
    greycard_ai::MODELS
        .iter()
        .any(|m| m.id == greycard_ai::DEPTH.id)
        || store.is_some_and(|s| s.have(&greycard_ai::DEPTH))
}

/// The map's size and aspect on a frame whose full develop is `frame`:
/// the learned rasters' width ([`RASTER_WIDTH`]), as tall as the frame's
/// shape.
pub fn depth_size(frame: (usize, usize)) -> (usize, usize, f32) {
    let aspect = frame.1 as f32 / frame.0.max(1) as f32;
    (RASTER_WIDTH, raster_height(RASTER_WIDTH, aspect), aspect)
}

/// A cached 16-bit map, if the file is there and is `width` by
/// `height` (another height is another aspect).
pub(super) fn read_raster16(path: &Path, width: usize, height: usize) -> Option<Vec<u16>> {
    let img = image::open(path).ok()?.into_luma16();
    if img.width() as usize != width || img.height() as usize != height {
        return None;
    }
    Some(img.into_raw())
}

/// A 16-bit map `height` rows tall, as wide as `data` makes it, as a
/// 16-bit grey PNG, written as [`write_raster`] writes the 8-bit ones:
/// whole or not at all, the slot's older keys evicted.
pub(super) fn write_raster16(path: &Path, height: usize, data: &[u16]) {
    let write = || -> Result<(), Box<dyn std::error::Error>> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let part = path.with_extension("part");
        let width = (data.len() / height.max(1)) as u32;
        let img = image::ImageBuffer::<image::Luma<u16>, _>::from_raw(width, height as u32, data)
            .ok_or("not whole rows")?;
        img.save_with_format(&part, image::ImageFormat::Png)?;
        std::fs::rename(&part, path)?;
        Ok(())
    };
    match write() {
        Ok(()) => evict_other_bases(path),
        Err(e) => tracing::warn!("depth cache {}: {e}", path.display()),
    }
}

#[cfg(test)]
mod tests;
