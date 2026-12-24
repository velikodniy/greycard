//! Translate the tool's absolute controls, never a partial sidecar, onto one edit.

use std::path::Path;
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
use serde::Deserialize;
use serde::de::{self, Error as _, IntoDeserializer, value::MapAccessDeserializer};
use serde_json::{Value, json};

// Serde also accepts structs as positional arrays. A recipe must name
// each field, even when the host skips JSON Schema validation.
pub(super) fn object<'de, D, T>(input: D) -> Result<Option<T>, D::Error>
where
    D: de::Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Object<T>(std::marker::PhantomData<T>);

    impl<'de, T: Deserialize<'de>> de::Visitor<'de> for Object<T> {
        type Value = Option<T>;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an object with named fields or null")
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_map<M: de::MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
            T::deserialize(MapAccessDeserializer::new(map)).map(Some)
        }
    }
    input.deserialize_any(Object(std::marker::PhantomData))
}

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
    #[schemars(range(min = -5, max = 5))]
    exposure: Option<f64>,
    /// Contrast multiplier. Neutral is 1.
    #[schemars(range(min = 0.5, max = 2))]
    contrast: Option<f64>,
    /// Highlight shift in EV. Lower to darken bright areas.
    #[schemars(range(min = -2, max = 2))]
    highlights: Option<f64>,
    /// Midtone shift in EV.
    #[schemars(range(min = -2, max = 2))]
    midtones: Option<f64>,
    /// Shadow shift in EV. Raise to open dark areas.
    #[schemars(range(min = -2, max = 2))]
    shadows: Option<f64>,
    /// White point shift in EV.
    #[schemars(range(min = -2, max = 2))]
    whites: Option<f64>,
    /// Black point as a fraction, not EV. Positive lifts blacks.
    #[schemars(range(min = -0.3, max = 0.3))]
    blacks: Option<f64>,
    /// Enable saturation and vibrance.
    color_enabled: Option<bool>,
    /// Overall color intensity. Neutral is 0.
    #[schemars(range(min = -1, max = 1))]
    saturation: Option<f64>,
    /// Favors muted colors and protects skin tones. Neutral is 0.
    #[schemars(range(min = -1, max = 1))]
    vibrance: Option<f64>,
    /// Enable texture, clarity, structure, and dehaze.
    detail_enabled: Option<bool>,
    /// Fine detail contrast. Negative softens texture.
    #[schemars(range(min = -1, max = 1))]
    texture: Option<f64>,
    /// Local contrast in the midtones.
    #[schemars(range(min = -1, max = 1))]
    clarity: Option<f64>,
    /// Contrast of broader details than texture.
    #[schemars(range(min = -1, max = 1))]
    structure: Option<f64>,
    /// Positive removes haze. Negative adds it.
    #[schemars(range(min = -1, max = 1))]
    dehaze: Option<f64>,
    /// Display curve for a raw only.
    #[serde(default, deserialize_with = "curve")]
    display_curve: Option<Curve>,
    /// Camera or picture white (as_shot), a color raw's light (custom), or a picture's offset.
    #[serde(default, deserialize_with = "object")]
    white_balance: Option<White>,
    /// Degrees counterclockwise. Applied before crop.
    #[schemars(range(min = -MAX_ANGLE, max = MAX_ANGLE))]
    straighten: Option<f64>,
    /// Fractions of the visible image after preset and straighten, before this crop.
    /// Origin at top left. x + w and y + h must not exceed 1.
    #[serde(default, deserialize_with = "object")]
    crop: Option<Rectangle>,
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Curve {
    Channels,
    Agx,
}

