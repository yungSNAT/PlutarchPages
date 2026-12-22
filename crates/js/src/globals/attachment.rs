use boa_engine::builtins::proxy::Proxy;
use boa_engine::property::PropertyKey;

use crate::host::{arg, error, host, text_line};
use crate::model::Request;
use crate::{Context, JsObject, JsResult, JsString, JsValue, js_string};

/// The attached file `exportDataObject` names, and whether to open it: from an object
/// (`{cName, nLaunch}`) or from the arguments (`cName, cDIPath, bAllowAuth, nLaunch`). `nLaunch`
/// 1 and 2 open the file; 0 (the default) and any other value save it.
pub(crate) fn data_object(args: &[JsValue], ctx: &mut Context) -> JsResult<(String, bool)> {
    let first = arg(args, 0);
    // Any object of named parameters is read by key, one without `cName` too, so a missing name
    // is refused rather than read as the object's text.
    let named = first.as_object().filter(|o| !o.is_array() && !o.is_callable());
    let name = match &named {
        Some(o) => text_line(&o.get(js_string!("cName"), ctx)?, ctx)?,
        None => text_line(&first, ctx)?,
    };
    if name.is_empty() {
        return Err(error("exportDataObject needs cName, the attached file's name"));
    }
    let launch = match &named {
        Some(o) => o.get(js_string!("nLaunch"), ctx)?,
        None => arg(args, 3),
    };
    let launch = if launch.is_undefined() || launch.is_null() { 0.0 } else { launch.to_number(ctx)? };
    Ok((name, launch == 1.0 || launch == 2.0))
}

const IGNORED_DI_PATH: &str = "exportDataObject ignored cDIPath; PdfCraft lets the user choose where to save attached files";
const IGNORED_ALLOW_AUTH: &str = "exportDataObject ignored bAllowAuth; PdfCraft does not pass script credentials when exporting attached files";

/// Whether `obj` or a plain prototype in its chain defines `key` to a non-nullish value (or as an
/// accessor), stopping at any `Proxy` so no `has`, `getOwnPropertyDescriptor`, `getPrototypeOf` or
/// getter runs.
fn has_plain_key(obj: &JsObject, key: &str) -> bool {
    const MAX_PROTO_DEPTH: usize = 64;
    let prop = PropertyKey::from(JsString::from(key));
    let mut cur = Some(obj.clone());
    for _ in 0..MAX_PROTO_DEPTH {
        let Some(next) = cur else { break };
        if next.is::<Proxy>() {
            return false;
        }
        if let Some(desc) = next.borrow().properties().get(&prop) {
            return desc.value().is_none_or(|v| !v.is_undefined() && !v.is_null());
        }
        cur = next.prototype();
    }
    false
}

/// Notices for ignored `exportDataObject` options (`cDIPath`, `bAllowAuth`) in either named or
/// positional form, inspected without running getters or `Proxy` traps.
pub(crate) fn data_object_notices(args: &[JsValue]) -> Vec<&'static str> {
    let first = arg(args, 0);
    let set = |i| {
        let v = arg(args, i);
        !v.is_undefined() && !v.is_null()
    };
    let (has_path, has_auth) = match first.as_object().filter(|o| !o.is_array() && !o.is_callable()) {
        Some(o) => (has_plain_key(&o, "cDIPath"), has_plain_key(&o, "bAllowAuth")),
        None => (set(1), set(2)),
    };
    let mut notices = Vec::new();
    if has_path {
        notices.push(IGNORED_DI_PATH);
    }
    if has_auth {
        notices.push(IGNORED_ALLOW_AUTH);
    }
    notices
}

/// `this.exportDataObject(…)`: asks the viewer to open or save an attached file.
pub(super) fn export_data_object(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (name, open) = data_object(args, ctx)?;
    let mut h = host(ctx)?.borrow_mut();
    for msg in data_object_notices(args) {
        h.notice(msg);
    }
    h.request(Request::OpenAttachment { name, open });
    Ok(JsValue::undefined())
}
