use super::model::{
    MAX_ALERTS, MAX_CONSOLE, MAX_DEPTH, MAX_EFFECTS, MAX_NODES, MAX_PAYLOAD, MAX_VALUE, XfaDoc, XfaEffect, XfaKind, XfaNode, clip, clip_value,
    effect_key, payload,
};
use std::sync::Arc;

use super::{Context, HashMap, JsResult, Message, RefCell, error};

/// One node of the flattened form, shared by the JavaScript and FormCalc engines. Its text is
/// shared (`Arc<str>`), so the copy each script starts from costs little: the scripts of one
/// event start from the same flattened form until it changes (see [`XHost::new`]).
#[derive(Clone)]
pub(crate) struct HNode {
    pub(crate) name: Arc<str>,
    pub(crate) som: Arc<str>,
    pub(crate) kind: XfaKind,
    pub(crate) value: String,
    pub(crate) numeric: bool,
    pub(crate) presence: Arc<str>,
    pub(crate) access: Arc<str>,
    pub(crate) repeatable: bool,
    pub(crate) occur_min: usize,
    pub(crate) occur_max: Option<usize>,
    pub(crate) index: usize,
    pub(crate) parent: Option<usize>,
    pub(crate) children: Arc<[usize]>,
    /// Removed by `removeInstance`: skipped everywhere.
    pub(crate) gone: bool,
    /// See [`XfaNode::formatted`]; dropped when a script sets the value, which it no longer shows.
    pub(crate) formatted: Option<Arc<str>>,
    /// See [`XfaNode::props`]; instances a script adds share their first instance's.
    pub(crate) props: std::sync::Arc<super::XfaProps>,
    /// A choice list's entries as a script's list methods leave them, one list per `<items>`;
    /// `None` while they are as the template lists them. The hook for PdfCraft's choice-list
    /// methods (`addItem`, `clearItems`; the Series 1 work, not on main yet), which will set it so
    /// that the `items` property reads (see [`super::props::list_entries`]) agree with them.
    /// Nothing sets it yet, so reads follow the template.
    pub(crate) items: Option<Vec<super::props::ItemList>>,
}

thread_local! {
    /// The form the last script on this thread started from, flattened: the next script of the
    /// event starts from a copy of it while the engine sends the same form.
    static BASE: std::cell::RefCell<Option<(Arc<XfaNode>, Vec<HNode>)>> = const { std::cell::RefCell::new(None) };
}

/// Let go of the form the scripts on this thread started from.
#[cfg(target_arch = "wasm32")]
pub(crate) fn forget_base() {
    BASE.with(|b| b.borrow_mut().take());
}

/// `root` flattened under a synthetic `form` node (index 0).
fn flattened(root: &XfaNode) -> Vec<HNode> {
    let mut nodes = vec![HNode {
        name: "form".into(),
        som: "".into(),
        kind: XfaKind::Form,
        value: String::new(),
        numeric: false,
        presence: "visible".into(),
        access: "open".into(),
        repeatable: false,
        occur_min: 0,
        occur_max: None,
        index: 0,
        parent: None,
        children: Arc::from([]),
        gone: false,
        formatted: None,
        props: Arc::default(),
        items: None,
    }];
    let _ = flatten(root, Some(0), &mut nodes, 1).map(|ci| {
        let _ = nodes.get_mut(0).map(|f| f.children = Arc::from([ci]));
    });
    nodes
}

