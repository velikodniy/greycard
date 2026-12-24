//! Translate the tool's absolute controls, never a partial sidecar, onto one edit.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use greycard_core::stop::Stop;
use greycard_edit::geometry::{Aspect, Crop, MAX_ANGLE, MIN_CROP};
use greycard_edit::preset::Store;
use greycard_edit::white::{TEMPERATURE_RANGE, TINT_RANGE, picture_offset_range};
use greycard_edit::{DisplayCurve, Edit, Noise, Preset, WhiteBalance};
use greycard_edit_io::on_disk::{self, Lift, Trouble, frame_shape};
use greycard_engine::settings::Shared;
use greycard_engine::stages::{Facts, InputKind};
use greycard_engine::worker::{Format, Photo};
use greycard_lens::Database;
use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};

pub(super) const MIN_LONG_EDGE: u32 = 16;
pub(super) const MAX_PREVIEW_LONG_EDGE: u32 = 1600;
pub(super) const DEFAULT_PREVIEW_LONG_EDGE: u32 = 1024;

const EXPOSURE_RANGE: (f64, f64) = (-5.0, 5.0);
const CONTRAST_RANGE: (f64, f64) = (0.5, 2.0);
const TONE_RANGE: (f64, f64) = (-2.0, 2.0);
const BLACKS_RANGE: (f64, f64) = (-0.3, 0.3);
const UNIT_RANGE: (f64, f64) = (-1.0, 1.0);

/// Absolute settings. Missing or null fields keep the saved or preset value.
#[derive(Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Edits {
    /// Exact key from list_presets. Applied before all other settings.
    #[schemars(length(min = 1))]
    preset: Option<String>,
    /// Enable light adjustments. Set true when changing sliders in a disabled section.
    light_enabled: Option<bool>,
    /// Overall exposure in EV. Positive brightens the picture.
    #[schemars(range(min = EXPOSURE_RANGE.0, max = EXPOSURE_RANGE.1))]
    exposure: Option<f64>,
    /// Contrast multiplier. Neutral is 1.
    #[schemars(range(min = CONTRAST_RANGE.0, max = CONTRAST_RANGE.1))]
    contrast: Option<f64>,
    /// Highlight shift in EV. Lower to darken bright areas.
    #[schemars(range(min = TONE_RANGE.0, max = TONE_RANGE.1))]
    highlights: Option<f64>,
    /// Midtone shift in EV.
    #[schemars(range(min = TONE_RANGE.0, max = TONE_RANGE.1))]
    midtones: Option<f64>,
    /// Shadow shift in EV. Raise to open dark areas.
    #[schemars(range(min = TONE_RANGE.0, max = TONE_RANGE.1))]
    shadows: Option<f64>,
    /// White point shift in EV.
    #[schemars(range(min = TONE_RANGE.0, max = TONE_RANGE.1))]
    whites: Option<f64>,
    /// Black point as a fraction, not EV. Positive lifts blacks.
    #[schemars(range(min = BLACKS_RANGE.0, max = BLACKS_RANGE.1))]
    blacks: Option<f64>,
    /// Enable saturation and vibrance.
    color_enabled: Option<bool>,
    /// Overall color intensity. Neutral is 0.
    #[schemars(range(min = UNIT_RANGE.0, max = UNIT_RANGE.1))]
    saturation: Option<f64>,
    /// Favors muted colors and protects skin tones. Neutral is 0.
    #[schemars(range(min = UNIT_RANGE.0, max = UNIT_RANGE.1))]
    vibrance: Option<f64>,
    /// Enable texture, clarity, structure, and dehaze.
    detail_enabled: Option<bool>,
    /// Fine detail contrast. Negative softens texture.
    #[schemars(range(min = UNIT_RANGE.0, max = UNIT_RANGE.1))]
    texture: Option<f64>,
    /// Local contrast in the midtones.
    #[schemars(range(min = UNIT_RANGE.0, max = UNIT_RANGE.1))]
    clarity: Option<f64>,
    /// Contrast of broader details than texture.
    #[schemars(range(min = UNIT_RANGE.0, max = UNIT_RANGE.1))]
    structure: Option<f64>,
    /// Positive removes haze. Negative adds it.
    #[schemars(range(min = UNIT_RANGE.0, max = UNIT_RANGE.1))]
    dehaze: Option<f64>,
    /// Display curve for a raw only.
    display_curve: Option<Curve>,
    /// Camera or picture white (as_shot), a color raw's light (custom), or a picture's offset.
    white_balance: Option<White>,
    /// Degrees counterclockwise. Applied before crop.
    #[schemars(range(min = -MAX_ANGLE, max = MAX_ANGLE))]
    straighten: Option<f64>,
    /// Fractions of the visible image after preset and straighten, before this crop.
    /// Origin at top left. x + w and y + h must not exceed 1.
    crop: Option<Rectangle>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum Curve {
    Channels,
    Agx,
}

