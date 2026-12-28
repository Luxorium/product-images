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
            "media":{"nodes":[{"__typename":"Video"},{"__typename":"MediaImage","id":"gid://shopify/MediaImage/72","updatedAt":version,
                "image":{"url":"https://cdn.shopify.com/products/bottle.png"}}],
                "pageInfo":{"hasNextPage":false,"endCursor":null}}}],
        "pageInfo":{"hasNextPage":false,"endCursor":"one"}
    }}}))
}
fn picture() -> Reply {
    picture_with_color(40)
}
fn picture_with_color(red: u8) -> Reply {
    let image = image::RgbaImage::from_fn(32, 32, |x, y| {
        if (8..24).contains(&x) && (4..28).contains(&y) {
            image::Rgba([red, 120, 60, 255])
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
            let location = match code {
                302 => "Location: /redirect\r\n",
                503 => "Retry-After: 1800\r\n",
                _ => "",
            };
            // Status zero simulates a dropped connection partway through a body.
            let (code, length) = if code == 0 {
                (200, body.len() + 1000)
            } else {
                (code, body.len())
            };
            write!(
                stream,
                "HTTP/1.1 {code} Test\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n",
                length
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

// Exercise the desktop worker and timer against a real loopback connection.
#[cfg(feature = "desktop")]
pub(crate) fn admin_renewals() -> (Store, tempfile::TempDir, impl FnOnce()) {
    let mut store = admin();
    let (tmp, rx) = server(
        &mut store,
        vec![
            list("1"),
            picture(),
            Reply(401, vec![]),
            list("1"),
            list("2"),
            picture(),
            list("2"),
            Reply(401, vec![]),
            Reply(401, vec![]),
        ],
    );
    (store, tmp, move || {
        for token in [
            "test-only-token",
            "",
            "rejected",
            "test-only-token",
            "accepted",
            "",
            "accepted",
            "accepted",
            "rejected",
        ] {
            let req = rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if token.is_empty() {
                assert!(req.first.starts_with("GET /cdn/"));
                assert!(!req.headers.contains("shopify-access-token"));
            } else {
                assert!(req.first.starts_with("POST /admin/"));
                assert!(
                    req.headers
                        .contains(&format!("x-shopify-access-token: {token}\r\n"))
                );
            }
        }
    })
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
fn damaged_cache_is_retrieved_separately_and_shared_without_overwriting_user_bytes() {
    let mut store = admin();
    let (_tmp, rx) = server(&mut store, vec![list("v1"), picture(), picture()]);
    let ctrl = Controls::default();
    let rows = store.catalog(&ctrl, |_| {}).unwrap();
    let first = store.download(&rows[0], &store.client(), &ctrl).unwrap();
    let local_edit = picture_with_color(20).1;
    fs::write(&first.path, &local_edit).unwrap();
    let mut second = rows[0].clone();
    second.product_id = "gid://shopify/Product/8".into();
    let mut sync = SyncImages::new(&store, None);
    let fresh = sync.check(&rows[0], &ctrl).unwrap().0;
    let shared = sync.check(&second, &ctrl).unwrap().0;
    assert_ne!(first.path, fresh.path);
    assert_eq!(fresh.source_sha256, first.source_sha256);
    assert_eq!(shared.path, fresh.path);
    assert_ne!(shared.listing, fresh.listing);
    assert_eq!(fs::read(&first.path).unwrap(), local_edit);
    assert_eq!(fs::read(&fresh.path).unwrap(), picture().1);
    assert_eq!(
        store.download(&rows[0], &store.client(), &ctrl).unwrap(),
        fresh
    );
    let requests: Vec<_> = rx.iter().collect();
    assert_eq!(requests.len(), 3);
    for request in &requests[1..] {
        assert!(request.first.starts_with("GET /cdn/photo.png "));
        assert!(!request.headers.contains("test-only-token"));
    }
    fs::write(&fresh.path, b"another edit").unwrap();
    assert!(store.download(&rows[0], &store.client(), &ctrl).is_err());
    assert_eq!(fs::read(&fresh.path).unwrap(), b"another edit");
    assert_eq!(fs::read(&first.path).unwrap(), local_edit);
}

#[test]
fn edited_valid_photo_with_missing_or_corrupt_metadata_cannot_replace_shopify() {
    for corrupt in [false, true] {
        let mut store = admin();
        let (_tmp, rx) = server(&mut store, vec![list("v1"), picture(), picture()]);
        let ctrl = Controls::default();
        let rows = store.catalog(&ctrl, |_| {}).unwrap();
        let get = || store.download(&rows[0], &store.client(), &ctrl).unwrap();
        let original = get();
        let metadata = original.path.with_extension("inspection.json");
        if corrupt {
            fs::write(&metadata, b"{").unwrap();
        } else {
            fs::remove_file(&metadata).unwrap();
        }
        let local = picture_with_color(22).1;
        fs::write(&original.path, &local).unwrap();
        let fresh = get();
        assert_ne!(fresh.path, original.path);
        assert_eq!(fresh.source_sha256, original.source_sha256);
        assert_eq!(get(), fresh);
        assert_eq!(fs::read(&original.path).unwrap(), local);
        assert_eq!(rx.iter().count(), 3);
    }
}

#[test]
fn a_missing_cached_photo_can_only_be_restored_in_place_with_the_pinned_bytes() {
    let mut store = admin();
    let (_tmp, rx) = server(
        &mut store,
        vec![list("v1"), picture(), picture(), picture_with_color(99)],
    );
    let ctrl = Controls::default();
    let rows = store.catalog(&ctrl, |_| {}).unwrap();
    let get = || store.download(&rows[0], &store.client(), &ctrl).unwrap();
    let first = get();
    fs::remove_file(&first.path).unwrap();
    assert_eq!(get(), first);
    fs::remove_file(&first.path).unwrap();
    let changed = get();
    assert_ne!(first.source_sha256, changed.source_sha256);
    assert_ne!(first.path, changed.path);
    assert!(!first.path.exists());
    assert_eq!(get(), changed);
    assert_eq!(rx.iter().count(), 4);
}

#[test]
fn storefront_media_pagination_uses_product_revision_and_removes_old_images() {
    let mut store = Store::published("sample").unwrap();
    let page = json_reply(json!({"data":{"products":{
        "nodes":[{"id":"gid://shopify/Product/5","title":"Pair","handle":"pair","updatedAt":"revision-1",
            "media":{"nodes":[{"__typename":"MediaImage","id":"gid://shopify/MediaImage/1","image":{"url":"https://cdn.shopify.com/one.png"}}],
                     "pageInfo":{"hasNextPage":true,"endCursor":"media-next"}}}],
        "pageInfo":{"hasNextPage":true,"endCursor":"product-next"}}}}));
    let next = json_reply(json!({"data":{"product":{"media":{
        "nodes":[{"__typename":"ExternalVideo"},{"__typename":"MediaImage","id":"gid://shopify/MediaImage/3","image":{"url":"https://cdn.shopify.com/three.png"}}],
        "pageInfo":{"hasNextPage":false}}}}}));
    let empty =
        || json_reply(json!({"data":{"products":{"nodes":[],"pageInfo":{"hasNextPage":false}}}}));
    let (_tmp, rx) = server(&mut store, vec![page, next, empty(), empty()]);
    let c = Controls::default();
    let rows = store.catalog(&c, |_| {}).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].first_photo && !rows[1].first_photo);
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
fn admin_gallery_and_products_without_photos_are_accounted_for() {
    let mut store = admin();
    let products = json_reply(json!({"data":{"products":{
        "nodes":[
            {"id":"gid://shopify/Product/1","title":"Video","handle":"video","media":{
                "nodes":[{"__typename":"Video"}],"pageInfo":{"hasNextPage":false}}},
            {"id":"gid://shopify/Product/2","title":"Set","handle":"set","media":{
                "nodes":[{"__typename":"Video"}],"pageInfo":{"hasNextPage":true,"endCursor":"after-video"}}},
            {"id":"gid://shopify/Product/3","title":"Empty","handle":"empty","media":{
                "nodes":[],"pageInfo":{"hasNextPage":false}}}
        ],"pageInfo":{"hasNextPage":false}
    }}}));
    let gallery = json_reply(json!({"data":{"product":{"media":{
        "nodes":[{"__typename":"MediaImage","id":"gid://shopify/MediaImage/8","updatedAt":"today","image":null}],
        "pageInfo":{"hasNextPage":false}
    }}}}));
    let (_dir, rx) = server(&mut store, vec![products, gallery]);
    let result = store
        .catalog_with_coverage(&Controls::default(), |_| {})
        .unwrap();
    assert_eq!(result.coverage.products, 3);
    assert_eq!(result.coverage.unique_media, 1);
    assert_eq!(
        result
            .coverage
            .without_images
            .iter()
            .map(|p| p.handle.as_str())
            .collect::<Vec<_>>(),
        ["video", "empty"]
    );
    assert_eq!(result.photos.len(), 1);
    assert!(result.photos[0].first_photo && result.photos[0].url.is_none());
    let requests: Vec<_> = rx.iter().collect();
    assert_eq!(requests.len(), 2);
    for r in &requests {
        assert!(
            r.headers
                .contains("x-shopify-access-token: test-only-token")
        );
    }
    let b: Value = serde_json::from_slice(&requests[1].body).unwrap();
    assert_eq!(b["query"], MORE);
    assert_eq!(
        b["variables"],
        json!({"product":"gid://shopify/Product/2","after":"after-video"})
    );
}

#[test]
fn shared_versioned_photos_download_once_and_keep_every_listing() {
    let mut store = Store::published("example").unwrap();
    let (_dir, rx) = server(
        &mut store,
        vec![list("v1"), picture(), picture_with_color(80)],
    );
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
fn parallel_audit_keeps_gallery_order_and_all_selected_references() {
    let mut store = Store::published("sample").unwrap();
    let image = |n| json!({"__typename":"MediaImage","id":format!("gid://shopify/MediaImage/{n}"),"image":{"url":format!("https://cdn.shopify.com/{n}.png?v=1")}});
    let product = |id, photos| json!({"id":format!("gid://shopify/Product/{id}"),"title":"Bottle","handle":format!("bottle-{id}"),"updatedAt":format!("revision-{id}"),"media":{"nodes":photos,"pageInfo":{"hasNextPage":false}}});
    let page = json_reply(json!({"data":{"products":{"nodes":[
        product(1,vec![json!({"__typename":"Video"}),image(10),image(11)]),
        product(2,vec![image(10),image(12)]),
        product(3,vec![image(12),image(10)]),
    ],"pageInfo":{"hasNextPage":false}}}}));
    let (tmp, received) = server(
        &mut store,
        vec![
            page,
            picture(),
            picture_with_color(60),
            picture_with_color(80),
        ],
    );
    let ctrl = Controls::default();
    let catalog = store.catalog(&ctrl, |_| {}).unwrap();
    assert_eq!(
        catalog.iter().map(|x| x.uses).collect::<Vec<_>>(),
        [3, 1, 3, 2, 2, 3]
    );
    assert!(catalog[0].first_photo && catalog[0].position == 2 && !catalog[1].first_photo);
    let mut inputs = Vec::new();
    inspect_catalog(&store, &catalog, None, &ctrl, |idx, item, result| {
        let (input, inspection) = result?;
        assert_eq!(inspection.bounds, Some([8, 4, 24, 28]));
        assert_eq!(inputs.len(), idx);
        assert_eq!(input.listing, Some(item.key()));
        inputs.push(input);
        Ok(())
    })
    .unwrap();
    assert_eq!(received.iter().count(), 4);
    let inputs = crate::batch::group_shared(inputs);
    assert_eq!(inputs.len(), 3);
    assert_eq!(inputs[0].listing_count(), 3);
    assert!(inputs[0].matches("bottle-3"));
    assert!(!inputs[1].matches("bottle-3"));
    assert_eq!(inputs[0].placements[2].position, 2);
    assert!(!inputs[0].placements[2].first_photo);
    assert!(inputs[0].placements[0].first_photo);
    assert_eq!(inputs[0].placements[0].position, 2);
    let output = tmp.path().join("batch");
    Job {
        inputs,
        output: output.clone(),
        preset: Preset {
            canvas: [32, 32],
            subject: Size::Longest(24),
            ..Default::default()
        },
        options: Options::default(),
        resume: false,
    }
    .run(&ctrl, |_| {})
    .unwrap();
    let (_, mut entries) = crate::review::open(&output).unwrap();
    let reused = entries[0].reuse(&output).unwrap();
    assert_eq!(reused.placements.len(), 3);
    assert_eq!(reused.placements[1].handle, "bottle-2");
    assert_eq!(reused.shopify_sha256, entries[0].item.input.source_sha256);
    assert_eq!(reused.source_sha256, entries[0].item.cutout_sha256);
    entries[0]
        .decide(&output, crate::review::Mark::Approved, None)
        .unwrap();
    let dir = crate::review::export_approved(&output, &entries, tmp.path()).unwrap();
    let approved: Vec<Value> =
        serde_json::from_slice(&fs::read(dir.join("approved.json")).unwrap()).unwrap();
    assert_eq!(approved.len(), 1);
    assert_eq!(approved[0]["listing"], catalog[0].key());
    assert_eq!(
        approved[0]["other_listings"],
        json!([catalog[2].key(), catalog[5].key()])
    );
    assert!(!approved[0].to_string().contains("cdn.shopify"));
    assert!(!approved[0].to_string().contains("sample.myshopify.com"));
    assert_eq!(approved[0]["placements"][1]["handle"], "bottle-2");
    assert_eq!(approved[0]["placements"][2]["position"], 2);
    assert_eq!(approved[0]["shopify_sha256"], json!(reused.shopify_sha256));
    let mut visits = 0;
    let many: Vec<_> = catalog.into_iter().cycle().take(300).collect();
    assert!(
        inspect_catalog(&store, &many, None, &ctrl, |_, _, r| {
            r?;
            visits += 1;
            if visits == 11 {
                ctrl.cancel();
            }
            Ok(())
        })
        .is_err()
    );
    assert_eq!(visits, 11);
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
fn internal_errors_retry_the_same_query_and_ignore_partial_data() {
    let mut store = admin();
    let mut partial: Value = serde_json::from_slice(&list("wrong").1).unwrap();
    partial["errors"] = json!([{"extensions":{"code":"INTERNAL_SERVER_ERROR"}}]);
    let mut malformed = partial.clone();
    malformed["errors"] = json!({"message":"test-only-token"});
    let (_tmp, requests) = server(
        &mut store,
        vec![json_reply(partial), list("correct"), json_reply(malformed)],
    );
    let ctrl = Controls::default();
    assert_eq!(store.catalog(&ctrl, |_| {}).unwrap()[0].revision, "correct");
    let err = store.catalog(&ctrl, |_| {}).unwrap_err();
    assert!(!err.to_string().contains("test-only-token"));
    let sent: Vec<_> = requests.iter().collect();
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[0].body, sent[1].body);
}

#[test]
fn a_missing_upload_is_local_but_exhausted_cdn_retries_fail_the_refresh() {
    let mut store = admin();
    let (tmp, requests) = server(
        &mut store,
        vec![
            list("v1"),
            Reply(404, vec![]),
            Reply(502, vec![]),
            Reply(502, vec![]),
            Reply(502, vec![]),
            Reply(502, vec![]),
        ],
    );
    let ctrl = Controls::default();
    let photos = store.catalog(&ctrl, |_| {}).unwrap();
    let mut unavailable = 0;
    inspect_catalog(&store, &photos, None, &ctrl, |_, _, row| {
        assert!(row.unwrap_err().to_string().contains("404"));
        unavailable += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(unavailable, 1);
    assert!(!ctrl.cancelled());
    let err = inspect_catalog(&store, &photos, None, &ctrl, |_, _, _| {
        panic!("Do not replace a catalog with a network failure")
    })
    .unwrap_err();
    assert!(err.is::<TemporaryFailure>());
    assert!(ctrl.cancelled());
    assert_eq!(requests.iter().count(), 6);
    assert_eq!(tmp.path().read_dir().unwrap().count(), 0);
}

#[test]
fn one_worker_can_stop_a_stalled_sibling_without_publishing_the_wrong_error() {
    let mut store = admin();
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let tmp = tempfile::tempdir().unwrap();
    store.fixture = Some((socket.local_addr().unwrap(), tmp.path().to_owned()));
    let rows = (0..2)
        .map(|n| Listing {
            product_id: "gid://shopify/Product/2".into(),
            media_id: format!("gid://shopify/MediaImage/{n}"),
            title: "Bottle".into(),
            handle: "bottle".into(),
            position: n + 1,
            first_photo: n == 0,
            uses: 1,
            revision: "v1".into(),
            url: Some("https://cdn.shopify.com/photo.png".into()),
        })
        .collect::<Vec<_>>();
    let (tx, rx) = mpsc::channel();
    let caller = thread::spawn(move || {
        let result = inspect_catalog(&store, &rows, None, &Controls::default(), |_, _, _| {
            panic!("An unavailable connection cannot publish a photo")
        });
        tx.send(result).unwrap();
    });
    let mut peers = Vec::new();
    for _ in 0..2 {
        let (mut peer, _) = socket.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut request = BufReader::new(&mut peer).lines();
        assert!(
            request
                .next()
                .unwrap()
                .unwrap()
                .starts_with("GET /cdn/photo")
        );
        for line in request {
            if line.unwrap().is_empty() {
                break;
            }
        }
        peers.push(peer);
    }
    // One GET receives a long cooldown. The other remains open, with no headers.
    peers[1]
        .write_all(
            b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1800\r\nContent-Length: 0\r\n\r\n",
        )
        .unwrap();
    let err = rx
        .recv_timeout(Duration::from_secs(4))
        .unwrap()
        .unwrap_err();
    assert!(err.is::<TemporaryFailure>());
    assert!(err.to_string().contains("seconds"));
    assert_eq!(tmp.path().read_dir().unwrap().count(), 0);
    drop(peers);
    caller.join().unwrap();
}

#[test]
fn a_stalled_connection_can_be_stopped_before_headers_or_during_the_body() {
    for headers in [false, true] {
        let mut store = admin();
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let tmp = tempfile::tempdir().unwrap();
        store.fixture = Some((socket.local_addr().unwrap(), tmp.path().to_owned()));
        let ctrl = Controls::default();
        let stop = ctrl.clone();
        let (tx, rx) = mpsc::channel();
        let client = thread::spawn(move || {
            let reply = store.catalog(&ctrl, |_| {});
            tx.send(reply).unwrap();
        });
        let (mut peer, _) = socket.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut reader = BufReader::new(&mut peer);
        let mut size = 0;
        for line in reader.by_ref().lines() {
            let line = line.unwrap();
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                size = value.trim().parse().unwrap();
            }
            if line.is_empty() {
                break;
            }
        }
        assert!(size > 0);
        reader.read_exact(&mut vec![0; size]).unwrap();
        if headers {
            peer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{\"data\":")
                .unwrap();
        }
        stop.cancel();
        // The client must return while the socket remains open.
        let err = rx
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap_err();
        assert_eq!(err.to_string(), "Sync stopped");
        assert_eq!(tmp.path().read_dir().unwrap().count(), 0);
        drop(peer);
        client.join().unwrap();
    }
}

#[test]
fn long_cdn_backoff_stops_the_catalog_and_is_shared_with_the_next_refresh() {
    let mut store = admin();
    let (tmp, rx) = server(&mut store, vec![list("1"), Reply(503, vec![])]);
    let ctrl = Controls::default();
    let photos = store.catalog(&ctrl, |_| {}).unwrap();
    let err = inspect_catalog(&store, &photos, None, &ctrl, |_, _, _| {
        panic!("A server pause must not replace the active catalog")
    })
    .unwrap_err();
    assert!(err.is::<TemporaryFailure>());
    assert!(store.requests.remaining() > Duration::from_secs(1700));
    let replacement = store.renewed("test-renewal".into()).unwrap();
    let blocked = replacement
        .catalog(&Controls::default(), |_| {})
        .unwrap_err();
    assert!(blocked.is::<TemporaryFailure>() && blocked.to_string().contains("seconds"));
    assert_eq!(rx.iter().count(), 2);
    assert_eq!(tmp.path().read_dir().unwrap().count(), 0);
}

#[test]
fn renewal_checks_the_new_token_on_the_same_store_and_keeps_the_previous_session() {
    let mut store = admin();
    let (_tmp, rx) = server(&mut store, vec![Reply(401, vec![]), list("2"), list("3")]);
    let c = Controls::default();
    assert!(store.renewed(String::new()).is_err());
    assert!(
        Store::published("example")
            .unwrap()
            .renewed("test-renewal".into())
            .is_err()
    );
    let failed = store.renewed("test-invalid".into()).unwrap();
    assert!(failed.catalog(&c, |_| {}).is_err());
    assert_eq!(store.catalog(&c, |_| {}).unwrap()[0].revision, "2");
    let updated = store.renewed("test-renewal".into()).unwrap();
    assert_eq!(updated.domain(), store.domain());
    assert_eq!(updated.catalog(&c, |_| {}).unwrap()[0].revision, "3");
    let sent = rx.iter().collect::<Vec<_>>();
    assert_eq!(sent.len(), 3);
    for (req, token) in sent
        .iter()
        .zip(["test-invalid", "test-only-token", "test-renewal"])
    {
        assert_eq!(req.first, sent[0].first);
        assert!(
            req.headers
                .contains(&format!("x-shopify-access-token: {token}"))
        );
        assert!(!String::from_utf8_lossy(&req.body).contains("test-"));
    }
}

#[test]
fn incomplete_images_cannot_be_mistaken_for_removed_photos() {
    for broken in [
        json!({}),
        json!({"__typename":"MediaImage","image":null}),
        json!({"__typename":"MediaImage","id":"gid://shopify/MediaImage/1","updatedAt":"v1"}),
        json!({"__typename":"MediaImage","id":"gid://shopify/Product/1","image":null,"updatedAt":"v1"}),
        json!({"__typename":"MediaImage","id":"gid://shopify/MediaImage/","image":null,"updatedAt":"v1"}),
    ] {
        let mut store = admin();
        let mut page: Value = serde_json::from_slice(&list("v1").1).unwrap();
        page["data"]["products"]["nodes"][0]["media"]["nodes"][1] = broken;
        let (_tmp, rx) = server(&mut store, vec![json_reply(page)]);
        assert!(store.catalog(&Controls::default(), |_| {}).is_err());
        assert_eq!(rx.iter().count(), 1);
    }
}

#[test]
fn a_repeated_media_node_cannot_silently_change_gallery_positions() {
    let mut store = admin();
    let mut page: Value = serde_json::from_slice(&list("v1").1).unwrap();
    let gallery = &mut page["data"]["products"]["nodes"][0]["media"];
    gallery["pageInfo"] = json!({"hasNextPage":true, "endCursor":"p2"});
    let duplicates = json_reply(json!({"data":{"product":{"media":{
        "nodes":[gallery["nodes"][1].clone()],"pageInfo":{"hasNextPage":false}
    }}}}));
    let (_tmp, rx) = server(&mut store, vec![json_reply(page), duplicates]);
    let error = store.catalog(&Controls::default(), |_| {}).unwrap_err();
    assert!(error.to_string().contains("repeated a photo"));
    assert_eq!(rx.iter().count(), 2);
}

#[test]
fn retries_interrupted_catalog_and_photo_bodies_without_caching_fragments() {
    let mut store = admin();
    let (_tmp, rx) = server(
        &mut store,
        vec![
            Reply(0, b"{\"data\":".to_vec()),
            list("v1"),
            Reply(0, picture().1[..15].to_vec()),
            picture(),
        ],
    );
    let ctrl = Controls::default();
    let catalog = store.catalog(&ctrl, |_| {}).unwrap();
    let input = store.download(&catalog[0], &store.client(), &ctrl).unwrap();
    assert_eq!(fs::read(&input.path).unwrap(), picture().1);
    let sent = rx.iter().collect::<Vec<_>>();
    assert_eq!(sent.len(), 4);
    assert_eq!(sent[0].body, sent[1].body);
    for (n, req) in sent.iter().enumerate() {
        assert_eq!(req.headers.contains("test-only-token"), n < 2);
    }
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
