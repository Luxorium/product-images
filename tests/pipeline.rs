use image::{GrayImage, ImageFormat, Luma, Rgba, RgbaImage};
use product_images::{
    audit::{Inspection, Status},
    batch::{self, Controls, Input, Job, MaskSource, Progress},
    brush::Region,
    hub::{self, Reference},
    imaging::{self, bounds, normalize},
    model::{Engine, Options},
    preset::{Anchor, Format, Preset, Size, Upscale, parse_color},
    review::{self, Mark},
};
use std::fs;

fn group() -> RgbaImage {
    RgbaImage::from_fn(80, 100, |x, y| {
        if (10..30).contains(&x) && (10..90).contains(&y) {
            Rgba([210, 34, 49, 255])
        } else if (50..70).contains(&x) && (50..90).contains(&y) {
            Rgba([25, 134, 59, 160])
        } else {
            Rgba([255, 50, 255, 0])
        }
    })
}

fn small() -> Preset {
    Preset {
        canvas: [120, 120],
        subject: Size::Longest(80),
        ..Default::default()
    }
}

#[test]
fn layout_and_soft_alpha_preserve_separate_objects() {
    let photo = group();
    let (image, g) = normalize(&photo, &small()).unwrap();
    assert_eq!(g.trimmed, [60, 80]);
    assert_eq!(g.offset, [30, 20]);
    assert_eq!(bounds(&image).unwrap(), [30, 20, 90, 100]);
    assert_eq!(image[(85, 70)], Rgba([25, 134, 59, 160]));
    assert_eq!(image[(60, 70)][3], 0);
    assert_eq!(photo, group());
    let mut one = photo.clone();
    one[(0, 0)][3] = 1;
    assert_eq!(bounds(&one), Some([0, 0, 70, 90]));
    let mut m = GrayImage::from_pixel(80, 100, Luma([180]));
    m[(51, 52)] = Luma([12]);
    imaging::apply_mask(&mut one, &m).unwrap();
    assert_eq!(one[(51, 52)].0, [25, 134, 59, 12]);
    assert_eq!(one[(50, 52)][3], 160);
    assert_eq!(one[(0, 0)][3], 1);
    assert!(normalize(&RgbaImage::new(8, 8), &small()).is_err());
}

#[test]
fn named_and_custom_backgrounds_are_unambiguous() {
    assert_eq!(parse_color("Transparent").unwrap(), None);
    assert_eq!(parse_color(" white ").unwrap(), Some([255; 3]));
    assert_eq!(parse_color("BLACK").unwrap(), Some([0; 3]));
    assert_eq!(parse_color("#001fbB").unwrap(), Some([0, 31, 187]));
    assert_eq!(parse_color("001FBB").unwrap(), Some([0, 31, 187]));
    for invalid in ["", "##eeeeee", "#fff", "blue", "nul🙂", "#00112233"] {
        assert!(parse_color(invalid).is_err());
    }
}

#[test]
fn output_color_only_composites_the_finished_cutout() {
    let mut p = small();
    let original = group();
    let (alpha, layout) = normalize(&original, &p).unwrap();
    assert_eq!(alpha[(60, 50)][3], 0);
    for color in [[255; 3], [0; 3], [39, 88, 164]] {
        p.background = Some(color);
        let (solid, geometry) = normalize(&original, &p).unwrap();
        assert_eq!(geometry.offset, layout.offset);
        assert_eq!(geometry.subject, layout.subject);
        for (out, src) in solid.pixels().zip(alpha.pixels()) {
            assert_eq!(out[3], 255);
            for i in 0..3 {
                let fraction = src[3] as f64 / 255.;
                let expected = src[i] as f64 * fraction + color[i] as f64 * (1. - fraction);
                assert_eq!(out[i], expected.round() as u8);
            }
        }
        for fmt in [Format::Png, Format::Webp, Format::Jpeg] {
            let mut bytes = Vec::new();
            imaging::encode(&solid, fmt, 96, &mut bytes).unwrap();
            let decoded = imaging::decode(&bytes).unwrap().into_rgba8();
            if fmt == Format::Jpeg {
                assert!(decoded.pixels().all(|p| p[3] == 255));
                for i in 0..3 {
                    assert!(decoded[(0, 0)][i].abs_diff(color[i]) <= 3);
                }
            } else {
                assert_eq!(decoded, solid);
            }
        }
    }
    assert_eq!(original, group());
    p.background = None;
    p.format = Format::Jpeg;
    assert!(normalize(&original, &p).is_err());
}

#[test]
fn mask_checks_distinguish_specks_from_a_product_group_without_editing_pixels() {
    use imaging::MaskIssue::*;
    let mut photo = RgbaImage::from_fn(300, 300, |x, y| {
        let solid = (80..139).contains(&x) || (172..220).contains(&x);
        Rgba([
            1,
            2,
            3,
            if solid && (30..270).contains(&y) {
                255
            } else {
                0
            },
        ])
    });
    let (_, mut g) = normalize(&photo, &small()).unwrap();
    g.check_mask(&photo, true);
    assert!(g.mask_issues.is_empty());
    photo[(0, 18)][3] = 12;
    let original = photo.clone();
    let (normalized, mut g) = normalize(&photo, &small()).unwrap();
    g.check_mask(&photo, true);
    assert_eq!(g.mask_issues, [SourceEdge, StrayPixels]);
    assert_eq!(photo, original);
    assert_eq!(normalize(&photo, &small()).unwrap().0, normalized);
    for p in photo.pixels_mut() {
        if p[3] > 0 {
            p[3] = 73;
        }
    }
    let (_, mut g) = normalize(&photo, &small()).unwrap();
    g.check_mask(&photo, false);
    assert!(g.mask_issues.contains(&SoftMask) && g.mask_issues.contains(&Sparse));
    assert!(!g.mask_issues.contains(&SourceEdge));
    let scattered = RgbaImage::from_fn(64, 64, |x, y| {
        Rgba([24, 36, 54, if x % 4 == 0 && y % 4 == 0 { 255 } else { 0 }])
    });
    let (_, mut g) = normalize(&scattered, &small()).unwrap();
    g.check_mask(&scattered, true);
    assert!(g.mask_issues.contains(&ComplexOutline));
}

