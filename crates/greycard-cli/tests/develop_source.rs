//! `greycard develop` never writes over the file it develops.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use greycard_core::merge::Noise;
use greycard_core::merge::testing::{mosaic, write_dng};

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "greycard-develop-source-{name}-{}",
        std::process::id()
    ));
    greycard_core::testing::remove_dir_retry(&dir);
    std::fs::create_dir_all(dir.join("sub")).expect("a temp dir");
    dir
}

fn develop(file: &Path, flag: &str, out: &Path, on_exists: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_greycard"))
        .arg("develop")
        .arg(file)
        .arg(flag)
        .arg(out)
        .args(["--on-exists", on_exists])
        .output()
        .expect("greycard runs")
}

/// `out` names `file` itself: the run fails, says why, and leaves the
/// file as it was.
fn refused(file: &Path, flag: &str, out: &Path) {
    let before = std::fs::read(file).expect("the source");
    let ran = develop(file, flag, out, "overwrite");
    let said = String::from_utf8_lossy(&ran.stderr);
    assert_eq!(ran.status.code(), Some(1), "{flag} {out:?}: {said}");
    assert!(said.contains("never written over its source"), "{said}");
    assert!(
        std::fs::read(file).expect("the source") == before,
        "{flag} {out:?} changed the source"
    );
}

#[test]
fn a_raw_is_never_written_over_by_its_own_develop() {
    let dir = folder("raw");
    let raw = dir.join("IMG_1.dng");
    write_dng(
        &raw,
        mosaic(96, 64, 0.25, Noise::ASSUMED, 1),
        96,
        64,
        (1, 100),
        "Develop",
    );
    refused(&raw, "--dng", &raw);
    // The same file by another spelling, and through a link.
    refused(&raw, "--dng", &dir.join("sub").join("..").join("IMG_1.dng"));
    #[cfg(unix)]
    {
        let link = dir.join("link.dng");
        std::os::unix::fs::symlink(&raw, &link).expect("a link");
        refused(&raw, "--dng", &link);
        refused(&link, "--dng", &raw);
    }

    // The other choices still do as they say, and leave the raw alone.
    let before = std::fs::read(&raw).expect("the raw");
    assert!(develop(&raw, "--dng", &raw, "skip").status.success());
    assert!(!dir.join("IMG_1-1.dng").exists(), "skip wrote a file");
    assert!(develop(&raw, "--dng", &raw, "increment").status.success());
    assert!(dir.join("IMG_1-1.dng").exists(), "increment wrote no file");
    // Another file is still written over when asked.
    let other = dir.join("other.dng");
    std::fs::write(&other, b"old").expect("a file to replace");
    assert!(develop(&raw, "--dng", &other, "overwrite").status.success());
    assert!(std::fs::read(&other).expect("the develop") != b"old");
    assert!(std::fs::read(&raw).expect("the raw") == before);
    greycard_core::testing::remove_dir_retry(&dir);
}

#[test]
fn a_picture_is_never_written_over_by_its_own_develop() {
    let dir = folder("picture");
    let grey = image::RgbImage::from_pixel(32, 24, image::Rgb([120, 130, 140]));
    let tiff = dir.join("scan.tif");
    grey.save(&tiff).expect("a TIFF");
    refused(&tiff, "--output", &tiff);
    let png = dir.join("picture.png");
    grey.save(&png).expect("a PNG");
    refused(&png, "--preview", &png);
    greycard_core::testing::remove_dir_retry(&dir);
}
