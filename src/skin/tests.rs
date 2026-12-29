// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use std::{fs, io::Cursor, path::Path};

use image::{
    ImageEncoder,
    codecs::png::{PngDecoder, PngEncoder},
};
use tempfile::{TempDir, tempdir};

use super::Skin;

const IDLE: &[u8] = include_bytes!("../../assets/sprout.png");
const HAPPY: &[u8] = include_bytes!("../../assets/sprout-happy.png");
const MANIFEST: &str = "schema_version = 1
id = 'local'
name = 'Local'
[expressions]
idle = 'idle.png'
";

fn package() -> TempDir {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("skin.toml"), MANIFEST).unwrap();
    fs::write(dir.path().join("idle.png"), IDLE).unwrap();
    dir
}

fn set_happy(root: &Path, path: &str) {
    fs::write(
        root.join("skin.toml"),
        format!("{MANIFEST}happy = '{path}'\n"),
    )
    .unwrap();
}

#[test]
fn loads_the_declared_images_from_the_root_and_a_subdirectory() {
    let dir = package();
    let root = dir.path();
    // Swap the two expressions so returning the built-ins cannot pass.
    fs::write(root.join("idle.png"), HAPPY).unwrap();
    fs::create_dir(root.join("images")).unwrap();
    fs::write(root.join("images/smile.png"), IDLE).unwrap();
    set_happy(root, "images/smile.png");

    let skin = Skin::load(root).unwrap();
    assert!(skin.idle == image::load_from_memory(HAPPY).unwrap().into_rgba8());
    assert!(skin.happy.unwrap() == image::load_from_memory(IDLE).unwrap().into_rgba8());
}

#[test]
fn sample_skin_can_be_loaded_again_after_replacing_the_files() {
    let dir = package();
    let root = dir.path();
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/snowcap");
    fs::copy(sample.join("skin.toml"), root.join("skin.toml")).unwrap();
    let idle = root.join("idle.png");
    for _ in 0..3 {
        fs::copy(sample.join("idle.png"), &idle).unwrap();
        let skin = Skin::load(root).unwrap();
        assert!(skin.happy.is_none());
        assert_eq!(skin.idle[(340, 158)][3], 0);
        drop(skin);
        fs::write(&idle, IDLE).unwrap();
        assert_eq!(Skin::load(root).unwrap().idle[(340, 158)][3], 255);
        fs::remove_file(&idle).unwrap();
    }
    dir.close().unwrap();
}

#[test]
fn omitted_or_missing_happy_stays_none() {
    let dir = package();
    let root = dir.path();
    fs::write(root.join("happy.png"), HAPPY).unwrap();
    assert!(Skin::load(root).unwrap().happy.is_none());
    for path in ["missing.png", "images/missing.png"] {
        set_happy(root, path);
        assert!(Skin::load(root).unwrap().happy.is_none());
    }
}

#[test]
fn drag_is_optional_and_must_not_change_the_hit_area() {
    let dir = package();
    let root = dir.path();
    assert!(Skin::load(root).unwrap().drag.is_none());
    fs::write(
        root.join("skin.toml"),
        format!("{MANIFEST}drag = 'drag.png'\n"),
    )
    .unwrap();
    assert!(Skin::load(root).unwrap().drag.is_none());
    let file = root.join("drag.png");
    fs::write(&file, include_bytes!("../../assets/sprout-drag.png")).unwrap();
    let skin = Skin::load(root).unwrap();
    assert!(skin.drag.unwrap() != skin.idle);
    fs::write(&file, include_bytes!("../../assets/snowcap/idle.png")).unwrap();
    assert!(Skin::load(root).is_err());
}

#[test]
fn breathing_is_opt_in_and_needs_no_extra_artwork() {
    let dir = package();
    let root = dir.path();
    assert!(!Skin::load(root).unwrap().breathe);
    fs::write(
        root.join("skin.toml"),
        format!("{MANIFEST}[animations]\nbreathe = true\n"),
    )
    .unwrap();
    let skin = Skin::load(root).unwrap();
    assert!(skin.breathe && skin.blink.is_none());
    fs::write(
        root.join("skin.toml"),
        format!("{MANIFEST}[animations]\nbreathe = 'true'\n"),
    )
    .unwrap();
    assert!(Skin::load(root).is_err());
}