#[test]
fn check_for_missing_packaging_only_on_predictions_with_a_plain_backdrop() {
    use imaging::MaskIssue::DiscardedRegion;
    let cutout = |keep_box: bool, shadow: bool, busy: bool| {
        RgbaImage::from_fn(288, 192, |x, y| {
            if (30..88).contains(&x) && (50..172).contains(&y) {
                Rgba([0, 0, 0, 255])
            } else if !shadow && (102..265).contains(&x) && (22..172).contains(&y) {
                Rgba([30, 35, 80, if keep_box { 255 } else { 0 }])
            } else if shadow && (40..110).contains(&x) && (65..188).contains(&y) {
                Rgba([100, 100, 100, 0])
            } else if busy && x < 140 {
                Rgba([70, 100, 120, 0])
            } else {
                Rgba([255, 255, 255, 0])
            }
        })
    };
    let missing = cutout(false, false, false);
    let (original, mut g) = normalize(&missing, &small()).unwrap();
    g.check_mask(&missing, false);
    assert!(!g.mask_issues.contains(&DiscardedRegion));
    g.check_mask(&missing, true);
    g.check_mask(&missing, true);
    assert_eq!(g.mask_issues, [DiscardedRegion]);
    assert_eq!(g.warnings.len(), 1);
    assert_eq!(normalize(&missing, &small()).unwrap().0, original);
    for image in [
        cutout(true, false, false),
        cutout(false, true, false),
        cutout(false, false, true),
    ] {
        let (_, mut geometry) = normalize(&image, &small()).unwrap();
        geometry.check_mask(&image, true);
        assert!(!geometry.mask_issues.contains(&DiscardedRegion));
    }
}

#[test]
fn defaults_match_the_exact_export_standard() {
    let p = Preset::default();
    let (image, g) = normalize(&group(), &p).unwrap();
    assert_eq!(image.dimensions(), (2000, 2000));
    assert_eq!(g.subject, [1275, 1700]);
    assert_eq!(g.offset, [362, 150]);
    assert_eq!(bounds(&image), Some([362, 150, 1637, 1850]));
    assert_eq!(g.warnings.len(), 1);
    let inspection = Inspection::measure(&image, ImageFormat::Png, None);
    assert_eq!(inspection.compare(&p).unwrap().status, Status::Meets);
    let mut bad = inspection;
    bad.bounds = Some([360, 150, 1635, 1850]);
    assert_eq!(bad.compare(&p).unwrap().status, Status::NeedsWork);
}

#[test]
fn resampling_does_not_pull_color_from_transparent_padding() {
    let input = RgbaImage::from_fn(6, 8, |x, _| {
        if x == 2 {
            Rgba([255, 0, 0, 0])
        } else {
            Rgba([0, 150, 90, 200])
        }
    });
    let (result, _) = normalize(&input, &small()).unwrap();
    assert!(result.pixels().filter(|p| p[3] > 0).all(|p| p[0] == 0));
    assert!(result.pixels().any(|p| p[3] > 0 && p[3] < 120));
}

#[test]
fn custom_layout_and_upscaling_policies() {
    let image = group();
    let mut p = Preset {
        canvas: [224, 200],
        subject: Size::Percent(50),
        margin: 12,
        horizontal: Anchor::End,
        vertical: Anchor::Start,
        upscale: Upscale::Hold,
        ..Default::default()
    };
    let (_, g) = normalize(&image, &p).unwrap();
    assert_eq!(g.subject, [66, 88]);
    assert_eq!(g.offset, [146, 12]);
    p.subject = Size::Fit([100, 89]);
    assert!(normalize(&image, &p).is_err());
    p.upscale = Upscale::Never;
    let (out, g) = normalize(&image, &p).unwrap();
    assert_eq!(g.subject, [60, 80]);
    assert_eq!(
        Inspection::measure(&out, ImageFormat::Png, None)
            .compare(&p)
            .unwrap()
            .status,
        Status::Meets
    );
    p.upscale = Upscale::Always;
    p.format = Format::Jpeg;
    assert!(p.bounds().is_err());
    p.background = Some([234, 235, 236]);
    let (out, g) = normalize(&image, &p).unwrap();
    assert_eq!(out[(0, 0)], Rgba([234, 235, 236, 255]));
    assert!(out.pixels().all(|p| p[3] == 255));
    assert!(g.warnings.is_empty());
    for format in [Format::Jpeg, Format::Png, Format::Webp] {
        let mut bytes = Vec::new();
        imaging::encode(&out, format, 90, &mut bytes).unwrap();
        assert_eq!(imaging::decode(&bytes).unwrap().width(), 224);
    }
    p.margin = u32::MAX;
    assert!(p.bounds().is_err());
    p.margin = 2;
    p.canvas = [0, 0];
    assert!(p.bounds().is_err());
}