// Do not accept Serde's other spelling of a unit variant, {"agx": null}.
fn curve<'de, D: de::Deserializer<'de>>(input: D) -> Result<Option<Curve>, D::Error> {
    let name = Option::<String>::deserialize(input)
        .map_err(|e| D::Error::custom(format_args!("display_curve: {e}")))?;
    name.map(|name| Curve::deserialize(name.into_deserializer()))
        .transpose()
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
enum White {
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
    #[schemars(range(min = 0.02, max = 1))]
    w: f64,
    /// Height as a fraction of the visible height.
    #[schemars(range(min = 0.02, max = 1))]
    h: f64,
}

// Both discovery and lookup use only keys the store itself returns. Store::find
// would also accept an arbitrary file outside the store.
pub(super) fn presets() -> Result<impl Iterator<Item = (String, Preset)>> {
    let store = Store::user().context("finding the preset configuration directory")?;
    Ok(store.list().into_iter().filter_map(move |entry| {
        let Some(key) = store.key_of(&entry.path) else {
            tracing::warn!("skipping non-UTF-8 preset key: {}", entry.path.display());
            return None;
        };
        Some((key, entry.preset))
    }))
}

fn apply_preset(path: &Path, key: &str, edit: &mut Edit, warnings: &mut Vec<String>) -> Result<()> {
    ensure!(
        !key.is_empty(),
        "preset must be a nonempty key from list_presets"
    );
    let (_, preset) = presets()?
        .find(|(k, _)| k == key)
        .with_context(|| format!("unknown preset key: {key}; call list_presets"))?;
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
    Ok(())
}

fn check(field: &str, value: f64, (min, max): (f64, f64)) -> Result<()> {
    ensure!(
        (min..=max).contains(&value),
        "{field} must be between {min} and {max}"
    );
    Ok(())
}

impl White {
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
    if value.fract() == 0.0 {
        return f64::from(value);
    }
    value
        .to_string()
        .parse()
        .expect("an f32 decimal fits in f64")
}

impl Rectangle {
    fn apply(&self, edit: &mut Edit, facts: &Facts) -> Result<()> {
        let Self { x, y, w, h } = *self;
        let min = decimal(MIN_CROP);
        ensure!(
            x >= 0.0 && y >= 0.0 && w >= min && h >= min && x + w <= 1.0 && y + h <= 1.0,
            "crop requires x, y >= 0, w, h >= {MIN_CROP}, x + w <= 1 and y + h <= 1"
        );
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

// Keep the reported values and the fields we change in the same mapping.
// Check the supplied number before narrowing it to the edit's precision.
type Slider<'a> = (&'static str, Option<f64>, &'a mut f32, (f64, f64));

fn section<const N: usize>(
    controls: &mut Value,
    switch: &str,
    requested: Option<bool>,
    enabled: &mut bool,
    sliders: [Slider<'_>; N],
) -> Result<()> {
    if let Some(on) = requested {
        *enabled = on;
    }
    controls[switch] = json!(*enabled);
    for (name, value, target, range) in sliders {
        if let Some(value) = value {
            ensure!(*enabled, "set {switch} to true to change {name}");
            check(name, value, range)?;
            *target = value as f32;
        }
        controls[name] = json!(decimal(*target));
    }
    Ok(())
}

impl Edits {
    fn apply(&self, edit: &mut Edit, facts: &Facts) -> Result<Value> {
        let mut controls = json!({});
        let light = &mut edit.light;
        let tone = &mut light.tone;
        let stops = (-2.0, 2.0);
        section(
            &mut controls,
            "light_enabled",
            self.light_enabled,
            &mut light.enabled,
            [
                ("exposure", self.exposure, &mut light.exposure, (-5.0, 5.0)),
                ("contrast", self.contrast, &mut tone.contrast, (0.5, 2.0)),
                ("highlights", self.highlights, &mut tone.highlights, stops),
                ("midtones", self.midtones, &mut tone.midtones, stops),
                ("shadows", self.shadows, &mut tone.shadows, stops),
                ("whites", self.whites, &mut tone.whites, stops),
                ("blacks", self.blacks, &mut tone.blacks, (-0.3, 0.3)),
            ],
        )?;
        let unit = (-1.0, 1.0);
        let color = &mut edit.color;
        section(
            &mut controls,
            "color_enabled",
            self.color_enabled,
            &mut color.enabled,
            [
                ("saturation", self.saturation, &mut color.saturation, unit),
                ("vibrance", self.vibrance, &mut color.vibrance, unit),
            ],
        )?;
        let detail = &mut edit.detail;
        section(
            &mut controls,
            "detail_enabled",
            self.detail_enabled,
            &mut detail.enabled,
            [
                ("texture", self.texture, &mut detail.texture, unit),
                ("clarity", self.clarity, &mut detail.clarity, unit),
                ("structure", self.structure, &mut detail.structure, unit),
                ("dehaze", self.dehaze, &mut detail.dehaze, unit),
            ],
        )?;
        if let Some(curve) = self.display_curve {
            ensure!(facts.is_raw(), "display_curve requires a raw");
            edit.display_curve = match curve {
                Curve::Channels => DisplayCurve::Channels,
                Curve::Agx => DisplayCurve::Agx,
            };
        }
        if facts.is_raw() {
            controls["display_curve"] = json!(edit.display_curve);
        }
        if let Some(white) = self.white_balance {
            edit.white_balance = white.resolve(&facts.input)?;
        }
        controls["white_balance"] = match edit.white_balance {
            WhiteBalance::AsShot => json!({"mode": "as_shot"}),
            WhiteBalance::Custom { temperature, tint } => {
                json!({"mode": "custom", "temperature": temperature, "tint": tint})
            }
            WhiteBalance::Offset { mired, tint } => {
                json!({"mode": "offset", "mired": mired, "tint": tint})
            }
        };
        if let Some(angle) = self.straighten {
            let max = f64::from(MAX_ANGLE);
            check("straighten", angle, (-max, max))?;
            edit.geometry.angle = angle as f32;
        }
        controls["straighten"] = json!(decimal(edit.geometry.angle));
        if let Some(crop) = &self.crop {
            crop.apply(edit, facts)?;
        }
        Ok(controls)
    }
}

/// Develop the complete recipe and report what actually made it into the file.
pub(super) fn develop(
    path: &Path,
    edits: &Edits,
    format: Format,
    long_edge: Option<u32>,
    lenses: Option<Arc<Database>>,
    stop: &Stop,
) -> Result<(Vec<u8>, Value)> {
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

    let (sidecar, trouble) =
        on_disk::read_edit_fresh(path, Shared::load().fresh(), frame_shape, Lift::Read);
    if let Some(Trouble::Unreadable(e)) = trouble {
        bail!("reading sidecar for {}: {e}", path.display());
    }
    let base = if sidecar.line.recorded() {
        "saved"
    } else {
        "default"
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
    if let Some(key) = &edits.preset {
        apply_preset(path, key, &mut edit, &mut warnings)?;
    }
    let controls = edits.apply(&mut edit, &facts)?;
    // The renderer sees only live shapes. A preset may replace the
    // sidecar's adjustments or add its own, so check the final edit.
    for a in &edit.adjustments {
        if a.enabled
            && a.mask
                .components
                .iter()
                .any(|c| c.enabled && c.shape.is_unknown())
        {
            warnings.push(format!(
                "{}: unsupported shapes were left out of this mask",
                a.name
            ));
        }
    }
    let (kind, offset) = match &facts.input {
        InputKind::Picture { white, .. } => ("picture", Some(picture_offset_range(*white))),
        InputKind::Raw { .. } => ("raw", None),
    };
    drop(facts);
    ensure!(!stop.is_stopped(), "request cancelled");
    let encoded = photo
        .encode(&edit, format, long_edge, lenses, stop)
        .with_context(|| format!("rendering {} as {}", path.display(), format.name()))?;
    let mut summary = json!({
        "kind": kind,
        "base": base,
        "width": encoded.width,
        "height": encoded.height,
        "format": format.name(),
    });
    summary["controls"] = controls;
    summary["warnings"] = Value::Array(
        warnings
            .into_iter()
            .chain(encoded.left_out)
            .map(Value::String)
            .collect(),
    );
    if let Some((mired, tint)) = offset {
        summary["offset_range"] = json!({"mired": mired, "tint": tint});
    }
    Ok((encoded.bytes, summary))
}
