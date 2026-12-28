//! Read-only Shopify GraphQL. Credentials live in memory. CDN requests have no Admin headers.
use crate::{
    app_data,
    audit::Inspection,
    batch::{Controls, Input, write_new},
    hub, imaging,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    io::Write,
    path::PathBuf,
    sync::Arc,
    thread,
    time::Duration,
};
use url::Url;
use zeroize::Zeroizing;

pub const API_VERSION: &str = "2026-10";
const CATALOG: &str = include_str!("shopify/admin.graphql");
const MORE: &str = include_str!("shopify/admin-gallery.graphql");
const PUBLISHED: &str = include_str!("shopify/storefront.graphql");
const GALLERY: &str = include_str!("shopify/storefront-gallery.graphql");

#[derive(Clone)]
pub struct Store {
    domain: String,
    token: Option<Arc<Zeroizing<String>>>,
    #[cfg(test)]
    fixture: Option<(std::net::SocketAddr, PathBuf)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    pub product_id: String,
    pub media_id: String,
    pub title: String,
    pub handle: String,
    pub position: usize,
    pub revision: String,
    pub url: Option<String>,
}

impl Listing {
    pub fn key(&self) -> String {
        format!("{} / {}", self.product_id, self.media_id)
    }
    pub fn admin_url(&self, store: &Store) -> String {
        format!(
            "https://{}/admin/products/{}",
            store.domain,
            self.product_id.rsplit('/').next().unwrap_or_default()
        )
    }
    pub fn cache_path(&self, store: &Store) -> Result<PathBuf> {
        let url = self
            .url
            .as_deref()
            .context("Image is not ready on Shopify")?;
        validate_cdn(url, &store.domain)?;
        // A public product's updatedAt also changes with inventory and price.
        // Several products may point at the same versioned Shopify media file.
        // Admin media revisions and unversioned storefront URLs still need the date.
        let has_version = Url::parse(url)?.query_pairs().any(|(key, value)| {
            key == "v" && !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit())
        });
        let revision = if !store.admin() && has_version {
            ""
        } else {
            &self.revision
        };
        // Never reuse copies from the old WebP-negotiating downloader.
        let key =
            hub::hex(format!("original-v1\n{}\n{}\n{}", self.media_id, revision, url).as_bytes());
        #[cfg(test)]
        if let Some((_, root)) = &store.fixture {
            return Ok(root.join(format!("{key}.image")));
        }
        Ok(app_data()?
            .join("shopify")
            .join(&store.domain)
            .join(format!("{key}.image")))
    }
    fn input(&self, path: PathBuf) -> Input {
        Input {
            path,
            label: format!("{}-{:02}", self.handle, self.position),
            listing: Some(self.key()),
            other_listings: Vec::new(),
        }
    }
}

/// Inspect each distinct file once per sync, while retaining every product association.
pub struct SyncImages<'a> {
    store: &'a Store,
    cdn: ureq::Agent,
    background: Option<[u8; 3]>,
    seen: HashMap<PathBuf, Inspection>,
}
impl<'a> SyncImages<'a> {
    pub fn new(store: &'a Store, background: Option<[u8; 3]>) -> Self {
        Self {
            store,
            cdn: store.client(),
            background,
            seen: HashMap::new(),
        }
    }
    pub fn check(&mut self, row: &Listing, ctrl: &Controls) -> Result<(Input, Inspection)> {
        ensure!(ctrl.ready(), "Sync stopped");
        let path = row.cache_path(self.store)?;
        if let Some(info) = self.seen.get(&path) {
            return Ok((row.input(path), info.clone()));
        }
        let (input, info) = self
            .store
            .download_checked(row, &self.cdn, ctrl, self.background)?;
        self.seen.insert(path, info.clone());
        Ok((input, info))
    }
}

/// Reopening a large store can check a hash much faster than decoding each photo.
/// Only an inspection of these exact bytes can be reused; URLs and tokens stay out.
#[derive(Serialize, Deserialize)]
struct CachedInspection {
    sha256: String,
    inspection: Inspection,
}

