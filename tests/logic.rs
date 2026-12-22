//! Pure logic: pixel transforms, view geometry, crop maths, folder order.
use std::path::PathBuf;
use umt_image_viewer::error::ViewerError;
use umt_image_viewer::folder::Folder;
use umt_image_viewer::geom::{CropBox, Handle, View, fit_scale, fit_size};
use umt_image_viewer::pixels::{CropRect, Op, Pixels, Turn, checked_len};

/// 2x3 image whose pixels are numbered 1..=6 in reading order.
fn numbered() -> Pixels {
    let data = (1u8..=6).flat_map(|n| [n, n, n, 255]).collect();
    Pixels::new(2, 3, data, false).unwrap()
}

fn ids(p: &Pixels) -> Vec<u8> {
    p.data.as_chunks::<4>().0.iter().map(|c| c[0]).collect()
}

#[test]
fn exif_orientations_map_to_expected_layout() {
    let expected: [(u16, (u32, u32), [u8; 6]); 8] = [
        (1, (2, 3), [1, 2, 3, 4, 5, 6]),
        (2, (2, 3), [2, 1, 4, 3, 6, 5]),
        (3, (2, 3), [6, 5, 4, 3, 2, 1]),
        (4, (2, 3), [5, 6, 3, 4, 1, 2]),
        (5, (3, 2), [1, 3, 5, 2, 4, 6]),
        (6, (3, 2), [5, 3, 1, 6, 4, 2]),
        (7, (3, 2), [6, 4, 2, 5, 3, 1]),
        (8, (3, 2), [2, 4, 6, 1, 3, 5]),
    ];
    for (tag, size, order) in expected {
        let out = numbered().orient(tag).unwrap();
        assert_eq!((out.width, out.height), size, "orientation {tag}");
        assert_eq!(ids(&out), order, "orientation {tag}");
    }
}

#[test]
fn unknown_orientation_is_ignored() {
    assert_eq!(ids(&numbered().orient(77).unwrap()), [1, 2, 3, 4, 5, 6]);
}

#[test]
fn four_turns_are_identity_and_left_undoes_right() {
    let mut p = numbered();
    for _ in 0..4 {
        p = p.rotate(Turn::Right).unwrap();
    }
    assert_eq!(ids(&p), [1, 2, 3, 4, 5, 6]);
    let p = numbered()
        .rotate(Turn::Right)
        .unwrap()
        .rotate(Turn::Left)
        .unwrap();
    assert_eq!(ids(&p), [1, 2, 3, 4, 5, 6]);
}

#[test]
fn rotation_larger_than_one_tile_is_correct() {
    let (w, h) = (150u32, 70u32);
    let data = (0..w * h).flat_map(|i| i.to_le_bytes()).collect();
    let out = Pixels::new(w, h, data, true)
        .unwrap()
        .rotate(Turn::Right)
        .unwrap();
    for y in 0..out.height {
        for x in 0..out.width {
            let at = ((y * out.width + x) * 4) as usize;
            let got = u32::from_le_bytes(out.data[at..at + 4].try_into().unwrap());
            assert_eq!(got, (h - 1 - x) * w + y);
        }
    }
}

#[test]
fn crop_keeps_the_selected_pixels() {
    let out = numbered()
        .crop(CropRect {
            x: 1,
            y: 1,
            width: 1,
            height: 2,
        })
        .unwrap();
    assert_eq!((out.width, out.height), (1, 2));
    assert_eq!(ids(&out), [4, 6]);
}

#[test]
fn crop_outside_the_image_is_an_error() {
    for rect in [
        CropRect {
            x: 1,
            y: 0,
            width: 2,
            height: 1,
        },
        CropRect {
            x: 0,
            y: 0,
            width: 0,
            height: 1,
        },
        CropRect {
            x: u32::MAX,
            y: 0,
            width: 2,
            height: 1,
        },
    ] {
        assert!(matches!(
            numbered().crop(rect),
            Err(ViewerError::InvalidEdit)
        ));
    }
}

#[test]
fn oversized_dimensions_are_rejected_without_overflow() {
    assert!(matches!(
        checked_len(u32::MAX, u32::MAX),
        Err(ViewerError::TooLarge)
    ));
    assert!(matches!(checked_len(0, 5), Err(ViewerError::Corrupt)));
    assert_eq!(checked_len(4000, 3000).unwrap(), 48_000_000);
}

#[test]
fn buffer_of_wrong_length_is_rejected() {
    assert!(Pixels::new(2, 2, vec![0; 15], false).is_err());
}

#[test]
fn premultiply_round_trip_keeps_opaque_and_clears_transparent() {
    let mut p = Pixels::new(
        3,
        1,
        vec![10, 20, 30, 255, 200, 100, 50, 128, 9, 9, 9, 0],
        true,
    )
    .unwrap();
    p.premultiply();
    assert_eq!(p.data, [10, 20, 30, 255, 100, 50, 25, 128, 0, 0, 0, 0]);
    p.unpremultiply();
    assert_eq!(&p.data[..4], [10, 20, 30, 255]);
    assert!(p.data[4].abs_diff(200) <= 1);
}

#[test]
fn op_output_sizes() {
    let size = (400, 300);
    assert_eq!(
        Op::Rotate(Turn::Left).output_size(size).unwrap(),
        (300, 400)
    );
    assert_eq!(
        Op::Resize {
            width: 10,
            height: 20
        }
        .output_size(size)
        .unwrap(),
        (10, 20)
    );
    let bad = Op::Crop(CropRect {
        x: 390,
        y: 0,
        width: 20,
        height: 10,
    });
    assert!(bad.output_size(size).is_err());
    assert!(
        Op::Resize {
            width: 100_000,
            height: 100_000
        }
        .output_size(size)
        .is_err()
    );
}

