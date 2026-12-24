//! The Fill patches: which engine makes each, their windows, the
//! fills made and failed in memory, the run of LaMa or the remove,
//! and the frame's noise put back over what they made.

use super::*;

/// Why a fill was not made: the patch is left as it was either way.
#[derive(Debug, Clone)]
pub enum NoFill {
    /// The model named is not in the store.
    Missing(&'static Model),
    /// A patch the generative remove made, on a machine without
    /// WebGPU, which the remove needs.
    NoGpu,
    /// It could not run.
    Failed(String),
    /// A removal on a card whose whole memory is under the remove's
    /// need ([`FillNotHere::Card`]): the need and the card, bytes.
    Card { need: u64, have: u64 },
    /// A removal too large for this card at any size it may run at,
    /// judged from its window before any develop
    /// ([`Ai::too_large_for_card`]): the cold need and the card's
    /// memory, bytes. Nothing freed would help.
    TooLarge { need: u64, card: u64 },
    /// Its model was to run and the caller said not now: a develop
    /// shows its picture first and makes its fills after, one at a
    /// time.
    Later,
}

/// A fill made: the patch, window and engine it was made for, what
/// the crop hid of the window ([`crate::shown::fingerprint`]), the
/// print of the picture under the window ([`window_print`]), whether
/// it is a removal made below its size for the card's memory, and the
/// region's values.
pub(super) type FillMade = (
    Patch,
    Window,
    Option<u64>,
    WindowPrint,
    Engine,
    bool,
    FillData,
);

/// A fill's values as kept, in memory as on disk: at half precision,
/// shared, so a develop that serves a kept fill blends it from where
/// it is kept and copies nothing.
pub type FillData = Arc<[half::f16]>;

/// A fill as a develop is served it: one kept ([`FillData`]), or one
/// read from the disk and taken down for a reduced develop, at full
/// precision since its box filter's means are not halves.
#[derive(Debug, Clone)]
pub enum FillValues {
    Kept(FillData),
    Reduced(Vec<f32>),
}

impl From<FillData> for FillValues {
    fn from(data: FillData) -> Self {
        Self::Kept(data)
    }
}

impl From<Vec<f32>> for FillValues {
    fn from(data: Vec<f32>) -> Self {
        Self::Reduced(data)
    }
}

impl greycard_core::develop::retouch::Replacement for FillValues {
    fn blend(&self, image: &mut WorkingImage, region: &Region, opacity: f32) {
        use greycard_core::develop::retouch::apply_replacement;
        match self {
            Self::Kept(data) => apply_replacement(image, region, data, opacity),
            Self::Reduced(data) => apply_replacement(image, region, data, opacity),
        }
    }
}

/// A fill that failed: the patch and window it was asked for, what the
/// crop hid of the window ([`crate::shown::fingerprint`]), and why.
pub(super) type FillFailed = (Patch, Window, Option<u64>, String);

/// Which model makes a Fill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    /// LaMa, on any machine and any window, through its tiles.
    Lama,
    /// The generative remove, on WebGPU, a window of any size taken
    /// down to [`greycard_ai::remove::MAX`] a side past it, but for a
    /// long thin stroke ([`greycard_ai::remove::takes`]).
    Remove,
}

/// What a Fill's makers need, as this machine has it: LaMa, the
/// remove, the four-step remove's own files, WebGPU, and the card's
/// memory where it is a card of its own ([`card_memory`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FillHaves {
    pub fill: bool,
    pub remove: bool,
    pub fast: bool,
    pub webgpu: bool,
    pub card: Option<u64>,
}

/// Why a remove can never make a Fill on this machine
/// ([`FillHaves::why_not`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillNotHere {
    /// No WebGPU, which both removes run on.
    NoGpu,
    /// The whole card is under the remove's smallest need: the need and
    /// the card, bytes.
    Card { need: u64, have: u64 },
}

impl FillNotHere {
    /// In English, for the log and a test; the window says it in the
    /// user's language.
    pub fn words(self) -> String {
        match self {
            FillNotHere::NoGpu => "Needs a GPU with WebGPU".into(),
            FillNotHere::Card { need, have } => {
                let gib = |b: u64| b as f64 / (1u64 << 30) as f64;
                format!(
                    "Needs {:.1} GiB VRAM, {:.1} available. Use Patch.",
                    gib(need),
                    gib(have)
                )
            }
        }
    }
}

/// What the log and an export's line say of a removal too large for
/// this card ([`NoFill::TooLarge`]): `need` and the card's memory. In
/// English, as [`FillNotHere::words`]; the window says it in the user's
/// language, without the figures.
pub fn too_large_words(need: u64, card: u64) -> String {
    let gib = |b: u64| b as f64 / (1u64 << 30) as f64;
    format!(
        "Too large for this card: needs {:.1} GiB VRAM of its {:.1}. Use Patch.",
        gib(need),
        gib(card)
    )
}

/// What an export's line says of a removal refused for memory greycard
/// itself held, not another program's nor the card's size
/// ([`Holder::Editor`]): `need` and the card's free memory, `have`. In
/// English, as [`FillNotHere::words`]; the window says it in the user's
/// language.
pub fn editor_holds_words(need: u64, have: u64) -> String {
    let gib = |b: u64| b as f64 / (1u64 << 30) as f64;
    format!(
        "Needs {:.1} GiB VRAM, {:.1} free; greycard holds the rest. Use Patch.",
        gib(need),
        gib(have)
    )
}

impl FillHaves {
    /// The store's models and this machine's providers.
    pub fn of(store: Option<&Store>) -> Self {
        let has = |m: &Model| store.is_some_and(|s| s.have(m));
        Self {
            fill: has(&greycard_ai::FILL),
            remove: has(&REMOVE),
            fast: has(&REMOVE_FAST),
            webgpu: on_webgpu(),
            card: card_memory(),
        }
    }

    /// Why `choice` can never make a Fill on this machine, or None:
    /// both removes want WebGPU, and a card of its own at least the
    /// remove's smallest need ([`remove_needs`] at 512), its whole
    /// memory, read at start. A model not downloaded is not a reason
    /// ([`FillHaves::missing`]): it can be fetched.
    pub fn why_not(self, choice: FillChoice) -> Option<FillNotHere> {
        let need = remove_needs(512, false);
        match choice {
            FillChoice::Patch => None,
            _ if !self.webgpu => Some(FillNotHere::NoGpu),
            _ => match self.card {
                Some(have) if have < need => Some(FillNotHere::Card { need, have }),
                _ => None,
            },
        }
    }