impl CachedInspection {
    fn load(path: &std::path::Path, background: Option<[u8; 3]>) -> Result<Inspection> {
        let meta = fs::symlink_metadata(path)?;
        ensure!(
            meta.is_file() && meta.len() <= imaging::MAX_INPUT_BYTES,
            "Invalid cached image"
        );
        let info = path.with_extension("inspection.json");
        if fs::symlink_metadata(&info).is_ok_and(|m| m.is_file() && m.len() < 16384)
            && let Ok(bytes) = fs::read(&info)
            && let Ok(cached) = serde_json::from_slice::<Self>(&bytes)
        {
            ensure!(
                cached.sha256 == hub::digest(path)?,
                "Cached photo changed. Move the changed copy out of the cache and sync again."
            );
            let s = cached.inspection;
            let [w, h] = s.dimensions;
            if w > 0
                && h > 0
                && s.bounds
                    .is_none_or(|[x, y, r, b]| x < r && r <= w && y < b && b <= h)
                && (s.transparency || s.solid == background)
            {
                return Ok(s);
            }
        }
        Ok(Inspection::read(path, background)?.0)
    }
}

#[derive(Deserialize)]
struct Products {
    nodes: Vec<Product>,
    #[serde(rename = "pageInfo")]
    page: Page,
}
#[derive(Deserialize)]
struct Product {
    id: String,
    title: String,
    handle: String,
    media: Media,
    #[serde(rename = "updatedAt")]
    updated: Option<String>,
}
#[derive(Deserialize)]
struct Media {
    nodes: Vec<Node>,
    #[serde(rename = "pageInfo")]
    page: Page,
}
#[derive(Deserialize)]
struct Node {
    id: Option<String>,
    #[serde(rename = "updatedAt")]
    updated: Option<String>,
    image: Option<Cdn>,
}
#[derive(Deserialize)]
struct Cdn {
    url: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    has_next_page: bool,
    end_cursor: Option<String>,
}
impl Page {
    fn next(self, seen: &mut BTreeSet<String>) -> Result<Option<String>> {
        if !self.has_next_page {
            return Ok(None);
        }
        let cursor = self
            .end_cursor
            .filter(|s| !s.is_empty())
            .context("Missing Shopify pagination cursor")?;
        ensure!(
            seen.insert(cursor.clone()),
            "Shopify repeated a cursor; sync stopped"
        );
        Ok(Some(cursor))
    }
}

fn domain(text: &str) -> Result<String> {
    let clean = text.trim().trim_end_matches('/').to_ascii_lowercase();
    let clean = clean.strip_prefix("https://").unwrap_or(&clean);
    let name = clean.strip_suffix(".myshopify.com").unwrap_or(clean);
    ensure!(
        (1..=63).contains(&name.len())
            && name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            && !name.starts_with('-')
            && !name.ends_with('-'),
        "Enter the store name or its exact myshopify.com domain"
    );
    Ok(format!("{name}.myshopify.com"))
}

fn validate_cdn(raw: &str, shop: &str) -> Result<()> {
    let url = Url::parse(raw).context("Invalid image URL")?;
    let host = url.host_str().unwrap_or_default();
    ensure!(
        url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && (host == "cdn.shopify.com"
                || host == "cdn.shopifycdn.net"
                || host.ends_with(".shopifycdn.com")
                || (host == shop && url.path().starts_with("/cdn/"))),
        "Image is outside Shopify's HTTPS CDN"
    );
    Ok(())
}

