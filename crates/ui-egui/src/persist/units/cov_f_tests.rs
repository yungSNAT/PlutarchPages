//! The first-start unit follows the system region's measurement system.

use super::Unit;

#[test]
fn the_system_unit_follows_the_regions_measurement() {
    let expected = match craft::i18n::Region::system().measurement {
        craft::i18n::Measurement::Us => Unit::Inches,
        craft::i18n::Measurement::Metric => Unit::Millimetres,
    };
    assert_eq!(Unit::system(), expected);
    assert!(matches!(Unit::system(), Unit::Inches | Unit::Millimetres), "never points on first start");
}