    /// The model `choice` waits for, the first to fetch: Patch wants
    /// LaMa, Best the remove, Fast the remove and then its own files,
    /// which sit beside the remove's.
    pub fn missing(self, choice: FillChoice) -> Option<&'static Model> {
        match choice {
            FillChoice::Patch if !self.fill => Some(&greycard_ai::FILL),
            FillChoice::Best | FillChoice::Fast if !self.remove => Some(&REMOVE),
            FillChoice::Fast if !self.fast => Some(&REMOVE_FAST),
            _ => None,
        }
    }

    /// Whether `choice` can make a Fill here now.
    pub fn runs(self, choice: FillChoice) -> bool {
        self.why_not(choice).is_none() && self.missing(choice).is_none()
    }

    /// What a Fill drawn now is made by when `wanted` is asked: it, or
    /// where it cannot run the other remove, or LaMa. A patch drawn
    /// before a model came keeps what it was drawn with.
    pub fn drawn(self, wanted: FillChoice) -> FillChoice {
        let other = match wanted {
            FillChoice::Fast => FillChoice::Best,
            FillChoice::Best => FillChoice::Fast,
            FillChoice::Patch => FillChoice::Patch,
        };
        [wanted, other]
            .into_iter()
            .find(|&c| self.runs(c))
            .unwrap_or(FillChoice::Patch)
    }

    /// The choice before one is made: Fast where the GPU shares the
    /// machine's memory and Fast can run, since the full remove is a
    /// minute a fill there; Patch where neither remove can ever run
    /// (a card under the remove's need, or no WebGPU); Best otherwise.
    pub fn default_choice(self, unified: bool) -> FillChoice {
        if unified && self.runs(FillChoice::Fast) {
            FillChoice::Fast
        } else if self.why_not(FillChoice::Best).is_some() {
            FillChoice::Patch
        } else {
            FillChoice::Best
        }
    }
}

/// The remove refused on a WebGPU adapter whose shaders take no 16-bit
/// floats (`f16` as [`greycard_ai::runtime::webgpu_shader_f16`]
/// answers), in words: the remove's models are fp16 through and
/// through. None where they take them, or no adapter answers.
pub fn remove_f16_refusal(f16: Option<&(bool, String)>) -> Option<String> {
    match f16 {
        Some((false, name)) => Some(format!(
            "the generative remove needs 16-bit floats in shaders, which {name} has none of"
        )),
        _ => None,
    }
}

/// [`Ai::never_here`] of a failure `why`, given whether there is no
/// runtime for good and the adapter's 16-bit float answer.
pub(crate) fn never_for(why: &str, no_runtime: bool, f16: Option<&(bool, String)>) -> bool {
    no_runtime || remove_f16_refusal(f16).is_some_and(|refusal| refusal == why)
}

/// The sampler a remove's Fill runs: four steps for a Fast one.
pub fn steps_for(patch: &Patch) -> greycard_ai::remove::Steps {
    match patch.fill_choice() {
        FillChoice::Fast => greycard_ai::remove::Steps::Lcm4,
        _ => greycard_ai::remove::Steps::Euler25,
    }
}

/// The engine a Fill patch's `window`, at the picture's own pixels,
/// round a hole `depth` deep, is made by. A patch drawn for the remove
/// ([`marks_remove`]) is made by it, the window taken down to
/// [`greycard_ai::remove::MAX`] however large, unless LaMa would see it
/// more than [`greycard_ai::remove::FACTOR`] times finer, as a long thin
/// stroke past four times the remove's side ([`greycard_ai::remove::takes`]):
/// that is LaMa's through its tiles. Where the remove cannot run (its
/// model missing or declined, no WebGPU), a patch whose window is up to
/// four times the remove's side is left as it was rather than made by
/// LaMa, so an export there is not another picture than the window's;
/// one past it ([`past_four`]) is LaMa's, as it was before the remove
/// took such windows.
pub fn engine_for(
    marked: bool,
    have_remove: bool,
    providers: &[Provider],
    window: Window,
    depth: f32,
) -> Result<Engine, NoFill> {
    let past = past_four(window);
    if !marked || !greycard_ai::remove::takes(window.width, window.height, depth) {
        Ok(Engine::Lama)
    } else if !providers.contains(&Provider::WebGpu) {
        if past {
            Ok(Engine::Lama)
        } else {
            Err(NoFill::NoGpu)
        }
    } else if have_remove {
        Ok(Engine::Remove)
    } else if past {
        Ok(Engine::Lama)
    } else {
        Err(NoFill::Missing(&REMOVE))
    }
}

/// Whether `window` is past four times the remove's side
/// ([`greycard_ai::remove::FACTOR`] times [`greycard_ai::remove::MAX`]):
/// LaMa made every removal there before the remove took such windows,
/// so where the remove cannot make one here, LaMa still does, rather
/// than leave it as it was.
pub(crate) fn past_four(window: Window) -> bool {
    window.width.max(window.height) > greycard_ai::remove::FACTOR * greycard_ai::remove::MAX
}

/// The noise seed of a patch's variation: its id and its seed, so two
/// patches at seed 0 do not share their noise.
pub(super) fn remove_seed(patch: &Patch) -> u64 {
    (patch.id << 32) ^ u64::from(patch.seed)
}

/// Whether a kept fill was made for this patch as it is now: its
/// opacity is applied afterwards and does not count, and its seed is
/// the cache's key.
pub(super) fn same_fill(a: &Patch, b: &Patch) -> bool {
    a.points == b.points
        && a.radius == b.radius
        && a.more == b.more
        && a.feather == b.feather
        && a.method == b.method
        && a.remove == b.remove
        && a.fast == b.fast
}

/// What [`regrain`] measured at the hole's mean level, in the frame
/// round it and in the fill before and after: the luma's and the
/// chroma's standard deviations; the grain's shape round the hole and
/// in the fill before, and the widths the grain added was drawn at.
struct Regrained {
    level: f32,
    frame: [f32; 2],
    before: [f32; 2],
    after: [f32; 2],
    shape: [noise::GrainShape; 2],
    widths: [f32; 2],
}

/// The frame's own noise put under a fill the model made smooth:
/// `out` is the region's replacement in the picture's values, filled
/// in `window` of `image`. The noise is measured on the window's known
/// pixels, those neither covered nor hidden by the crop (`hidden`, row
/// by row), in the picture's values after the develop's own denoise, so
/// a denoised frame is given back only what it kept, and on its luma
/// and chroma axes, so its grain keeps the frame's color
/// ([`noise::PictureNoise`]), and drawn to make up the frame's grain at
/// both distances ([`noise::GrainShape`]); it is added under the
/// region's coverage less what the fill carries already, and the
/// retouch's blend feathers it with the coverage's own edge. Seeded
/// by `seed` and the place in the frame, so a fill made again is the
/// same. `None` when the frame measures no noise, or nothing is known:
/// a window whose every uncovered pixel the crop hides is left smooth,
/// which is rare and out of sight.
fn regrain(
    out: &mut [f32],
    region: &Region,
    window: Window,
    hidden: Option<&[bool]>,
    image: &WorkingImage,
    seed: u64,
) -> Option<Regrained> {
    let Window {
        x: wx,
        y: wy,
        width: ww,
        height: wh,
    } = window;
    let covered = |px: usize, py: usize| {
        (region.x..region.x + region.width).contains(&px)
            && (region.y..region.y + region.height).contains(&py)
            && region.cover[(py - region.y) * region.width + (px - region.x)] > 0.0
    };
    let mut values = Vec::with_capacity(ww * wh * 3);
    let mut known = Vec::with_capacity(ww * wh);
    for py in wy..wy + wh {
        let row = (py * image.width + wx) * 3;
        values.extend_from_slice(&image.data[row..row + ww * 3]);
        // What the crop hides is not measured: the user never saw it.
        known
            .extend((wx..wx + ww).map(|px| {
                !covered(px, py) && !hidden.is_some_and(|h| h[(py - wy) * ww + px - wx])
            }));
    }
    let frame = noise::estimate_picture_noise(&values, ww, wh, &known);
    if frame.is_silent() {
        return None;
    }
    let (rw, rh) = (region.width, region.height);
    let hole: Vec<bool> = (0..rw * rh)
        .map(|i| {
            let (px, py) = (region.x + i % rw, region.y + i / rw);
            region.cover[i] > 0.0 && (wx..wx + ww).contains(&px) && (wy..wy + wh).contains(&py)
        })
        .collect();
    let present = noise::estimate_picture_noise(out, rw, rh, &hole);
    let mask: Vec<f32> = hole.iter().map(|&h| f32::from(u8::from(h))).collect();
    let widths =
        noise::add_picture_noise(out, rw, (region.x, region.y), &mask, &frame, &present, seed);
    let after = noise::estimate_picture_noise(out, rw, rh, &hole);
    let inside = hole.iter().filter(|&&h| h).count().max(1);
    let level = (0..rw * rh)
        .filter(|&i| hole[i])
        .map(|i| (out[i * 3] + out[i * 3 + 1] + out[i * 3 + 2]) / 3.0)
        .sum::<f32>()
        / inside as f32;
    let at = |m: &noise::PictureNoise| {
        let l = level.max(0.0);
        let chroma = (m.axes.variance(1, l) + m.axes.variance(2, l)) / 2.0;
        [m.luma_sigma(l), chroma.sqrt()]
    };
    Some(Regrained {
        level,
        frame: at(&frame),
        before: at(&present),
        after: at(&after),
        shape: [frame.shape.at(level), present.shape.at(level)],
        widths: [widths[0], widths[1]],
    })
}

