use super::Seg;

/// Vertical centre tolerance for same-baseline segment merges, in units of line height.
fn baseline_cy_limit(h: f32) -> f32 {
    h * 0.3
}

/// Whether ordered pair `(sa, sb)` satisfies the same-baseline merge rule (including asymmetric
/// height-ratio and padded-cell checks).
pub(super) fn can_merge_baseline_dir(sa: &Seg, sb: &Seg) -> bool {
    let h = sa.h.min(sb.h);
    let gap = (sb.bbox[0] - sa.bbox[2]).max(sa.bbox[0] - sb.bbox[2]);
    let joined = (gap < h * 1.2 || sa.padded_towards(sb, h)) && sa.barcode == sb.barcode;
    let ratio = sa.h / sb.h;
    (sa.cy() - sb.cy()).abs() < baseline_cy_limit(h) && ratio > 0.65 && ratio < 1.35 && joined
}

#[cfg(test)]
mod tests {
    use super::super::Run;
    use super::{Seg, baseline_cy_limit, can_merge_baseline_dir};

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
}