fn retry(ctrl: &Controls, attempt: u32) -> Result<()> {
    for _ in 0..(10 << attempt) {
        ensure!(!ctrl.cancelled(), "Sync stopped");
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

impl Store {
    pub fn domain(&self) -> &str {
        &self.domain
    }
    pub fn admin(&self) -> bool {
        self.token.is_some()
    }
    /// Storefront API: only images available on the published storefront.
    pub fn published(shop: &str) -> Result<Self> {
        let host = if shop.trim() == "mock.shop" {
            "mock.shop".to_owned()
        } else {
            domain(shop)?
        };
        Ok(Self {
            domain: host,
            token: None,
            #[cfg(test)]
            fixture: None,
        })
    }
    pub fn new(shop: &str, token: String) -> Result<Self> {
        let token = Zeroizing::new(token);
        ensure!(
            !token.trim().is_empty()
                && token.len() < 4096
                && token.trim().bytes().all(|b| b.is_ascii_graphic()),
            "Enter an Admin API access token with read_products"
        );
        Ok(Self {
            domain: domain(shop)?,
            token: Some(Arc::new(token)),
            #[cfg(test)]
            fixture: None,
        })
    }
    pub fn client(&self) -> ureq::Agent {
        let builder = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(75)))
            .timeout_connect(Some(Duration::from_secs(15)))
            .http_status_as_error(false);
        #[cfg(test)]
        let builder = if self.fixture.is_some() {
            builder.proxy(None).https_only(false)
        } else {
            builder
        };
        builder.build().into()
    }
    fn endpoint(&self) -> String {
        let prefix = if self.admin() { "/admin" } else { "" };
        let path = format!("{prefix}/api/{API_VERSION}/graphql.json");
        #[cfg(test)]
        if let Some((addr, _)) = &self.fixture {
            assert!(addr.ip().is_loopback());
            return format!("http://{addr}{path}");
        }
        format!("https://{}{path}", self.domain)
    }
    fn query(
        &self,
        client: &ureq::Agent,
        ctrl: &Controls,
        query: &str,
        variables: Value,
    ) -> Result<Value> {
        let endpoint = self.endpoint();
        let query = match (self.admin(), query) {
            (false, CATALOG) => PUBLISHED,
            (false, MORE) => GALLERY,
            (true, CATALOG | MORE) => query,
            _ => bail!("Unexpected Shopify query"),
        };
        let bytes = serde_json::to_vec(&json!({"query":query,"variables":variables}))?;
        for attempt in 0..5 {
            ensure!(!ctrl.cancelled(), "Sync stopped");
            let mut request = client
                .post(&endpoint)
                .header("Content-Type", "application/json");
            if let Some(token) = &self.token {
                let mut secret = ureq::http::HeaderValue::from_str(token.trim())
                    .context("Invalid Admin token")?;
                secret.set_sensitive(true);
                request = request.header("X-Shopify-Access-Token", secret);
            }
            let mut response = request.send(bytes.as_slice()).map_err(|_| {
                anyhow::anyhow!("Could not reach Shopify. Check your connection and store name.")
            })?;
            match response.status().as_u16() {
                200 => {}
                401 | 403 if !self.admin() => bail!(
                    "Shopify refused public catalog access. Check the store domain or use an Admin token."
                ),
                401 | 403 => {
                    bail!("Shopify refused access. Reconnect with a valid read_products token.")
                }
                429 | 500..=599 => {
                    retry(ctrl, attempt)?;
                    continue;
                }
                s => bail!("Shopify HTTP {s}. Check your myshopify.com domain and API access."),
            }
            let mut reply: Value = serde_json::from_slice(
                &response
                    .body_mut()
                    .with_config()
                    .limit(8 * 1024 * 1024)
                    .read_to_vec()?,
            )?;
            if let Some(errors) = reply["errors"].as_array().filter(|e| !e.is_empty()) {
                if errors
                    .iter()
                    .all(|e| e["extensions"]["code"] == "THROTTLED")
                {
                    retry(ctrl, attempt)?;
                    continue;
                }
                if !self.admin() {
                    bail!(
                        "Shopify could not return all published products. Check the storefront or connect with an Admin token."
                    );
                }
                bail!(
                    "Shopify returned an incomplete catalog. Check read_products access and API version {API_VERSION}."
                );
            }
            ensure!(
                reply["data"].is_object(),
                "Shopify did not return catalog data"
            );
            return Ok(reply["data"].take());
        }
        bail!("Shopify is busy or rate-limited; retry the sync later")
    }
    pub fn catalog(&self, ctrl: &Controls, progress: impl FnMut(usize)) -> Result<Vec<Listing>> {
        let client = self.client();
        pages(
            ctrl,
            |query, vars| self.query(&client, ctrl, query, vars),
            progress,
        )
    }
    pub fn download(&self, row: &Listing, cdn: &ureq::Agent, ctrl: &Controls) -> Result<Input> {
        self.download_checked(row, cdn, ctrl, None).map(|v| v.0)
    }
    pub fn download_checked(
        &self,
        row: &Listing,
        cdn: &ureq::Agent,
        ctrl: &Controls,
        background: Option<[u8; 3]>,
    ) -> Result<(Input, Inspection)> {
        ensure!(ctrl.ready(), "Sync stopped");
        let file = row.cache_path(self)?;
        let url = row
            .url
            .as_deref()
            .context("Image is still processing on Shopify")?;
        #[cfg(test)]
        let test_url = self.fixture.as_ref().map(|(addr, _)| {
            assert!(addr.ip().is_loopback());
            format!("http://{addr}/cdn/photo.png")
        });
        #[cfg(test)]
        let url = test_url.as_deref().unwrap_or(url);
        let mut inspection = None;
        if !file.is_file() {
            fs::create_dir_all(file.parent().context("Invalid image cache folder")?)?;
            for attempt in 0..4 {
                ensure!(!ctrl.cancelled(), "Sync stopped");
                // Advertising WebP or AVIF invites Shopify to transcode a compliant
                // PNG. Request the original representation and inspect its bytes.
                let mut response = cdn
                    .get(url)
                    .header("Accept", "*/*")
                    .call()
                    .map_err(|_| anyhow::anyhow!("Cannot download Shopify image"))?;
                match response.status().as_u16() {
                    200 => {}
                    429 | 500..=599 => {
                        retry(ctrl, attempt)?;
                        continue;
                    }
                    n => bail!("Shopify image HTTP {n}"),
                }
                let bytes = response
                    .body_mut()
                    .with_config()
                    .limit(imaging::MAX_INPUT_BYTES)
                    .read_to_vec()?;
                let im = imaging::decode(&bytes)
                    .context("Shopify returned an unreadable or unsupported image")?
                    .into_rgba8();
                ensure!(ctrl.ready(), "Sync stopped");
                let measured = Inspection::measure(&im, image::guess_format(&bytes)?, background);
                write_new(&file, |w| Ok(w.write_all(&bytes)?))?;
                let cache = CachedInspection {
                    sha256: hub::hex(&bytes),
                    inspection: measured,
                };
                // Inspection metadata is optional. A missing sidecar costs a decode.
                let _ = write_new(&file.with_extension("inspection.json"), |w| {
                    Ok(serde_json::to_writer(w, &cache)?)
                });
                inspection = Some(cache.inspection);
                break;
            }
            ensure!(
                file.is_file(),
                "Shopify image download failed after several attempts"
            );
        }
        let info = match inspection {
            Some(info) => info,
            None => CachedInspection::load(&file, background)?,
        };
        Ok((row.input(file), info))
    }
}

