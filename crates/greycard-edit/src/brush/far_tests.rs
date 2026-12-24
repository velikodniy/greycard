//! Strokes no brush makes: a point far off the picture or not a number,
//! a radius of nothing or of everything. Each paints in bounded work,
//! and a real stroke paints what it always did.

use super::*;
use crate::mask::Shape;
use crate::{Edit, Preset, Sidecar};

/// What `f` gives, or a failure when it is not back in a minute: a
/// stroke that never ends fails its test rather than hanging the suite.
/// The thread is left behind then, and goes with the process.
fn in_time<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(f()));
    rx.recv_timeout(std::time::Duration::from_secs(60))
        .unwrap_or_else(|e| panic!("{what}: {e}"))
}

fn line(points: Vec<Pos>, radius: f32) -> Stroke {
    Stroke {
        points,
        ..Stroke::new(Op::Add, radius, 0.5, 1.0)
    }
}

/// The far strokes, by name.
fn far() -> Vec<(&'static str, Stroke)> {
    let to = |x: f32| line(vec![[0.0, 0.0], [x, 0.0]], 0.05);
    vec![
        ("1e9", to(1e9)),
        ("1e30", to(1e30)),
        ("f32::MAX", to(f32::MAX)),
        ("NaN", to(f32::NAN)),
        ("infinity", to(f32::INFINITY)),
        ("-infinity", to(f32::NEG_INFINITY)),
        ("a thin brush, 1e9", line(vec![[0.0, 0.0], [1e9, 0.0]], 0.0)),
        (
            "a huge radius",
            line(vec![[0.0, 0.0], [0.5, 0.0]], f32::MAX),
        ),
        (
            "a radius of NaN",
            line(vec![[0.0, 0.0], [0.5, 0.0]], f32::NAN),
        ),
    ]
}

macro_rules! far_strokes {
    ($($name:ident: $i:expr,)*) => {$(
        #[test]
        fn $name() {
            let (what, stroke) = far().swap_remove($i);
            in_time(what, move || Raster::of(&[stroke], 0.75));
        }
    )*};
}

far_strokes! {
    a_point_at_1e9_paints_in_time: 0,
    a_point_at_1e30_paints_in_time: 1,
    a_point_at_the_end_of_f32_paints_in_time: 2,
    a_point_that_is_not_a_number_paints_in_time: 3,
    a_point_at_infinity_paints_in_time: 4,
    a_point_at_minus_infinity_paints_in_time: 5,
    a_thin_far_stroke_paints_in_time: 6,
    a_huge_radius_paints_in_time: 7,
    a_radius_that_is_not_a_number_paints_in_time: 8,
}

/// An edit's JSON with one brush whose stroke runs to `[x, 0]`.
fn edit_json(x: &str) -> String {
    format!(
        r#"{{"version":10,"adjustments":[{{"id":1,"mask":{{"components":[
            {{"shape":{{"kind":"brush","strokes":[
                {{"points":[[0.0,0.0],[{x},0.0]],"radius":0.05,"feather":0.5,"flow":1.0}}
            ]}}}}]}}}}]}}"#
    )
}

fn strokes(edit: &Edit) -> Vec<Stroke> {
    match &edit.adjustments[0].mask.components[0].shape {
        Shape::Brush { strokes } => strokes.clone(),
        s => panic!("a brush, not {s:?}"),
    }
}