const BLINK: &str = "[animations.blink]
frames = ['half.png', 'closed.png', 'half.png']
frame_ms = 60
repeat = false
";

#[test]
fn blink_is_optional_but_uses_the_same_hit_area_when_present() {
    let dir = package();
    let root = dir.path();
    fs::write(root.join("skin.toml"), format!("{MANIFEST}{BLINK}")).unwrap();
    fs::write(
        root.join("half.png"),
        include_bytes!("../../assets/sprout-blink-1.png"),
    )
    .unwrap();
    assert!(Skin::load(root).unwrap().blink.is_none());
    let closed = root.join("closed.png");
    fs::write(&closed, include_bytes!("../../assets/sprout-blink-2.png")).unwrap();
    let skin = Skin::load(root).unwrap();
    let blink = skin.blink.unwrap();
    assert_eq!(blink.frame_time.as_millis(), 60);
    assert!(blink.half != blink.closed && blink.half != skin.idle && blink.closed != skin.idle);
    assert!(skin.happy.is_none());
    fs::write(closed, include_bytes!("../../assets/snowcap/idle.png")).unwrap();
    assert!(Skin::load(root).is_err());
}

#[test]
fn rejects_unbounded_or_invalid_blinks_even_when_frames_are_missing() {
    let dir = package();
    for (from, to) in [
        ("60", "39"),
        ("60", "121"),
        ("false", "true"),
        ("'half.png', 'closed.png', 'half.png'", ""),
        ("'closed.png'", "'../closed.png'"),
        ("'half.png']", "'other.png']"),
        ("'half.png']", "'half.png', 'extra.png']"),
    ] {
        let manifest = format!("{MANIFEST}{}", BLINK.replace(from, to));
        fs::write(dir.path().join("skin.toml"), &manifest).unwrap();
        assert!(Skin::load(dir.path()).is_err(), "{manifest}");
    }
}

#[test]
fn rejects_invalid_manifests() {
    let dir = package();
    for (field, replacement) in [
        ("schema_version = 1", ""),
        ("schema_version = 1", "schema_version = 2"),
        ("id = 'local'", ""),
        ("id = 'local'", "id = ''"),
        ("name = 'Local'", ""),
        ("name = 'Local'", "name = ''"),
        ("idle = 'idle.png'", ""),
        ("[expressions]", "extra = true\n[expressions]"),
        ("[expressions]", "[expressions]\nextra = 'idle.png'"),
    ] {
        let manifest = MANIFEST.replace(field, replacement);
        fs::write(dir.path().join("skin.toml"), &manifest).unwrap();
        assert!(Skin::load(dir.path()).is_err(), "{manifest}");
    }
}

#[test]
fn idle_must_exist_inside_the_package() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("skin");
    fs::create_dir(&root).unwrap();
    fs::write(dir.path().join("outside.png"), IDLE).unwrap();
    for path in ["missing.png", "../outside.png"] {
        fs::write(root.join("skin.toml"), MANIFEST.replace("idle.png", path)).unwrap();
        assert!(Skin::load(&root).is_err(), "{path}");
    }
}

#[test]
fn missing_happy_does_not_excuse_an_invalid_path() {
    let dir = package();
    for path in [
        "",
        "../missing.png",
        "/missing.png",
        "C:/missing.png",
        r"images\missing.png",
        "https://example.invalid/missing.png",
        "missing.jpg",
        "missing/../file.png",
        "a//file.png",
        "./idle.png",
        "NUL.png",
        "com1.png",
        "LPT².png",
        "aux .png",
        "missing.png:other.png",
        "bad./idle.png",
        "a /idle.png",
        "//server/share/file.png",
    ] {
        set_happy(dir.path(), path);
        assert!(Skin::load(dir.path()).is_err(), "{path:?}");
    }
}

#[test]
fn refuses_a_directory_junction_to_a_valid_image_outside_the_package() {
    let dir = package();
    let outside = package();
    let junction = dir.path().join("linked");
    // Directory junctions, unlike symlinks, do not require developer mode.
    let result = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&junction)
        .arg(outside.path())
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    set_happy(dir.path(), "linked/idle.png");
    assert!(Skin::load(dir.path()).is_err());
}