/// The form as a script sees and changes it, with the effects it records.
pub(crate) struct XHost {
    pub(crate) nodes: Vec<HNode>,
    pub(crate) effects: Vec<XfaEffect>,
    pub(crate) console: Vec<String>,
    console_notices: Vec<&'static str>,
    pub(crate) doc: XfaDoc,
    pub(super) added: usize,
    /// Index of `this`.
    pub(crate) current: usize,
    /// Where the effect setting a property of an object is in `effects`, by (property, SOM):
    /// setting it again replaces that effect (the last value wins) unless something that
    /// depends on order (rows added or removed, a reset) came after it.
    set_at: HashMap<(u8, String), usize>,
    /// Effects before this index are behind an order-dependent effect.
    barrier: usize,
    alerts: usize,
    dropped_effects: usize,
    clipped_values: usize,
    dropped_alerts: usize,
    dropped_console: usize,
    /// Bytes of text kept in effects, console lines and values written, against [`MAX_PAYLOAD`].
    kept: usize,
    dropped_bytes: usize,
    /// What the script wrote to property objects, by (node, property path): read back later in
    /// the run, applied nowhere yet. Charged against [`MAX_PAYLOAD`].
    pub(crate) prop_writes: super::props::PropWrites,
    /// Attributes written to a property past [`super::props::MAX_WRITTEN_ATTRS`], left out.
    pub(super) dropped_prop_writes: usize,
    /// Bytes of edges and corners copied when a script reached sides a border doesn't list,
    /// against [`super::props::MAX_COPIED`].
    pub(super) copied: usize,
}

impl XHost {
    /// The host for a script on `root` (the template's root subform), with `this` at the node
    /// named by `target`. `xfa.form` is a synthetic root whose child is the root subform.
    /// With `reuse`, the flattened form is kept on this thread for the next script given the
    /// same `root` (the scripts of one event, [`crate::xfa_session`]).
    pub(crate) fn new(root: Arc<XfaNode>, reuse: bool, target: &str, doc: &XfaDoc) -> XHost {
        let nodes = if !reuse {
            flattened(&root)
        } else {
            BASE.with(|b| {
                let mut b = b.borrow_mut();
                match b.as_ref() {
                    Some((r, nodes)) if Arc::ptr_eq(r, &root) => nodes.clone(),
                    _ => {
                        let nodes = flattened(&root);
                        *b = Some((root, nodes.clone()));
                        nodes
                    }
                }
            })
        };
        let current = nodes.iter().position(|n| &*n.som == target && n.kind != XfaKind::Form).unwrap_or(1.min(nodes.len().saturating_sub(1)));
        XHost {
            nodes,
            effects: Vec::new(),
            console: Vec::new(),
            console_notices: Vec::new(),
            doc: doc.clone(),
            added: 0,
            current,
            set_at: HashMap::new(),
            barrier: 0,
            alerts: 0,
            dropped_effects: 0,
            clipped_values: 0,
            dropped_alerts: 0,
            dropped_console: 0,
            kept: 0,
            dropped_bytes: 0,
            prop_writes: super::props::PropWrites::new(),
            dropped_prop_writes: 0,
            copied: 0,
        }
    }

    /// Room for `bytes` more bytes of kept text: charged when there is, a drop counted when not.
    pub(super) fn room(&mut self, bytes: usize) -> bool {
        match self.kept.checked_add(bytes).filter(|k| *k <= MAX_PAYLOAD) {
            Some(k) => {
                self.kept = k;
                true
            }
            None => {
                self.dropped_bytes = self.dropped_bytes.saturating_add(1);
                false
            }
        }
    }

    /// Record an effect: values, presence and access set again on the same object replace the
    /// earlier one; past [`MAX_EFFECTS`] (or [`MAX_ALERTS`] message boxes, or [`MAX_PAYLOAD`]
    /// bytes of text) effects are counted and dropped.
    pub(crate) fn push(&mut self, e: XfaEffect) {
        let e = self.clip_effect(e);
        if self.room(payload(&e)) {
            self.record(e);
        }
    }

    /// Room for `e`, which holds `bytes` of text, charged now: a change to the snapshot is made
    /// only when the effect that applies it will be kept, so a script never sees a change its
    /// effects leave out. An effect that replaces an earlier one needs no new slot. A drop is
    /// counted when there is no room.
    pub(super) fn reserve(&mut self, e: &XfaEffect, bytes: usize) -> bool {
        let replaces = effect_key(e).and_then(|k| self.set_at.get(&k)).is_some_and(|&at| at >= self.barrier && at < self.effects.len());
        if !replaces && self.effects.len() >= MAX_EFFECTS {
            self.dropped_effects += 1;
            return false;
        }
        self.room(bytes)
    }

