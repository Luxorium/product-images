//! Read-only Shopify GraphQL. Credentials live in memory. CDN requests have no Admin headers.
mod limits;
mod transport;
use crate::{
    app_data,
    audit::Inspection,
    batch::{Controls, Input, Placement, regular_file, write_new},
    hub, imaging,
};
use anyhow::{Context, Result, bail, ensure};
pub use limits::TemporaryFailure;
use limits::{Budget, retry};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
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
    requests: transport::Requests,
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
    /// First image, even when a video precedes it in the product gallery.
    pub first_photo: bool,
    /// Number of different products that reference this media ID.
    pub uses: usize,
    pub revision: String,
    pub url: Option<String>,
}

#[derive(Debug)]
pub struct Catalog {
    pub photos: Vec<Listing>,
    pub coverage: Coverage,
}

#[derive(Clone, Default, Debug, Serialize)]
pub struct Coverage {
    pub products: usize,
    pub unique_media: usize,
    pub without_images: Vec<MissingPhotos>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MissingPhotos {
    pub product_id: String,
    pub title: String,
    pub handle: String,
}

pub fn admin_url(shop: &str, product_id: &str) -> Option<String> {
    let host = domain(shop).ok()?;
    let id = product_id.strip_prefix("gid://shopify/Product/")?;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        .then(|| format!("https://{host}/admin/products/{id}"))
}

impl Listing {
    pub fn key(&self) -> String {
        format!("{} / {}", self.product_id, self.media_id)
    }
    pub fn admin_url(&self, store: &Store) -> Option<String> {
        admin_url(store.domain(), &self.product_id)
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
        Ok(store.cache_dir()?.join(format!("{key}.image")))
    }
    fn input(&self, store: &Store, path: PathBuf, sha256: String) -> Input {
        Input {
            path,
            shopify_sha256: Some(sha256.clone()),
            source_sha256: Some(sha256),
            label: format!("{}-{:02}", self.handle, self.position),
            listing: Some(self.key()),
            other_listings: Vec::new(),
            placements: vec![Placement {
                store: store.domain.clone(),
                product_id: self.product_id.clone(),
                media_id: self.media_id.clone(),
                title: self.title.clone(),
                handle: self.handle.clone(),
                position: self.position,
                first_photo: self.first_photo,
            }],
        }
    }
}

/// Inspect each distinct file once per sync, while retaining every product association.
pub struct SyncImages<'a> {
    store: &'a Store,
    cdn: ureq::Agent,
    background: Option<[u8; 3]>,
    seen: HashMap<PathBuf, Result<(PathBuf, CachedInspection), String>>,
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
        // Missing or broken uploads are per-photo errors. Exhausting network
        // retries is a failed refresh, even in a catalog with just one image.
        let (file, cached) = match self.seen.entry(path.clone()) {
            std::collections::hash_map::Entry::Occupied(v) => v.into_mut(),
            std::collections::hash_map::Entry::Vacant(v) => {
                let result = self
                    .store
                    .cached_photo(row, &path, &self.cdn, ctrl, self.background);
                v.insert(match result {
                    Err(e) if e.is::<TemporaryFailure>() => return Err(e),
                    other => other.map_err(|e| format!("{e:#}")),
                })
            }
        }
        .clone()
        .map_err(anyhow::Error::msg)?;
        Ok((
            row.input(self.store, file, cached.sha256),
            cached.inspection,
        ))
    }
}

