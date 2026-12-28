//! A saved batch describes a past catalog. Compare approved placements with
//! the latest complete sync, independently of the store's change history.
use super::{App, Dialog, widgets::*, work::Photo};
use crate::{
    batch::{Input, Placement},
    review::Mark,
};
use eframe::egui::*;
use std::collections::HashMap;

#[derive(Debug, PartialEq, Eq)]
struct Problem {
    row: usize,
    label: String,
    reason: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Report {
    placements: usize,
    problems: Vec<Problem>,
}

struct Catalog<'a> {
    domain: Option<&'a str>,
    photos: HashMap<(&'a str, &'a str), &'a Photo>,
}

impl<'a> Catalog<'a> {
    fn new(domain: Option<&'a str>, photos: &'a [Photo]) -> Self {
        let photos = photos
            .iter()
            .filter_map(|photo| {
                let l = photo.listing.as_ref()?;
                Some(((l.product_id.as_str(), l.media_id.as_str()), photo))
            })
            .collect();
        Self { domain, photos }
    }

    fn problem(&self, p: &Placement, hash: Option<&str>) -> Option<String> {
        let Some(domain) = self.domain else {
            return Some("No complete sync available. Connect or sync this store.".into());
        };
        if domain != p.store {
            return Some("This batch belongs to another store.".into());
        }
        let Some(photo) = self
            .photos
            .get(&(p.product_id.as_str(), p.media_id.as_str()))
        else {
            // An Admin-only listing may be absent in a published view.
            return Some("This listing photo was absent from the last sync.".into());
        };
        let Some(now) = photo
            .input
            .as_ref()
            .and_then(|i| i.source_sha256.as_deref())
        else {
            return Some("This photo was unavailable at the last sync.".into());
        };
        let Some(original) = hash else {
            return Some("This batch lacks an original Shopify checksum.".into());
        };
        if now != original {
            return Some("The image file has changed.".into());
        }
        let current = photo.listing.as_ref()?;
        if p.position != current.position {
            return Some(format!(
                "Moved from #{} to #{}.",
                p.position, current.position
            ));
        }
        if p.first_photo != current.first_photo {
            return Some("The first photo has changed.".into());
        }
        if p.handle != current.handle || p.title != current.title {
            return Some("The product name or handle has changed.".into());
        }
        None
    }

    fn compare<'b>(&self, approved: impl Iterator<Item = (usize, &'b Input)>) -> Report {
        let mut report = Report::default();
        for (row, input) in approved {
            report.placements += input.listing_count().max(input.placements.len());
            for p in &input.placements {
                if let Some(reason) = self.problem(p, input.shopify_sha256.as_deref()) {
                    report.problems.push(Problem {
                        row,
                        label: format!("{}  ·  {}  ·  #{}", p.title, p.handle, p.position),
                        reason,
                    });
                }
            }
            for pair in input
                .listing
                .iter()
                .chain(&input.other_listings)
                .skip(input.placements.len())
            {
                report.problems.push(Problem {
                    row,
                    label: pair.clone(),
                    reason: "This batch lacks the saved listing details.".into(),
                });
            }
        }
        report
    }
}

impl App {
    fn listing_check(&self) -> Report {
        let synced = self.last_sync.is_some()
            && self
                .next_sync
                .is_some_and(|t| t > std::time::Instant::now())
            && self.sync_problem.is_none();
        let domain = self.store.as_ref().filter(|_| synced).map(|s| s.domain());
        let approved =
            self.rows.iter().enumerate().filter_map(|(n, row)| {
                (row.mark == Mark::Approved).then_some((n, &row.item.input))
            });
        Catalog::new(domain, &self.photos).compare(approved)
    }

    pub(super) fn check_export(&mut self) {
        let report = self.listing_check();
        if report.problems.is_empty() {
            self.pick_export_folder();
        } else {
            self.modal(Dialog::CheckListings(report.into()));
        }
    }

    pub(super) fn pick_export_folder(&mut self) {
        if let Some(parent) = rfd::FileDialog::new()
            .set_title("Choose destination for approved images")
            .pick_folder()
        {
            self.export_approved(parent);
        }
    }