fn setup() -> (tempfile::TempDir, Job) {
    let temp = tempfile::tempdir().unwrap();
    let mut inputs = Vec::new();
    for folder in ["one", "two"] {
        let dir = temp.path().join(folder);
        fs::create_dir_all(&dir).unwrap();
        let img = dir.join("same.png");
        group().save(&img).unwrap();
        inputs.push(Input::local(img));
    }
    let job = Job {
        inputs,
        output: temp.path().join("batch"),
        options: Options::default(),
        preset: small(),
        resume: false,
    };
    (temp, job)
}

#[test]
fn cancellation_resume_collision_and_tampering() {
    let (_temp, mut job) = setup();
    let ctrl = Controls::default();
    let first = job
        .clone()
        .run(&ctrl, |p| {
            if matches!(p, Progress::Item(_)) {
                ctrl.cancel();
            }
        })
        .unwrap();
    assert!(first.stopped);
    assert_eq!(first.saved, 1);
    assert!(job.clone().run(&Controls::default(), |_| {}).is_err());
    job.resume = true;
    let after = job.clone().run(&Controls::default(), |_| {}).unwrap();
    assert_eq!((after.saved, after.skipped, after.failed), (2, 1, 0));
    let folder = job.output.clone();
    let (_, rows) = review::open(&folder).unwrap();
    assert_ne!(rows[0].item.export, rows[1].item.export);
    assert_eq!(
        batch::discover(&[folder.parent().unwrap().into()])
            .unwrap()
            .len(),
        2
    );
    let dest = rows[0].export(&folder).unwrap();
    fs::write(&dest, b"manual edit").unwrap();
    assert!(job.run(&Controls::default(), |_| {}).is_err());
    assert_eq!(fs::read(dest).unwrap(), b"manual edit");
}

#[test]
fn interrupted_preparation_can_retry_without_overwriting_the_destination() {
    let (_temp, job) = setup();
    let stop = Controls::default();
    let status = job
        .clone()
        .run(&stop, |p| {
            if let Progress::Message(_) = p {
                stop.cancel();
            }
        })
        .unwrap();
    assert!(status.stopped);
    assert!(!job.output.join("luxor-job.json").exists());
    assert!(job.output.join(".lock").is_file());
    let mut invalid = job.clone();
    invalid.options.model = "not-a-model".into();
    assert!(invalid.run(&Controls::default(), |_| {}).is_err());
    let unrelated = job.output.join("notes.txt");
    fs::write(&unrelated, b"mine").unwrap();
    assert!(job.clone().run(&Controls::default(), |_| {}).is_err());
    assert_eq!(fs::read(&unrelated).unwrap(), b"mine");
    fs::remove_file(unrelated).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&job.output).unwrap().permissions().mode() & 0o077,
            0
        );
    }
    assert_eq!(job.run(&Controls::default(), |_| {}).unwrap().saved, 2);
}

#[test]
fn interrupted_job_refuses_changed_source() {
    let (_temp, mut job) = setup();
    job.clone().run(&Controls::default(), |_| {}).unwrap();
    let source = &job.inputs[0].path;
    fs::write(source, b"changed").unwrap();
    job.resume = true;
    assert!(job.run(&Controls::default(), |_| {}).is_err());
}

#[test]
fn a_torn_report_is_saved_and_only_byte_identical_artifacts_are_recovered() {
    let (_tmp, mut job) = setup();
    job.clone().run(&Controls::default(), |_| {}).unwrap();
    let dir = job.output.clone();
    let report = dir.join("report.jsonl");
    let rows = fs::read_to_string(&report).unwrap();
    let first = rows.lines().next().unwrap();
    let (_, before) = review::open(&dir).unwrap();
    let cutout = before[1].cutout(&dir).unwrap();
    let stamp = cutout.metadata().unwrap().modified().unwrap();
    let export = before[1].export(&dir).unwrap();
    let fragment = "{\"index\":1,\"input\":";
    fs::write(&report, format!("{first}\n{fragment}")).unwrap();
    fs::remove_file(&export).unwrap();
    assert_eq!(review::open(&dir).unwrap().1.len(), 1);
    job.resume = true;
    let done = job.clone().run(&Controls::default(), |_| {}).unwrap();
    assert_eq!((done.saved, done.skipped, done.failed), (2, 1, 0));
    assert_eq!(
        before[1].item.export_sha256,
        Some(hub::digest(&export).unwrap())
    );
    assert_eq!(cutout.metadata().unwrap().modified().unwrap(), stamp);
    assert_eq!(review::open(&dir).unwrap().1.len(), 2);
    let backup = dir
        .read_dir()
        .unwrap()
        .flatten()
        .find(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("incomplete-report-")
        })
        .unwrap();
    assert_eq!(fs::read_to_string(backup.path()).unwrap(), fragment);
    fs::write(&report, first).unwrap();
    fs::write(&cutout, b"manual correction").unwrap();
    let done = job.clone().run(&Controls::default(), |_| {}).unwrap();
    assert_eq!((done.saved, done.skipped, done.failed), (1, 1, 1));
    assert_eq!(fs::read(&cutout).unwrap(), b"manual correction");
    assert_eq!(review::open(&dir).unwrap().1.len(), 2);
    let broken = format!("{first}\n{{\n");
    fs::write(&report, &broken).unwrap();
    assert!(job.run(&Controls::default(), |_| {}).is_err());
    assert_eq!(fs::read_to_string(&report).unwrap(), broken);
}

