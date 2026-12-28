use super::*;
use crate::{
    audit::{Inspection, Status},
    batch::{Job, Progress},
    model::Options,
    preset::{Format, Preset, Size},
};
use std::{
    io::{BufRead, BufReader, Read},
    net::TcpListener,
    sync::mpsc,
};

struct Reply(u16, Vec<u8>);
fn json_reply(v: Value) -> Reply {
    Reply(200, serde_json::to_vec(&v).unwrap())
}
fn list(version: &str) -> Reply {
    json_reply(json!({"data":{"products":{
        "nodes":[{"id":"gid://shopify/Product/7","title":"Bottle","handle":"bottle",
            "updatedAt":version,
            "media":{"nodes":[{},{"id":"gid://shopify/MediaImage/72","updatedAt":version,
                "image":{"url":"https://cdn.shopify.com/products/bottle.png"}}],
                "pageInfo":{"hasNextPage":false,"endCursor":null}}}],
        "pageInfo":{"hasNextPage":false,"endCursor":"one"}
    }}}))
}
fn picture() -> Reply {
    let image = image::RgbaImage::from_fn(32, 32, |x, y| {
        if (8..24).contains(&x) && (4..28).contains(&y) {
            image::Rgba([40, 120, 60, 255])
        } else {
            image::Rgba([0; 4])
        }
    });
    let mut data = Vec::new();
    imaging::encode(&image, Format::Png, 100, &mut data).unwrap();
    Reply(200, data)
}
struct Request {
    first: String,
    headers: String,
    body: Vec<u8>,
}
fn server(store: &mut Store, replies: Vec<Reply>) -> (tempfile::TempDir, mpsc::Receiver<Request>) {
    // Real HTTP client, real sockets. Test builds alone can redirect to loopback.
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let temp = tempfile::tempdir().unwrap();
    store.fixture = Some((socket.local_addr().unwrap(), temp.path().to_path_buf()));
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for Reply(code, body) in replies {
            let (mut stream, _) = socket.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(6)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut headers = String::new();
            let mut size = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                if let Some(len) = line.to_lowercase().strip_prefix("content-length:") {
                    size = len.trim().parse().unwrap();
                }
                headers.push_str(&line.to_lowercase());
            }
            let mut payload = vec![0; size];
            reader.read_exact(&mut payload).unwrap();
            tx.send(Request {
                first,
                headers,
                body: payload,
            })
            .unwrap();
            let location = if code == 302 {
                "Location: /redirect\r\n"
            } else {
                ""
            };
            write!(
                stream,
                "HTTP/1.1 {code} Test\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(&body).unwrap();
        }
    });
    (temp, rx)
}
fn admin() -> Store {
    Store::new("example", "test-only-token".into()).unwrap()
}