    /// Set the presence or access of node `i` to what `e` (a [`XfaEffect::SetPresence`] or
    /// [`XfaEffect::SetAccess`]) says, in the snapshot only when the effect is kept.
    pub(crate) fn set_state(&mut self, i: usize, e: XfaEffect) {
        if self.removed(i) || !self.reserve(&e, payload(&e)) {
            return;
        }
        let _ = self.nodes.get_mut(i).map(|n| match &e {
            XfaEffect::SetPresence { presence, .. } => n.presence = presence.as_str().into(),
            XfaEffect::SetAccess { access, .. } => n.access = access.as_str().into(),
            _ => {}
        });
        self.record(e);
    }

    /// `e` with its text cut to the lengths an effect keeps.
    fn clip_effect(&mut self, e: XfaEffect) -> XfaEffect {
        match e {
            XfaEffect::MessageBox(m) => XfaEffect::MessageBox(Message { text: clip(m.text), title: m.title.map(clip), ..m }),
            XfaEffect::LaunchUrl(u) => XfaEffect::LaunchUrl(clip(u)),
            XfaEffect::SetFocus(s) => XfaEffect::SetFocus(clip(s)),
            XfaEffect::ResetData(names) => XfaEffect::ResetData(names.into_iter().map(clip).collect()),
            XfaEffect::SetValue { som, value } => {
                let (value, cut) = clip_value(value);
                if cut {
                    self.clipped_values += 1;
                }
                XfaEffect::SetValue { som, value }
            }
            other => other,
        }
    }

    /// Keep `e`, whose bytes are already charged, against the count limits.
    pub(super) fn record(&mut self, e: XfaEffect) {
        if let Some(key) = effect_key(&e) {
            if let Some(&at) = self.set_at.get(&key)
                && at >= self.barrier
                && let Some(slot) = self.effects.get_mut(at)
            {
                *slot = e;
                return;
            }
            if self.effects.len() >= MAX_EFFECTS {
                self.dropped_effects += 1;
                return;
            }
            self.set_at.insert(key, self.effects.len());
            self.effects.push(e);
            return;
        }
        if matches!(e, XfaEffect::MessageBox(_)) {
            if self.alerts >= MAX_ALERTS {
                self.dropped_alerts += 1;
                return;
            }
            self.alerts += 1;
        }
        if self.effects.len() >= MAX_EFFECTS {
            self.dropped_effects += 1;
            return;
        }
        if matches!(e, XfaEffect::AddInstance { .. } | XfaEffect::RemoveInstance { .. } | XfaEffect::MoveInstance { .. } | XfaEffect::ResetData(_)) {
            self.barrier = self.effects.len() + 1;
        }
        self.effects.push(e);
    }

    pub(crate) fn print(&mut self, line: String) {
        if self.console.len() >= MAX_CONSOLE + self.console_notices.len() {
            self.dropped_console += 1;
        } else if self.room(line.len()) {
            self.console.push(line);
        }
    }

    /// Record a host notice in the console without charging the script's console or byte budgets.
    pub(crate) fn notice(&mut self, msg: &'static str) {
        if !self.console_notices.contains(&msg) {
            self.console.push(msg.to_string());
            self.console_notices.push(msg);
        }
    }