#[test]
fn interrupted_review_preserves_edits_and_withholds_uncertain_approvals() {
    let (tmp, job) = setup();
    let dir = job.output.clone();
    job.run(&Controls::default(), |_| {}).unwrap();
    let (manifest, mut rows) = review::open(&dir).unwrap();
    let mut pixels = rows[0].editor(&dir, &manifest).unwrap().cutout();
    pixels[(15, 15)][3] = 0;
    rows[0].correct(&dir, &manifest, &pixels).unwrap();
    let old_path = rows[0].export(&dir);
    for row in &mut rows {
        row.decide(&dir, Mark::Approved, row.edit.clone()).unwrap();
    }
    let path = dir.join("review.jsonl");
    let whole = fs::read_to_string(&path).unwrap();
    let tail = "{\"index\":0,\"source_sha256\":\"0123";
    fs::write(&path, format!("{whole}{tail}")).unwrap();
    assert!(review::export_approved(&dir, &rows, tmp.path()).is_err());
    assert!(rows[1].decide(&dir, Mark::Flagged, None).is_err());
    let (_, pending) = review::open(&dir).unwrap();
    assert_eq!(pending[0].mark, Mark::Pending);
    assert_eq!(pending[0].export(&dir), old_path);
    assert!(pending[0].interrupted);
    assert_eq!(pending[1].mark, Mark::Approved);
    let dest = review::export_approved(&dir, &pending, tmp.path()).unwrap();
    assert_eq!(dest.read_dir().unwrap().count(), 2);
    assert!(dir.read_dir().unwrap().flatten().any(|file| {
        file.file_name()
            .to_string_lossy()
            .starts_with("incomplete-review-")
            && fs::read_to_string(file.path()).unwrap() == tail
    }));
    let (_, mut checked) = review::open(&dir).unwrap();
    assert!(checked[0].interrupted);
    let edit = checked[0].edit.clone();
    checked[0].decide(&dir, Mark::Approved, edit).unwrap();
    assert!(!review::open(&dir).unwrap().1[0].interrupted);
    let data = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("{data}{{\"ind")).unwrap();
    let (_, uncertain) = review::open(&dir).unwrap();
    assert!(
        uncertain
            .iter()
            .all(|r| r.mark == Mark::Pending && r.interrupted)
    );
    assert!(review::export_approved(&dir, &checked, tmp.path()).is_err());
    fs::write(&path, whole.trim_end()).unwrap();
    let (_, mut valid) = review::open(&dir).unwrap();
    assert!(
        valid
            .iter()
            .all(|r| r.mark == Mark::Approved && !r.interrupted)
    );
    valid[1].decide(&dir, Mark::Flagged, None).unwrap();
    assert_eq!(review::open(&dir).unwrap().1[1].mark, Mark::Flagged);
    for bad in [format!("{whole}{{\n"), format!("{whole}broken data")] {
        fs::write(&path, &bad).unwrap();
        assert!(review::open(&dir).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), bad);
    }
}

#[test]
fn a_copy_without_hidden_files_can_reopen_and_resume() {
    let (_tmp, mut job) = setup();
    let dir = job.output.clone();
    let lock = dir.join(".lock");
    job.clone().run(&Controls::default(), |_| {}).unwrap();
    let (_, mut rows) = review::open(&dir).unwrap();
    rows[0].decide(&dir, Mark::Approved, None).unwrap();
    let journal = fs::read(dir.join("review.jsonl")).unwrap();
    fs::remove_file(&lock).unwrap();
    assert_eq!(review::open(&dir).unwrap().1[0].mark, Mark::Approved);
    assert_eq!(lock.metadata().unwrap().len(), 0);
    fs::remove_file(&lock).unwrap();
    let report = fs::read(dir.join("report.jsonl")).unwrap();
    job.resume = true;
    let result = job.clone().run(&Controls::default(), |_| {}).unwrap();
    assert_eq!((result.saved, result.skipped), (2, 2));
    assert_eq!(fs::read(dir.join("report.jsonl")).unwrap(), report);
    fs::write(&lock, b"unrelated").unwrap();
    assert!(review::open(&dir).is_err());
    assert!(job.run(&Controls::default(), |_| {}).is_err());
    assert_eq!(fs::read(&lock).unwrap(), b"unrelated");
    assert_eq!(fs::read(dir.join("review.jsonl")).unwrap(), journal);
}

#[cfg(unix)]
#[test]
fn a_dangling_link_is_not_an_absent_batch_file() {
    let (tmp, mut job) = setup();
    let dir = job.output.clone();
    job.clone().run(&Controls::default(), |_| {}).unwrap();
    job.resume = true;
    let dest = tmp.path().join("missing");
    for name in ["review.jsonl", "report.jsonl", ".lock"] {
        let path = dir.join(name);
        let original = fs::read(&path).ok();
        if original.is_some() {
            fs::remove_file(&path).unwrap();
        }
        std::os::unix::fs::symlink(&dest, &path).unwrap();
        assert!(review::open(&dir).is_err());
        if name != "review.jsonl" {
            assert!(job.clone().run(&Controls::default(), |_| {}).is_err());
        }
        assert!(!dest.exists());
        fs::remove_file(&path).unwrap();
        if let Some(bytes) = original {
            fs::write(&path, bytes).unwrap();
        }
    }
}