#[test]
fn admin_download_resync_and_local_export() {
    let mut store = admin();
    let (tmp, rx) = server(
        &mut store,
        vec![list("v1"), picture(), list("v1"), list("v2"), picture()],
    );
    let ctrl = Controls::default();
    let mut inputs = Vec::new();
    for _ in 0..3 {
        let catalog = store.catalog(&ctrl, |_| {}).unwrap();
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].position, 2);
        inputs.push(store.download(&catalog[0], &store.client(), &ctrl).unwrap());
    }
    let requests: Vec<_> = rx.iter().collect();
    assert_eq!(requests.len(), 5);
    assert_eq!(inputs[0], inputs[1]);
    assert_ne!(inputs[0].path, inputs[2].path);
    for (i, req) in requests.iter().enumerate() {
        if i == 1 || i == 4 {
            assert!(req.first.starts_with("GET /cdn/photo.png "));
            assert!(req.headers.contains("accept: */*"));
            assert!(!req.headers.contains("image/webp"));
            assert!(
                !req.headers.contains("test-only-token")
                    && !req.headers.contains("shopify-access-token")
            );
        } else {
            assert!(
                req.first
                    .starts_with("POST /admin/api/2026-10/graphql.json ")
            );
            assert!(
                req.headers
                    .contains("x-shopify-access-token: test-only-token")
            );
            let body: Value = serde_json::from_slice(&req.body).unwrap();
            assert_eq!(body["query"], CATALOG);
            assert!(body["variables"]["after"].is_null());
        }
    }
    let preset = Preset {
        canvas: [64, 64],
        subject: Size::Longest(48),
        ..Default::default()
    };
    let (before, _) = Inspection::read(&inputs[0].path, None).unwrap();
    assert_eq!(before.compare(&preset).unwrap().status, Status::NeedsWork);
    let output = tmp.path().join("results");
    let job = Job {
        inputs: vec![inputs.remove(0)],
        output: output.clone(),
        preset: preset.clone(),
        options: Options::default(),
        resume: false,
    };
    let summary = job
        .run(&ctrl, |p| {
            if let Progress::Item(item) = p {
                let (out, _) =
                    Inspection::read(&output.join(item.export.as_ref().unwrap()), None).unwrap();
                assert_eq!(out.compare(&preset).unwrap().status, Status::Meets);
                assert!(item.input.listing.unwrap().contains("MediaImage/72"));
            }
        })
        .unwrap();
    assert_eq!(summary.saved, 1);
    let path = &inputs[0].path;
    let sidecar = fs::read_to_string(path.with_extension("inspection.json")).unwrap();
    assert!(!sidecar.contains("test-only-token") && !sidecar.contains("cdn.shopify.com"));
    fs::write(path, b"corrupt cache").unwrap();
    assert!(CachedInspection::load(path, None).is_err());
    for name in ["luxor-job.json", "report.jsonl"] {
        let text = fs::read_to_string(output.join(name)).unwrap();
        assert!(!text.contains("test-only-token") && !text.contains("cdn.shopify.com"));
    }
}

#[test]
fn storefront_media_pagination_uses_product_revision_and_removes_old_images() {
    let mut store = Store::published("sample").unwrap();
    let page = json_reply(json!({"data":{"products":{
        "nodes":[{"id":"gid://shopify/Product/5","title":"Pair","handle":"pair","updatedAt":"revision-1",
            "media":{"nodes":[{"id":"gid://shopify/MediaImage/1","image":{"url":"https://cdn.shopify.com/one.png"}}],
                     "pageInfo":{"hasNextPage":true,"endCursor":"media-next"}}}],
        "pageInfo":{"hasNextPage":true,"endCursor":"product-next"}}}}));
    let next = json_reply(json!({"data":{"product":{"media":{
        "nodes":[{},{"id":"gid://shopify/MediaImage/3","image":{"url":"https://cdn.shopify.com/three.png"}}],
        "pageInfo":{"hasNextPage":false}}}}}));
    let empty =
        || json_reply(json!({"data":{"products":{"nodes":[],"pageInfo":{"hasNextPage":false}}}}));
    let (_tmp, rx) = server(&mut store, vec![page, next, empty(), empty()]);
    let c = Controls::default();
    let rows = store.catalog(&c, |_| {}).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].position, 3);
    assert_eq!(rows[1].revision, "revision-1");
    assert!(store.catalog(&c, |_| {}).unwrap().is_empty());
    let reqs: Vec<Value> = rx
        .iter()
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect();
    assert_eq!(reqs[1]["query"], GALLERY);
    assert_eq!(
        reqs[1]["variables"],
        json!({"after":"media-next","product":"gid://shopify/Product/5"})
    );
    assert_eq!(reqs[2]["variables"]["after"], "product-next");
    assert!(reqs[3]["variables"]["after"].is_null());
}

#[test]
fn storefront_never_sends_admin_header() {
    let mut store = Store::published("example.myshopify.com").unwrap();
    assert_eq!(
        store.endpoint(),
        "https://example.myshopify.com/api/2026-10/graphql.json"
    );
    let (_tmp, rx) = server(&mut store, vec![list("v1")]);
    store.catalog(&Controls::default(), |_| {}).unwrap();
    let req = rx.recv().unwrap();
    assert!(req.first.starts_with("POST /api/2026-10/graphql.json "));
    assert!(!req.headers.contains("access-token"));
    assert_eq!(
        serde_json::from_slice::<Value>(&req.body).unwrap()["query"],
        PUBLISHED
    );
    assert!(Store::new("mock.shop", "test-only-token".to_string()).is_err());
}

