//! The fork's tests of `util.printf`, `printd`, `printx` and `scand`.

use super::*;
use crate::{DocInfo, Event, Limits, Outcome, run};

fn go(script: &str) -> Outcome {
    run(script, &Event::doc("Console"), &DocInfo::default(), &[], &[], Limits::default())
}

#[test]
fn printf_space_sign_alternate_form_and_comma_decimal_without_grouping() {
    let out = go("util.printf('% d|%#x|%,3.2f', 5, 255, 1234.5);");
    assert_eq!((out.error, out.result.as_deref()), (None, Some(" 5|FF|1234,50")));
}

#[test]
fn printd_numbered_formats_and_twelve_hour_clock() {
    let out = go("var d0 = new Date(2024, 0, 1, 0, 5, 9); \
         var d1 = new Date(2024, 0, 1, 15, 5, 9); \
         [util.printd(0, d0), util.printd(1, d0), util.printd(2, d0), util.printd('ddd h:MM:ss t tt', d0), util.printd('ddd h:MM:ss t tt', d1)].join('|')");
    assert_eq!(out.error, None, "{:?}", out.error);
    // Midnight is 12 am; 15:05 is 3 pm.
    assert_eq!(out.result.as_deref(), Some("D:20240101000509|2024.01.01 00:05:09|1/1/24 12:05:09 am|Mon 12:05:09 a am|Mon 3:05:09 p pm"));
    let bad = go("util.printd('yyyy', new Date(NaN));");
    assert!(bad.error.as_deref().is_some_and(|e| e.contains("invalid date")), "{:?}", bad.error);
}

#[test]
fn printf_groups_complete_triples_without_a_leading_separator() {
    let out = go("util.printf('%,0d|%,2d', 123, 123456)");
    assert_eq!((out.error, out.result.as_deref()), (None, Some("123|123.456")));
}