    pub(super) fn listing_conflicts(&mut self, ui: &mut Ui, report: &Report) {
        ui.label(
            title(
                format!(
                    "Changed or unverified: {} of {}",
                    report.problems.len(),
                    quantity(report.placements, "listing photo")
                ),
                16.,
            )
            .color(WARN),
        );
        ui.label("Export uses the saved batch and listing positions. Choose Sync now in Catalog to check again. Shopify stays unchanged.");
        ui.add(
            TextEdit::singleline(&mut self.listing_search)
                .desired_width(f32::INFINITY)
                .hint_text("Filter by product, handle or reason"),
        );
        let term = self.listing_search.trim().to_lowercase();
        let shown: Vec<_> = report
            .problems
            .iter()
            .filter(|p| {
                term.is_empty()
                    || p.label.to_lowercase().contains(&term)
                    || p.reason.to_lowercase().contains(&term)
            })
            .collect();
        if shown.is_empty() {
            ui.label(muted("No matches. The filter only affects this list."));
        }
        ScrollArea::vertical()
            .id_salt(("placement-check", &term))
            .max_height((ui.ctx().content_rect().height() - 390.).clamp(115., 380.))
            .show_rows(ui, 55., shown.len(), |ui, range| {
                for p in &shown[range] {
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), 55.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            let width = (ui.available_width() - 114.).max(200.);
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                ui.spacing_mut().item_spacing.y = 2.;
                                ui.add(Label::new(title(&p.label, 15.)).truncate())
                                    .on_hover_text(&p.label);
                                ui.add(Label::new(muted(&p.reason)).truncate())
                                    .on_hover_text(&p.reason);
                            });
                            if flat(ui, EYE, "Review").clicked() {
                                self.navigate(Some(p.row));
                                self.dialog = None;
                            }
                        },
                    );
                }
            });
        ui.label(muted(
            "Export includes all approvals, even those hidden by filters.",
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        audit::{Audit, Status},
        batch::{Item, group_shared},
        hub,
        review::Entry,
        shopify::{Listing, Store},
        ui::work::Prefs,
    };
    use std::time::{Duration, Instant};

    fn photo(n: usize) -> Photo {
        let listing = Listing {
            product_id: format!("gid://shopify/Product/{n}"),
            media_id: "gid://shopify/MediaImage/34".into(),
            title: format!("Example {n}"),
            handle: format!("example-{n}"),
            position: 2,
            first_photo: false,
            uses: 3,
            revision: "1".into(),
            url: None,
        };
        let mut input = Input::local("original.image".into());
        input.source_sha256 = Some(hub::hex(b"original"));
        input.shopify_sha256 = input.source_sha256.clone();
        input.listing = Some(listing.key());
        input.placements.push(Placement {
            store: "sample.myshopify.com".into(),
            product_id: listing.product_id.clone(),
            media_id: listing.media_id.clone(),
            title: listing.title.clone(),
            handle: listing.handle.clone(),
            position: listing.position,
            first_photo: listing.first_photo,
        });
        Photo {
            input: Some(input),
            listing: Some(listing),
            inspection: None,
            audit: Audit {
                status: Status::Review,
                reasons: vec![],
            },
            selected: false,
            change: None,
        }
    }

    fn approved(input: Input) -> Entry {
        let mut row = Entry::from(Item {
            index: 99,
            input,
            mask_source: None,
            geometry: None,
            cutout: Some("cutouts/example.png".into()),
            cutout_sha256: Some(hub::hex(b"processed")),
            export: None,
            export_sha256: None,
            error: None,
        });
        row.mark = Mark::Approved;
        row
    }

    #[test]
    fn compares_all_approved_placements_even_after_reuse_and_acknowledgment() {
        let mut app = App::new(Context::default(), Prefs::default(), vec![], None);
        app.store = Some(Store::published("sample").unwrap());
        app.last_sync = Some(Instant::now());
        app.next_sync = Some(Instant::now() + Duration::from_secs(900));
        app.photos = (1..=3).map(photo).collect();
        let mut inputs = group_shared(
            app.photos
                .iter()
                .map(|p| p.input.clone().unwrap())
                .collect(),
        );
        assert_eq!(inputs.len(), 1);
        let row = approved(inputs.pop().unwrap());
        let reused = row.reuse(std::path::Path::new("batch")).unwrap();
        assert_ne!(reused.source_sha256, reused.shopify_sha256);
        let mut pending = row;
        pending.mark = Mark::Pending;
        app.rows = vec![
            pending,
            approved(reused),
            approved(Input::local("local".into())),
        ];
        app.search = "hides everything".into();
        assert_eq!(
            app.listing_check(),
            Report {
                placements: 3,
                problems: vec![]
            }
        );
        app.photos[0].input.as_mut().unwrap().source_sha256 = Some(hub::hex(b"changed"));
        app.photos[1].listing.as_mut().unwrap().position = 1;
        app.photos.pop();
        let report = app.listing_check();
        assert_eq!(report.placements, 3);
        assert_eq!(report.problems.len(), 3);
        assert!(report.problems.iter().all(|p| p.row == 1));
        assert!(report.problems[0].reason.contains("file has changed"));
        assert!(report.problems[1].reason.contains("#2 to #1"));
        assert!(report.problems[2].reason.contains("absent"));
        app.check_export();
        assert!(matches!(app.dialog,Some(Dialog::CheckListings(ref r))if **r==report));
        assert_eq!(app.rows[1].mark, Mark::Approved);
        app.photos = (1..=3).map(photo).collect();
        for (age, failed) in [
            (Some(Instant::now()), false),
            (None, false),
            (Some(Instant::now() + Duration::from_secs(60)), true),
        ] {
            app.next_sync = age;
            app.sync_problem = failed.then_some("connection lost".into());
            assert_eq!(app.listing_check().problems.len(), 3);
        }
    }

    #[test]
    fn disconnected_legacy_and_unavailable_placements_are_never_claimed_as_matches() {
        let mut live = photo(4);
        let mut input = live.input.clone().unwrap();
        let domain = Some("sample.myshopify.com");
        let reason = |d, q: &Photo, i: &Input| {
            let rows = [q.clone()];
            let report = Catalog::new(d, &rows).compare(std::iter::once((0, i)));
            assert_eq!(report.placements, 1);
            report.problems[0].reason.clone()
        };
        assert!(reason(None, &live, &input).contains("sync"));
        assert!(reason(Some("other.myshopify.com"), &live, &input).contains("another store"));
        live.listing.as_mut().unwrap().first_photo = true;
        assert!(reason(domain, &live, &input).contains("first photo"));
        live.listing.as_mut().unwrap().first_photo = false;
        live.listing.as_mut().unwrap().title = "New title".into();
        assert!(reason(domain, &live, &input).contains("name"));
        live.input = None;
        assert!(reason(domain, &live, &input).contains("unavailable"));
        input.shopify_sha256 = None;
        assert!(reason(domain, &photo(4), &input).contains("checksum"));
        input.placements.clear();
        assert!(reason(domain, &photo(4), &input).contains("listing details"));
    }
}