fn sidecar_paints(x: &str) {
    let json = format!(r#"{{"current":{}}}"#, edit_json(x));
    in_time(x, move || {
        let sidecar = Sidecar::from_json(&json, &Edit::default()).unwrap();
        Raster::of(&strokes(&sidecar.current), 0.75)
    });
}

#[test]
fn a_sidecar_with_a_point_at_1e9_paints_in_time() {
    sidecar_paints("1e9");
}

#[test]
fn a_sidecar_with_a_point_at_1e30_paints_in_time() {
    sidecar_paints("1e30");
}

#[test]
fn a_preset_with_a_far_point_paints_in_time() {
    let json = format!(
        r#"{{"version":10,"name":"far","sections":["adjustments"],"edit":{}}}"#,
        edit_json("1e9")
    );
    in_time("a preset", move || {
        let preset = Preset::from_json(&json).unwrap();
        Raster::of(&strokes(&preset.applied(&Edit::default())), 0.75)
    });
}

/// What real strokes paint, to the bit, as the build before the bounds
/// painted it: thin and wide, slow and fast, dragged off the picture on
/// every side, and one flung past the horizon of a corrected
/// perspective, hundreds of widths away.
#[test]
fn a_real_stroke_paints_what_it_always_did() {
    let wave = |n: usize| -> Vec<Pos> {
        (0..n)
            .map(|i| {
                let t = i as f32 / n as f32;
                // A zigzag by arithmetic alone, the same on every machine.
                let z = (t * 9.0).fract();
                [t, if z < 0.5 { z } else { 1.0 - z }]
            })
            .collect()
    };
    let strokes = vec![
        line(wave(400), 0.03),
        Stroke {
            points: wave(60),
            ..Stroke::new(Op::Subtract, 0.002, 0.2, 0.7)
        },
        Stroke {
            points: vec![[0.2, 0.2], [-0.8, 0.3], [0.4, 1.9], [2.6, 0.4], [0.6, 0.5]],
            ..Stroke::new(Op::Add, 0.011, 1.0, 0.4)
        },
        Stroke {
            points: vec![[0.7, 0.6], [310.0, -95.0], [0.1, 0.7]],
            ..Stroke::new(Op::Subtract, 0.004, 0.5, 0.9)
        },
        Stroke {
            points: vec![[0.9, 0.1], [0.95, 0.4]],
            ..Stroke::new(Op::Erase, 0.5, 0.5, 1.0)
        },
        Stroke {
            points: vec![[0.5, 0.5]],
            ..Stroke::new(Op::Lift, 0.08, 0.5, 0.5)
        },
    ];
    let read: Vec<Stroke> =
        serde_json::from_str(&serde_json::to_string(&strokes).unwrap()).unwrap();
    assert_eq!(read, strokes, "read as written");
    let hash = |aspect: f32| {
        let r = Raster::of(&read, aspect);
        let mut h = blake3::Hasher::new();
        h.update(r.data()).update(r.cut().unwrap());
        h.finalize().to_hex()[..16].to_string()
    };
    assert_eq!(
        (hash(0.75), hash(1.5)),
        ("76755d5492c01eed".into(), "755e7b2254a6ba72".into())
    );
}

/// A line too long to walk paints on the picture what one ending just
/// off it does, whichever way it runs, and the stroke goes on from
/// there: to within a level, the stamps being placed by their number
/// rather than by adding up.
#[test]
fn a_far_line_paints_what_a_near_one_does_on_the_picture() {
    let most = |a: &[Pos], b: &[Pos], radius: f32| {
        let of = |p: &[Pos]| Raster::of(&[line(p.to_vec(), radius)], 0.75);
        let (a, b) = (of(a), of(b));
        assert!(b.data().iter().any(|&v| v > 0));
        let apart = a.data().iter().zip(b.data());
        apart.map(|(&x, &y)| x.abs_diff(y)).max().unwrap()
    };
    for radius in [0.004, 0.05] {
        for x in [1e6f32, 1e8, 1e30, f32::INFINITY] {
            let out = [[0.1, 0.3], [x, 0.3]];
            assert!(most(&out, &[[0.1, 0.3], [2.0, 0.3]], radius) <= 1, "{x}");
            // In from the left: the phase of the stamps differs, so the
            // rim between two may, by little.
            let through = [[-x, 0.3], [x, 0.3]];
            let near = [[-1.0, 0.3], [2.0, 0.3]];
            assert!(most(&through, &near, radius) <= 12, "{x}");
        }
        // Past the picture and never near it: the first dab alone.
        let away = [[0.5, 0.3], [0.5, -0.3], [1e8, -0.3]];
        assert_eq!(most(&away, &away[..2], radius), 0);
    }
    // What follows a far point is painted too.
    let r = Raster::of(
        &[line(
            vec![[0.1, 0.1], [1e8, 0.1], [0.9, 0.6], [0.2, 0.6]],
            0.02,
        )],
        0.75,
    );
    assert_eq!(r.at(0.5, 0.6), 1.0);
}

/// Over what a stroke may cost it is painted no further, at the same
/// stamp painted at once or as it was drawn; the stroke after it starts
/// its own count.
#[test]
fn a_stroke_that_costs_too_much_stops_at_the_same_stamp_either_way() {
    let points: Vec<Pos> = (0..40).map(|i| [0.02 * i as f32, 0.3]).collect();
    let stroke = line(points, 0.03);
    let after = line(vec![[0.9, 0.6]], 0.03);
    let of = |most: u64, list: &[Stroke]| {
        let mut r = Raster::new(0.75);
        r.most = most;
        r.update(list);
        r
    };
    let both = [stroke.clone(), after.clone()];
    let short = of(400_000, &both);
    assert_eq!(short.at(0.1, 0.3), 1.0);
    assert_eq!(short.at(0.7, 0.3), 0.0);
    assert_eq!(short.at(0.9, 0.6), 1.0);
    let mut step = Raster::new(0.75);
    step.most = 400_000;
    for n in 1..=stroke.points.len() {
        step.update(&[line(stroke.points[..n].to_vec(), 0.03)]);
    }
    step.update(&both);
    assert_eq!(step.data(), short.data());
    assert_eq!(of(STROKE_WORK, &both).at(0.7, 0.3), 1.0);
}

/// A stroke's settings are held as they are read, in a sidecar's edit
/// and a repair's strokes alike, and one in range is read as written.
#[test]
fn what_a_file_says_of_a_stroke_is_held_as_it_is_read() {
    let read = |json: &str| serde_json::from_str::<Stroke>(json).unwrap();
    let s = read(r#"{"points":[[1e9,-1e30],[-0.4,1.7]],"radius":1e20,"feather":-3.0,"flow":7.0}"#);
    assert_eq!(s.points, [[FAR, -FAR], [-0.4, 1.7]]);
    assert_eq!((s.radius, s.feather, s.flow), (MOST_RADIUS, 0.0, 1.0));
    assert_eq!(read(r#"{"radius":-1.0}"#).radius, 0.0);
    // Points no JSON can say: left out.
    let nan = [[f32::NAN, 0.0], [0.5, 0.5]];
    let points = nan.map(|p| p.to_vec()).to_vec();
    let d: serde::de::value::SeqDeserializer<_, serde::de::value::Error> =
        serde::de::value::SeqDeserializer::new(points.into_iter());
    assert_eq!(held_points(d).unwrap(), [[0.5, 0.5]]);
    // The furthest a brush can put one stays.
    let far = line(vec![[9e6, -9e6]], 0.002);
    assert_eq!(read(&serde_json::to_string(&far).unwrap()), far);
    let p: crate::retouch::Patch = serde_json::from_str(
        r#"{"points":[[1e30,0.0]],"radius":1e9,"feather":2.0,"opacity":-1.0,
            "more":[{"points":[[0.0,-1e30]],"radius":1e9}]}"#,
    )
    .unwrap();
    assert_eq!(p.points, [[FAR, 0.0]]);
    assert_eq!((p.radius, p.feather, p.opacity), (MOST_RADIUS, 1.0, 0.0));
    assert_eq!(p.more[0].points, [[0.0, -FAR]]);
    assert_eq!(p.more[0].radius, MOST_RADIUS);
    // Off the picture as it is, it has a region or none, and no fault.
    let _ = p.region(600, 400);
}

/// A number past an `f32` is refused in this build's edits, and reads
/// as infinity in a newer build's, which no migration touches: held
/// there too.
#[test]
fn a_point_past_f32_is_refused_or_held() {
    let json = format!(r#"{{"current":{}}}"#, edit_json("1e39"));
    assert!(Sidecar::from_json(&json, &Edit::default()).is_err());
    let newer = crate::VERSION + 1;
    let json = json.replace(r#""version":10"#, &format!(r#""version":{newer}"#));
    let json = json.replacen(
        '{',
        &format!(
            r#"{{"floors":{{"read":{},"write":{}}},"#,
            crate::VERSION,
            crate::Floors::KNOWN + 1
        ),
        1,
    );
    let sidecar = Sidecar::from_json(&json, &Edit::default()).unwrap();
    assert!(sidecar.read_only());
    assert_eq!(strokes(&sidecar.current)[0].points[1], [FAR, 0.0]);
}