/// Two independent CDN connections. All occurrences of one file stay on the
/// same worker. Short bounded queues preserve gallery order and backpressure.
pub fn inspect_catalog(
    store: &Store,
    rows: &[Listing],
    background: Option<[u8; 3]>,
    ctrl: &Controls,
    mut emit: impl FnMut(usize, &Listing, Result<(Input, Inspection)>) -> Result<()>,
) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let mut lanes = HashMap::new();
    let mut assigned = [Vec::new(), Vec::new()];
    let mut order = Vec::with_capacity(rows.len());
    for row in rows {
        let next = lanes.len() % 2;
        let lane = *lanes.entry(&row.media_id).or_insert(next);
        assigned[lane].push(row);
        order.push(lane);
    }
    // The next ordered row can belong to a different worker with a stalled
    // connection. Stop both workers as soon as either exhausts its retries.
    let failure = Mutex::new(None);
    thread::scope(|scope| {
        let queues = assigned.map(|items| {
            let (tx, rx) = std::sync::mpsc::sync_channel(4);
            let failure = &failure;
            scope.spawn(move || {
                let mut images = SyncImages::new(store, background);
                for listing in items {
                    if !ctrl.ready() {
                        break;
                    }
                    let photo = match images.check(listing, ctrl) {
                        Err(e) if e.is::<TemporaryFailure>() => {
                            failure.lock().unwrap().get_or_insert(e);
                            ctrl.cancel();
                            break;
                        }
                        result => result,
                    };
                    if tx.send(photo).is_err() {
                        break;
                    }
                }
            });
            rx
        });
        for (index, lane) in order.into_iter().enumerate() {
            let result = queues[lane].recv();
            if !ctrl.ready() {
                return Err(failure
                    .lock()
                    .unwrap()
                    .take()
                    .unwrap_or_else(|| anyhow::anyhow!("Sync stopped")));
            }
            let photo = result.context("Photo reader stopped unexpectedly")?;
            if let Err(e) = emit(index, &rows[index], photo) {
                ctrl.cancel();
                return Err(failure.lock().unwrap().take().unwrap_or(e));
            }
        }
        Ok(())
    })
}

/// Reopening a large store can check a hash much faster than decoding each photo.
/// Only an inspection of these exact bytes can be reused; URLs and tokens stay out.
#[derive(Clone, Serialize, Deserialize)]
struct CachedInspection {
    sha256: String,
    inspection: Inspection,
}

