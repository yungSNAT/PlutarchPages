use std::collections::BTreeSet;

use super::{Seg, is_script_on};

/// Vertical centre tolerance for same-baseline segment merges, in units of line height.
fn baseline_cy_limit(h: f32) -> f32 {
    h * 0.3
}

/// Whether ordered pair `(sa, sb)` satisfies the same-baseline merge rule (including asymmetric
/// height-ratio and padded-cell checks).
fn can_merge_baseline_dir(sa: &Seg, sb: &Seg) -> bool {
    let h = sa.h.min(sb.h);
    let gap = (sb.bbox[0] - sa.bbox[2]).max(sa.bbox[0] - sb.bbox[2]);
    let joined = (gap < h * 1.2 || sa.padded_towards(sb, h)) && sa.barcode == sb.barcode;
    let ratio = sa.h / sb.h;
    (sa.cy() - sb.cy()).abs() < baseline_cy_limit(h) && ratio > 0.65 && ratio < 1.35 && joined
}

/// Whether `sb` may attach as a superscript or subscript to host `sa`.
fn can_attach_script(sa: &Seg, sb: &Seg) -> bool {
    let gap = (sb.bbox[0] - sa.bbox[2]).max(sa.bbox[0] - sb.bbox[2]);
    sa.bbox[2] - sa.bbox[0] > sb.bbox[2] - sb.bbox[0] && gap < sa.h * 1.2 && sa.barcode == sb.barcode && is_script_on(&sa.bbox, sa.h, &sb.bbox, sb.h)
}

/// Only the survivor and segments that can now absorb it need another baseline search.
fn merge_into(slots: &mut [Option<Seg>], pending: &mut BTreeSet<usize>, keep: usize, drop: usize) {
    let Ok([Some(sa), other]) = slots.get_disjoint_mut([keep, drop]) else { return };
    let Some(sb) = other.take() else { return };
    sa.merge(sb);
    pending.insert(keep);
    let neighbours = 0..slots.len();
    let survivor = slots.get(keep).and_then(Option::as_ref);
    pending
        .extend(neighbours.filter(|&i| slots.get(i).and_then(Option::as_ref).zip(survivor).is_some_and(|(s, host)| can_merge_baseline_dir(s, host))));
}

/// Returns the smallest alive segment index that can merge with `a` on the same baseline.
fn find_baseline_partner(slots: &[Option<Seg>], a: usize, sa: &Seg) -> Option<usize> {
    (0..slots.len()).find(|&b| b != a && slots.get(b).and_then(Option::as_ref).is_some_and(|sb| can_merge_baseline_dir(sa, sb)))
}

/// Returns the closest host segment (smallest `|host.cy() - sb.cy()|`, index tiebreak) for script `b`.
fn find_best_host(slots: &[Option<Seg>], b: usize, sb: &Seg) -> Option<usize> {
    (0..slots.len())
        .filter_map(|a| {
            let sa = (a != b).then(|| slots.get(a).and_then(Option::as_ref))??;
            can_attach_script(sa, sb).then(|| (a, (sa.cy() - sb.cy()).abs()))
        })
        .min_by(|&(a1, d1), &(a2, d2)| d1.total_cmp(&d2).then(a1.cmp(&a2)))
        .map(|(a, _)| a)
}