#[test]
fn a_second_window_cannot_revert_a_newer_review_or_race_a_resume() {
    let (_tmp, job) = setup();
    let dir = job.output.clone();
    job.run(&Controls::default(), |_| {}).unwrap();
    let (_, mut first) = review::open(&dir).unwrap();
    let mut second = first.clone();
    first[0].decide(&dir, Mark::Flagged, None).unwrap();
    assert!(second[0].decide(&dir, Mark::Approved, None).is_err());
    second[1].decide(&dir, Mark::Approved, None).unwrap();
    let lock = fs::File::open(dir.join(".lock")).unwrap();
    lock.try_lock().unwrap();
    assert!(second[1].decide(&dir, Mark::Pending, None).is_err());
    drop(lock);
    let (_, saved) = review::open(&dir).unwrap();
    assert_eq!(
        (saved[0].mark, saved[1].mark),
        (Mark::Flagged, Mark::Approved)
    );
}

#[test]
fn group_decisions_verify_every_file_and_commit_together() {
    let (_tmp, job) = setup();
    let dir = job.output.clone();
    job.run(&Controls::default(), |_| {}).unwrap();
    let (spec, mut rows) = review::open(&dir).unwrap();
    let first = rows[0].editor(&dir, &spec).unwrap().cutout();
    rows[0].correct(&dir, &spec, &first).unwrap();
    let revision = rows[0].edit.as_ref().unwrap().revision;
    let journal = dir.join("review.jsonl");
    let original = fs::read(&journal).unwrap();
    let mut stale = rows.clone();
    let approve = |r: &[review::Entry]| review::decide_group(&dir, r, Mark::Approved, |_, _| true);
    let path = rows[1].export(&dir).unwrap();
    let bytes = fs::read(&path).unwrap();
    fs::write(&path, b"modified").unwrap();
    assert!(approve(&rows).is_err());
    assert!(rows[1].decide(&dir, Mark::Approved, None).is_err());
    fs::write(&path, bytes).unwrap();
    assert!(approve(&[rows[1].clone(), rows[1].clone()]).is_err());
    assert!(review::decide_group(&dir, &rows, Mark::Approved, |n, total| n < total).is_err());
    assert_eq!(fs::read(&journal).unwrap(), original);
    let mut updated = approve(&rows).unwrap();
    assert!(updated.iter().all(|r| r.mark == Mark::Approved));
    assert_eq!(updated[0].edit.as_ref().unwrap().revision, revision);
    assert!(stale[1].decide(&dir, Mark::Flagged, None).is_err());
    assert!(review::decide_group(&dir, &stale, Mark::Flagged, |_, _| true).is_err());
    updated[1].decide(&dir, Mark::Pending, None).unwrap();
    let flagged = review::decide_group(&dir, &updated[1..], Mark::Flagged, |_, _| true).unwrap();
    assert_eq!(flagged[0].mark, Mark::Approved);
    assert_eq!(flagged[1].mark, Mark::Flagged);
    let (_, saved) = review::open(&dir).unwrap();
    assert_eq!(saved[0].edit.as_ref().unwrap().revision, revision);
    assert_eq!(saved[1].mark, Mark::Flagged);
}

#[test]
fn reprocessing_pins_the_original_even_for_local_files() {
    let (_tmp, mut job) = setup();
    let dir = job.output.clone();
    job.clone().run(&Controls::default(), |_| {}).unwrap();
    let (spec, rows) = review::open(&dir).unwrap();
    job.inputs = rows
        .iter()
        .map(|row| row.original(&spec).unwrap())
        .collect();
    assert_eq!(job.inputs[0].source_sha256, spec.hashes[0]);
    job.output = dir.with_file_name("different");
    let initial = fs::read(&job.inputs[1].path).unwrap();
    fs::write(&job.inputs[1].path, b"new file").unwrap();
    let result = job.clone().run(&Controls::default(), |_| {}).unwrap();
    assert_eq!((result.saved, result.failed), (1, 1));
    let (retry, failed_rows) = review::open(&job.output).unwrap();
    assert_eq!(retry.hashes, spec.hashes);
    assert_eq!(failed_rows[1].original(&retry).unwrap(), job.inputs[1]);
    job.resume = true;
    assert!(job.clone().run(&Controls::default(), |_| {}).is_err());
    fs::write(&job.inputs[1].path, initial).unwrap();
    let restored = job.run(&Controls::default(), |_| {}).unwrap();
    assert_eq!(
        (restored.saved, restored.skipped, restored.failed),
        (2, 1, 0)
    );
    let (_, prior) = review::open(&dir).unwrap();
    assert!(prior.iter().all(|r| r.item.error.is_none()));
}

#[test]
fn approved_local_export_keeps_the_processed_hash_when_the_input_has_moved() {
    let (tmp, job) = setup();
    let dir = job.output.clone();
    let source = job.inputs[0].path.clone();
    let original = hub::digest(&source).unwrap();
    assert!(job.inputs[0].source_sha256.is_none());
    job.run(&Controls::default(), |_| {}).unwrap();
    let (_, mut rows) = review::open(&dir).unwrap();
    rows[0].decide(&dir, Mark::Approved, None).unwrap();
    fs::remove_file(&source).unwrap();
    let dest = review::export_approved(&dir, &rows, tmp.path()).unwrap();
    let meta: Vec<serde_json::Value> =
        serde_json::from_slice(&fs::read(dest.join("approved.json")).unwrap()).unwrap();
    assert_eq!(meta.len(), 1);
    assert_eq!(meta[0]["source_sha256"], original);
    assert_eq!(
        meta[0]["sha256"],
        hub::digest(&dest.join(meta[0]["image"].as_str().unwrap())).unwrap()
    );
    assert!(
        !meta[0]
            .to_string()
            .contains(&source.to_string_lossy().to_string())
    );
}

