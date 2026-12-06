//! The sign tab's measuring leaf: the suite's sample measures 'Sign' and takes no pointer input.

use craft::behavior::Sense;
use craft::ui::contract::Component;

use super::SignTabMetrics;

#[test]
fn the_sign_tab_sample_measures_sign_and_senses_nothing() {
    let sample = SignTabMetrics::sample();
    assert_eq!(sample.label, "Sign");
    assert_eq!(sample.sense(), Sense::empty());
}