#[test]
fn printx_handles_trailing_escapes_and_consumes_each_input_character_once() {
    let out = go(r#"[util.printx('>A\\A9\\', '1äb3'), util.printx('X9A', '!a-4?z'), util.printx('>*?*', 'aß')].join('|')"#);
    assert_eq!((out.error, out.result.as_deref()), (None, Some("ÄA3\\|a4z|ASS")));
}

#[test]
fn printx_masks_cases_escapes_and_running_out_of_source() {
    let out = go("[util.printx('?X-A9*\\\\9', '!1B2rest'), util.printx('>A<A=A', 'aBc'), util.printx('?XA9', '')].join('|')");
    assert_eq!(out.error, None, "{:?}", out.error);
    // `*` copies the rest, `\9` is a literal 9; `>` and `<` set the case until `=`.
    assert_eq!(out.result.as_deref(), Some("!1-B2rest9|Abc|"));
}

#[test]
fn english_names_skip_empty_and_overlong_names() {
    let overlong = "x".repeat(MAX_NAME_CHARS + 1);
    assert_eq!(english_names("Jan 2024", "yyyy", [&[""], &[overlong.as_str()], &[], &[]]), "January 2024");
}

#[test]
fn a_month_name_slot_takes_no_number_and_a_bad_meridiem_fails_the_scan() {
    let mut sv = ScanValues::default();
    sv.set(DateUnit::MonthName, 3);
    assert_eq!(sv.mo, None);
    assert_eq!(scan_date("yyyy-mm-dd tt", "2024-01-01 xx", 2024), None);
    assert!(scan_date("yyyy-mm-dd tt", "2024-01-01 pm", 2024).is_some());
}

#[test]
fn folding_treats_dotted_and_dotless_i_and_final_sigma_alike() {
    assert_eq!([fold('I'), fold('ı'), fold('İ'), fold('ς')], ["i", "i", "i", "σ"]);
}

#[test]
fn a_dotted_short_name_touching_digits_is_spaced_apart() {
    assert_eq!(english_names("10mar.2024", "ddmmmyyyy", [&["jan.", "feb.", "mar."], &[], &[], &[]]), "10 March 2024");
}

#[test]
fn printf_alternate_form_preserves_decimal_point_for_finite_zero_precision_floats() {
    let out = go("[util.printf('%#.0f', 42), util.printf('%#.0f', 0), util.printf('%#.0f', -1234), \
          util.printf('%,0#.0f', 1234), util.printf('%,1#.0f', 1234), util.printf('%,2#.0f', 1234), util.printf('%,3#.0f', 1234), \
          util.printf('%#08.0f', -12), util.printf('%#+6.0f', 5), util.printf('%# 6.0f', 5), \
          util.printf('%#.2f', 12.5), util.printf('%.0f', 42), util.printf('%#d', 42), \
          util.printf('%#.0f', Infinity), util.printf('%#.0f', -Infinity), util.printf('%#.0f', NaN)].join('|')");
    assert_eq!(out.error, None, "{:?}", out.error);
    assert_eq!(out.result.as_deref(), Some("42.|0.|-1234.|1,234.|1234.|1.234,|1234,|-000012.|   +5.|    5.|12.50|42|42|inf|-inf|NaN"));
}

#[test]
fn printd_rejects_non_finite_fractional_and_out_of_range_date_parts() {
    let valid = go("var lo = { getFullYear: () => -271821, getMonth: () => 0, getDate: () => 1, getDay: () => 0, \
                    getHours: () => 0, getMinutes: () => 0, getSeconds: () => 0 }; \
         var hi = { getFullYear: () => 275760, getMonth: () => 11, getDate: () => 31, getDay: () => 6, \
                    getHours: () => 23, getMinutes: () => 59, getSeconds: () => 59 }; \
         [util.printd('yyyy-mm-dd ddd HH:MM:ss', lo), util.printd('yyyy-mm-dd ddd HH:MM:ss', hi)].join('|')");
    assert_eq!(valid.error, None, "{:?}", valid.error);
    assert_eq!(valid.result.as_deref(), Some("-271821-01-01 Sun 00:00:00|275760-12-31 Sat 23:59:59"));

    for (method, bad_val) in [
        ("getFullYear", "Infinity"),
        ("getFullYear", "-Infinity"),
        ("getFullYear", "1e20"),
        ("getFullYear", "NaN"),
        ("getFullYear", "2024.5"),
        ("getFullYear", "-271822"),
        ("getFullYear", "275761"),
        ("getMonth", "Infinity"),
        ("getMonth", "-Infinity"),
        ("getMonth", "1e20"),
        ("getMonth", "-1e20"),
        ("getMonth", "NaN"),
        ("getMonth", "1.5"),
        ("getMonth", "-1"),
        ("getMonth", "12"),
        ("getDate", "0"),
        ("getDate", "32"),
        ("getDate", "1.5"),
        ("getDay", "-1"),
        ("getDay", "7"),
        ("getHours", "-1"),
        ("getHours", "24"),
        ("getMinutes", "-1"),
        ("getMinutes", "60"),
        ("getSeconds", "-1"),
        ("getSeconds", "60"),
    ] {
        let script = format!("var d = new Date(2024, 0, 5, 9, 7, 3); d.{method} = function() {{ return {bad_val}; }}; util.printd('yyyy-mm-dd', d);");
        let out = go(&script);
        assert!(out.error.as_deref().is_some_and(|e| e.contains("invalid date")), "{method}={bad_val}: {:?}", out.error);
    }

    let proto = go("Date.prototype.getMonth = function() { return 1e20; }; util.printd('mm', new Date(2024, 0, 1));");
    assert!(proto.error.as_deref().is_some_and(|e| e.contains("invalid date")), "{:?}", proto.error);

    for bad_date in ["util.printd('yyyy', 123);", "util.printd('yyyy', { getFullYear: 1 });"] {
        let out = go(bad_date);
        assert!(out.error.as_deref().is_some_and(|e| e.contains("needs a Date")), "{bad_date}: {:?}", out.error);
    }
}
