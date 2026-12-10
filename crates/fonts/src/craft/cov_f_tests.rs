//! The interface's CJK fallback over the faces this build embeds.

use super::*;

#[test]
fn ui_cjk_fonts_lists_only_cjk_faces_preferred_script_first() {
    for (prefer_hans, first) in [(true, "Hans"), (false, "Jpan")] {
        let faces = ui_cjk_fonts(prefer_hans);
        assert!(faces.iter().all(|f| f.has_script("Hans") || f.has_script("Jpan")));
        assert_eq!(faces.len(), CRAFT_FONTS.iter().filter(|f| f.has_script("Hans") || f.has_script("Jpan")).count());
        // Once a face lacks the preferred script, none after it has it.
        let preferred = faces.iter().take_while(|f| f.has_script(first)).count();
        assert!(faces[preferred..].iter().all(|f| !f.has_script(first)), "prefer {first}");
    }
}