/// Whether a fill made by `engine` at `scale` has the frame's noise
/// put back ([`regrain`]): LaMa's when it was taken down, the remove's
/// always.
fn regrains(engine: Engine, scale: f32) -> bool {
    engine == Engine::Remove || scale < 1.0
}

/// The window a region's fill is made in, in a picture of `width` ×
/// `height`, and how deep the hole is: round the box of what the
/// region covers, at the picture's own pixels
/// ([`greycard_ai::fill::window`]).
pub(crate) fn window_for(region: &Region, width: usize, height: usize) -> (Window, f32) {
    let hole: Vec<f32> = region
        .cover
        .iter()
        .map(|&c| if c > 0.0 { 1.0 } else { 0.0 })
        .collect();
    let depth = greycard_ai::fill::depth(&hole, region.width, region.height);
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for y in 0..region.height {
        for x in 0..region.width {
            if region.cover[y * region.width + x] > 0.0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    let hole = if x0 < x1 {
        Window {
            x: region.x + x0,
            y: region.y + y0,
            width: x1 - x0,
            height: y1 - y0,
        }
    } else {
        Window {
            x: region.x,
            y: region.y,
            width: region.width,
            height: region.height,
        }
    };
    (greycard_ai::fill::window(hole, depth, width, height), depth)
}

impl Ai {
    /// Whether more fills are queued behind the next one the remove
    /// makes: while they are, it keeps its UNet open between them,
    /// whatever its memory mode, at the sizes the machine's memory
    /// allows ([`greycard_ai::remove::queued_up_to`]). The last of a
    /// queue is made with `more` false and lets the UNet go after it.
    pub fn fills_queued(&mut self, more: bool) {
        self.fills_queued = more;
    }

    /// Whether a test makes the fills with no model ([`Ai::fill_by_test`]).
    fn fills_by_test(&self) -> bool {
        #[cfg(any(test, feature = "testing"))]
        {
            self.fill_by_test.is_some()
        }
        #[cfg(not(any(test, feature = "testing")))]
        {
            false
        }
    }

    /// Whether a test loads the remove's graphs
    /// ([`Remove::loading_by_test`]): its removals run, with no model.
    #[cfg(any(test, feature = "testing"))]
    fn loads_by_test(&self) -> bool {
        self.remove.as_ref().is_some_and(Remove::loads_by_test)
    }

    /// Whether no fill can run in this process: no ONNX Runtime can be
    /// had (a test's fills, made with no model, run anyway).
    pub fn runtime_off(&self) -> bool {
        // A test's LaMa loads no model.
        #[cfg(any(test, feature = "testing"))]
        if greycard_ai::fill::loads_by_test() {
            return false;
        }
        !self.fills_by_test() && greycard_ai::runtime::status().is_err()
    }

    /// Whether a fill that failed with `why` can never run in this
    /// session, so a try again cannot help: no ONNX Runtime and none to
    /// fetch (a CPU-only one fetched turns the features on without a
    /// restart, [`greycard_ai::runtime::refresh`]), or the remove
    /// refused on a card whose shaders take no 16-bit floats.
    pub fn never_here(&self, why: &str) -> bool {
        let no_runtime = self.runtime_off() && greycard_ai::runtime::fetchable().is_none();
        never_for(
            why,
            no_runtime,
            greycard_ai::runtime::webgpu_shader_f16().as_ref(),
        )
    }

    /// A UNet held for the queue goes now, the queue going on: a walk of
    /// it is about to load another model (the learned denoiser of a
    /// base made again). The next fill opens it again.
    pub fn let_go_held_unet(&mut self) {
        if let Some(r) = self.remove.as_mut() {
            r.release_unet();
        }
    }

    /// A queue of fills is over or given up, for another develop or
    /// another model: a UNet held for it goes now, unless the memory
    /// mode keeps it anyway.
    pub fn release_fills(&mut self) {
        self.fills_queued = false;
        if let Some(r) = self.remove.as_mut() {
            r.release_unet();
        }
    }

    /// Whether the fill model is in the store, so a fill not kept
    /// will be made rather than left.
    pub fn fill_available(&self) -> bool {
        self.store
            .as_ref()
            .is_some_and(|s| s.have(&greycard_ai::FILL))
    }

    /// Whether a Fill of `retouch` on `image` that is not kept could be
    /// made now, by either engine: a picture kept with fills left out
    /// is made again only then.
    /// `image` is a kept picture past the retouch, not what any fill
    /// was made from, so a fill in memory for the patch and window
    /// counts as kept whatever picture it was made from.
    pub fn could_fill_more(&mut self, retouch: &Retouch, image: &WorkingImage) -> bool {
        !self.unmade(retouch, image, true).is_empty()
    }

    /// How many Fills of `retouch` on `image` are not kept and could be
    /// made now, by either engine: what a develop has ahead of it,
    /// asked on the picture before the retouch. A fill whose window
    /// takes in an earlier patch's region was kept for the picture
    /// that patch left, so it may be counted and then found kept; the
    /// count can stop short of its total; the status line holds it
    /// at least at the fill being made.
    pub fn fills_unmade(&mut self, retouch: &Retouch, image: &WorkingImage) -> usize {
        self.unmade(retouch, image, false).len()
    }

    /// [`Ai::fills_unmade`]'s Fills, by patch id.
    pub fn fills_unmade_ids(&mut self, retouch: &Retouch, image: &WorkingImage) -> Vec<u64> {
        self.unmade(retouch, image, false)
    }

    /// The ids of the Fills of `retouch` on `image` not kept that could
    /// be made; `any_print` takes one in memory for the patch and
    /// window as kept whatever picture it was made from.
    fn unmade(&mut self, retouch: &Retouch, image: &WorkingImage, any_print: bool) -> Vec<u64> {
        retouch
            .patches
            .iter()
            .filter(|p| p.method == greycard_edit::retouch::Method::Fill)
            .filter(|p| {
                p.region(image.width, image.height).is_some_and(|region| {
                    let (window, _) = self.window_of(p, &region, image);
                    let hidden = self.hidden_key(window, (image.width, image.height));
                    let in_memory = any_print
                        && self
                            .fills
                            .get(&(p.id, p.seed))
                            .is_some_and(|(kept, w, k, ..)| {
                                same_fill(kept, p) && *w == window && *k == hidden
                            });
                    !in_memory
                        && self.never_on_card(p, window).is_none()
                        && self.too_large_for_card(p, window).is_none()
                        && self.still_refused(p, window).is_none()
                        && !self.fill_kept(p, &region, image)
                        && self.failed_before(p, &region, image).is_none()
                        && self.engine(p, &region, image).is_ok()
                })
            })
            .map(|p| p.id)
            .collect()
    }

    /// Why the patch's fill, left unmade in a picture kept past the
    /// retouch, is not made, as [`Ai::fill_or_run`] would say it,
    /// asking nothing of the card and running nothing: a failure kept,
    /// a card that can never hold it, no runtime, a model missing, no
    /// WebGPU, or a refusal for the card's memory that stands. None
    /// where it could be made now: it is still to come.
    pub fn why_unmade(
        &mut self,
        patch: &Patch,
        region: &Region,
        image: &WorkingImage,
    ) -> Option<NoFill> {
        let (window, _) = self.window_of(patch, region, image);
        if let Some(why) = self.failed_before(patch, region, image) {
            return Some(NoFill::Failed(why));
        }
        if let Some((need, have)) = self.never_on_card(patch, window) {
            return Some(NoFill::Card { need, have });
        }
        if let Some((need, card, _)) = self.too_large_for_card(patch, window) {
            return Some(NoFill::TooLarge { need, card });
        }
        if self.runtime_off()
            && let Err(why) = greycard_ai::runtime::status()
        {
            return Some(NoFill::Failed(why.to_string()));
        }
        if self.store.is_none() {
            return Some(NoFill::Missing(&greycard_ai::FILL));
        }
        let engine = match self.engine(patch, region, image) {
            Ok(engine) => engine,
            Err(why) => return Some(why),
        };
        if self.held_to_card(patch, window, engine) {
            return self.still_refused(patch, window).map(NoFill::Failed);
        }
        None
    }

    /// The patch `id`'s fill is asked for again, from its row: the
    /// failure kept for it, and a refusal for the card's memory, let go.
    pub fn try_fill_again(&mut self, id: u64) {
        self.failed.retain(|(p, _), _| *p != id);
        self.refused.remove(&id);
    }

    /// Why the patch's fill was refused for the card's memory, when it
    /// was as it is, in `window`, with no more free since and no
    /// give-back: a give-back, a patch or window changed, or more memory
    /// free lets it be asked again. An export, patient, always asks, and
    /// so does a removal due at 512 ([`Ai::card_given_back`]).
    fn still_refused(&mut self, patch: &Patch, window: Window) -> Option<String> {
        if self.patience.is_some() || self.due_at_512_for(patch, window) {
            return None;
        }
        let (p, w, at, _, why, _) = self.refused.get(&patch.id)?;
        let still = same_fill(p, patch)
            && *w == window
            && self.free_restored().is_some_and(|free| free <= *at);
        let why = still.then(|| why.clone());
        if why.is_none() {
            self.refused.remove(&patch.id);
        }
        why
    }

    /// Why the patch's fill failed when its model last ran on it as it
    /// is now, if it did.
    pub(crate) fn failed_before(
        &mut self,
        patch: &Patch,
        region: &Region,
        image: &WorkingImage,
    ) -> Option<String> {
        let (window, _) = self.window_of(patch, region, image);
        let hidden = self.hidden_key(window, (image.width, image.height));
        self.failed
            .get(&(patch.id, patch.seed))
            .filter(|(p, w, k, _)| same_fill(p, patch) && *w == window && *k == hidden)
            .map(|(_, _, _, why)| why.clone())
    }

    /// The patch's fill, as it is now, failed with `why` in `window`
    /// of a picture of `size`: kept by what the crop hides of the
    /// window too, so a crop that changes the hole asks again.
    pub(crate) fn remember_failure(
        &mut self,
        patch: &Patch,
        window: Window,
        size: (usize, usize),
        why: String,
    ) -> NoFill {
        let hidden = self.hidden_key(window, size);
        self.failed.insert(
            (patch.id, patch.seed),
            (patch.clone(), window, hidden, why.clone()),
        );
        NoFill::Failed(why)
    }

    /// Whether the patch's fill is made already and kept, so asking
    /// for it costs nothing.
    pub fn fill_kept(&mut self, patch: &Patch, region: &Region, image: &WorkingImage) -> bool {
        let (window, _) = self.window_of(patch, region, image);
        let print = window_print(image, region, window);
        let size = (image.width, image.height);
        self.fill_in_memory(patch, window, size, &print).is_some()
            || self.fill_from_disk(patch, region, size, window, &print)
    }

    /// What the crop shows of the open file's picture, for the fills
    /// asked for from now: the retouch step's, set by the walk before
    /// its fills are asked for. A Fill's window takes what the crop
    /// hides as unknown, and its fill is keyed by it.
    pub fn set_shown(&mut self, shown: Option<crate::shown::Shown>) {
        if shown != self.shown {
            self.hidden_keys_kept().clear();
        }
        self.shown = shown;
    }

    pub(super) fn hidden_keys_kept(&self) -> std::sync::MutexGuard<'_, HiddenKeys> {
        self.hidden_keys
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The pixels of `window`, in a picture of `size`, the crop hides:
    /// none when it hides none.
    fn hidden(&self, window: Window, size: (usize, usize)) -> Option<Vec<bool>> {
        self.shown.as_ref()?.hidden(window, size)
    }

    /// [`Ai::hidden`]'s fingerprint, for the fill's keys: worked out
    /// once for the window and size under this crop.
    pub(super) fn hidden_key(&self, window: Window, size: (usize, usize)) -> Option<u64> {
        self.shown?;
        if let Some(key) = self.hidden_keys_kept().get(&(window, size)) {
            return *key;
        }
        let key = crate::shown::fingerprint(self.hidden(window, size).as_deref());
        let mut kept = self.hidden_keys_kept();
        // A develop's Fills are a handful; one that walks many sizes
        // or windows starts over rather than growing.
        if kept.len() >= 256 {
            kept.clear();
        }
        kept.insert((window, size), key);
        key
    }

    /// The patch's fill, as it is now, kept in memory: made for this
    /// patch, this window, and this picture under it within
    /// [`PRINT_TOLERANCE`], so a fill made under another white balance
    /// or noise setting is not served after the base changes, as it is
    /// not from disk, and one made from the same picture rounded
    /// otherwise is.
    pub(super) fn fill_in_memory(
        &self,
        patch: &Patch,
        window: Window,
        size: (usize, usize),
        print: &[[u16; 3]],
    ) -> Option<(FillData, Engine, bool)> {
        let hidden = self.hidden_key(window, size);
        self.fills
            .get(&(patch.id, patch.seed))
            .filter(|(p, w, k, pr, ..)| {
                same_fill(p, patch)
                    && *w == window
                    && *k == hidden
                    && prints_agree(pr, print, PRINT_TOLERANCE, Compare::Every)
            })
            .map(|(_, _, _, _, engine, lesser, data)| (Arc::clone(data), *engine, *lesser))
    }

    /// The fill in memory that stands in for the patch's while it is
    /// remade because the crop changed what its window sees: made for
    /// this patch, this window, and this picture under it, under
    /// another crop. Kept until the new fill takes its place.
    pub fn stand_in(
        &mut self,
        patch: &Patch,
        region: &Region,
        image: &WorkingImage,
    ) -> Option<FillData> {
        let (window, _) = self.window_of(patch, region, image);
        let size = (image.width, image.height);
        let hidden = self.hidden_key(window, size);
        let print = window_print(image, region, window);
        let under_another_crop = self
            .fills
            .get(&(patch.id, patch.seed))
            .filter(|(p, w, k, pr, ..)| {
                same_fill(p, patch)
                    && *w == window
                    && *k != hidden
                    && prints_agree(pr, &print, PRINT_TOLERANCE, Compare::Every)
            })
            .map(|(.., data)| Arc::clone(data));
        // LaMa's, kept from before the remove took the window, while the
        // remove makes it.
        under_another_crop.or_else(|| {
            self.superseded(patch, window, &print)
                .map(|(.., data)| Arc::clone(data))
        })
    }

    /// The engine the patch's fill is made by here, or why it is left
    /// as it was ([`engine_for`]). The card's memory is not asked: the
    /// fills ahead are counted whatever it has free, and a fill asks it
    /// once it is sure to start ([`Ai::fill_or_run`]), so a count, or a
    /// fill left for later, gives nothing back and is never left out.
    pub fn engine(
        &mut self,
        patch: &Patch,
        region: &Region,
        image: &WorkingImage,
    ) -> Result<Engine, NoFill> {
        let (window, depth) = self.window_of(patch, region, image);
        // Made with no model, by LaMa's name ([`Ai::held_to_card`]), but
        // where the test loads the remove's graphs.
        #[cfg(any(test, feature = "testing"))]
        if self.fill_by_test.is_some() {
            if self.loads_by_test() && self.held_to_card(patch, window, Engine::Remove) {
                return Ok(Engine::Remove);
            }
            return Ok(Engine::Lama);
        }
        let has = |m: &Model| self.store.as_ref().is_some_and(|s| s.have(m));
        // A Fast one wants its own files too, and names them missing.
        let (have, needed) = match patch.fill_choice() {
            FillChoice::Fast if has(&REMOVE) => (has(&REMOVE_FAST), &REMOVE_FAST),
            _ => (has(&REMOVE), &REMOVE),
        };
        if patch.remove && self.providers.is_empty() {
            self.providers = Provider::available();
        }
        let engine = engine_for(patch.remove, have, &self.providers, window, depth).map_err(
            |e| match e {
                NoFill::Missing(_) => NoFill::Missing(needed),
                e => e,
            },
        )?;
        // Past four times the remove's side, LaMa's where the remove
        // cannot hold it here, as it was before the remove took it.
        let engine =
            if engine == Engine::Remove && past_four(window) && !self.remove_holds(patch, window) {
                Engine::Lama
            } else {
                engine
            };
        if engine == Engine::Lama && !self.fill_available() {
            return Err(NoFill::Missing(&greycard_ai::FILL));
        }
        // Said plainly before any model is asked for: the chain's
        // first model fails on such a card with the shader compiler's
        // words, and a failure here is not counted as a fill ahead.
        if engine == Engine::Remove
            && let Some(why) = self.f16_refusal()
        {
            return Err(NoFill::Failed(why));
        }
        Ok(engine)
    }

    /// The patch's window and depth in `image`, found once for the
    /// patch as it is and the picture's size.
    pub(crate) fn window_of(
        &mut self,
        patch: &Patch,
        region: &Region,
        image: &WorkingImage,
    ) -> (Window, f32) {
        let size = (image.width, image.height);
        if let Some((p, s, w, d)) = self.windows.get(&patch.id)
            && same_fill(p, patch)
            && *s == size
        {
            return (*w, *d);
        }
        let (window, depth) = window_for(region, image.width, image.height);
        self.windows
            .insert(patch.id, (patch.clone(), size, window, depth));
        (window, depth)
    }

    /// The depth of the patch's hole in `window`, as [`Ai::window_of`]
    /// last found it; unknown, as deep as can be, which the remove
    /// takes ([`greycard_ai::remove::takes`]).
    pub(super) fn depth_in(&self, patch: &Patch, window: Window) -> f32 {
        self.windows
            .get(&patch.id)
            .filter(|(p, _, w, _)| same_fill(p, patch) && *w == window)
            .map_or(f32::INFINITY, |(.., depth)| *depth)
    }

    /// Whether the remove would make `patch`'s fill in `window` here
    /// now, where LaMa made it before the remove took windows past four
    /// times its side: drawn for it, its window past four times that
    /// and one it takes, and the remove able to hold it here
    /// ([`Ai::remove_holds`]). A fill kept from LaMa for such a patch is
    /// then made again by the remove ([`Ai::fill_from_disk`]); kept
    /// otherwise.
    pub(super) fn remove_runs_here(&self, patch: &Patch, window: Window) -> bool {
        self.removal_by_size(patch, window) && past_four(window) && self.remove_holds(patch, window)
    }

    /// Whether the remove can make `patch`'s removal in `window` here,
    /// as far as is known before the card is asked: its model in the
    /// store, WebGPU with 16-bit floats in its shaders, a card that may
    /// hold a run at its size ([`Ai::never_holds_removal`],
    /// [`Ai::too_large_removal`]), and the remove not failed nor short
    /// of the card on it in this process ([`Ai::lama_past_four`]).
    pub(super) fn remove_holds(&self, patch: &Patch, window: Window) -> bool {
        let has = |m: &Model| self.store.as_ref().is_some_and(|s| s.have(m));
        let have = match patch.fill_choice() {
            FillChoice::Fast => has(&REMOVE) && has(&REMOVE_FAST),
            _ => has(&REMOVE),
        };
        // A test making fills with no model has the remove.
        let have = have || self.fills_by_test();
        let gpu = if self.providers.is_empty() {
            Provider::available().contains(&Provider::WebGpu)
        } else {
            self.providers.contains(&Provider::WebGpu)
        };
        let lama_here = self
            .lama_past_four
            .get(&patch.id)
            .is_some_and(|(p, w)| same_fill(p, patch) && *w == window);
        have && gpu
            && !lama_here
            && self.never_holds_removal(patch, window).is_none()
            && self.too_large_removal(patch, window).is_none()
            && self.f16_refusal().is_none()
    }

    /// Whether `patch`, drawn for the remove, is made by LaMa here, as
    /// far as is known before the card is asked: a thin stroke past
    /// four times the remove's side, or a window past it the remove
    /// cannot hold here ([`Ai::remove_holds`]). Said as the fill starts.
    pub(crate) fn removal_made_by_lama(
        &mut self,
        patch: &Patch,
        region: &Region,
        image: &WorkingImage,
    ) -> bool {
        if !patch.remove {
            return false;
        }
        let (window, _) = self.window_of(patch, region, image);
        !self.removal_by_size(patch, window)
            || (past_four(window) && !self.remove_holds(patch, window))
    }

    /// Why the remove cannot run on this adapter's shaders
    /// ([`remove_f16_refusal`]), or None.
    pub(super) fn f16_refusal(&self) -> Option<String> {
        #[cfg(any(test, feature = "testing"))]
        if let Some(f16) = self.f16_by_test {
            return remove_f16_refusal(Some(&(f16, "a test's adapter".into())));
        }
        remove_f16_refusal(greycard_ai::runtime::webgpu_shader_f16().as_ref())
    }

    /// LaMa's fill kept for `patch` from before the remove took its
    /// window past four times its side, read from disk while the
    /// remove is to make it ([`Ai::superseded`]): for this window and
    /// this picture under it.
    fn superseded(&self, patch: &Patch, window: Window, print: &[[u16; 3]]) -> Option<&FillMade> {
        self.superseded
            .get(&(patch.id, patch.seed))
            .filter(|(p, w, _, pr, ..)| {
                same_fill(p, patch)
                    && *w == window
                    && prints_agree(pr, print, PRINT_TOLERANCE, Compare::Every)
            })
    }

    /// `patch`'s removal past four times the remove's side made by
    /// LaMa, as before the remove took such windows, where the remove
    /// failed on it or the card was short of it when asked: LaMa's fill
    /// kept for it served where there is one, else made; and the remove
    /// not asked again for it until the file is opened again, so a card
    /// that stays short brings no fill round and nothing made again.
    fn lama_instead(
        &mut self,
        patch: &Patch,
        region: &Region,
        image: &WorkingImage,
        window: Window,
        told: &mut dyn FnMut(usize, usize),
    ) -> Result<(FillData, Engine), NoFill> {
        self.lama_past_four
            .insert(patch.id, (patch.clone(), window));
        let print = window_print(image, region, window);
        if self.superseded(patch, window, &print).is_some()
            && let Some(kept) = self.superseded.remove(&(patch.id, patch.seed))
        {
            let made = (Arc::clone(&kept.6), kept.4);
            self.fills.insert((patch.id, patch.seed), kept);
            return Ok(made);
        }
        self.fill_or_run(patch, region, image, |_| true, told)
    }

    /// Whether `patch` is a removal the remove makes in `window`, by
    /// its size and its hole's depth ([`engine_for`]), whether or not
    /// the remove can run here.
    pub(crate) fn removal_by_size(&self, patch: &Patch, window: Window) -> bool {
        patch.remove
            && greycard_ai::remove::takes(window.width, window.height, self.depth_in(patch, window))
    }

    /// The region's window made up from what is around it, in the
    /// picture's own values, and the engine that made it ([`Engine`],
    /// [`engine_for`]); or why not. Kept by patch, seed, window, and
    /// the picture under the window, so a slider elsewhere does not run
    /// the model again.
    pub fn fill(
        &mut self,
        patch: &Patch,
        region: &Region,
        image: &WorkingImage,
    ) -> Result<(FillData, Engine), NoFill> {
        self.fill_or_run(patch, region, image, |_| true, &mut |_, _| {})
    }

    /// [`Ai::fill`], with `starting` told the engine when a fill not
    /// kept is about to be made, since that takes a while, and asked
    /// whether to make it now: [`NoFill::Later`] when not, nothing
    /// loaded. `told` is given the remove's UNet calls made, and of
    /// how many, as it makes them; LaMa's one call tells nothing.
    pub fn fill_or_run(
        &mut self,
        patch: &Patch,
        region: &Region,
        image: &WorkingImage,
        starting: impl FnOnce(Engine) -> bool,
        told: &mut dyn FnMut(usize, usize),
    ) -> Result<(FillData, Engine), NoFill> {
        let (window, depth) = self.window_of(patch, region, image);
        let print = window_print(image, region, window);
        let size = (image.width, image.height);
        // A kept removal made below its size is a step-down for whatever
        // takes it, as when it was made ([`Ai::take_stepped_down`]).
        if let Some((data, engine, lesser)) = self.fill_in_memory(patch, window, size, &print) {
            self.stepped_down |= lesser;
            return Ok((data, engine));
        }
        if self.fill_from_disk(patch, region, size, window, &print)
            && let Some((data, engine, lesser)) = self.fill_in_memory(patch, window, size, &print)
        {
            self.stepped_down |= lesser;
            return Ok((data, engine));
        }
        if let Some(why) = self.failed_before(patch, region, image) {
            return Err(NoFill::Failed(why));
        }
        // A card under the remove's need never holds it, as the panel
        // greys it: refused at once, before its model is asked for (it is
        // not offered) and with nothing given back or let go.
        if let Some((need, have)) = self.never_on_card(patch, window) {
            return Err(NoFill::Card { need, have });
        }
        // Too large for this card at any size it may run at: refused
        // from its window alone, before its model or the card is asked.
        if let Some((need, card, size)) = self.too_large_for_card(patch, window) {
            tracing::info!(
                "fill {}: a window of {}x{} runs at {size} at the least, which needs {} GiB cold, past the card's {} GiB: too large for this card",
                patch.name(),
                window.width,
                window.height,
                gib_said(need),
                gib_said(card)
            );
            return Err(NoFill::TooLarge { need, card });
        }
        if self.runtime_off() {
            greycard_ai::runtime::status().map_err(|why| NoFill::Failed(why.to_string()))?;
        }
        if self.store.is_none() {
            return Err(NoFill::Missing(&greycard_ai::FILL));
        }
        let engine = self.engine(patch, region, image)?;
        // Refused as it is, with nothing changed since: said so again,
        // and nothing asked of the card.
        if self.held_to_card(patch, window, engine)
            && let Some(why) = self.still_refused(patch, window)
        {
            // Its figures again, so the window says what it said the
            // first time.
            let refused = self.refused.get(&patch.id);
            self.short_figures = refused.map(|(_, _, at, need, ..)| (*need, *at));
            self.short_ours = refused.is_some_and(|r| r.5);
            return Err(NoFill::Failed(why));
        }
        if !starting(engine) {
            // A develop's first round leaves it for the round after: what
            // that round will run, said once here, at the start.
            let ran = match engine {
                Engine::Remove => format!(
                    "the remove at {} at most",
                    greycard_ai::remove::run_size(window.width, window.height)
                        .unwrap_or(greycard_ai::remove::MAX)
                ),
                Engine::Lama => {
                    let scale = greycard_ai::fill::scale_for(depth);
                    let lesser = if patch.remove {
                        ", a thin hole in a window past the remove's largest"
                    } else {
                        ""
                    };
                    format!(
                        "LaMa at {scale:.2} ({}x{}){lesser}",
                        (window.width as f32 * scale).round(),
                        (window.height as f32 * scale).round()
                    )
                }
            };
            tracing::info!(
                "fill {}: a window of {}x{}, to be made by {ran}",
                patch.name(),
                window.width,
                window.height
            );
            return Err(NoFill::Later);
        }
        // Sure to start, the card is asked: given back on a short, and
        // waited on as an export's [`Patience`] says ([`Ai::room`]). What
        // the window lent for it stays lent across the removals after it
        // until the worker ends the loan ([`Ai::end_window_loan`]).
        let removal = self.held_to_card(patch, window, engine);
        // Read before the ask, which takes it.
        let last = self.last_ask_at_1024(patch, window);
        let side = if removal {
            // Past four times the remove's side, a card short of it now
            // leaves the fill LaMa's, as it was before the remove took
            // such windows: nothing refused, nothing said short.
            let said = self.shorts_said();
            let side = match self.room_for_remove(patch, window) {
                Ok(side) => side,
                Err(why) if past_four(window) => {
                    // An export's patience is not spent on it either.
                    self.say_shorts(said);
                    self.refused.remove(&patch.id);
                    self.short_at_1024.remove(&patch.id);
                    tracing::info!(
                        "fill {}: the card is short of the remove for a window of {}x{} ({why:?}); LaMa's, as before the remove took such windows",
                        patch.name(),
                        window.width,
                        window.height
                    );
                    return self.lama_instead(patch, region, image, window, told);
                }
                Err(why) => return Err(why),
            };
            #[cfg(any(test, feature = "testing"))]
            self.rooms_by_test.push(self.fill_room.map(|b| b.room));
            side
        } else {
            greycard_ai::remove::MAX
        };
        // Below the size its window asks, a removal is less than another
        // card would make: so said wherever it is kept. A fill not held
        // to the card runs at the largest.
        let mut lesser = side
            < greycard_ai::remove::run_size(window.width, window.height)
                .unwrap_or(greycard_ai::remove::MAX);
        self.stepped_down |= lesser;
        self.refused.remove(&patch.id);
        self.short_at_1024.remove(&patch.id);
        self.due_at_512.remove(&patch.id);
        self.fills_ran = true;
        #[cfg(any(test, feature = "testing"))]
        self.ran_at_by_test.push((patch.name(), side));
        // A removal about to run, its remove loaded and fitted to the
        // room here; never for LaMa's fill, nor one kept, which were
        // served above. What it leaves is counted held only once it
        // loaded: a load that failed holds nothing.
        if removal {
            if let Err(why) = self.load_remove(patch) {
                if past_four(window) {
                    tracing::info!(
                        "fill {}: the remove would not load ({why:?}); LaMa's, as before the remove took such windows",
                        patch.name()
                    );
                    return self.lama_instead(patch, region, image, window, told);
                }
                return Err(why);
            }
            self.removes_ran = true;
            self.fit_removal(patch, side);
        }
        #[cfg(any(test, feature = "testing"))]
        if let Some(v) = self.fill_by_test.filter(|_| engine != Engine::Remove) {
            if v < 0.0 {
                return Err(NoFill::Failed("the model would not load".into()));
            }
            // A test's removal ran: what it left is counted as a real
            // one's is.
            if removal {
                self.note_context();
            }
            let data = vec![v; region.width * region.height * 3];
            let data = self.keep_fill(patch, region, image, window, (engine, lesser), data);
            return Ok((data, engine));
        }
        let store = self.store.clone().expect("a store, asked above");
        if self.providers.is_empty() {
            self.providers = Provider::available();
        }
        let Window {
            x: wx,
            y: wy,
            width: ww,
            height: wh,
        } = window;
        let to_srgb = greycard_render::export::Space::Srgb.matrix();
        let from_srgb = invert(&to_srgb);
        // The hole the engine is given: the region's coverage, and what
        // the crop hides of the window, which the user never saw, so
        // the engine is not shown it either ([`crate::shown`]).
        let hidden = self.hidden(window, (image.width, image.height));
        let hole = engine_hole(region, window, hidden.as_deref());
        // The picture's values over the window.
        let mut values = Vec::with_capacity(ww * wh * 3);
        let (mut luma_sum, mut luma_n) = (0.0f32, 0usize);
        for y in 0..wh {
            for x in 0..ww {
                let i = ((wy + y) * image.width + wx + x) * 3;
                let p = [image.data[i], image.data[i + 1], image.data[i + 2]];
                let s = mul(&to_srgb, p).map(|v| v.max(0.0));
                values.extend(s);
                if hole[y * ww + x] <= 0.0 {
                    luma_sum += 0.2126 * s[0] + 0.7152 * s[1] + 0.0722 * s[2];
                    luma_n += 1;
                }
            }
        }
        // The window shown at a middle grey, so the model sees a picture.
        let mean = if luma_n > 0 {
            luma_sum / luma_n as f32
        } else {
            0.18
        };
        let gain = (0.18 / mean.max(1e-4)).clamp(0.25, 16.0);
        let encoded: Vec<f32> = values.iter().map(|v| encode(v * gain)).collect();
        let input = Rgbf::new(ww, wh, encoded);
        // The hidden pixels made the hole deeper: LaMa's scale follows,
        // so near a crop's edge LaMa may take the window down further
        // and fill softer, the regrain making up the grain.
        let lama_depth = if hidden.is_some() {
            greycard_ai::fill::depth(&hole, ww, wh)
        } else {
            depth
        };
        let started = Instant::now();
        // The scale LaMa made the window at; the remove's answer is
        // regrained at any factor it was taken down by, so it counts
        // as its own pixels here.
        let (filled, scale) = match engine {
            Engine::Lama => {
                // Said by the depth the engine was chosen by, the hole
                // before what the crop hides.
                if patch.remove && !greycard_ai::remove::takes(ww, wh, depth) {
                    tracing::info!(
                        "fill {}: a window of {ww}x{wh} is {:.2} times the remove's {}, and LaMa sees its hole, {depth:.0} deep, more than {} times finer; LaMa makes it",
                        patch.name(),
                        ww.max(wh) as f32 / greycard_ai::remove::MAX as f32,
                        greycard_ai::remove::MAX,
                        greycard_ai::remove::FACTOR
                    );
                } else if patch.remove {
                    tracing::info!(
                        "fill {}: a window of {ww}x{wh}, past four times the remove's {}, that the remove cannot make here; LaMa makes it",
                        patch.name(),
                        greycard_ai::remove::MAX
                    );
                }
                // The card is asked right before the load and the run.
                let on = self.lama_room(greycard_ai::fill::tile_pixels(ww, wh, lama_depth));
                if self.fill.is_none() {
                    match Fill::load(&store, &on) {
                        Ok(f) => self.fill = Some(f),
                        Err(e) => {
                            // The worker warns, with the patch's name.
                            tracing::debug!("fill model: {e}");
                            return Err(NoFill::Failed(e.to_string()));
                        }
                    }
                }
                let fill = self.fill.as_mut().expect("LaMa, loaded above");
                let made = match fill.fill_window(&input, &hole, lama_depth) {
                    Ok(f) => f,
                    Err(e) => {
                        tracing::debug!("fill: {e}");
                        return Err(self.remember_failure(patch, window, size, e.to_string()));
                    }
                };
                let fill = self.fill.as_ref().expect("LaMa, loaded above");
                // A deep hole in one smooth surface is that surface,
                // whatever LaMa drew there, as the remove's is.
                let (image, surface) = greycard_ai::remove::surfaced(&input, &hole, &made.image);
                // LaMa's answer sits a little off the picture's level
                // too, across a wide hole; matched across the edge as
                // the remove's is.
                let (image, under) = greycard_ai::remove::matched(&input, &hole, &image);
                let (image, evened) = greycard_ai::remove::evened(&input, &hole, &image);
                let made = greycard_ai::fill::Filled { image, ..made };
                tracing::info!(
                    "fill {}: LaMa, a window of {ww}x{wh} at {:.2} ({}x{}), {} tile(s) of up to {} on {}, {:.2}s",
                    patch.name(),
                    made.scale,
                    made.size.0,
                    made.size.1,
                    made.tiles,
                    greycard_ai::fill::MAX,
                    fill.provider().name(),
                    started.elapsed().as_secs_f64()
                );
                if let Some(s) = surface {
                    tracing::info!(
                        "fill {}: made from the smooth surface round it ({:.0}% of it), fitted to {:.4} in blocks of {}, {:.0}% of the surround",
                        patch.name(),
                        100.0 * s.strength,
                        s.spread,
                        s.block,
                        100.0 * s.share
                    );
                }
                if let Some(g) = under {
                    tracing::info!(
                        "fill {}: level under the hole matched to the picture's across its edge, gain {:.3}, {:.3}, and {:.3} in R, G, and B",
                        patch.name(),
                        g.gain[0],
                        g.gain[1],
                        g.gain[2]
                    );
                }
                if let Some(m) = evened {
                    tracing::info!(
                        "fill {}: the fill's middle brought to the smooth surface round it, by up to {:.1}%, mean gains {:.3}, {:.3}, and {:.3} in R, G, and B",
                        patch.name(),
                        100.0 * m.largest,
                        m.mean[0],
                        m.mean[1],
                        m.mean[2]
                    );
                }
                (made.image, made.scale)
            }
            Engine::Remove => {
                // A queue of fills keeps the UNet open across them, at
                // the sizes the machine's memory allows.
                let remove = self.remove.as_mut().expect("the remove, loaded above");
                remove.hold_unet(self.fills_queued);
                if let Err(e) = remove.set_steps(steps_for(patch)) {
                    if past_four(window) {
                        tracing::info!("fill {}: the remove failed ({e}); LaMa's", patch.name());
                        return self.lama_instead(patch, region, image, window, told);
                    }
                    return Err(self.remember_failure(patch, window, size, e.to_string()));
                }
                let said = self.shorts_said();
                let made = self.run_removal(patch, window, (side, last), (&input, &hole), told);
                // Whether its context outlived it, for the next removal.
                self.note_context();
                let made = match made {
                    Ok((f, at)) => {
                        lesser |= at < side;
                        f
                    }
                    Err(e) => {
                        tracing::debug!("remove: {e}");
                        let short = matches!(e, greycard_ai::runtime::Error::Short(_));
                        if past_four(window) {
                            // Not refused, as where the card was short
                            // of it before it began.
                            if short {
                                self.say_shorts(said);
                                self.refused.remove(&patch.id);
                                self.short_at_1024.remove(&patch.id);
                            }
                            tracing::info!(
                                "fill {}: the remove failed ({e}); LaMa's, as before the remove took such windows",
                                patch.name()
                            );
                            return self.lama_instead(patch, region, image, window, told);
                        }
                        // Refused for the card's memory, it is asked for
                        // again, as one refused before it began is.
                        if short {
                            return Err(NoFill::Failed(e.to_string()));
                        }
                        return Err(self.remember_failure(patch, window, size, e.to_string()));
                    }
                };
                let remove = self.remove.as_ref().expect("the remove, loaded above");
                let t = remove.times();
                tracing::info!(
                    "fill {}: the generative remove in {}, seed {}, a window of {ww}x{wh} taken down by {:.2} to run at {} on {}: loads {:.2}s, encode {:.2}s, {} UNet calls {:.2}s, decode {:.2}s, {:.2}s in all ({:?})",
                    patch.name(),
                    remove.steps().words(),
                    patch.seed,
                    t.factor,
                    t.size,
                    remove.provider().name(),
                    t.loads,
                    t.encode,
                    t.unet_calls,
                    t.steps,
                    t.decode,
                    t.total,
                    remove.memory()
                );
                if let Some(g) = t.under {
                    tracing::info!(
                        "fill {}: level under the hole matched to the picture's across its edge, gain {:.3}, {:.3}, and {:.3} in R, G, and B",
                        patch.name(),
                        g.gain[0],
                        g.gain[1],
                        g.gain[2]
                    );
                }
                (made, 1.0)
            }
        };
        if let Some(dir) = std::env::var_os("GREYCARD_AI_DUMP") {
            let dir = std::path::PathBuf::from(dir);
            let png = |name: &str, img: &Rgbf| {
                let data: Vec<u8> = img
                    .data
                    .iter()
                    .map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8)
                    .collect();
                if let Err(e) = image::save_buffer(
                    dir.join(name),
                    &data,
                    img.width as u32,
                    img.height as u32,
                    image::ExtendedColorType::Rgb8,
                ) {
                    tracing::warn!("dump {name}: {e}");
                }
            };
            png("fill_in.png", &input);
            png("fill_out.png", &filled);
            let hole8: Vec<u8> = hole.iter().map(|v| (v * 255.0) as u8).collect();
            if let Err(e) = image::save_buffer(
                dir.join("fill_hole.png"),
                &hole8,
                ww as u32,
                wh as u32,
                image::ExtendedColorType::L8,
            ) {
                tracing::warn!("dump fill_hole.png: {e}");
            }
        }
        // The region's window, decoded to the picture's values; where
        // the region reaches past the window (its ring, at the frame's
        // edge) the picture as it is, under no coverage.
        let mut out = Vec::with_capacity(region.width * region.height * 3);
        for y in 0..region.height {
            for x in 0..region.width {
                let (px, py) = (region.x + x, region.y + y);
                if (wx..wx + ww).contains(&px) && (wy..wy + wh).contains(&py) {
                    let s = filled.at(px - wx, py - wy).map(|v| decode(v) / gain);
                    out.extend(mul(&from_srgb, s));
                } else {
                    let i = (py * image.width + px) * 3;
                    out.extend_from_slice(&image.data[i..i + 3]);
                }
            }
        }
        // Taken down for LaMa, the hole comes back smooth where the
        // frame round it has grain; at its own pixels it keeps its
        // own. The remove's answer is smooth at any size, its VAE
        // giving back no grain: the frame's is put back always.
        if regrains(engine, scale)
            && let Some(r) = regrain(
                &mut out,
                region,
                window,
                hidden.as_deref(),
                image,
                patch.id ^ (u64::from(patch.seed) << 40),
            )
        {
            tracing::info!(
                "fill {}: the frame's noise put back, luma and chroma sigma at {:.2}: {:.5} and {:.5} round the hole, {:.5} and {:.5} in the fill before, {:.5} and {:.5} after; spread at one over two {:.2} and {:.2} round the hole, {:.2} and {:.2} in the fill before, drawn smoothed by {:.2} and {:.2} px",
                patch.name(),
                r.level,
                r.frame[0],
                r.frame[1],
                r.before[0],
                r.before[1],
                r.after[0],
                r.after[1],
                r.shape[0].ratio[0],
                r.shape[0].ratio[1],
                r.shape[1].ratio[0],
                r.shape[1].ratio[1],
                r.widths[0],
                r.widths[1]
            );
        }
        let out = self.keep_fill(patch, region, image, window, (engine, lesser), out);
        Ok((out, engine))
    }
}

fn mul(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2])
}

fn invert(m: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let c = |r: usize, k: usize| {
        let (r1, r2) = ((r + 1) % 3, (r + 2) % 3);
        let (k1, k2) = ((k + 1) % 3, (k + 2) % 3);
        m[r1][k1] * m[r2][k2] - m[r1][k2] * m[r2][k1]
    };
    std::array::from_fn(|r| std::array::from_fn(|k| c(k, r) / det))
}

fn encode(v: f32) -> f32 {
    greycard_render::finish::encode(v.clamp(0.0, 1.0))
}

fn decode(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
mod tests;