fn pages(
    ctrl: &Controls,
    mut query: impl FnMut(&str, Value) -> Result<Value>,
    mut progress: impl FnMut(usize),
) -> Result<Vec<Listing>> {
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut after = None::<String>;
    loop {
        ensure!(ctrl.ready(), "Sync stopped");
        let mut reply = query(CATALOG, json!({"after":after}))?;
        let products: Products =
            serde_json::from_value(reply["products"].take()).context("Malformed product page")?;
        for product in products.nodes {
            let mut media = product.media;
            let mut cursors = BTreeSet::new();
            let mut position = 0;
            loop {
                for node in media.nodes {
                    position += 1;
                    let Some(id) = node.id else { continue }; // videos and 3D models
                    if !id.starts_with("gid://shopify/MediaImage/") {
                        continue;
                    }
                    let listing = Listing {
                        product_id: product.id.clone(),
                        media_id: id,
                        title: product.title.clone(),
                        handle: product.handle.clone(),
                        position,
                        revision: node
                            .updated
                            .or_else(|| product.updated.clone())
                            .context("Image is missing revision data")?,
                        url: node.image.map(|i| i.url),
                    };
                    if ids.insert(listing.key()) {
                        result.push(listing);
                    }
                }
                let Some(cursor) = media.page.next(&mut cursors)? else {
                    break;
                };
                ensure!(ctrl.ready(), "Sync stopped");
                let mut next = query(MORE, json!({"product":product.id,"after":cursor}))?;
                media = serde_json::from_value(next["product"]["media"].take())
                    .context("Incomplete product gallery")?;
            }
        }
        progress(result.len());
        after = products.page.next(&mut seen)?;
        if after.is_none() {
            return Ok(result);
        }
    }
}

