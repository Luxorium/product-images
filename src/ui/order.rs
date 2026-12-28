//! View order only. Batch indices, filenames and listing positions never change.
use crate::review::Entry;
use std::cmp::Ordering;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum OrderBy {
    #[default]
    Batch,
    Attention,
    Enlargement,
    Smallest,
    Name,
}

impl OrderBy {
    pub const ALL: [Self; 5] = [
        Self::Batch,
        Self::Attention,
        Self::Enlargement,
        Self::Smallest,
        Self::Name,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Batch => "Batch order",
            Self::Attention => "Check first",
            Self::Enlargement => "Most enlarged",
            Self::Smallest => "Smallest subject",
            Self::Name => "Name A–Z",
        }
    }
    fn compare(self, rows: &[Entry], left: usize, right: usize) -> Ordering {
        let a = &rows[left];
        let b = &rows[right];
        let priority = |r: &Entry| {
            if r.item.error.is_some() || r.interrupted {
                0
            } else if r.mask_warning() {
                1
            } else if r.inferred() {
                2
            } else if r.warning() {
                3
            } else {
                4
            }
        };
        let scale = |r: &Entry| r.geometry().map_or(0., |g| g.scale);
        let size = |r: &Entry| {
            r.geometry()
                .map_or(u32::MAX, |g| g.trimmed[0].max(g.trimmed[1]))
        };
        let order = match self {
            Self::Batch => Ordering::Equal,
            Self::Attention => priority(a).cmp(&priority(b)),
            Self::Enlargement => scale(b).total_cmp(&scale(a)),
            Self::Smallest => size(a).cmp(&size(b)),
            Self::Name => a
                .item
                .input
                .label
                .to_lowercase()
                .cmp(&b.item.input.label.to_lowercase()),
        };
        order.then(left.cmp(&right))
    }
    pub fn sort(self, rows: &[Entry], visible: &mut [usize]) {
        // Callers collect matching indices in batch order.
        match self {
            Self::Batch => {}
            Self::Name => {
                visible.sort_by_cached_key(|&i| (rows[i].item.input.label.to_lowercase(), i))
            }
            _ => visible.sort_unstable_by(|&a, &b| self.compare(rows, a, b)),
        }
    }
    /// After a decision, the current item can disappear from the active filter.
    /// Use its position in the same ordering for both arrow keys and Shift+A/F.
    pub fn position(self, rows: &[Entry], visible: &[usize], current: usize) -> Position {
        let before = visible.partition_point(|&i| self.compare(rows, i, current).is_lt());
        let included = visible.get(before) == Some(&current);
        let after = before + usize::from(included);
        Position {
            previous: before.checked_sub(1).map(|i| visible[i]),
            current: included.then_some(before),
            next: visible.get(after).copied(),
            after,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Position {
    pub previous: Option<usize>,
    pub current: Option<usize>,
    pub next: Option<usize>,
    pub after: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        batch::{Input, Item, MaskSource},
        imaging::{Geometry, MaskIssue},
    };

    fn row(name: &str, side: u32, scale: f64) -> Entry {
        let geometry = (side != 0).then_some(Geometry {
            original: [2048, 2048],
            trimmed: [side / 2, side],
            subject: [850, 1700],
            offset: [575, 150],
            canvas: [2000; 2],
            scale,
            warnings: vec![],
            mask_issues: vec![],
        });
        Item {
            index: 0,
            input: Input::local(name.into()),
            geometry,
            error: (side == 0).then(|| "No subject".into()),
            mask_source: Some(MaskSource::Transparency),
            cutout: None,
            export: None,
            cutout_sha256: None,
            export_sha256: None,
        }
        .into()
    }
    #[test]
    fn sorted_navigation_survives_decisions_and_tied_sizes() {
        let mut rows = [
            row("C", 1700, 1.),
            row("a", 425, 4.),
            row("b", 0, 0.),
            row("d", 425, 4.),
            row("e", 850, 2.),
        ];
        rows[3].item.mask_source = Some(MaskSource::Model);
        rows[4].item.geometry.as_mut().unwrap().mask_issues = vec![MaskIssue::Sparse];
        for (sort, expected) in [
            (OrderBy::Batch, [0, 1, 2, 3, 4]),
            (OrderBy::Attention, [2, 4, 3, 0, 1]),
            (OrderBy::Enlargement, [1, 3, 4, 0, 2]),
            (OrderBy::Smallest, [1, 3, 4, 0, 2]),
            (OrderBy::Name, [1, 2, 0, 3, 4]),
        ] {
            let mut ids = vec![0, 1, 2, 3, 4];
            sort.sort(&rows, &mut ids);
            assert_eq!(ids, expected);
            let p = sort.position(&rows, &ids, expected[2]);
            assert_eq!(p.current, Some(2));
            assert_eq!(p.previous, Some(expected[1]));
            assert_eq!(p.next, Some(expected[3]));
            assert_eq!(p.after, 3);
            ids.remove(2);
            let hidden = sort.position(&rows, &ids, expected[2]);
            assert_eq!(hidden.current, None);
            assert_eq!(hidden.previous, p.previous);
            assert_eq!(hidden.next, p.next);
            assert_eq!(hidden.after, 2);
            assert!(sort.position(&rows, &ids, expected[0]).previous.is_none());
            assert!(sort.position(&rows, &ids, expected[4]).next.is_none());
            assert_eq!(sort.position(&rows, &[], expected[0]).after, 0);
        }
    }
}