#[test]
fn rejects_corrupt_files_even_for_happy() {
    let dir = package();
    let root = dir.path();
    set_happy(root, "happy.png");
    fs::write(root.join("happy.png"), &HAPPY[..40]).unwrap();
    assert!(Skin::load(root).is_err());
    fs::write(root.join("happy.png"), HAPPY).unwrap();
    fs::write(root.join("idle.png"), b"not a PNG").unwrap();
    assert!(Skin::load(root).is_err());
}

#[test]
fn rejects_wrong_dimensions_and_non_rgba8_pngs() {
    let dir = package();
    let file = dir.path().join("idle.png");
    let idle = image::load_from_memory(IDLE).unwrap();
    for image in [
        idle.crop_imm(0, 0, 383, 384),
        idle.crop_imm(0, 0, 384, 383),
        idle.to_luma_alpha8().into(),
        idle.to_rgba16().into(),
    ] {
        image.save(&file).unwrap();
        assert!(
            Skin::load(dir.path()).is_err(),
            "{:?} {}x{}",
            image.color(),
            image.width(),
            image.height()
        );
    }
}

#[test]
fn rejects_pngs_declaring_multiple_frames() {
    let dir = package();
    // Insert acTL (two frames, infinite plays) right after IHDR.
    let control = b"\0\0\0\x08acTL\0\0\0\x02\0\0\0\0\xf3\x8d\x93\x70";
    let png = [&IDLE[..33], control, &IDLE[33..]].concat();
    let decoder = PngDecoder::new(Cursor::new(&png)).unwrap();
    assert!(decoder.is_apng().unwrap());
    fs::write(dir.path().join("idle.png"), png).unwrap();
    assert!(Skin::load(dir.path()).is_err());
}

#[test]
fn requires_fully_transparent_corners_and_an_opaque_center() {
    let dir = package();
    let idle = image::load_from_memory(IDLE).unwrap().into_rgba8();
    for (x, y, alpha) in [
        (0, 0, 1),
        (383, 0, 1),
        (0, 383, 1),
        (383, 383, 1),
        (192, 192, 254),
    ] {
        let mut changed = idle.clone();
        changed[(x, y)][3] = alpha;
        changed.save(dir.path().join("idle.png")).unwrap();
        assert!(Skin::load(dir.path()).is_err(), "({x}, {y})");
    }
}

#[test]
fn rejects_a_one_step_alpha_change_on_a_translucent_edge() {
    let dir = package();
    set_happy(dir.path(), "happy.png");
    let mut happy = image::load_from_memory(HAPPY).unwrap().into_rgba8();
    let edge = happy
        .pixels_mut()
        .find(|p| (2..=253).contains(&p[3]))
        .unwrap();
    edge[3] ^= 1;
    happy.save(dir.path().join("happy.png")).unwrap();
    assert!(Skin::load(dir.path()).is_err());
}

#[test]
fn manifest_limit_is_16_kib_inclusive() {
    let dir = package();
    let file = dir.path().join("skin.toml");
    let mut manifest = format!("{MANIFEST:<width$}", width = 16 * 1024);
    fs::write(&file, &manifest).unwrap();
    Skin::load(dir.path()).unwrap();
    manifest.push(' ');
    fs::write(&file, manifest).unwrap();
    assert!(Skin::load(dir.path()).is_err());
}

#[test]
fn png_limit_is_one_mib_per_file_inclusive() {
    let dir = package();
    set_happy(dir.path(), "happy.png");
    let happy = image::load_from_memory(HAPPY).unwrap();
    // Pad an uncompressed metadata chunk, not the bytes after IEND.
    let encode = |padding| {
        let mut bytes = Vec::new();
        let mut encoder = PngEncoder::new(&mut bytes);
        encoder.set_exif_metadata(vec![0; padding]).unwrap();
        happy.write_with_encoder(encoder).unwrap();
        bytes
    };
    let overhead = encode(1).len() - 1;
    let limit = 1024 * 1024;
    for size in [limit, limit + 1] {
        let png = encode(size - overhead);
        assert_eq!(png.len(), size);
        fs::write(dir.path().join("happy.png"), png).unwrap();
        assert_eq!(Skin::load(dir.path()).is_ok(), size == limit, "{size}");
    }
}