#[cfg(test)]
mod wire_tests;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tokens_stay_on_the_shop() {
        assert_eq!(
            domain("https://Test-Shop.myshopify.com/").unwrap(),
            "test-shop.myshopify.com"
        );
        for s in [
            "test.myshopify.com.example.org",
            "a/b",
            "@",
            "-test",
            "foo?bar",
            "user@example.org",
            "localhost:8080",
            "xn..org",
            "",
        ] {
            assert!(domain(s).is_err());
        }
        for url in [
            "http://cdn.shopify.com/x",
            "https://cdn.shopify.com.example.org/b",
            "https://cdn.shopify.com@bad.com/",
            "https://shop.myshopify.com/admin",
        ] {
            assert!(validate_cdn(url, "shop.myshopify.com").is_err());
        }
        assert!(
            validate_cdn(
                "https://cdn.shopify.com/s/files/a.png?v=2",
                "shop.myshopify.com"
            )
            .is_ok()
        );
        assert!(!CATALOG.contains("mutation") && !MORE.contains("mutation"));
    }
    #[test]
    fn paginates_products_and_galleries_without_losing_positions() {
        let end = json!({"hasNextPage":false,"endCursor":null});
        let photo = |n: usize| json!({"id":format!("gid://shopify/MediaImage/{n}"),"updatedAt":"2026-11-02","image":{"url":"https://cdn.shopify.com/a.png"}});
        let mut count = 0;
        let items=pages(&Controls::default(),|query,v|{
            count+=1;
            Ok(match count{
                1=>{
                    assert_eq!(query,CATALOG);assert!(v["after"].is_null());
                    json!({"products":{"nodes":[{"id":"A","title":"Bottle","handle":"bottle","media":{"nodes":[photo(1),{}],"pageInfo":{"hasNextPage":true,"endCursor":"gallery"}}}],"pageInfo":{"hasNextPage":true,"endCursor":"next"}}})
                },
                2=>{
                    assert_eq!(query,MORE);assert_eq!(v["after"],"gallery");
                    json!({"product":{"media":{"nodes":[photo(2)],"pageInfo":end}}})
                },
                _=>{
                    assert_eq!(v["after"],"next");
                    json!({"products":{"nodes":[{"id":"B","title":"Box","handle":"box","media":{"nodes":[photo(1),{"id":"gid://shopify/MediaImage/5","updatedAt":"2026-11-01","image":null}],"pageInfo":end}}],"pageInfo":end}})
                }
            })
        },|_|{}).unwrap();
        assert_eq!(count, 3);
        assert_eq!(items.len(), 4);
        assert_eq!(items[1].position, 3);
        assert!(items[3].url.is_none());
        assert_ne!(items[0].key(), items[2].key());
    }
    #[test]
    fn rejects_stuck_pagination() {
        let err = pages(
            &Controls::default(),
            |_, _| {
                Ok(json!({"products":{"nodes":[],"pageInfo":{"hasNextPage":true,"endCursor":"x"}}}))
            },
            |_| {},
        )
        .unwrap_err();
        assert!(err.to_string().contains("repeated"));
    }
}
