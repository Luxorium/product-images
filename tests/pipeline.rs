use image::{GrayImage, ImageFormat, Luma, Rgba, RgbaImage};
use product_images::{
    audit::{Inspection, Status},
    batch::{self, Controls, Input, Job, Progress},
    hub::{self, Reference},
    imaging::{self, bounds, normalize},
    model::{Engine, Options},
    preset::{Anchor, Format, Preset, Size, Upscale},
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
fn interrupted_job_refuses_changed_source() {
    let (_temp, mut job) = setup();
    job.clone().run(&Controls::default(), |_| {}).unwrap();
    let source = &job.inputs[0].path;
    fs::write(source, b"changed").unwrap();
    job.resume = true;
    assert!(job.run(&Controls::default(), |_| {}).is_err());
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
    let subject = engine.cutout(input).unwrap();
    assert_eq!(bounds(&subject), Some([5, 0, 8, 6]));
    assert_eq!(subject[(5, 0)], Rgba([255, 120, 160, 255]));
    assert_eq!(subject[(0, 0)], Rgba([0, 120, 160, 0]));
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