#[test]
fn approved_export_rechecks_newer_decisions_and_cleans_up_on_error() {
    let (tmp, job) = setup();
    let dir = job.output.clone();
    job.run(&Controls::default(), |_| {}).unwrap();
    let (_, mut rows) = review::open(&dir).unwrap();
    for row in &mut rows {
        row.decide(&dir, Mark::Approved, None).unwrap();
    }
    let stale = rows.clone();
    rows[1].decide(&dir, Mark::Flagged, None).unwrap();
    let dest = tmp.path().join("ready");
    assert!(review::export_approved(&dir, &stale, &dest).is_err());
    assert!(!dest.exists());
    let before_new_approval = rows.clone();
    rows[1].decide(&dir, Mark::Approved, None).unwrap();
    assert!(review::export_approved(&dir, &before_new_approval, &dest).is_err());
    assert!(!dest.exists());
    assert!(review::export_with_progress(&dir, &rows, &dest, |i, n| i < n).is_err());
    assert_eq!(dest.read_dir().unwrap().count(), 0);
    assert!(
        review::open(&dir)
            .unwrap()
            .1
            .iter()
            .all(|row| row.mark == Mark::Approved)
    );
    fs::write(rows[1].export(&dir).unwrap(), b"modified").unwrap();
    assert!(review::export_approved(&dir, &rows, &dest).is_err());
    assert_eq!(dest.read_dir().unwrap().count(), 0);
}

#[test]
fn failure_is_isolated_and_reported() {
    let (_temp, mut job) = setup();
    fs::write(&job.inputs[0].path, b"bad").unwrap();
    job.inputs.reverse();
    let report = job.run(&Controls::default(), |_| {}).unwrap();
    assert_eq!((report.saved, report.failed), (1, 1));
}

#[test]
fn identical_uploads_and_corrected_reuse_preserve_associations_and_source_pins() {
    let (temp, mut job) = setup();
    let dir = job.output.clone();
    for (index, i) in job.inputs.iter_mut().enumerate() {
        i.listing = Some(format!("product-{index} / photo-{index}"));
        i.source_sha256 = Some(hub::digest(&i.path).unwrap());
    }
    assert_ne!(job.inputs[0].path, job.inputs[1].path);
    job.inputs = batch::group_shared(job.inputs);
    assert_eq!(job.inputs.len(), 1);
    job.run(&Controls::default(), |_| {}).unwrap();
    let (manifest, mut rows) = review::open(&dir).unwrap();
    let row = &mut rows[0];
    let mut pixels = row.editor(&dir, &manifest).unwrap().cutout();
    pixels[(20, 20)][3] = 0;
    row.correct(&dir, &manifest, &pixels).unwrap();
    let input = row.reuse(&dir).unwrap();
    assert_eq!(input.other_listings, vec!["product-1 / photo-1"]);
    assert_eq!(input.listing.as_deref(), Some("product-0 / photo-0"));
    let mut next = Job {
        inputs: vec![input.clone()],
        output: temp.path().join("next"),
        preset: Preset {
            subject: Size::Longest(40),
            ..small()
        },
        options: Options::default(),
        resume: false,
    };
    let summary = next.clone().run(&Controls::default(), |_| {}).unwrap();
    assert_eq!(summary.saved, 1);
    let (_, new_rows) = review::open(&next.output).unwrap();
    assert_eq!(new_rows[0].item.input, input);
    assert_eq!(new_rows[0].geometry().unwrap().subject, [30, 40]);
    assert_eq!(new_rows[0].item.cutout_sha256, input.source_sha256);
    group().save(&input.path).unwrap();
    next.output = temp.path().join("tampered");
    let failed = next.run(&Controls::default(), |_| {}).unwrap();
    assert_eq!((failed.failed, failed.saved), (1, 0));
}