#[test]
fn fit_shrinks_large_but_never_enlarges_small() {
    assert_eq!(fit_scale((4000, 3000), (1000.0, 1000.0)), 0.25);
    assert_eq!(fit_scale((100, 100), (1000.0, 1000.0)), 1.0);
    assert_eq!(fit_size((4000, 3000), (1000, 1000)), (1000, 750));
    assert_eq!(fit_size((10_000, 1), (100, 100)), (100, 1));
}

#[test]
fn zoom_keeps_the_point_under_the_cursor() {
    let (img, area) = ((4000, 3000), (1000.0, 800.0));
    let mut view = View::default();
    view.zoom_at(8.0, (300.0, 350.0), img, area);
    let before = view.image_rect(img, area);
    let cursor = (420.0, 390.0);
    let u = (cursor.0 - before.x) / before.w;
    let v = (cursor.1 - before.y) / before.h;
    view.zoom_at(1.5, cursor, img, area);
    let after = view.image_rect(img, area);
    assert!((after.x + u * after.w - cursor.0).abs() < 0.5);
    assert!((after.y + v * after.h - cursor.1).abs() < 0.5);
}

#[test]
fn zooming_out_returns_to_fit_and_pan_stays_on_screen() {
    let (img, area) = ((4000, 3000), (1000.0, 800.0));
    let mut view = View::default();
    view.zoom_at(4.0, (0.0, 0.0), img, area);
    view.pan_by(1e6, 1e6, img, area);
    let r = view.image_rect(img, area);
    assert!(
        r.x <= 0.0 && r.y <= 0.0,
        "no gap at top-left while zoomed in"
    );
    view.zoom_at(0.001, (0.0, 0.0), img, area);
    assert!(view.is_fit());
    let r = view.image_rect(img, area);
    assert!((r.x + r.w / 2.0 - 500.0).abs() < 0.01);
}

#[test]
fn free_crop_drag_is_clamped_to_the_image() {
    let img = (400, 300);
    let start = CropBox::full(img);
    let b = start.drag(Handle::SE, -100.0, -50.0, None, img);
    assert_eq!(
        b.to_rect(img),
        CropRect {
            x: 0,
            y: 0,
            width: 300,
            height: 250
        }
    );
    let b = b.drag(Handle::Move, 1e5, 1e5, None, img);
    assert_eq!(
        b.to_rect(img),
        CropRect {
            x: 100,
            y: 50,
            width: 300,
            height: 250
        }
    );
    let b = b.drag(Handle::W, 1e5, 0.0, None, img).to_rect(img);
    assert!(b.width >= 1 && b.x + b.width == 400);
}

#[test]
fn locked_aspect_holds_for_every_handle_and_stays_inside() {
    let img = (400, 300);
    let aspect = 16.0 / 9.0;
    let start = CropBox::with_aspect(aspect, img);
    let handles = [
        Handle::N,
        Handle::S,
        Handle::E,
        Handle::W,
        Handle::NE,
        Handle::NW,
        Handle::SE,
        Handle::SW,
    ];
    for h in handles {
        for (dx, dy) in [
            (-60.0, -40.0),
            (60.0, 40.0),
            (900.0, 900.0),
            (-900.0, -900.0),
        ] {
            let b = start.drag(h, dx, dy, Some(aspect), img);
            assert!(b.x0 >= -0.01 && b.y0 >= -0.01, "{h:?} {dx} {b:?}");
            assert!(b.x1 <= 400.01 && b.y1 <= 300.01, "{h:?} {dx} {b:?}");
            let ratio = (b.x1 - b.x0) / (b.y1 - b.y0);
            assert!((ratio - aspect).abs() < 0.02, "{h:?} {dx} ratio {ratio}");
        }
    }
}

#[test]
fn folder_is_sorted_naturally_filtered_and_wraps() {
    let dir = std::env::temp_dir().join(format!("umt-folder-ğüş {}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["10.jpg", "2.JPG", "1.png", "notes.txt", "clip.mp4"] {
        std::fs::write(dir.join(name), b"x").unwrap();
    }
    std::fs::create_dir_all(dir.join("folder.png")).unwrap();
    let mut f = Folder::scan(&dir.join("2.jpg"));
    let names: Vec<_> = f
        .files()
        .iter()
        .map(|p| p.file_name().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["1.png", "2.JPG", "10.jpg"]);
    assert_eq!(f.position(), (2, 3));
    assert!(f.step(1).unwrap().ends_with("10.jpg"));
    assert!(f.step(1).unwrap().ends_with("1.png"));
    assert!(f.step(-1).unwrap().ends_with("10.jpg"));
    // Deleting another file must not move away from the current one.
    let other = dir.join("2.jpg");
    assert!(f.remove(&other).unwrap().ends_with("10.jpg"));
    assert_eq!(f.position(), (2, 2));
    assert!(f.remove(&other).unwrap().ends_with("10.jpg"));
    assert_eq!(f.position(), (2, 2));
    // Deleting the current one shows the next, here wrapping to the first.
    let current = f.current().unwrap().to_path_buf();
    assert!(f.remove(&current).unwrap().ends_with("1.png"));
    assert_eq!(f.position(), (1, 1));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn file_missing_from_the_listing_is_still_shown() {
    let f = Folder::scan(&PathBuf::from(r"Z:\no such folder\photo.jpg"));
    assert_eq!(f.position(), (1, 1));
}
