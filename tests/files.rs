//! Decoding, editing and saving real files through Windows Imaging Component.
mod common;
use common::*;
use std::os::windows::fs::OpenOptionsExt;
use umt_image_viewer::codec::{load_full, load_view, read_orientation, read_text_tag};
use umt_image_viewer::error::ViewerError;
use umt_image_viewer::pixels::{CropRect, Op, Turn};
use umt_image_viewer::save::{Format, Output, encode, save};

const EXIF_DATE: &str = "/app1/ifd/exif/{ushort=36867}";
const EXIF_MAKE: &str = "/app1/ifd/{ushort=271}";

#[test]
fn every_format_round_trips_size_and_colour() {
    let dir = TempDir::new("roundtrip");
    for name in ["a.jpg", "a.png", "a.bmp", "a.tiff"] {
        let path = dir.file(name);
        write(&halves(64, 32), &path);
        let p = load_full(&path, &[]).unwrap();
        assert_eq!((p.width, p.height), (64, 32), "{name}");
        let [b, _, r, a] = pixel(&p, 5, 5);
        assert!(r > 240 && b < 15 && a == 255, "{name}: {b} {r}");
    }
}

#[test]
fn view_respects_bound_without_enlarging() {
    let dir = TempDir::new("bound");
    let path = dir.file("a.jpg");
    write(&halves(800, 400), &path);
    let v = load_view(&path, &[], (200, 200)).unwrap();
    assert_eq!((v.pixels.width, v.pixels.height), (200, 100));
    assert_eq!(v.natural, (800, 400));
    let v = load_view(&path, &[], (5000, 5000)).unwrap();
    assert_eq!((v.pixels.width, v.pixels.height), (800, 400));
}

#[test]
fn exif_orientation_applies_to_scaled_and_full_images() {
    let dir = TempDir::new("orient");
    let path = dir.file("a.jpg");
    write(&halves(80, 40), &path);
    add_exif(&path, 6, &[0xFF, 0xD8, 0xFF, 0xD9]);
    let full = load_full(&path, &[]).unwrap();
    assert_eq!((full.width, full.height), (40, 80));
    let v = load_view(&path, &[], (20, 20)).unwrap();
    assert_eq!((v.pixels.width, v.pixels.height), (10, 20));
    assert_eq!(v.natural, (40, 80));
    assert!(
        pixel(&v.pixels, 5, 2)[2] > 200,
        "red half is on top after turning right"
    );
}

#[test]
fn edits_apply_in_order() {
    let dir = TempDir::new("ops");
    let path = dir.file("a.png");
    write(&halves(80, 40), &path);
    let ops = [
        Op::Crop(CropRect {
            x: 0,
            y: 0,
            width: 40,
            height: 40,
        }),
        Op::Resize {
            width: 20,
            height: 10,
        },
        Op::Rotate(Turn::Right),
    ];
    let p = load_full(&path, &ops).unwrap();
    assert_eq!((p.width, p.height), (10, 20));
    assert_eq!(pixel(&p, 5, 10), [0, 0, 255, 255]);
    let v = load_view(&path, &ops, (5, 5)).unwrap();
    assert_eq!(v.natural, (10, 20));
    assert!(v.pixels.width <= 5 && v.pixels.height <= 5);
}

#[test]
fn colour_profile_is_converted_to_srgb() {
    let dir = TempDir::new("icc");
    let path = dir.file("a.jpg");
    write(&solid(32, 32, [0, 0, 255, 255]), &path);
    add_swapped_profile(&path);
    let [_, g, r, _] = pixel(&load_full(&path, &[]).unwrap(), 9, 9);
    assert!(
        g > 230 && r < 40,
        "swapped primaries must show green, got r={r} g={g}"
    );
    let copy = dir.file("copy.png");
    save(&path, &[], &copy, to(Format::Png, 0.9)).unwrap();
    let [_, g, r, _] = pixel(&load_full(&copy, &[]).unwrap(), 9, 9);
    assert!(g > 230 && r < 40, "saved copy keeps the visible colour");
}