#[test]
fn a_hand_drawn_mask_finishes_a_failed_photo_and_survives_resume_and_export() {
    let (tmp, mut job) = setup();
    let dir = job.output.clone();
    let source = job.inputs[0].path.clone();
    let mut original = group();
    for p in original.pixels_mut() {
        p[3] = 255;
    }
    original.save(&source).unwrap();
    let hash = hub::digest(&source).unwrap();
    job.inputs[0].source_sha256 = Some(hash.clone());
    job.inputs[0].listing = Some("product / image".into());
    let summary = job.run(&Controls::default(), |_| {}).unwrap();
    assert_eq!((summary.failed, summary.saved), (1, 1));
    let (manifest, mut rows) = review::open(&dir).unwrap();
    let mut stale = rows[0].clone();
    let mut editor = rows[0].editor(&dir, &manifest).unwrap();
    assert!(editor.mask().as_raw().iter().all(|&v| v == 0));
    assert_eq!(editor.original(), &original);
    assert!(rows[0].decide(&dir, Mark::Approved, None).is_err());
    assert!(rows[0].correct(&dir, &manifest, &editor.cutout()).is_err());
    assert!(rows[0].correct(&dir, &manifest, &original).is_err());
    for (l, t, r) in [(10., 10., 30.), (50., 50., 70.)] {
        editor
            .polygon(&[[l, t], [r, t], [r, 90.], [l, 90.]], Region::Restore)
            .unwrap();
    }
    let pixels = editor.cutout();
    assert_eq!(bounds(&pixels), Some([10, 10, 70, 90]));
    rows[0].correct(&dir, &manifest, &pixels).unwrap();
    let first = rows[0].export(&dir).unwrap();
    assert!(rows[0].item.error.is_none() && rows[0].edited() && !rows[0].inferred());
    assert_eq!(rows[0].mark, Mark::Pending);
    assert_eq!(rows[0].item.mask_source, Some(MaskSource::Manual));
    assert_eq!(rows[0].editor(&dir, &manifest).unwrap().cutout(), pixels);
    assert!(stale.correct(&dir, &manifest, &pixels).is_err());
    let report = fs::read_to_string(dir.join("report.jsonl")).unwrap();
    assert_eq!(report.lines().count(), 3);
    assert!(report.contains("Opaque image") && report.contains("manual"));
    rows[0].decide(&dir, Mark::Approved, None).unwrap();
    let resume = Job::resume_local(&dir)
        .unwrap()
        .run(&Controls::default(), |_| {})
        .unwrap();
    assert_eq!((resume.saved, resume.skipped, resume.failed), (2, 2, 0));
    assert_eq!(
        report,
        fs::read_to_string(dir.join("report.jsonl")).unwrap()
    );
    let (_, mut loaded) = review::open(&dir).unwrap();
    let dest = review::export_approved(&dir, &loaded, tmp.path()).unwrap();
    let meta: serde_json::Value =
        serde_json::from_slice(&fs::read(dest.join("approved.json")).unwrap()).unwrap();
    assert_eq!(meta[0]["mask_source"], "manual");
    assert_eq!(meta[0]["corrected"], true);
    assert_eq!(meta[0]["listing"], "product / image");
    assert_eq!(meta[0]["source_sha256"], hash);
    assert_eq!(meta[0]["sha256"], hub::digest(&first).unwrap());
    editor.undo();
    loaded[0]
        .correct(&dir, &manifest, &editor.cutout())
        .unwrap();
    assert_eq!(loaded[0].mark, Mark::Pending);
    assert_ne!(loaded[0].export(&dir).unwrap(), first);
    assert_eq!(hub::digest(&source).unwrap(), hash);
}

#[test]
fn drawing_by_hand_cannot_bypass_pins_or_modify_original_pixels() {
    let (_tmp, job) = setup();
    let dir = job.output.clone();
    let src = job.inputs[0].path.clone();
    let original = RgbaImage::from_pixel(80, 100, Rgba([1, 2, 3, 255]));
    original.save(&src).unwrap();
    job.run(&Controls::default(), |_| {}).unwrap();
    let (manifest, mut rows) = review::open(&dir).unwrap();
    let mut pixels = original.clone();
    pixels[(50, 40)][3] = 0;
    let report = fs::read(dir.join("report.jsonl")).unwrap();
    let mut wrong = pixels.clone();
    wrong[(50, 40)][0] = 9;
    assert!(rows[0].correct(&dir, &manifest, &wrong).is_err());
    let mut fake = manifest.clone();
    fake.preset.subject = Size::Longest(12);
    assert!(rows[0].correct(&dir, &fake, &pixels).is_err());
    fs::write(&src, b"changed").unwrap();
    assert!(rows[0].editor(&dir, &manifest).is_err());
    assert!(rows[0].correct(&dir, &manifest, &pixels).is_err());
    let mut extra = group();
    extra[(0, 0)][3] = 1;
    assert!(rows[1].correct(&dir, &manifest, &extra).is_err());
    assert_eq!(fs::read(dir.join("report.jsonl")).unwrap(), report);
    assert_eq!(dir.join("cutouts").read_dir().unwrap().count(), 1);
}

#[test]
fn corrections_are_versioned_and_approval_is_persistent() {
    let (temp, job) = setup();
    let folder = job.output.clone();
    let source = job.inputs[0].path.clone();
    let old = hub::digest(&source).unwrap();
    job.run(&Controls::default(), |_| {}).unwrap();
    let (manifest, mut rows) = review::open(&folder).unwrap();
    let prev = rows[0].export(&folder).unwrap();
    let original = hub::digest(&prev).unwrap();
    rows[0].decide(&folder, Mark::Approved, None).unwrap();
    let editor = rows[0].editor(&folder, &manifest).unwrap();
    let mut cutout = editor.cutout();
    cutout[(20, 20)][3] = 0;
    rows[0].correct(&folder, &manifest, &cutout).unwrap();
    assert_eq!(rows[0].mark, Mark::Pending);
    assert_eq!(hub::digest(&prev).unwrap(), original);
    assert_eq!(hub::digest(&source).unwrap(), old);
    let edit = rows[0].edit.clone();
    rows[0].decide(&folder, Mark::Approved, edit).unwrap();
    rows[1].decide(&folder, Mark::Flagged, None).unwrap();
    let (_, loaded) = review::open(&folder).unwrap();
    assert_ne!(prev, loaded[0].export(&folder).unwrap());
    assert_eq!(
        (loaded[0].mark, loaded[1].mark),
        (Mark::Approved, Mark::Flagged)
    );
    let dest = review::export_approved(&folder, &loaded, temp.path()).unwrap();
    assert_eq!(dest.read_dir().unwrap().count(), 2);
    assert!(
        !fs::read_to_string(dest.join("approved.json"))
            .unwrap()
            .contains(&*source.to_string_lossy())
    );
}