#[test]
fn shared_versioned_photos_download_once_and_keep_every_listing() {
    let mut store = Store::published("example").unwrap();
    let (_dir, rx) = server(&mut store, vec![list("v1"), picture(), picture()]);
    let c = Controls::default();
    let mut row = store.catalog(&c, |_| {}).unwrap().pop().unwrap();
    row.url = Some("https://cdn.shopify.com/picture.png?v=10".into());
    let mut sync = SyncImages::new(&store, None);
    let first = sync.check(&row, &c).unwrap().0;
    row.product_id = "gid://shopify/Product/21".into();
    row.revision = "new stock".into();
    let second = sync.check(&row, &c).unwrap().0;
    assert_eq!(first.path, second.path);
    assert_ne!(first.listing, second.listing);
    let key = second.listing.clone().unwrap();
    row.url = Some("https://cdn.shopify.com/picture.png?v=11".into());
    let third = sync.check(&row, &c).unwrap().0;
    assert_ne!(first.path, third.path);
    let grouped = crate::batch::group_shared(vec![first, second, third]);
    assert_eq!(grouped.len(), 2);
    assert_eq!(grouped[0].other_listings, vec![key]);
    assert_eq!(rx.iter().count(), 3);
}

#[test]
fn rejects_redirects_auth_errors_partial_data_and_bad_images() {
    for code in [401, 403, 302] {
        let mut store = admin();
        let (_tmp, rx) = server(&mut store, vec![Reply(code, b"test-only-token".to_vec())]);
        let err = store
            .catalog(&Controls::default(), |_| {})
            .unwrap_err()
            .to_string();
        assert!(!err.contains("test-only-token"));
        assert_eq!(rx.iter().count(), 1);
    }
    let mut store = admin();
    let bad = json_reply(
        json!({"data":{"products":{"nodes":[]}},"errors":[{"message":"test-only-token"}]}),
    );
    let (tmp, _rx) = server(
        &mut store,
        vec![bad, list("v1"), Reply(200, b"not a photo".to_vec())],
    );
    let ctrl = Controls::default();
    assert!(
        !store
            .catalog(&ctrl, |_| {})
            .unwrap_err()
            .to_string()
            .contains("test-only-token")
    );
    let photos = store.catalog(&ctrl, |_| {}).unwrap();
    assert!(store.download(&photos[0], &store.client(), &ctrl).is_err());
    assert_eq!(tmp.path().read_dir().unwrap().count(), 0);
}

#[test]
fn rate_limit_and_cancellation() {
    let mut store = admin();
    let (_tmp, rx) = server(
        &mut store,
        vec![
            Reply(429, vec![]),
            json_reply(json!({"errors":[{"extensions":{"code":"THROTTLED"}}]})),
            list("v1"),
        ],
    );
    let c = Controls::default();
    assert_eq!(store.catalog(&c, |_| {}).unwrap().len(), 1);
    assert_eq!(rx.iter().count(), 3);
    c.cancel();
    assert!(
        store
            .catalog(&c, |_| {})
            .unwrap_err()
            .to_string()
            .contains("stopped")
    );
}

#[test]
#[ignore = "live read-only test against Shopify's public demo service"]
fn shopify_demo() {
    let demo = Store::published("mock.shop").unwrap();
    let ctrl = Controls::default();
    let mut pages = 0;
    let catalog = demo.catalog(&ctrl, |_| pages += 1).unwrap();
    let photos: Vec<_> = catalog.iter().filter(|r| r.url.is_some()).collect();
    assert!(!photos.is_empty());
    let client = demo.client();
    for row in photos.iter().take(2) {
        let input = demo.download(row, &client, &ctrl).unwrap();
        let (info, _) = Inspection::read(&input.path, None).unwrap();
        println!(
            "{} · {}×{} · {} · {:?}",
            row.title,
            info.dimensions[0],
            info.dimensions[1],
            info.format,
            info.compare(&Preset::default()).unwrap().status
        );
        assert_eq!(input, demo.download(row, &client, &ctrl).unwrap());
    }
    println!("{pages} product pages · {} catalog images", photos.len());
}