impl From<DisplayCurve> for Curve {
    fn from(curve: DisplayCurve) -> Self {
        match curve {
            DisplayCurve::Channels => Self::Channels,
            DisplayCurve::Agx => Self::Agx,
        }
    }
}

impl From<Curve> for DisplayCurve {
    fn from(curve: Curve) -> Self {
        match curve {
            Curve::Channels => Self::Channels,
            Curve::Agx => Self::Agx,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum White {
    // Empty struct variant so `deny_unknown_fields` rejects extra keys alongside `as_shot`.
    AsShot {},
    Custom {
        /// Light temperature in kelvin. Higher warms the picture.
        #[schemars(range(min = TEMPERATURE_RANGE.0, max = TEMPERATURE_RANGE.1))]
        temperature: f64,
        /// Light tint in Duv. Positive corrects green light by making the picture more magenta.
        #[schemars(range(min = -TINT_RANGE, max = TINT_RANGE))]
        tint: f64,
    },
    Offset {
        /// Positive warms the picture. See offset_range.mired in the preview.
        mired: f64,
        /// Duv shift. Positive makes the picture more magenta. See offset_range.tint.
        tint: f64,
    },
}

impl From<WhiteBalance> for White {
    fn from(white: WhiteBalance) -> Self {
        match white {
            WhiteBalance::AsShot => Self::AsShot {},
            WhiteBalance::Custom { temperature, tint } => Self::Custom { temperature, tint },
            WhiteBalance::Offset { mired, tint } => Self::Offset { mired, tint },
        }
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Rectangle {
    /// Left edge as a fraction of width.
    #[schemars(range(min = 0, max = 1))]
    x: f64,
    /// Top edge as a fraction of height.
    #[schemars(range(min = 0, max = 1))]
    y: f64,
    /// Width as a fraction of the visible width.
    #[schemars(range(min = MIN_CROP, max = 1))]
    w: f64,
    /// Height as a fraction of the visible height.
    #[schemars(range(min = MIN_CROP, max = 1))]
    h: f64,
}

#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct PresetSummary {
    /// Exact key to pass as edits.preset.
    pub(super) key: String,
    /// Display name of the preset.
    pub(super) name: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct PresetList {
    /// Installed develop presets in store order.
    pub(super) presets: Vec<PresetSummary>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PhotoKind {
    Raw,
    Picture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum EditBase {
    Saved,
    Default,
}

#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct Controls {
    light_enabled: bool,
    exposure: f64,
    contrast: f64,
    highlights: f64,
    midtones: f64,
    shadows: f64,
    whites: f64,
    blacks: f64,
    color_enabled: bool,
    saturation: f64,
    vibrance: f64,
    detail_enabled: bool,
    texture: f64,
    clarity: f64,
    structure: f64,
    dehaze: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_curve: Option<Curve>,
    white_balance: White,
    straighten: f64,
}

impl Controls {
    fn from_edit(edit: &Edit, is_raw: bool) -> Self {
        Self {
            light_enabled: edit.light.enabled,
            exposure: decimal(edit.light.exposure),
            contrast: decimal(edit.light.tone.contrast),
            highlights: decimal(edit.light.tone.highlights),
            midtones: decimal(edit.light.tone.midtones),
            shadows: decimal(edit.light.tone.shadows),
            whites: decimal(edit.light.tone.whites),
            blacks: decimal(edit.light.tone.blacks),
            color_enabled: edit.color.enabled,
            saturation: decimal(edit.color.saturation),
            vibrance: decimal(edit.color.vibrance),
            detail_enabled: edit.detail.enabled,
            texture: decimal(edit.detail.texture),
            clarity: decimal(edit.detail.clarity),
            structure: decimal(edit.detail.structure),
            dehaze: decimal(edit.detail.dehaze),
            display_curve: is_raw.then(|| edit.display_curve.into()),
            white_balance: edit.white_balance.clone().into(),
            straighten: decimal(edit.geometry.angle),
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct OffsetRange {
    /// Allowed [min, max] mired range for white_balance.mode = "offset".
    mired: (f64, f64),
    /// Allowed [min, max] Duv tint range for white_balance.mode = "offset".
    tint: (f64, f64),
}

#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct PhotoSummary {
    /// Whether the source is a raw or a rendered picture.
    pub(super) kind: PhotoKind,
    /// Whether edits started from a saved sidecar or frame defaults.
    pub(super) base: EditBase,
    /// Output image width in pixels.
    pub(super) width: u32,
    /// Output image height in pixels.
    pub(super) height: u32,
    /// Encoded image format name.
    pub(super) format: &'static str,
    /// Effective control values after applying presets and overrides.
    pub(super) controls: Controls,
    /// Adjustments or preset sections omitted during rendering.
    pub(super) warnings: Vec<String>,
    /// Allowed white-balance offset ranges for rendered pictures.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) offset_range: Option<OffsetRange>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct ExportSummary {
    /// Written output path.
    pub(super) output: PathBuf,
    #[serde(flatten)]
    pub(super) photo: PhotoSummary,
}

fn preset_store() -> Result<Store> {
    Store::user().context("finding the preset configuration directory")
}

pub(super) fn list_presets() -> Result<PresetList> {
    let store = preset_store()?;
    let presets = store
        .list()
        .into_iter()
        .filter_map(|entry| {
            let Some(key) = store.key_of(&entry.path) else {
                tracing::warn!("skipping non-UTF-8 preset key: {}", entry.path.display());
                return None;
            };
            Some(PresetSummary {
                key,
                name: entry.preset.name,
            })
        })
        .collect();
    Ok(PresetList { presets })
}

fn load_preset(key: &str) -> Result<Preset> {
    ensure!(
        !key.is_empty(),
        "preset must be a nonempty key from list_presets"
    );
    preset_store()?
        .load_by_key(key)
        .map(|entry| entry.preset)
        .with_context(|| format!("unknown preset key: {key}; call list_presets"))
}

fn apply_preset(
    path: &Path,
    key: &str,
    preset: &Preset,
    edit: &mut Edit,
    warnings: &mut Vec<String>,
) {
    let preset = preset.settled(&greycard_edit_io::Stores::user());
    let fitted = greycard_engine::preset_fit::frame_fitted(&preset, path, edit);
    for section in &preset.sections {
        if !fitted.sections.contains(section) {
            warnings.push(format!(
                "preset {key}: {} does not apply to this frame",
                section.name()
            ));
        }
    }
    fitted.apply(edit);
}

fn check(field: &str, value: f64, (min, max): (f64, f64)) -> Result<()> {
    ensure!(
        (min..=max).contains(&value),
        "{field} must be between {min} and {max}"
    );
    Ok(())
}

impl White {
    fn validate(self, is_picture: bool) -> Result<()> {
        match self {
            Self::AsShot {} => Ok(()),
            Self::Custom { temperature, tint } => {
                ensure!(!is_picture, "white_balance custom requires a color raw");
                check("white_balance.temperature", temperature, TEMPERATURE_RANGE)?;
                check("white_balance.tint", tint, (-TINT_RANGE, TINT_RANGE))
            }
            Self::Offset { .. } => {
                ensure!(
                    is_picture,
                    "white_balance offset requires a rendered picture"
                );
                Ok(())
            }
        }
    }

    fn resolve(self, input: &InputKind) -> Result<WhiteBalance> {
        match self {
            Self::AsShot {} => Ok(WhiteBalance::AsShot),
            Self::Custom { temperature, tint } => {
                ensure!(
                    matches!(
                        input,
                        InputKind::Raw {
                            monochrome: false,
                            ..
                        }
                    ),
                    "white_balance custom requires a color raw"
                );
                check("white_balance.temperature", temperature, TEMPERATURE_RANGE)?;
                check("white_balance.tint", tint, (-TINT_RANGE, TINT_RANGE))?;
                Ok(WhiteBalance::Custom { temperature, tint })
            }
            Self::Offset { mired, tint } => {
                let InputKind::Picture { white, .. } = input else {
                    bail!("white_balance offset requires a rendered picture");
                };
                let (m, t) = picture_offset_range(*white);
                check("white_balance.mired", mired, m)?;
                check("white_balance.tint", tint, t)?;
                Ok(WhiteBalance::offset_of(mired, tint))
            }
        }
    }
}

// JSON numbers here are f64. Use the edit's shortest round-tripping decimal:
// widening 0.3_f32 directly would put blacks outside its own tool schema.
fn decimal(value: f32) -> f64 {
    if value == 0.0 {
        return 0.0;
    }
    if value.fract() == 0.0 {
        return f64::from(value);
    }
    value
        .to_string()
        .parse()
        .expect("an f32 decimal fits in f64")
}

impl Rectangle {
    fn validate(&self) -> Result<()> {
        let Self { x, y, w, h } = *self;
        let min = decimal(MIN_CROP);
        ensure!(
            x >= 0.0 && y >= 0.0 && w >= min && h >= min && x + w <= 1.0 && y + h <= 1.0,
            "crop requires x, y >= 0, w, h >= {MIN_CROP}, x + w <= 1 and y + h <= 1"
        );
        Ok(())
    }

    fn apply(&self, edit: &mut Edit, facts: &Facts) -> Result<()> {
        self.validate()?;
        let Self { x, y, w, h } = *self;
        let (width, height) = facts.full();
        let (width, height) = (width as f32, height as f32);
        let g = &mut edit.geometry;
        let b = g.effective_crop(width, height, facts.camera());
        let crop = Crop::of([
            b.x + x as f32 * b.w,
            b.y + y as f32 * b.h,
            w as f32 * b.w,
            h as f32 * b.h,
        ]);
        let (pw, ph) = g.plane_size(width, height);
        ensure!(
            crop.w * pw >= 1.0 && crop.h * ph >= 1.0,
            "crop must be at least one pixel on each side"
        );
        ensure!(
            g.holds(&crop, width, height),
            "crop does not fit the straightened picture"
        );
        g.crop = Some(crop);
        g.aspect = Aspect::Free;
        g.portrait = false;
        Ok(())
    }
}

fn validate_section<const N: usize>(
    switch: &str,
    requested: Option<bool>,
    sliders: [(&'static str, Option<f64>, (f64, f64)); N],
) -> Result<()> {
    for (name, value, range) in sliders {
        if let Some(value) = value {
            ensure!(
                requested != Some(false),
                "set {switch} to true to change {name}"
            );
            check(name, value, range)?;
        }
    }
    Ok(())
}

fn apply_section<const N: usize>(
    switch: &str,
    requested: Option<bool>,
    enabled: &mut bool,
    sliders: [(&'static str, Option<f64>, &mut f32); N],
) -> Result<()> {
    if let Some(on) = requested {
        *enabled = on;
    }
    for (name, value, target) in sliders {
        if let Some(value) = value {
            ensure!(*enabled, "set {switch} to true to change {name}");
            *target = value as f32;
        }
    }
    Ok(())
}

impl Edits {
    /// Reject frame-independent input errors before reading sidecars or decoding.
    fn validate(&self, is_picture: bool) -> Result<()> {
        validate_section(
            "light_enabled",
            self.light_enabled,
            [
                ("exposure", self.exposure, EXPOSURE_RANGE),
                ("contrast", self.contrast, CONTRAST_RANGE),
                ("highlights", self.highlights, TONE_RANGE),
                ("midtones", self.midtones, TONE_RANGE),
                ("shadows", self.shadows, TONE_RANGE),
                ("whites", self.whites, TONE_RANGE),
                ("blacks", self.blacks, BLACKS_RANGE),
            ],
        )?;
        validate_section(
            "color_enabled",
            self.color_enabled,
            [
                ("saturation", self.saturation, UNIT_RANGE),
                ("vibrance", self.vibrance, UNIT_RANGE),
            ],
        )?;
        validate_section(
            "detail_enabled",
            self.detail_enabled,
            [
                ("texture", self.texture, UNIT_RANGE),
                ("clarity", self.clarity, UNIT_RANGE),
                ("structure", self.structure, UNIT_RANGE),
                ("dehaze", self.dehaze, UNIT_RANGE),
            ],
        )?;
        if self.display_curve.is_some() {
            ensure!(!is_picture, "display_curve requires a raw");
        }
        if let Some(white) = self.white_balance {
            white.validate(is_picture)?;
        }
        if let Some(angle) = self.straighten {
            let max = f64::from(MAX_ANGLE);
            check("straighten", angle, (-max, max))?;
        }
        if let Some(crop) = &self.crop {
            crop.validate()?;
        }
        Ok(())
    }

    fn apply(&self, edit: &mut Edit, facts: &Facts) -> Result<()> {
        self.validate(!facts.is_raw())?;
        let light = &mut edit.light;
        let tone = &mut light.tone;
        apply_section(
            "light_enabled",
            self.light_enabled,
            &mut light.enabled,
            [
                ("exposure", self.exposure, &mut light.exposure),
                ("contrast", self.contrast, &mut tone.contrast),
                ("highlights", self.highlights, &mut tone.highlights),
                ("midtones", self.midtones, &mut tone.midtones),
                ("shadows", self.shadows, &mut tone.shadows),
                ("whites", self.whites, &mut tone.whites),
                ("blacks", self.blacks, &mut tone.blacks),
            ],
        )?;
        let color = &mut edit.color;
        apply_section(
            "color_enabled",
            self.color_enabled,
            &mut color.enabled,
            [
                ("saturation", self.saturation, &mut color.saturation),
                ("vibrance", self.vibrance, &mut color.vibrance),
            ],
        )?;
        let detail = &mut edit.detail;
        apply_section(
            "detail_enabled",
            self.detail_enabled,
            &mut detail.enabled,
            [
                ("texture", self.texture, &mut detail.texture),
                ("clarity", self.clarity, &mut detail.clarity),
                ("structure", self.structure, &mut detail.structure),
                ("dehaze", self.dehaze, &mut detail.dehaze),
            ],
        )?;
        if let Some(curve) = self.display_curve {
            edit.display_curve = curve.into();
        }
        if let Some(white) = self.white_balance {
            edit.white_balance = white.resolve(&facts.input)?;
        }
        if let Some(angle) = self.straighten {
            edit.geometry.angle = angle as f32;
        }
        if let Some(crop) = &self.crop {
            crop.apply(edit, facts)?;
        }
        Ok(())
    }
}

/// Warn about unsupported mask shapes that are active in the final edit.
fn unknown_shape_warnings(edit: &Edit) -> Vec<String> {
    edit.adjustments
        .iter()
        .filter(|a| {
            a.enabled
                && a.mask
                    .components
                    .iter()
                    .any(|c| c.enabled && c.shape.is_unknown())
        })
        .map(|a| format!("{}: unsupported shapes were left out of this mask", a.name))
        .collect()
}

/// Develop the complete recipe and report what actually made it into the file.
pub(super) fn develop(
    path: &Path,
    edits: &Edits,
    format: Format,
    long_edge: Option<u32>,
    lenses: Option<Arc<Database>>,
    stop: &Stop,
) -> Result<(Vec<u8>, PhotoSummary)> {
    ensure!(!path.as_os_str().is_empty(), "path must not be empty");
    let metadata = path
        .metadata()
        .with_context(|| format!("reading path {}", path.display()))?;
    ensure!(
        metadata.is_file(),
        "path is not a regular file: {}",
        path.display()
    );
    ensure!(
        greycard_core::decode::is_frame_path(path),
        "unsupported photo path: {}",
        path.display()
    );
    ensure!(
        !greycard_core::picture::is_hdr_heif_file(path),
        "path names an unsupported HDR HEIF picture"
    );

    let is_picture = greycard_core::picture::is_picture_path(path);
    edits.validate(is_picture)?;
    let preset = edits
        .preset
        .as_deref()
        .map(|key| load_preset(key).map(|preset| (key, preset)))
        .transpose()?;

    let (sidecar, trouble) =
        on_disk::read_edit_fresh(path, Shared::load().fresh(), frame_shape, Lift::Read);
    if let Some(Trouble::Unreadable(e)) = trouble {
        bail!("reading sidecar for {}: {e}", path.display());
    }
    let base = if sidecar.line.recorded() {
        EditBase::Saved
    } else {
        EditBase::Default
    };
    let mut edit = sidecar
        .line
        .ready()
        .context("sidecar masks cannot be placed without the frame shape")?
        .clone();
    let turn = sidecar.turn;
    let fresh = on_disk::line_never_developed(&sidecar.line);
    drop(sidecar);
    let photo = Photo::open(path, turn).with_context(|| format!("decoding {}", path.display()))?;
    let facts = photo.facts();
    if facts.is_raw() && fresh {
        edit.noise.learned_strength = Noise::blend_for_iso(facts.identity.shot.iso);
    }
    let mut warnings = Vec::new();
    if let Some((key, preset)) = &preset {
        apply_preset(path, key, preset, &mut edit, &mut warnings);
    }
    edits.apply(&mut edit, &facts)?;
    let controls = Controls::from_edit(&edit, facts.is_raw());
    // The renderer sees only live shapes. A preset may replace the
    // sidecar's adjustments or add its own, so check the final edit.
    warnings.extend(unknown_shape_warnings(&edit));
    let (kind, offset_range) = match &facts.input {
        InputKind::Picture { white, .. } => {
            let (mired, tint) = picture_offset_range(*white);
            (PhotoKind::Picture, Some(OffsetRange { mired, tint }))
        }
        InputKind::Raw { .. } => (PhotoKind::Raw, None),
    };
    drop(facts);
    ensure!(!stop.is_stopped(), "request cancelled");
    let encoded = photo
        .encode(&edit, format, long_edge, lenses, stop)
        .with_context(|| format!("rendering {} as {}", path.display(), format.name()))?;
    warnings.extend(encoded.left_out);
    let summary = PhotoSummary {
        kind,
        base,
        width: encoded.width,
        height: encoded.height,
        format: format.name(),
        controls,
        warnings,
        offset_range,
    };
    Ok((encoded.bytes, summary))
}

#[cfg(test)]
mod tests {
    use greycard_core::TempTint;
    use greycard_core::raw::{Orientation, Shot};
    use greycard_edit::mask::{Component, LandscapeGroup, Shape};
    use greycard_engine::stages::Identity;
    use serde_json::json;

    use super::*;

    fn raw_facts(monochrome: bool) -> Facts {
        Facts {
            input: InputKind::Raw {
                pattern: None,
                crop: (160, 100),
                tag: Orientation::Normal,
                warp: None,
                shading: false,
                merged: false,
                headroom: 0.0,
                makers: None,
                own_render: false,
                lens_corrected: false,
                monochrome,
                white: None,
                gains: None,
            },
            identity: Identity {
                make: String::new(),
                model: String::new(),
                shot: Shot::default(),
            },
            turn: 0,
        }
    }

    fn picture_facts(size: (usize, usize)) -> Facts {
        Facts {
            input: InputKind::Picture {
                size,
                white: TempTint {
                    cct: 6504.0,
                    duv: 0.0,
                },
                bits: 8,
            },
            identity: Identity {
                make: String::new(),
                model: String::new(),
                shot: Shot::default(),
            },
            turn: 0,
        }
    }

    #[test]
    fn slider_and_geometry_bounds_are_validated() {
        for (input, is_picture, why) in [
            (json!({"exposure": 5.0000001}), true, "exposure"),
            (json!({"contrast": 0.49}), true, "contrast"),
            (json!({"highlights": 2.1}), true, "highlights"),
            (json!({"midtones": -3}), true, "midtones"),
            (json!({"shadows": 3}), true, "shadows"),
            (json!({"whites": -2.1}), true, "whites"),
            (json!({"blacks": 0.31}), true, "blacks"),
            (json!({"saturation": -1.1}), true, "saturation"),
            (json!({"vibrance": 1.1}), true, "vibrance"),
            (json!({"texture": 2}), true, "texture"),
            (json!({"clarity": -2}), true, "clarity"),
            (json!({"structure": 1.1}), true, "structure"),
            (json!({"dehaze": 1.1}), true, "dehaze"),
            (
                json!({"light_enabled": false, "exposure": 0}),
                true,
                "light_enabled",
            ),
            (json!({"display_curve": "channels"}), true, "display_curve"),
            (
                json!({"white_balance": {"mode": "custom", "temperature": 5000, "tint": 0}}),
                true,
                "color raw",
            ),
            (
                json!({"white_balance": {"mode": "custom", "temperature": 1999, "tint": 0}}),
                false,
                "temperature",
            ),
            (
                json!({"white_balance": {"mode": "custom", "temperature": 5000, "tint": 0.06}}),
                false,
                "tint",
            ),
            (
                json!({"white_balance": {"mode": "offset", "mired": 1, "tint": 0}}),
                false,
                "picture",
            ),
            (json!({"straighten": -46}), true, "straighten"),
            (
                json!({"crop": {"x": -0.1, "y": 0, "w": 1, "h": 1}}),
                true,
                "crop",
            ),
            (
                json!({"crop": {"x": 0.5, "y": 0, "w": 0.6, "h": 1}}),
                true,
                "crop",
            ),
            (
                json!({"crop": {"x": 0, "y": 0.2, "w": 0.9, "h": 0.9}}),
                true,
                "crop",
            ),
            (
                json!({"crop": {"x": 0, "y": 0, "w": 0.01, "h": 1}}),
                true,
                "crop",
            ),
        ] {
            let edits: Edits = serde_json::from_value(input.clone()).unwrap();
            let err = edits.validate(is_picture).unwrap_err();
            assert!(err.to_string().contains(why), "{input}: {err}");
        }

        for bad in [
            json!({"typo": 1}),
            json!({"white_balance": {"mode": "as_shot", "tint": 0}}),
            json!({"white_balance": {"mode": "offset", "mired": 1}}),
            json!({"crop": {"x": 0, "y": 0, "w": 1, "h": 1, "extra": 0}}),
        ] {
            assert!(
                serde_json::from_value::<Edits>(bad.clone()).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn frame_dependent_checks_and_controls_round_trip() {
        let custom: Edits = serde_json::from_value(
            json!({"white_balance": {"mode": "custom", "temperature": 5000, "tint": 0}}),
        )
        .unwrap();
        assert!(
            custom
                .apply(&mut Edit::default(), &raw_facts(true))
                .unwrap_err()
                .to_string()
                .contains("color raw")
        );
        custom
            .apply(&mut Edit::default(), &raw_facts(false))
            .unwrap();

        let pic = picture_facts((64, 40));
        for (input, why) in [
            (
                json!({"white_balance": {"mode": "offset", "mired": 800, "tint": 0}}),
                "mired",
            ),
            (
                json!({"white_balance": {"mode": "offset", "mired": 0, "tint": 1}}),
                "tint",
            ),
            (
                json!({"crop": {"x": 0, "y": 0, "w": 1, "h": 0.02}}),
                "pixel",
            ),
        ] {
            let edits: Edits = serde_json::from_value(input.clone()).unwrap();
            let err = edits.apply(&mut Edit::for_picture(), &pic).unwrap_err();
            assert!(err.to_string().contains(why), "{input}: {err}");
        }

        let mut disabled = Edit::for_picture();
        disabled.color.enabled = false;
        let vibrance: Edits = serde_json::from_value(json!({"vibrance": 0.2})).unwrap();
        assert!(
            vibrance
                .apply(&mut disabled, &pic)
                .unwrap_err()
                .to_string()
                .contains("color_enabled")
        );

        let mut edit = Edit::for_picture();
        let limits: Edits =
            serde_json::from_value(json!({"blacks": 0.3, "clarity": 0.15, "straighten": -0.2}))
                .unwrap();
        limits.apply(&mut edit, &pic).unwrap();
        let controls = Controls::from_edit(&edit, false);
        assert_eq!(controls.blacks, 0.3);
        assert_eq!(decimal(-0.0_f32), 0.0);
        let replayed: Edits =
            serde_json::from_value(serde_json::to_value(controls).unwrap()).unwrap();
        replayed.apply(&mut Edit::for_picture(), &pic).unwrap();
    }

    #[test]
    fn unknown_shape_warnings_reports_only_active_unsupported_shapes() {
        let adjustment = |id, name: &str, enabled, active, shape| greycard_edit::Adjustment {
            id,
            name: name.into(),
            enabled,
            mask: greycard_edit::Mask {
                components: vec![Component {
                    enabled: active,
                    shape,
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        let unknown = || Shape::Landscape {
            group: LandscapeGroup::Other("grass".into()),
        };
        let mut edit = Edit::for_picture();
        edit.adjustments = vec![
            adjustment(1, "Lawn", true, true, unknown()),
            adjustment(2, "Disabled adjustment", false, true, unknown()),
            adjustment(3, "Disabled shape", true, false, unknown()),
            adjustment(4, "Known", true, true, Shape::Subject {}),
        ];
        let warnings = unknown_shape_warnings(&edit);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("Lawn") && warnings[0].contains("unsupported"));
    }
}