#[test]
fn hub_sources_are_scoped_to_one_onnx_file() {
    let a = Reference::parse("hf://publisher/name@1.0/onnx/model.onnx").unwrap();
    let b = Reference::parse(
        "https://huggingface.co/publisher/name/blob/1.0/onnx/model.onnx?download=true",
    )
    .unwrap();
    assert_eq!(a, b);
    for url in [
        "https://example.com/a.onnx",
        "hf://o/r/../something.onnx",
        "hf://o/r/model.py",
        "hf://o/r/a%2Fb.onnx",
        "hf://o/r@x/dir//m.onnx",
    ] {
        assert!(Reference::parse(url).is_err());
    }
    assert!(hub::check_sha(&"z".repeat(64)).is_err());
    assert_eq!(batch::filename(0, "../a:b*?.jpg"), "00001-a-b");
}

#[test]
fn explicit_keep_background_mode_accepts_opaque_photos() {
    let im = RgbaImage::from_pixel(8, 4, Rgba([255; 4]));
    let mut alpha = Engine::load(&Options::default(), &mut |_| {}).unwrap();
    assert!(alpha.cutout(im.clone()).is_err());
    let mut frame = Engine::load(
        &Options {
            model: "frame".into(),
            ..Default::default()
        },
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(frame.cutout(im.clone()).unwrap(), im);
}

// Tiny test graph: ONNX opset 17, Gather the red channel of [1,3,8,8] along axis 1.
// CI passes the packaged runtime explicitly; ordinary offline builds need no runtime.
#[test]
#[ignore = "set ORT_DYLIB_PATH to run the native ONNX integration test"]
fn native_onnx() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("red.onnx");
    let graph=hex::decode("08083a88010a280a05696d6167650a037265641205616c70686122064761746865722a0b0a04617869731801a00102120c7265642d61732d616c7068612a0c080110073a010042037265645a1f0a05696d61676512160a14080112100a0208010a0208030a0208080a020808621f0a05616c70686112160a14080112100a0208010a0208010a0208080a02080842040a001011").unwrap();
    fs::write(&file, graph).unwrap();
    let cfg = serde_json::json!({"name":"red","model":"red.onnx","sha256":hub::digest(&file).unwrap(),
        "transform":{"mean":[0,0,0],"std":[1,1,1],"activation":"probability"}});
    fs::write(dir.path().join("model.json"), cfg.to_string()).unwrap();
    let mut engine = Engine::load(
        &Options {
            model: dir.path().display().to_string(),
            ..Default::default()
        },
        &mut |_| {},
    )
    .unwrap();
    let input = RgbaImage::from_fn(8, 8, |x, y| {
        Rgba([if x > 4 && y < 6 { 255 } else { 0 }, 120, 160, 255])
    });
    let subject = engine.cutout(input.clone()).unwrap();
    assert_eq!(bounds(&subject), Some([5, 0, 8, 6]));
    assert_eq!(subject[(5, 0)], Rgba([255, 120, 160, 255]));
    assert_eq!(subject[(0, 0)], Rgba([0, 120, 160, 0]));
    let opts = Options {
        model: dir.path().join("model.json").to_string_lossy().into_owned(),
        ..Default::default()
    };
    assert_eq!(opts.display_name(), "red");
    let report = product_images::model::profile(&opts, input.clone(), &mut |_| {}).unwrap();
    assert_eq!(report.bounds, [5, 0, 8, 6]);
    if cfg!(target_os = "macos") && report.providers.is_empty() {
        assert!(!report.requested_provider_observed);
    } else {
        assert!(report.requested_provider_observed);
        assert!(report.providers["CPUExecutionProvider"].kernel_events > 0);
    }
    let (_temp, mut job) = setup();
    job.options = Options {
        keep_alpha: true,
        ..opts.clone()
    };
    input.save(&job.inputs[1].path).unwrap();
    let folder = job.output.clone();
    let summary = job.run(&Controls::default(), |_| {}).unwrap();
    assert_eq!(summary.saved, 2);
    let (_, rows) = review::open(&folder).unwrap();
    assert_eq!(rows[0].item.mask_source, Some(MaskSource::Transparency));
    assert_eq!(rows[1].item.mask_source, Some(MaskSource::Model));
    assert!(!rows[0].inferred() && rows[1].inferred());
    assert_eq!(
        image::open(rows[0].cutout(&folder).unwrap())
            .unwrap()
            .into_rgba8(),
        group()
    );
    assert_eq!(
        image::open(rows[1].cutout(&folder).unwrap())
            .unwrap()
            .into_rgba8(),
        subject
    );
    let mut changed = cfg;
    changed["transform"]["floor"] = serde_json::json!(15);
    fs::write(dir.path().join("model.json"), changed.to_string()).unwrap();
    let other = Engine::load(&opts, &mut |_| {}).unwrap();
    assert_eq!(engine.identity.sha256, other.identity.sha256);
    assert_ne!(
        engine.identity.transform_sha256,
        other.identity.transform_sha256
    );
}

#[cfg(unix)]
#[test]
fn adapter_executes_only_when_explicitly_selected() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("trusted adapter");
    fs::write(&exe, "#!/bin/sh\ncp \"$1\" \"$2\"\n").unwrap();
    fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
    let opt = Options {
        adapter: Some(exe),
        ..Default::default()
    };
    let mut engine = Engine::load(&opt, &mut |_| {}).unwrap();
    assert_eq!(engine.cutout(group()).unwrap(), group());
}