/// Preserve the original ordered pair scan. Height and padding checks are directional, so
/// the earliest eligible host must survive to break ties in the following script pass.
pub(super) fn merge_segments(segs: Vec<Seg>) -> Vec<Seg> {
    let mut slots: Vec<Option<Seg>> = segs.into_iter().map(Some).collect();
    let mut pending: BTreeSet<_> = (0..slots.len()).collect();
    while !pending.is_empty() {
        while let Some(a) = pending.pop_first() {
            if let Some(b) = slots.get(a).and_then(Option::as_ref).and_then(|sa| find_baseline_partner(&slots, a, sa)) {
                merge_into(&mut slots, &mut pending, a, b);
            }
        }
        for b in 0..slots.len() {
            if let Some(a) = slots.get(b).and_then(Option::as_ref).and_then(|sb| find_best_host(&slots, b, sb)) {
                merge_into(&mut slots, &mut pending, a, b);
            }
        }
    }
    slots.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::super::{Run, TextGlyph, layout};
    use super::{Seg, baseline_cy_limit, can_merge_baseline_dir, merge_into, merge_segments};

    fn glyph(text: &str, rect: [f32; 4]) -> TextGlyph {
        let quad = [[rect[0], rect[3]], [rect[2], rect[3]], [rect[2], rect[1]], [rect[0], rect[1]]];
        TextGlyph { text: text.into(), rect, quad, direction: [1.0, 0.0] }
    }

    fn seg(id: usize, bbox: [f32; 4], h: f32) -> Seg {
        Seg::new(Run { start: id, end: id + 1 }, bbox, h, bbox[2])
    }

    #[test]
    fn baseline_tests_gaps_in_both_directions_and_separates_barcodes() {
        let mut left = seg(0, [0.0, 0.0, 10.0, 10.0], 10.0);
        let mut right = seg(1, [21.5, 0.0, 31.5, 10.0], 10.0);
        assert!(can_merge_baseline_dir(&left, &right));
        assert!(can_merge_baseline_dir(&right, &left));
        left.barcode = true;
        assert!(!can_merge_baseline_dir(&left, &right));
        right.barcode = true;
        assert!(can_merge_baseline_dir(&left, &right));
        right.bbox[0] = 22.0;
        assert!(!can_merge_baseline_dir(&left, &right));
        assert!(!can_merge_baseline_dir(&right, &left));
    }

    #[test]
    fn baseline_merges_padded_cells_only_in_the_direction_of_the_padding() {
        let left = Seg::new(Run { start: 0, end: 1 }, [0.0, 10.0, 50.0, 20.0], 10.0, 20.0);
        let right = seg(1, [125.0, 10.0, 165.0, 20.0], 10.0);
        assert!(can_merge_baseline_dir(&left, &right));
        assert!(!can_merge_baseline_dir(&right, &left));
    }

    #[test]
    fn baseline_requires_strict_centre_and_height_bounds() {
        assert_eq!(baseline_cy_limit(10.0), 3.0);
        let left = seg(0, [0.0, 95.0, 10.0, 105.0], 10.0);
        assert!(can_merge_baseline_dir(&left, &seg(1, [15.0, 97.9, 25.0, 107.9], 10.0)));
        assert!(!can_merge_baseline_dir(&left, &seg(1, [15.0, 98.0, 25.0, 108.0], 10.0)));
        let reference = seg(1, [20.0, 0.0, 30.0, 100.0], 100.0);
        let at_h = |h: f32| seg(0, [0.0, 50.0 - h / 2.0, 10.0, 50.0 + h / 2.0], h);
        assert!(!can_merge_baseline_dir(&at_h(65.0), &reference));
        assert!(can_merge_baseline_dir(&at_h(66.0), &reference));
        assert!(can_merge_baseline_dir(&at_h(134.0), &reference));
        assert!(!can_merge_baseline_dir(&at_h(135.0), &reference));
    }

    #[test]
    fn script_attachment_band_width_gap_and_barcode_boundaries() {
        // Extreme 0.45 height ratio: host_h = 100, script_h = 45, dy = 47.3 (inside 45 * 1.6 = 72, outside 45 + 1.6 = 46.6).
        let merged = merge_segments(vec![seg(0, [0.0, 100.0, 200.0, 200.0], 100.0), seg(1, [210.0, 80.2, 230.0, 125.2], 45.0)]);
        assert_eq!(merged.len(), 1);

        // Equal width at non-zero x0: is_script_on is true, but host_w > script_w is strict.
        assert_eq!(merge_segments(vec![seg(0, [10.0, 10.0, 20.0, 20.0], 10.0), seg(1, [25.0, 7.0, 35.0, 13.0], 6.0)]).len(), 2);

        // Gap boundary: host_h = 10.0 -> limit = 12.0; gap = 11.5 attaches on right and left, gap = 12.0 does not.
        assert_eq!(merge_segments(vec![seg(0, [0.0, 10.0, 20.0, 20.0], 10.0), seg(1, [31.5, 7.0, 36.5, 13.0], 6.0)]).len(), 1);
        assert_eq!(merge_segments(vec![seg(0, [20.0, 10.0, 40.0, 20.0], 10.0), seg(1, [3.5, 7.0, 8.5, 13.0], 6.0)]).len(), 1);
        assert_eq!(merge_segments(vec![seg(0, [0.0, 10.0, 20.0, 20.0], 10.0), seg(1, [32.0, 7.0, 37.0, 13.0], 6.0)]).len(), 2);
        assert_eq!(merge_segments(vec![seg(0, [20.0, 10.0, 40.0, 20.0], 10.0), seg(1, [3.0, 7.0, 8.0, 13.0], 6.0)]).len(), 2);

        // Barcode mismatch blocks script attachment.
        let mut bar_host = seg(0, [0.0, 10.0, 20.0, 20.0], 10.0);
        bar_host.barcode = true;
        assert_eq!(merge_segments(vec![bar_host, seg(1, [25.0, 7.0, 30.0, 13.0], 6.0)]).len(), 2);
    }

    #[test]
    fn script_host_selection_prefers_closest_cy_and_breaks_ties_by_index() {
        // Lower host (larger cy = 27) is strictly closer (4.0) to script (cy = 23) than upper host (cy = 18, dist = 5.0).
        let page =
            layout(vec![glyph("2", [105.0, 20.0, 109.0, 26.0]), glyph("Upper", [0.0, 12.0, 100.0, 24.0]), glyph("Lower", [0.0, 21.0, 100.0, 33.0])]);
        let texts: Vec<&str> = page.glyphs.iter().map(|g| g.text.as_str()).collect();
        assert_eq!(texts, ["Upper", "Lower", "2"]);
        assert_eq!(page.line_of, [0, 1, 1]);

        // Equidistant hosts (both dist = 4.0): index 0 has larger cy (27) than index 1 (19), so a vertical scan visits
        // index 1 first, yet index 0 must win the tiebreak to match the original index-order scan.
        let merged = merge_segments(vec![
            seg(0, [0.0, 21.0, 100.0, 33.0], 12.0),
            seg(1, [0.0, 13.0, 100.0, 25.0], 12.0),
            seg(2, [105.0, 20.0, 109.0, 26.0], 6.0),
        ]);
        assert_eq!(merged.len(), 2);
        assert!((merged[0].bbox[2] - 109.0).abs() < 1e-5);
        assert!((merged[1].bbox[2] - 100.0).abs() < 1e-5);
    }

    #[test]
    fn stale_pairs_leave_the_surviving_segment_intact() {
        let mut slots = [Some(seg(0, [0.0, 0.0, 10.0, 10.0], 10.0)), Some(seg(1, [12.0, 1.0, 22.0, 14.0], 13.0))];
        let mut pending = BTreeSet::new();
        merge_into(&mut slots, &mut pending, 0, 1);
        assert_eq!(pending.pop_first(), Some(0));
        merge_into(&mut slots, &mut pending, 0, 1);
        merge_into(&mut slots, &mut pending, 1, 0);
        assert!(pending.is_empty());
        assert!(slots[0].is_some());
        assert!(slots[1].is_none());
    }

    #[test]
    fn directed_merge_preserves_the_winning_host_of_a_tied_script() {
        // Only segment 2 can absorb segment 0. That leaves segment 1 first in reading order,
        // so it wins the script midway between the two lines.
        let merged = merge_segments(vec![
            seg(0, [0.0, 19.5, 60.0, 34.5], 15.0),
            seg(1, [0.0, 10.5, 100.0, 25.5], 15.0),
            seg(2, [65.0, 22.0, 100.0, 32.0], 10.0),
            seg(3, [105.0, 18.5, 109.0, 26.5], 8.0),
        ]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].first.start, 1);
        assert_eq!(merged[0].bbox[2], 109.0);
        assert_eq!(merged[1].first.start, 2);
        assert_eq!(merged[1].bbox[2], 100.0);
    }

    #[test]
    fn chained_merges_and_padded_asymmetry() {
        // Script S1 attaches to A -> widened A merges baseline C -> combined A+S1+C is wide enough to attach S2.
        let chained = merge_segments(vec![
            seg(0, [0.0, 10.0, 20.0, 20.0], 10.0),
            seg(1, [25.0, 7.0, 30.0, 13.0], 6.0),
            seg(2, [38.0, 10.0, 48.0, 20.0], 10.0),
            seg(3, [52.0, 7.0, 64.0, 13.0], 6.0),
        ]);
        assert_eq!(chained.len(), 1);
        assert!((chained[0].bbox[2] - 64.0).abs() < 1e-5);

        // Chained baseline merges A -> B -> C shift A.cy() from 5.0 to 10.0 (moving it into D's [6.2, 15.8] band);
        // subscript S then attaches to D, bridging the gap so D finds A.
        let reindexed = merge_segments(vec![
            seg(0, [0.0, 0.0, 10.0, 10.0], 10.0),
            seg(1, [12.0, 1.0, 22.0, 14.0], 13.0),
            seg(2, [24.0, 2.0, 34.0, 18.0], 16.0),
            seg(3, [60.0, 3.0, 90.0, 19.0], 16.0),
            seg(4, [46.0, 13.0, 56.0, 21.0], 8.0),
        ]);
        assert_eq!(reindexed.len(), 1);
        assert!((reindexed[0].bbox[2] - 90.0).abs() < 1e-5);

        // Padded cell `left` (index 0) is initially 85 pt from `right` (reach = 80). Attaching leading script `s`
        // moves `right`'s left edge to 125 (gap = 75 < 80), so `left` must be reconsidered even though only
        // `right` changed. Only `left.padded_towards(right)` can join this pair.
        let left = Seg::new(Run { start: 0, end: 1 }, [0.0, 10.0, 50.0, 20.0], 10.0, 20.0);
        let right = seg(1, [135.0, 10.0, 165.0, 20.0], 10.0);
        let script = seg(2, [125.0, 7.0, 130.0, 13.0], 6.0);
        let padded = merge_segments(vec![left, right, script]);
        assert_eq!(padded.len(), 1);
        assert!((padded[0].bbox[0] - 0.0).abs() < 1e-5);
        assert!((padded[0].bbox[2] - 165.0).abs() < 1e-5);
    }
}