impl CachedInspection {
    fn metadata(path: &std::path::Path) -> Option<Self> {
        let info = path.with_extension("inspection.json");
        let meta = fs::symlink_metadata(&info).ok()?;
        if !meta.is_file() || meta.len() >= 16384 {
            return None;
        }
        serde_json::from_slice(&fs::read(info).ok()?).ok()
    }
    fn load(path: &std::path::Path, background: Option<[u8; 3]>) -> Result<Self> {
        let meta = fs::symlink_metadata(path)?;
        ensure!(
            meta.is_file() && meta.len() <= imaging::MAX_INPUT_BYTES,
            "Invalid cached image"
        );
        // Decoding an arbitrary image cannot establish that it came from
        // this listing. A lost checksum requires a fresh read from Shopify.
        let cached = Self::metadata(path).context("Missing cached photo checksum")?;
        let sha256 = hub::digest(path)?;
        ensure!(
            cached.sha256 == sha256,
            "Cached photo changed. Move the changed copy out of the cache and sync again."
        );
        let s = &cached.inspection;
        let [w, h] = s.dimensions;
        if w > 0
            && h > 0
            && s.bounds
                .is_none_or(|[x, y, r, b]| x < r && r <= w && y < b && b <= h)
            && (s.transparency || s.solid == background)
        {
            return Ok(cached);
        }
        let (inspection, measured) = Inspection::read_pinned(path, background)?;
        ensure!(measured == sha256, "Cached photo changed during inspection");
        Ok(Self { sha256, inspection })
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
// Missing fields must not look like a video. That would silently count a
// previously synced photo as removed. Shopify explicitly returns image: null
// for a photo still processing, which we keep as an unavailable placement.
#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum Node {
    MediaImage {
        id: String,
        #[serde(rename = "updatedAt")]
        updated: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        image: Option<Cdn>,
    },
    Video,
    ExternalVideo,
    Model3d,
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
    // A merchant can paste the address of a screen they already have open.
    // Extract only the store ID. Never request the supplied URL or forward
    // its path, query, or fragment to either Shopify API.
    let name = if let Some(rest) = clean.strip_prefix("admin.shopify.com/store/") {
        rest.split(['/', '?', '#']).next().unwrap_or_default()
    } else {
        clean.strip_suffix(".myshopify.com").unwrap_or(clean)
    };
    ensure!(
        (1..=63).contains(&name.len())
            && name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            && !name.starts_with('-')
            && !name.ends_with('-'),
        "Use the myshopify.com domain from Settings → Domains, or paste an admin.shopify.com/store/… link"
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

impl Store {
    pub(crate) fn cache_dir(&self) -> Result<PathBuf> {
        #[cfg(test)]
        if let Some((_, root)) = &self.fixture {
            return Ok(root.clone());
        }
        Ok(app_data()?.join("shopify").join(&self.domain))
    }
    pub fn domain(&self) -> &str {
        &self.domain
    }
    pub fn admin(&self) -> bool {
        self.token.is_some()
    }
    /// Keep the same origin, cooldown and catalog while checking a replacement
    /// credential. Only a successful sync adopts the new session in the UI.
    pub fn renewed(&self, token: String) -> Result<Self> {
        let mut next = Self::new(&self.domain, token)?;
        ensure!(self.admin(), "Only Admin connections can renew a token");
        next.requests = self.requests.clone();
        #[cfg(test)]
        {
            next.fixture = self.fixture.clone();
        }
        Ok(next)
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
            requests: Default::default(),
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
            requests: Default::default(),
            #[cfg(test)]
            fixture: None,
        })
    }
    pub fn client(&self) -> ureq::Agent {
        let builder = ureq::Agent::config_builder()
            .https_only(true)
            .user_agent(concat!("Luxor-Product-Images/", env!("CARGO_PKG_VERSION")))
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
        budget: &mut Budget,
    ) -> Result<Value> {
        let endpoint = self.endpoint();
        let gallery = query == MORE;
        let query = match (self.admin(), query) {
            (false, CATALOG) => PUBLISHED,
            (false, MORE) => GALLERY,
            (true, CATALOG | MORE) => query,
            _ => bail!("Unexpected Shopify query"),
        };
        let bytes = serde_json::to_vec(&json!({"query":query,"variables":variables}))?;
        for attempt in 0..5 {
            budget.ready(gallery, ctrl)?;
            let mut request = client
                .post(&endpoint)
                .header("Content-Type", "application/json");
            if let Some(token) = &self.token {
                let mut secret = ureq::http::HeaderValue::from_str(token.trim())
                    .context("Invalid Admin token")?;
                secret.set_sensitive(true);
                request = request.header("X-Shopify-Access-Token", secret);
            }
            let payload = bytes.clone();
            let Some((status, body)) = self.requests.request(
                move || request.send(payload.as_slice()),
                8 * 1024 * 1024,
                ctrl,
                attempt,
                "Could not read the Shopify catalog. Check your connection and store name.",
            )?
            else {
                continue;
            };
            match status {
                200 => {}
                401 | 403 if !self.admin() => bail!(
                    "Shopify refused public catalog access. Check the store domain or use an Admin token."
                ),
                401 | 403 => {
                    bail!(
                        "Shopify refused access. Use a valid read_products token. For an existing connection, renew Admin access in Manage store."
                    )
                }
                s => bail!("Shopify HTTP {s}. Check your myshopify.com domain and API access."),
            }
            let mut reply: Value =
                serde_json::from_slice(&body).context("Invalid Shopify catalog response")?;
            budget.observe(gallery, &reply);
            ensure!(
                reply["errors"].is_null() || reply["errors"].is_array(),
                "Invalid Shopify error response. Sync again to check the complete catalog."
            );
            if let Some(errors) = reply["errors"].as_array().filter(|e| !e.is_empty()) {
                if errors.iter().all(|e| {
                    matches!(
                        e["extensions"]["code"].as_str(),
                        Some("THROTTLED" | "INTERNAL_SERVER_ERROR")
                    )
                }) {
                    if attempt == 4 {
                        break;
                    }
                    retry(ctrl, attempt, Duration::ZERO)?;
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
        Err(TemporaryFailure("Shopify is busy or rate-limited; retry the sync later").into())
    }
    pub fn catalog(&self, ctrl: &Controls, progress: impl FnMut(usize)) -> Result<Vec<Listing>> {
        Ok(self.catalog_with_coverage(ctrl, progress)?.photos)
    }
    pub fn catalog_with_coverage(
        &self,
        ctrl: &Controls,
        progress: impl FnMut(usize),
    ) -> Result<Catalog> {
        let client = self.client();
        let mut budget = Budget::default();
        pages(
            ctrl,
            |query, vars| self.query(&client, ctrl, query, vars, &mut budget),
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
        let (file, cached) = self.cached_photo(row, &file, cdn, ctrl, background)?;
        Ok((row.input(self, file, cached.sha256), cached.inspection))
    }
    fn cached_photo(
        &self,
        row: &Listing,
        primary: &std::path::Path,
        cdn: &ureq::Agent,
        ctrl: &Controls,
        background: Option<[u8; 3]>,
    ) -> Result<(PathBuf, CachedInspection)> {
        // A changed local file may contain someone's work and may also be
        // pinned by an older batch. Never overwrite, move or silently use it.
        // A successful fresh read can be cached separately for future syncs.
        let recovered = primary.with_extension("recovered.image");
        let mut file = primary;
        if regular_file(primary)? {
            if let Ok(cached) = CachedInspection::load(primary, background) {
                return Ok((primary.to_owned(), cached));
            }
            file = &recovered;
        }
        if regular_file(&recovered)? {
            let cached = CachedInspection::load(&recovered, background)
                .context("Both cached photos need attention. Move the changed copies out of the cache and sync again.")?;
            return Ok((recovered, cached));
        }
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
        crate::create_private_dir(file.parent().context("Invalid image cache folder")?, true)?;
        for attempt in 0..4 {
            ensure!(ctrl.ready(), "Sync stopped");
            // Advertising WebP or AVIF invites Shopify to transcode a compliant
            // PNG. Request the original representation and inspect its bytes.
            let request = cdn.get(url).header("Accept", "*/*");
            let Some((status, bytes)) = self.requests.request(
                move || request.call(),
                imaging::MAX_INPUT_BYTES,
                ctrl,
                attempt,
                "Cannot read the Shopify image. Check your connection and sync again.",
            )?
            else {
                continue;
            };
            ensure!(status == 200, "Shopify image HTTP {status}");
            let im = imaging::decode(&bytes)
                .context("Shopify returned an unreadable or unsupported image")?
                .into_rgba8();
            ensure!(ctrl.ready(), "Sync stopped");
            let measured = Inspection::measure(&im, image::guess_format(&bytes)?, background);
            let cache = CachedInspection {
                sha256: hub::hex(&bytes),
                inspection: measured,
            };
            // If the image disappeared but its metadata survived, restore
            // the old path only when it still identifies these exact bytes.
            if CachedInspection::metadata(file).is_some_and(|m| m.sha256 != cache.sha256) {
                ensure!(
                    file == primary,
                    "Cached copies differ from Shopify. Move the old copies out of the cache and sync again."
                );
                file = &recovered;
                ensure!(
                    CachedInspection::metadata(file).is_none_or(|m| m.sha256 == cache.sha256),
                    "The saved recovery copy differs from Shopify. Check the cache before syncing again."
                );
            }
            ensure!(ctrl.ready(), "Sync stopped");
            if let Err(error) = write_new(file, |w| Ok(w.write_all(&bytes)?)) {
                // Another Luxor window may have finished the same download.
                if !fs::symlink_metadata(file)
                    .is_ok_and(|m| m.is_file() && m.len() == bytes.len() as u64)
                    || hub::digest(file)? != cache.sha256
                {
                    return Err(error);
                }
            }
            // This read is already verified. Future syncs require the checksum
            // before they can reuse a photo without downloading it again.
            let _ = write_new(&file.with_extension("inspection.json"), |w| {
                Ok(serde_json::to_writer(w, &cache)?)
            });
            return Ok((file.to_owned(), cache));
        }
        bail!("Shopify image download failed after several attempts")
    }
}

fn pages(
    ctrl: &Controls,
    mut query: impl FnMut(&str, Value) -> Result<Value>,
    mut progress: impl FnMut(usize),
) -> Result<Catalog> {
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut products_seen = BTreeSet::new();
    let mut without_images = Vec::new();
    let mut after = None::<String>;
    loop {
        ensure!(ctrl.ready(), "Sync stopped");
        let mut reply = query(CATALOG, json!({"after":after}))?;
        let products: Products =
            serde_json::from_value(reply["products"].take()).context("Malformed product page")?;
        ensure!(
            !products.nodes.is_empty() || !products.page.has_next_page,
            "Shopify returned an empty intermediate product page. Sync again."
        );
        for product in products.nodes {
            ensure!(
                !product.id.trim().is_empty(),
                "Shopify returned a product without an ID. Sync again."
            );
            ensure!(
                products_seen.insert(product.id.clone()),
                "Shopify repeated a product during pagination. Sync again for a consistent catalog."
            );
            ensure!(
                products_seen.len() < 25_000,
                "The catalog reached Shopify’s 25,000 product pagination limit. A complete comparison is unavailable."
            );
            let mut media = product.media;
            let mut cursors = BTreeSet::new();
            let mut position = 0;
            let mut first_photo = true;
            loop {
                ensure!(
                    !media.nodes.is_empty() || !media.page.has_next_page,
                    "Shopify returned an empty intermediate gallery page. Sync again."
                );
                for node in media.nodes {
                    position += 1;
                    ensure!(
                        position < 25_000,
                        "Incomplete Shopify product gallery at the pagination limit."
                    );
                    let Node::MediaImage { id, updated, image } = node else {
                        continue;
                    };
                    ensure!(
                        id.strip_prefix("gid://shopify/MediaImage/")
                            .is_some_and(|s| !s.trim().is_empty()),
                        "Shopify returned an invalid photo ID. Sync again."
                    );
                    let listing = Listing {
                        product_id: product.id.clone(),
                        media_id: id,
                        title: product.title.clone(),
                        handle: product.handle.clone(),
                        position,
                        first_photo,
                        uses: 1,
                        revision: updated
                            .or_else(|| product.updated.clone())
                            .filter(|s| !s.trim().is_empty())
                            .context("Image is missing revision data")?,
                        url: image.map(|i| i.url),
                    };
                    ensure!(
                        ids.insert(listing.key()),
                        "Shopify repeated a photo while reading a product gallery. Sync again to check its position."
                    );
                    result.push(listing);
                    first_photo = false;
                }
                let Some(cursor) = media.page.next(&mut cursors)? else {
                    break;
                };
                ensure!(ctrl.ready(), "Sync stopped");
                let mut next = query(MORE, json!({"product":product.id,"after":cursor}))?;
                media = serde_json::from_value(next["product"]["media"].take())
                    .context("Incomplete product gallery")?;
            }
            if first_photo {
                without_images.push(MissingPhotos {
                    product_id: product.id,
                    title: product.title,
                    handle: product.handle,
                });
            }
        }
        progress(result.len());
        after = products.page.next(&mut seen)?;
        if after.is_none() {
            let mut uses = HashMap::new();
            for row in &result {
                *uses.entry(row.media_id.clone()).or_insert(0) += 1;
            }
            for row in &mut result {
                row.uses = uses[&row.media_id];
            }
            return Ok(Catalog {
                photos: result,
                coverage: Coverage {
                    products: products_seen.len(),
                    unique_media: uses.len(),
                    without_images,
                },
            });
        }
    }
}

#[cfg(test)]
pub(crate) mod wire_tests;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tokens_stay_on_the_shop() {
        assert_eq!(
            domain("https://Test-Shop.myshopify.com/").unwrap(),
            "test-shop.myshopify.com"
        );
        for text in [
            "https://admin.shopify.com/store/Test-Shop",
            "admin.shopify.com/store/test-shop/products/32?tab=test",
            "https://admin.shopify.com/store/test-shop?tab=settings",
        ] {
            let store = Store::new(text, "test-only-token".into()).unwrap();
            assert_eq!(store.domain(), "test-shop.myshopify.com");
            assert_eq!(
                store.endpoint(),
                "https://test-shop.myshopify.com/admin/api/2026-10/graphql.json"
            );
        }
        for s in [
            "test.myshopify.com.example.org",
            "admin.shopify.com/store/",
            "http://admin.shopify.com/store/example",
            "admin.shopify.com/store//bad",
            "admin.shopify.com/store/../bad",
            "admin.shopify.com/store/bad%2Fevil",
            "admin.shopify.com/store/example@host.com",
            "admin.shopify.com.evil.org/store/test-shop",
            "admin.shopify.com:443/store/example",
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
        assert!(admin_url("mock.shop", "gid://shopify/Product/1").is_none());
        assert!(admin_url("test", "gid://shopify/Product/../settings").is_none());
        assert_eq!(
            admin_url("test", "gid://shopify/Product/42").unwrap(),
            "https://test.myshopify.com/admin/products/42"
        );
        for q in [CATALOG, MORE, PUBLISHED, GALLERY] {
            assert!(q.starts_with("query ") && !q.contains("mutation"));
        }
    }
    #[test]
    fn paginates_products_and_galleries_without_losing_positions() {
        let end = json!({"hasNextPage":false,"endCursor":null});
        let photo = |n: usize| json!({"__typename":"MediaImage","id":format!("gid://shopify/MediaImage/{n}"),"updatedAt":"2026-11-02","image":{"url":"https://cdn.shopify.com/a.png"}});
        let mut count = 0;
        let items=pages(&Controls::default(),|query,v|{
            count+=1;
            Ok(match count{
                1=>{
                    assert_eq!(query,CATALOG);assert!(v["after"].is_null());
                    json!({"products":{"nodes":[{"id":"A","title":"Bottle","handle":"bottle","media":{"nodes":[photo(1),{"__typename":"Model3d"}],"pageInfo":{"hasNextPage":true,"endCursor":"gallery"}}}],"pageInfo":{"hasNextPage":true,"endCursor":"next"}}})
                },
                2=>{
                    assert_eq!(query,MORE);assert_eq!(v["after"],"gallery");
                    json!({"product":{"media":{"nodes":[photo(2)],"pageInfo":end}}})
                },
                _=>{
                    assert_eq!(v["after"],"next");
                    json!({"products":{"nodes":[{"id":"B","title":"Box","handle":"box","media":{"nodes":[photo(1),{"__typename":"MediaImage","id":"gid://shopify/MediaImage/5","updatedAt":"2026-11-01","image":null}],"pageInfo":end}}],"pageInfo":end}})
                }
            })
        },|_|{}).unwrap();
        assert_eq!(count, 3);
        assert_eq!(items.coverage.products, 2);
        assert_eq!(items.coverage.unique_media, 3);
        let items = items.photos;
        assert_eq!(items.len(), 4);
        assert_eq!(items[1].position, 3);
        assert!(items[3].url.is_none());
        assert_ne!(items[0].key(), items[2].key());
    }
    #[test]
    fn rejects_stuck_pagination() {
        let mut seen = BTreeSet::new();
        let page = || Page {
            has_next_page: true,
            end_cursor: Some("same cursor".into()),
        };
        assert!(page().next(&mut seen).unwrap().is_some());
        assert!(
            page()
                .next(&mut seen)
                .unwrap_err()
                .to_string()
                .contains("repeated")
        );
        let err = pages(
            &Controls::default(),
            |_, _| {
                Ok(json!({"products":{"nodes":[],"pageInfo":{"hasNextPage":true,"endCursor":"x"}}}))
            },
            |_| {},
        )
        .unwrap_err();
        assert!(err.to_string().contains("empty intermediate"));
    }
}