    /// What the limits left out.
    pub(crate) fn notes(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.dropped_effects > 0 {
            out.push(format!("the script made more than {MAX_EFFECTS} changes; {} more were left out", self.dropped_effects));
        }
        if self.dropped_alerts > 0 {
            out.push(format!("the script showed more than {MAX_ALERTS} messages; {} more were left out", self.dropped_alerts));
        }
        if self.dropped_console > 0 {
            out.push(format!("the script printed more than {MAX_CONSOLE} console lines; {} more were left out", self.dropped_console));
        }
        if self.dropped_bytes > 0 {
            out.push(format!("the script's changes and output passed {} MiB of text; {} more were left out", MAX_PAYLOAD >> 20, self.dropped_bytes));
        }
        if self.clipped_values > 0 {
            out.push(format!("the script set {} value(s) longer than {MAX_VALUE} characters; they were cut", self.clipped_values));
        }
        if self.dropped_prop_writes > 0 {
            out.push(format!(
                "the script wrote more than {} attributes to one property; {} more were left out",
                super::props::MAX_WRITTEN_ATTRS,
                self.dropped_prop_writes
            ));
        }
        out
    }

    /// Whether node `i` or one of its ancestors was removed by `removeInstance`. A reference a
    /// script kept keeps the removed row's SOM, which now names the row that moved up into its
    /// place, so nothing may be written through it.
    pub(crate) fn removed(&self, i: usize) -> bool {
        std::iter::successors(self.nodes.get(i), |n| n.parent.and_then(|p| self.nodes.get(p))).any(|n| n.gone)
    }

    /// Give node `i` the value `text` when it is a field or exclusion group (nothing else
    /// holds a value; writing one into a subform would put text where another viewer expects
    /// a data group). Returns whether it was.
    pub(crate) fn set_value(&mut self, i: usize, text: String) -> bool {
        let Some(n) = self.nodes.get(i) else { return false };
        if self.removed(i) || !matches!(n.kind, XfaKind::Field | XfaKind::ExclGroup) {
            return false;
        }
        let som = n.som.to_string();
        // Cut here, not only in the effect: later reads in the script see what is saved, and
        // the snapshot stays bounded however often a long value is written.
        let (text, cut) = clip_value(text);
        if cut {
            self.clipped_values += 1;
        }
        // The snapshot's copy and the effect's are charged together, before either is kept:
        // past the byte budget or the effect cap the write is left out of both.
        let effect = XfaEffect::SetValue { som, value: text.clone() };
        if !self.reserve(&effect, text.len().saturating_add(payload(&effect))) {
            return true;
        }
        let _ = self.nodes.get_mut(i).map(|n| {
            n.value = text;
            n.formatted = None;
        });
        self.record(effect);
        true
    }
}

pub(super) type Shared = RefCell<XHost>;

/// The form host of the script running in `ctx`.
pub(super) fn host(ctx: &Context) -> JsResult<&Shared> {
    ctx.get_data::<Shared>().ok_or_else(|| error("the XFA script host is not set up"))
}

/// The snapshot `n` and its descendants flattened into `out` under `parent` (to [`MAX_DEPTH`]
/// and [`MAX_NODES`]): the index of `n`'s node, `None` past the limits.
fn flatten(n: &XfaNode, parent: Option<usize>, out: &mut Vec<HNode>, depth: usize) -> Option<usize> {
    if depth > MAX_DEPTH || out.len() >= MAX_NODES {
        return None;
    }
    let idx = out.len();
    out.push(HNode {
        name: n.name.as_str().into(),
        som: n.som.as_str().into(),
        kind: n.kind.unwrap_or(XfaKind::Subform),
        value: n.value.clone(),
        numeric: n.numeric,
        presence: if n.presence.is_empty() { "visible".into() } else { n.presence.as_str().into() },
        access: if n.access.is_empty() { "open".into() } else { n.access.as_str().into() },
        repeatable: n.repeatable,
        occur_min: n.occur_min,
        occur_max: n.occur_max,
        index: n.index,
        parent,
        children: Arc::from([]),
        gone: false,
        formatted: n.formatted.as_deref().map(Arc::from),
        props: Arc::clone(&n.props),
        items: None,
    });
    let mut kids = Vec::new();
    for c in &n.children {
        if let Some(ci) = flatten(c, Some(idx), out, depth + 1) {
            kids.push(ci);
        }
    }
    let _ = out.get_mut(idx).map(|h| h.children = kids.into());
    Some(idx)
}