#[test]
fn damaged_files_fail_cleanly() {
    let dir = TempDir::new("bad");
    let good = dir.file("good.png");
    write(&halves(300, 300), &good);
    let bytes = std::fs::read(&good).unwrap();

    std::fs::write(dir.file("empty.jpg"), b"").unwrap();
    std::fs::write(dir.file("text.jpg"), b"this is not a picture at all, sorry").unwrap();
    std::fs::write(dir.file("cut.png"), &bytes[..40]).unwrap();
    let mut huge = bytes.clone();
    huge[16..24].copy_from_slice(&[0x7F, 0xFF, 0xFF, 0xFF, 0x7F, 0xFF, 0xFF, 0xFF]);
    std::fs::write(dir.file("huge.png"), &huge).unwrap();

    for name in ["empty.jpg", "text.jpg", "cut.png", "huge.png"] {
        assert!(
            load_view(&dir.file(name), &[], (500, 500)).is_err(),
            "{name}"
        );
        assert!(load_full(&dir.file(name), &[]).is_err(), "{name}");
    }
    assert_eq!(
        load_full(&dir.file("text.jpg"), &[]).err(),
        Some(ViewerError::Corrupt)
    );
    std::fs::write(
        dir.file("text.webp"),
        b"this is not a picture at all, sorry",
    )
    .unwrap();
    assert_eq!(
        load_full(&dir.file("text.webp"), &[]).err(),
        Some(ViewerError::MissingCodec)
    );
    assert!(matches!(
        load_full(&dir.file("yok.jpg"), &[]),
        Err(ViewerError::NotFound)
    ));
}

#[test]
fn wrong_extension_is_decoded_by_content() {
    let dir = TempDir::new("ext");
    let path = dir.file("really a png.jpg");
    encode(&halves(20, 10), &path, Format::Png, 1.0).unwrap();
    assert_eq!(load_full(&path, &[]).unwrap().width, 20);
}

#[test]
fn saving_keeps_details_fixes_orientation_and_drops_old_thumbnail() {
    let dir = TempDir::new("meta");
    let (src, dst) = (dir.file("a.jpg"), dir.file("b.jpg"));
    write(&halves(80, 40), &src);
    let marker = b"SECRET-THUMBNAIL";
    let mut thumb = vec![0xFF, 0xD8, 0xFF, 0xFE, 0, 18];
    thumb.extend(marker);
    thumb.extend([0xFF, 0xD9]);
    add_exif(&src, 6, &thumb);
    assert_eq!(
        read_text_tag(&src, EXIF_DATE).as_deref(),
        Some(DATE),
        "fixture is readable"
    );

    let crop = Op::Crop(CropRect {
        x: 0,
        y: 0,
        width: 40,
        height: 40,
    });
    save(&src, &[crop], &dst, to(Format::Jpeg, 0.9)).unwrap();
    assert_eq!(read_text_tag(&dst, EXIF_DATE).as_deref(), Some(DATE));
    assert_eq!(read_text_tag(&dst, EXIF_MAKE).as_deref(), Some("UMTCAM1"));
    assert_eq!(read_orientation(&dst), 1);
    let p = load_full(&dst, &[]).unwrap();
    assert_eq!((p.width, p.height), (40, 40));
    let bytes = std::fs::read(&dst).unwrap();
    assert!(
        !bytes.windows(marker.len()).any(|w| w == marker),
        "old thumbnail leaked"
    );
}

#[test]
fn transparent_picture_becomes_white_in_jpeg_and_stays_transparent_in_png() {
    let dir = TempDir::new("alpha");
    let src = dir.file("a.png");
    write(&solid(16, 16, [0, 0, 255, 0]), &src);
    save(&src, &[], &dir.file("b.jpg"), to(Format::Jpeg, 1.0)).unwrap();
    let [b, g, r, _] = pixel(&load_full(&dir.file("b.jpg"), &[]).unwrap(), 4, 4);
    assert!(b > 250 && g > 250 && r > 250);
    save(&src, &[], &dir.file("c.png"), to(Format::Png, 1.0)).unwrap();
    assert_eq!(
        pixel(&load_full(&dir.file("c.png"), &[]).unwrap(), 4, 4)[3],
        0
    );
}

