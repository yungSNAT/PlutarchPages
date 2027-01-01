use super::attachment::export_data_object;
use super::{
    XFA_VERSION, af_simple_calculate, alert, beep, calculate_now, color_object, console_clear, document_file_name_get, document_info_get,
    exec_menu_item, get_page_box, launch_url, num_pages_get, open_doc, platform, println, runtime_highlight, set_runtime_highlight, zoom_get,
    zoom_set,
};
use crate::document::{
    get_field, get_nth_field_name, get_template, noop, num_fields, page_num_get, page_num_set, print, reset_form, spawn_page_from_template,
    submit_form, template_object,
};
use crate::format::{printd, printf, printx, scand};
use crate::host::{function, host, s};
use crate::model::{DISPLAY_HIDDEN, DISPLAY_NO_PRINT, DISPLAY_NO_VIEW, DISPLAY_VISIBLE};
use crate::{Attribute, Context, JsArray, JsResult, JsString, JsValue, NativeFunction, ObjectInitializer, js_string};

/// Install the host API once; live document properties continue reading each job's snapshot.
pub(crate) fn install(ctx: &mut Context) -> JsResult<()> {
    let globals: [(&str, usize, NativeFunction); 15] = [
        ("getField", 1, NativeFunction::from_fn_ptr(get_field)),
        ("getNthFieldName", 1, NativeFunction::from_fn_ptr(get_nth_field_name)),
        ("resetForm", 1, NativeFunction::from_fn_ptr(reset_form)),
        ("print", 1, NativeFunction::from_fn_ptr(print)),
        ("submitForm", 1, NativeFunction::from_fn_ptr(submit_form)),
        ("mailDoc", 1, NativeFunction::from_fn_ptr(noop)),
        ("calculateNow", 0, NativeFunction::from_fn_ptr(calculate_now)),
        ("getPageBox", 2, NativeFunction::from_fn_ptr(get_page_box)),
        ("AFSimple_Calculate", 2, NativeFunction::from_fn_ptr(af_simple_calculate)),
        ("syncAnnotScan", 0, NativeFunction::from_fn_ptr(noop)),
        ("dirty", 0, NativeFunction::from_fn_ptr(noop)),
        ("getTemplate", 1, NativeFunction::from_fn_ptr(get_template)),
        ("spawnPageFromTemplate", 5, NativeFunction::from_fn_ptr(spawn_page_from_template)),
        ("exportDataObject", 4, NativeFunction::from_fn_ptr(export_data_object)),
        ("getOCGs", 1, NativeFunction::from_fn_ptr(crate::ocg::get_ocgs)),
    ];
    for (name, len, f) in globals {
        ctx.register_global_callable(JsString::from(name), len, f)?;
    }
    let zg = function(ctx, NativeFunction::from_fn_ptr(zoom_get));
    let zs = function(ctx, NativeFunction::from_fn_ptr(zoom_set));

    let border = ObjectInitializer::new(ctx)
        .property(js_string!("s"), s("solid"), Attribute::all())
        .property(js_string!("d"), s("dashed"), Attribute::all())
        .property(js_string!("b"), s("beveled"), Attribute::all())
        .property(js_string!("i"), s("inset"), Attribute::all())
        .property(js_string!("u"), s("underline"), Attribute::all())
        .build();
    ctx.register_global_property(js_string!("border"), border, Attribute::CONFIGURABLE)?;
    let global = ctx.global_object();
    global.define_property_or_throw(
        js_string!("zoom"),
        boa_engine::property::PropertyDescriptor::builder().get(zg).set(zs).configurable(true).build(),
        ctx,
    )?;
    let rw = Attribute::CONFIGURABLE;
    let nf = function(ctx, NativeFunction::from_fn_ptr(num_fields));
    let pg = function(ctx, NativeFunction::from_fn_ptr(page_num_get));
    let ps = function(ctx, NativeFunction::from_fn_ptr(page_num_set));
    let xfa = host(ctx)?.borrow().doc.xfa;
    use boa_engine::property::PropertyDescriptor;
    global.define_property_or_throw(js_string!("numFields"), PropertyDescriptor::builder().get(nf).configurable(true), ctx)?;
    global.define_property_or_throw(js_string!("pageNum"), PropertyDescriptor::builder().get(pg).set(ps).configurable(true), ctx)?;
    for (name, getter) in [
        ("numPages", num_pages_get as fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>),
        ("documentFileName", document_file_name_get),
        ("info", document_info_get),
    ] {
        let getter = function(ctx, NativeFunction::from_fn_ptr(getter));
        global.define_property_or_throw(JsString::from(name), PropertyDescriptor::builder().get(getter).configurable(true), ctx)?;
    }
    // `this.templates`: every page template, as Template objects (#1429).
    let names: Vec<String> = host(ctx)?.borrow().doc.templates.iter().map(|(n, _)| n.clone()).collect();
    let templates: Vec<JsValue> = names.iter().map(|n| template_object(ctx, n).into()).collect();
    let templates = JsArray::from_iter(templates, ctx);
    ctx.register_global_property(js_string!("templates"), templates, rw)?;
    // XFA forms check both before they run: every document sees the XFA version, and only an
    // XFA form sees `xfa_installed`.
    ctx.register_global_property(js_string!("xfa_version"), JsValue::from(XFA_VERSION), rw)?;
    if xfa {
        ctx.register_global_property(js_string!("xfa_installed"), JsValue::from(true), rw)?;
    }

    let highlight_get = function(ctx, NativeFunction::from_fn_ptr(runtime_highlight));
    let highlight_set = function(ctx, NativeFunction::from_fn_ptr(set_runtime_highlight));
    let app = ObjectInitializer::new(ctx)
        .accessor(js_string!("runtimeHighlight"), Some(highlight_get), Some(highlight_set), rw)
        .function(NativeFunction::from_fn_ptr(alert), js_string!("alert"), 1)
        .function(NativeFunction::from_fn_ptr(beep), js_string!("beep"), 0)
        .function(NativeFunction::from_fn_ptr(crate::interaction::response), js_string!("response"), 1)
        .function(NativeFunction::from_fn_ptr(launch_url), js_string!("launchURL"), 2)
        .function(NativeFunction::from_fn_ptr(crate::interaction::popup_menu), js_string!("popUpMenuEx"), 0)
        .function(NativeFunction::from_fn_ptr(open_doc), js_string!("openDoc"), 1)
        .function(NativeFunction::from_fn_ptr(exec_menu_item), js_string!("execMenuItem"), 1)
        .function(NativeFunction::from_fn_ptr(crate::timers::set_time_out), js_string!("setTimeOut"), 2)
        .function(NativeFunction::from_fn_ptr(crate::timers::set_interval), js_string!("setInterval"), 2)
        .function(NativeFunction::from_fn_ptr(crate::timers::clear), js_string!("clearTimeOut"), 1)
        .function(NativeFunction::from_fn_ptr(crate::timers::clear), js_string!("clearInterval"), 1)
        .property(js_string!("viewerType"), s("Exchange-Pro"), Attribute::READONLY)
        .property(js_string!("viewerVariation"), s("Full"), Attribute::READONLY)
        .property(js_string!("viewerVersion"), JsValue::from(24.0), Attribute::READONLY)
        .property(js_string!("formsVersion"), JsValue::from(24.0), Attribute::READONLY)
        .property(js_string!("platform"), s(platform()), Attribute::READONLY)
        .property(js_string!("language"), s("ENU"), Attribute::READONLY)
        .build();
    ctx.register_global_property(js_string!("app"), app, rw)?;
    let util = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(printf), js_string!("printf"), 1)
        .function(NativeFunction::from_fn_ptr(printd), js_string!("printd"), 2)
        .function(NativeFunction::from_fn_ptr(printx), js_string!("printx"), 2)
        .function(NativeFunction::from_fn_ptr(scand), js_string!("scand"), 2)
        .build();
    ctx.register_global_property(js_string!("util"), util, rw)?;
    let console = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(println), js_string!("println"), 1)
        .function(NativeFunction::from_fn_ptr(noop), js_string!("show"), 0)
        .function(NativeFunction::from_fn_ptr(noop), js_string!("hide"), 0)
        .function(NativeFunction::from_fn_ptr(console_clear), js_string!("clear"), 0)
        .build();
    ctx.register_global_property(js_string!("console"), console, rw)?;
    let display = ObjectInitializer::new(ctx)
        .property(js_string!("visible"), DISPLAY_VISIBLE, Attribute::READONLY)
        .property(js_string!("hidden"), DISPLAY_HIDDEN, Attribute::READONLY)
        .property(js_string!("noPrint"), DISPLAY_NO_PRINT, Attribute::READONLY)
        .property(js_string!("noView"), DISPLAY_NO_VIEW, Attribute::READONLY)
        .build();
    ctx.register_global_property(js_string!("display"), display, rw)?;
    let color = color_object(ctx);
    ctx.register_global_property(js_string!("color"), color, rw)?;
    crate::source::install(ctx)?;
    Ok(())
}