#[cfg(test)]
mod fork_tests;

#[cfg(test)]
mod cov_tests {
    use super::*;
    use crate::formcalc::run_formcalc;
    use crate::xfa::{XfaEvent, XfaProp, XfaProps, run_xfa};

    fn sample_form() -> XfaNode {
        let border_prop = XfaProp {
            tag: "border".into(),
            attrs: vec![],
            text: None,
            children: vec![XfaProp { tag: "edge".into(), attrs: vec![], text: None, children: vec![] }],
        };
        let mut a = XfaNode {
            name: "a".into(),
            som: "form[0].a[0]".into(),
            kind: Some(XfaKind::Field),
            value: "10".into(),
            numeric: true,
            props: Arc::new(XfaProps { attrs: vec![], elements: vec![border_prop] }),
            ..Default::default()
        };
        a.presence = "visible".into();
        let row0 = XfaNode {
            name: "row".into(),
            som: "form[0].row[0]".into(),
            kind: Some(XfaKind::Subform),
            repeatable: true,
            occur_min: 1,
            occur_max: Some(5),
            index: 0,
            ..Default::default()
        };
        let row1 = XfaNode {
            name: "row".into(),
            som: "form[0].row[1]".into(),
            kind: Some(XfaKind::Subform),
            repeatable: true,
            occur_min: 1,
            occur_max: Some(5),
            index: 1,
            ..Default::default()
        };
        XfaNode { name: "form".into(), som: "form[0]".into(), kind: Some(XfaKind::Subform), children: vec![a, row0, row1], ..Default::default() }
    }

    #[test]
    fn cov_xfa_host_nodes_instances_props_and_formcalc() {
        let root = sample_form();
        let doc = XfaDoc::default();

        // host.rs:223 — clip_effect clipping SetValue > MAX_VALUE
        let mut h = XHost::new(Arc::new(root.clone()), false, "form[0]", &doc);
        h.push(XfaEffect::SetValue { som: "form[0].a[0]".into(), value: "x".repeat(MAX_VALUE + 10) });
        assert_eq!(h.clipped_values, 1);
        // A value within the limit is kept whole and not counted.
        h.push(XfaEffect::SetValue { som: "form[0].a[0]".into(), value: "short".into() });
        assert_eq!(h.clipped_values, 1);

        // nodes.rs:130 — resolve_som("parent") on root node 0 (parent is None)
        assert!(super::super::nodes::resolve_som(&h, 0, "parent").is_empty());

        // instances.rs:64 (JS removeInstance(-1)), props.rs:530 (raw_source child with text=None),
        // props.rs:1388 (setAttribute with empty name)
        let ev = XfaEvent { activity: "click".into(), target: "form[0]".into(), ..Default::default() };
        let out = run_xfa("_row.removeInstance(-1); a.border.rawValue; a.border.setAttribute('v', '');", &ev, &doc, &root, crate::Limits::default());
        assert_eq!(out.error, None);

        // formcalc: access.rs:47 (duplicate node in gather: row[*]),
        // access.rs:216 (ident matching multiple siblings: row),
        // builtins.rs:448 (IPmt with first=2 skipping period 1),
        // eval.rs:363, 376, 438, 444, 478 (negative removeInstance/setInstances/count, bogus presence/access)
        let fc = r#"
            var s = Sum(a, a)
            var r = row
            var star = row[*]
            var ip = IPmt(1000, 0.05, 100, 2, 1)
            _row.removeInstance(-1)
            _row.setInstances(-1)
            _row.count = -1
            a.presence = "bogus"
            a.access = "bogus"
            s
        "#;
        let out_fc = run_formcalc(fc, &ev, &doc, &root, crate::Limits::default());
        assert_eq!(out_fc.error, None);
        assert_eq!(out_fc.result.as_deref(), Some("20"));
    }
}