#[test]
fn overwriting_the_original_works() {
    let dir = TempDir::new("over");
    let path = dir.file("a.jpg");
    write(&halves(80, 40), &path);
    save(
        &path,
        &[Op::Rotate(Turn::Left)],
        &path,
        to(Format::Jpeg, 0.9),
    )
    .unwrap();
    let p = load_full(&path, &[]).unwrap();
    assert_eq!((p.width, p.height), (40, 80));
    assert_eq!(dir.names(), ["a.jpg"]);
}

#[test]
fn failed_overwrite_leaves_original_and_no_temp_file() {
    let dir = TempDir::new("locked");
    let path = dir.file("a.jpg");
    write(&halves(80, 40), &path);
    let before = std::fs::read(&path).unwrap();
    // Share reading only: replacing the file must fail while this handle is open.
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)
        .unwrap();
    let result = save(
        &path,
        &[Op::Rotate(Turn::Left)],
        &path,
        to(Format::Jpeg, 0.9),
    );
    assert!(result.is_err());
    drop(lock);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(dir.names(), ["a.jpg"]);
}

#[test]
fn invalid_edit_does_not_create_a_file() {
    let dir = TempDir::new("invalid");
    let path = dir.file("a.png");
    write(&halves(80, 40), &path);
    let bad = Op::Crop(CropRect {
        x: 70,
        y: 0,
        width: 40,
        height: 40,
    });
    assert!(save(&path, &[bad], &dir.file("b.png"), to(Format::Png, 1.0)).is_err());
    assert_eq!(dir.names(), ["a.png"]);
}

#[test]
fn overwriting_a_multi_page_file_is_refused() {
    let dir = TempDir::new("pages");
    let path = dir.file("a.tiff");
    write(&halves(80, 40), &path);
    add_tiff_page(&path);
    let before = std::fs::read(&path).unwrap();
    let turn = [Op::Rotate(Turn::Left)];
    assert_eq!(
        save(&path, &turn, &path, to(Format::Tiff, 1.0)),
        Err(ViewerError::MultiPage)
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    save(&path, &turn, &dir.file("copy.tiff"), to(Format::Tiff, 1.0)).unwrap();
    assert_eq!(dir.names(), ["a.tiff", "copy.tiff"]);
}

fn to(format: Format, quality: f32) -> Output {
    Output {
        format,
        quality,
        keep_details: true,
    }
}

#[test]
fn details_are_left_out_on_request() {
    let dir = TempDir::new("private");
    let (src, dst) = (dir.file("a.jpg"), dir.file("b.jpg"));
    write(&halves(80, 40), &src);
    add_exif(&src, 6, b"thumb");
    let private = Output {
        keep_details: false,
        ..to(Format::Jpeg, 0.9)
    };
    save(&src, &[], &dst, private).unwrap();
    assert_eq!(read_text_tag(&dst, EXIF_DATE), None);
    assert_eq!(read_text_tag(&dst, EXIF_MAKE), None);
    let bytes = std::fs::read(&dst).unwrap();
    assert!(!bytes.windows(7).any(|w| w == b"UMTCAM1"));
    // Still upright: the rotation is in the pixels now.
    let p = load_full(&dst, &[]).unwrap();
    assert_eq!((p.width, p.height), (40, 80));
}

#[test]
fn overwriting_through_a_link_keeps_the_link() {
    let dir = TempDir::new("link");
    let (real, link) = (dir.file("real.png"), dir.file("link.png"));
    write(&halves(80, 40), &real);
    if std::os::windows::fs::symlink_file(&real, &link).is_err() {
        eprintln!("skipped: creating links needs developer mode");
        return;
    }
    let turn = [Op::Rotate(Turn::Left)];
    save(&link, &turn, &link, to(Format::Png, 1.0)).unwrap();
    assert!(link.symlink_metadata().unwrap().is_symlink());
    let p = load_full(&real, &[]).unwrap();
    assert_eq!((p.width, p.height), (40, 80));
}
