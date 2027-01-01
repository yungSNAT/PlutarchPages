//! The form as scripts see it (XFA 3.3 part 6): the instance tree with values and presence, the
//! events a template declares, the presence overrides scripts make (kept in the PDF so they
//! survive undo and reopening), and laying the form out again after scripts changed it.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use pdfcraft_cos::{Dict, Document, Object, PdfString};

use crate::data::{DataNode, data_path, parse_datasets};
use crate::model::{Access, Field, Node, Presence, Props, Script, SomIndices, Template};
use crate::{Report, XfaError};

/// Private key on the AcroForm: presence scripts set, by SOM path.
pub const OVERRIDES_KEY: &[u8] = b"PCXfaOverrides";

const MAX_DEPTH: usize = 64;
const MAX_EVENTS: usize = 20_000;
/// Most `/Fields` and `/Kids` entries [`fields_by_som`] looks at in all: fields already read, and
/// entries that are not references, included.
const MAX_FIELD_STEPS: usize = 1 << 20;
/// Most bytes of script the events hold together: each instance of a repeated subform holds its
/// own copy, so a long script repeated many times stops here (as much as the XFA packets hold).
pub(crate) const MAX_EVENT_SCRIPT_BYTES: usize = 64 << 20;
/// Most objects of the live form built (the scripting engine's snapshot holds as many):
/// nested repeating subforms multiply, so the walk stops here and says so.
pub const MAX_FORM_NODES: usize = 200_000;
const MAX_OVERRIDES: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Subform,
    Field,
    ExclGroup,
    Draw,
    Area,
}

/// One object of the live form.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FormNode {
    pub name: String,
    pub som: String,
    pub kind: Option<NodeKind>,
    pub value: String,
    pub numeric: bool,
    pub presence: String,
    pub access: String,
    pub repeatable: bool,
    pub occur_min: usize,
    pub occur_max: Option<usize>,
    pub index: usize,
    pub children: Vec<FormNode>,
    /// Fields: the display picture (see [`Field::display_picture`]), for `formattedValue`.
    pub display_picture: Option<String>,
    /// The object's attributes and property elements as the template gives them, for scripts to
    /// read: shared with the template and every other instance of the object, never copied.
    pub props: Arc<Props>,
}

/// A script the template runs for an event of one node instance.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptEvent {
    pub som: String,
    /// `initialize`, `calculate`, `validate`, `click`, `change`, `exit`, …
    pub activity: String,
    pub script: String,
    pub formcalc: bool,
    /// Validate scripts: the message shown when they fail.
    pub message: Option<String>,
}

/// The live form as [`form_tree`] builds it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveForm {
    /// The root subform's instance tree.
    pub root: FormNode,
    /// Every scripted event, in document order.
    pub events: Vec<ScriptEvent>,
    /// The form was larger than [`MAX_FORM_NODES`] objects (or [`MAX_EVENTS`] events, or
    /// [`MAX_EVENT_SCRIPT_BYTES`] of their scripts): what is past that was left out.
    pub truncated: bool,
}

/// What scripts changed about the template's objects, by SOM path.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overrides {
    pub presence: BTreeMap<String, String>,
    pub access: BTreeMap<String, String>,
}

impl Overrides {
    pub fn is_empty(&self) -> bool {
        self.presence.is_empty() && self.access.is_empty()
    }
}

fn presence_name(p: Presence) -> &'static str {
    match p {
        Presence::Visible => "visible",
        Presence::Invisible => "invisible",
        Presence::Hidden => "hidden",
        Presence::Inactive => "inactive",
    }
}

fn access_name(a: Access) -> &'static str {
    match a {
        Access::Open => "open",
        Access::ReadOnly => "readOnly",
        Access::Protected => "protected",
        Access::NonInteractive => "nonInteractive",
    }
}

fn acroform(doc: &Document) -> Option<(Option<pdfcraft_cos::ObjRef>, Dict)> {
    let root = doc.root()?;
    let catalog = doc.get(root);
    let o = catalog.as_dict()?.get(b"AcroForm")?.clone();
    let d = doc.resolve(&o).as_dict().cloned()?;
    Some((o.as_ref(), d))
}

/// The overrides the document carries.
pub fn overrides(doc: &Document) -> Overrides {
    let mut out = Overrides::default();
    let Some((_, acro)) = acroform(doc) else { return out };
    let Some(o) = acro.get(OVERRIDES_KEY).map(|o| doc.resolve(o)) else { return out };
    let Some(d) = o.as_dict() else { return out };
    for (which, map) in [(&b"Presence"[..], &mut out.presence), (&b"Access"[..], &mut out.access)] {
        if let Some(m) = d.get(which).map(|m| doc.resolve(m))
            && let Some(m) = m.as_dict()
        {
            for (k, v) in m.iter().take(MAX_OVERRIDES) {
                if let Some(v) = v.as_string() {
                    map.insert(String::from_utf8_lossy(k).into_owned(), v.to_text());
                }
            }
        }
    }
    out
}

/// Store `ov` in the document (none: the key is removed).
pub fn set_overrides(doc: &mut Document, ov: &Overrides) -> Result<(), XfaError> {
    let Some(root) = doc.root() else { return Ok(()) };
    let Some((acro_ref, mut acro)) = acroform(doc) else { return Ok(()) };
    if ov.is_empty() {
        acro.remove(OVERRIDES_KEY);
    } else {
        let mut d = Dict::new();
        for (which, map) in [("Presence", &ov.presence), ("Access", &ov.access)] {
            if map.is_empty() {
                continue;
            }
            let mut m = Dict::new();
            for (k, v) in map.iter().take(MAX_OVERRIDES) {
                m.set(k.as_bytes().to_vec(), Object::String(PdfString::text(v)));
            }
            d.set(which.as_bytes().to_vec(), Object::Dict(m));
        }
        acro.set(OVERRIDES_KEY.to_vec(), Object::Dict(d));
    }
    match acro_ref {
        Some(r) => doc.set(r, Object::Dict(acro)),
        None => doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(acro)))?,
    }
    Ok(())
}

fn child_som(parent: &str, name: Option<&str>, index: usize) -> String {
    match name {
        Some(n) if !parent.is_empty() => format!("{parent}.{n}[{index}]"),
        Some(n) => format!("{n}[{index}]"),
        None => parent.to_string(),
    }
}

struct Walker<'a> {
    /// For data paths (areas are not data scopes).
    tpl: &'a Template,
    data: Option<&'a DataNode>,
    ov: &'a Overrides,
    events: Vec<ScriptEvent>,
    /// An unnamed inactive template container cannot be reactivated through a SOM override:
    /// it shares its parent's path. Its scripts must not be recorded against that parent.
    suppress_events: bool,
    /// Bytes of script the events hold.
    script_bytes: usize,
    /// Objects built so far.
    nodes: usize,
    truncated: bool,
}

impl Walker<'_> {
    /// Count one more object; false once the budget is spent.
    fn take(&mut self) -> bool {
        if self.nodes >= MAX_FORM_NODES {
            self.truncated = true;
            return false;
        }
        self.nodes += 1;
        true
    }

    /// Record the scripts of the object at `som` as events: each non-empty event script, then its
    /// calculate and validate scripts (the validate one with `message`). Once [`MAX_EVENTS`] events
    /// or [`MAX_EVENT_SCRIPT_BYTES`] of their scripts are recorded, nothing more is and the form is
    /// marked truncated.
    fn push_events(&mut self, som: &str, scripts: &[Script], calculate: Option<&Script>, validate: Option<&Script>, message: Option<&str>) {
        if self.suppress_events {
            return;
        }
        let all = scripts
            .iter()
            .map(|s| (s, s.activity.as_str(), None))
            .chain(calculate.map(|c| (c, "calculate", None)))
            .chain(validate.map(|v| (v, "validate", message)));
        for (s, activity, message) in all {
            if s.text.trim().is_empty() {
                continue;
            }
            if self.events.len() >= MAX_EVENTS {
                self.truncated = true;
                return;
            }
            match self.script_bytes.checked_add(s.text.len()).filter(|n| *n <= MAX_EVENT_SCRIPT_BYTES) {
                Some(n) => self.script_bytes = n,
                None => {
                    self.truncated = true;
                    return;
                }
            }
            self.events.push(ScriptEvent {
                som: som.to_string(),
                activity: activity.to_string(),
                script: s.text.clone(),
                formcalc: s.formcalc,
                message: message.map(str::to_string),
            });
        }
    }

    /// The presence of the object named `name` at `som`: a script's, or else the template's. An
    /// unnamed object shares its parent's SOM path, so a presence set there is not its own.
    fn presence(&self, name: Option<&str>, som: &str, p: Presence) -> String {
        name.and_then(|_| self.ov.presence.get(som)).cloned().unwrap_or_else(|| presence_name(p).to_string())
    }

    /// The access of the object at `som`: a script's, or else the template's `a`.
    fn access(&self, som: &str, a: Access) -> String {
        self.ov.access.get(som).cloned().unwrap_or_else(|| access_name(a).to_string())
    }

    /// The live node of field `f`, child `index` of `parent_som`, with its scripts recorded. In an
    /// exclusion group (`radio` is the group's selected value) its value is its on value when picked,
    /// else empty; elsewhere it is its data value (as saved, as scripts read it) or its template default.
    fn field(&mut self, f: &Field, parent_som: &str, index: usize, radio: Option<&str>) -> FormNode {
        let som = child_som(parent_som, f.common.name.as_deref().or(Some("field")), index);
        let data_value = self.data.and_then(|d| d.value_at(&data_path(self.tpl, &som))).map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        let value = match (radio, data_value) {
            // A radio button's value is its on value when the group picked it.
            (Some(selected), _) => {
                let on = f.items.first().cloned().unwrap_or_default();
                if selected == on { on } else { String::new() }
            }
            (None, Some(v)) => f.saved_value(&Walker::as_scripts_read(f, &v)),
            (None, None) => f.value.plain().map(|v| f.saved_value(v.trim())).unwrap_or_default(),
        };
        self.push_events(&som, &f.scripts, f.calculate.as_ref(), f.validate.as_ref(), f.validate_message.as_deref());
        FormNode {
            name: f.common.name.clone().unwrap_or_else(|| "field".into()),
            som: som.clone(),
            kind: Some(NodeKind::Field),
            value,
            numeric: f.numeric,
            presence: self.presence(Some("field"), &som, f.common.presence),
            access: self.access(&som, f.access),
            repeatable: false,
            occur_min: 1,
            occur_max: Some(1),
            index,
            children: Vec::new(),
            display_picture: f.display_picture.clone(),
            props: Arc::clone(&f.common.props),
        }
    }

    /// A value the data holds as scripts read it: a date the field's data picture writes in
    /// another form (`20261018`) is the ISO date (`2026-10-18`) another viewer gives scripts as
    /// `rawValue`. Other values, and dates that don't match the picture, are as they are.
    fn as_scripts_read(f: &Field, v: &str) -> String {
        crate::data::data_to_iso(v, crate::data::data_date_letters(f).as_deref())
    }

    /// What [`Self::field`] gives a field outside an exclusion group: its data value (as saved,
    /// as scripts read it) or its template default.
    fn plain_field_value(tpl: &Template, data: Option<&DataNode>, f: &Field, som: &str) -> String {
        let data_value = data.and_then(|d| d.value_at(&data_path(tpl, som))).map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        match data_value {
            Some(v) => f.saved_value(&Walker::as_scripts_read(f, &v)),
            None => f.value.plain().map(|v| f.saved_value(v.trim())).unwrap_or_default(),
        }
    }

    /// The live nodes of `nodes`, the children of `parent_som`, with their scripts recorded: one per
    /// instance of a repeating subform (what the data holds, else its initial count). Nothing past
    /// [`MAX_DEPTH`] is built, and building stops once the object budget is spent.
    fn children(&mut self, nodes: &[Node], parent_som: &str, depth: usize) -> Vec<FormNode> {
        let mut out = Vec::new();
        if depth > MAX_DEPTH {
            return out;
        }
        let sibs = SomIndices::of(nodes);
        for (i, n) in nodes.iter().enumerate() {
            if !self.take() {
                break;
            }
            let sib = sibs.at(i);
            match n {
                Node::Subform(sf) => {
                    let from_data = match (&sf.common.name, self.data) {
                        (Some(name), Some(d)) if sf.occur.max != Some(1) => d.count(&data_path(self.tpl, parent_som), name),
                        _ => 0,
                    };
                    let instances = crate::layout::instance_count(&sf.occur, from_data);
                    for k in 0..instances {
                        // The first instance was counted above.
                        if k > 0 && !self.take() {
                            break;
                        }
                        let index = sib + k;
                        let som = child_som(parent_som, sf.common.name.as_deref(), index);
                        let suppress = self.suppress_events;
                        self.suppress_events |= sf.common.name.is_none() && sf.common.presence == Presence::Inactive;
                        self.push_events(&som, &sf.scripts, None, None, None);
                        let children = self.children(&sf.children, &som, depth + 1);
                        self.suppress_events = suppress;
                        out.push(FormNode {
                            name: sf.common.name.clone().unwrap_or_else(|| "#subform".into()),
                            som: som.clone(),
                            kind: Some(NodeKind::Subform),
                            value: String::new(),
                            numeric: false,
                            presence: self.presence(sf.common.name.as_deref(), &som, sf.common.presence),
                            access: "open".into(),
                            repeatable: sf.occur.max != Some(1),
                            occur_min: sf.occur.min,
                            occur_max: sf.occur.max,
                            index,
                            children,
                            display_picture: None,
                            props: Arc::clone(&sf.common.props),
                        });
                    }
                }
                Node::Area(a) => {
                    let som = child_som(parent_som, a.common.name.as_deref(), sib);
                    let suppress = self.suppress_events;
                    self.suppress_events |= a.common.name.is_none() && a.common.presence == Presence::Inactive;
                    let children = self.children(&a.children, &som, depth + 1);
                    self.suppress_events = suppress;
                    out.push(FormNode {
                        name: a.common.name.clone().unwrap_or_else(|| "#area".into()),
                        som: som.clone(),
                        kind: Some(NodeKind::Area),
                        presence: self.presence(a.common.name.as_deref(), &som, a.common.presence),
                        access: "open".into(),
                        occur_min: 1,
                        occur_max: Some(1),
                        index: sib,
                        children,
                        props: Arc::clone(&a.common.props),
                        ..Default::default()
                    });
                }
                Node::Field(f) => out.push(self.field(f, parent_som, sib, None)),
                Node::Draw(d) => {
                    let som = child_som(parent_som, d.common.name.as_deref(), sib);
                    out.push(FormNode {
                        name: d.common.name.clone().unwrap_or_else(|| "draw".into()),
                        som: som.clone(),
                        kind: Some(NodeKind::Draw),
                        value: d.value.plain().unwrap_or_default(),
                        props: Arc::clone(&d.common.props),
                        presence: self.presence(d.common.name.as_deref(), &som, d.common.presence),
                        access: "open".into(),
                        occur_min: 1,
                        occur_max: Some(1),
                        index: sib,
                        ..Default::default()
                    });
                }
                Node::ExclGroup(g) => {
                    let som = child_som(parent_som, g.common.name.as_deref().or(Some("group")), sib);
                    let selected =
                        self.data.and_then(|d| d.text_at(&data_path(self.tpl, &som))).map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
                    self.push_events(&som, &g.scripts, None, None, None);
                    let fields: Vec<Node> = g.fields.iter().map(|f| Node::Field(Box::new(f.clone()))).collect();
                    let fsibs = SomIndices::of(&fields);
                    let mut children = Vec::new();
                    for (fi, f) in g.fields.iter().enumerate() {
                        if !self.take() {
                            break;
                        }
                        children.push(self.field(f, &som, fsibs.at(fi), Some(selected.as_deref().unwrap_or(""))));
                    }
                    out.push(FormNode {
                        name: g.common.name.clone().unwrap_or_else(|| "group".into()),
                        som: som.clone(),
                        kind: Some(NodeKind::ExclGroup),
                        value: selected.unwrap_or_default(),
                        presence: self.presence(Some("group"), &som, g.common.presence),
                        access: "open".into(),
                        occur_min: 1,
                        occur_max: Some(1),
                        index: sib,
                        children,
                        props: Arc::clone(&g.common.props),
                        ..Default::default()
                    });
                }
            }
        }
        out
    }
}

/// The live form: the root subform's instance tree (values from `data`, presence and access
/// from the template and `ov`) and every scripted event, in document order, within
/// [`MAX_FORM_NODES`] objects.
pub fn form_tree(tpl: &Template, data: Option<&DataNode>, ov: &Overrides) -> LiveForm {
    form_tree_paged(tpl, data, ov, &HashMap::new())
}

/// [`form_tree`] for a laid-out form whose page areas made `uses` pages each, by name
/// ([`page_area_uses`]): the master content of each of those pages is a node of its own
/// (`master[0]`, `master[1]`, …), as the layout names its fields, so a button repeated on every
/// page runs its click script as itself. A page area not in `uses` gets one node.
pub fn form_tree_paged(tpl: &Template, data: Option<&DataNode>, ov: &Overrides, uses: &HashMap<String, usize>) -> LiveForm {
    let mut w = Walker { tpl, data, ov, events: Vec::new(), suppress_events: false, script_bytes: 0, nodes: 0, truncated: false };
    let root = Node::Subform(Box::new(tpl.root.clone()));
    let mut nodes = w.children(std::slice::from_ref(&root), "", 0);
    let mut root_node = nodes.pop().unwrap_or_default();
    // Page masters' fields (Print and Save buttons, page numbers) belong to the layout model
    // in XFA; they hang off the root here, under their page area's name, one node per page made
    // from it, as the layouter names them, so their click scripts can run.
    if let Some(ps) = &tpl.root.page_set {
        let mut area_counts: HashMap<&str, usize> = HashMap::new();
        for a in &ps.areas {
            if let Some(n) = a.name.as_deref() {
                *area_counts.entry(n).or_insert(0) += 1;
            }
        }
        for (i, area) in ps.areas.iter().enumerate() {
            // A name two areas share stays one node: its pages can't be told apart by it.
            let unique = area.name.as_deref().is_some_and(|n| area_counts.get(n) == Some(&1));
            let pages = match &area.name {
                Some(n) if unique => uses.get(n).copied().unwrap_or(1).clamp(1, crate::layout::MAX_PAGES),
                _ => 1,
            };
            for page in 0..pages {
                let som = area.name.clone().map(|n| format!("{n}[{page}]")).unwrap_or_else(|| format!("#pageArea[{i}]"));
                let children = w.children(&area.items, &som, 1);
                if children.is_empty() {
                    break;
                }
                root_node.children.push(FormNode {
                    name: area.name.clone().unwrap_or_else(|| "#pageArea".into()),
                    som,
                    kind: Some(NodeKind::Area),
                    presence: "visible".into(),
                    access: "open".into(),
                    occur_min: 1,
                    occur_max: Some(1),
                    index: page,
                    children,
                    ..Default::default()
                });
            }
        }
    }
    LiveForm { root: root_node, events: w.events, truncated: w.truncated }
}

/// Does the template declare any script (an event, calculation or validation)? Forms without
/// one need no live form and run nothing.
pub fn has_scripts(tpl: &Template) -> bool {
    /// Is any of `s` a non-blank script?
    fn any(s: &[Script]) -> bool {
        s.iter().any(|s| !s.text.trim().is_empty())
    }
    /// Has field `f` an event, calculate or validate script?
    fn field(f: &Field) -> bool {
        any(&f.scripts) || [&f.calculate, &f.validate].into_iter().flatten().any(|s| !s.text.trim().is_empty())
    }
    /// Has any object among `nodes` (and their containers, `depth` levels down) a script?
    fn walk(nodes: &[Node], depth: usize) -> bool {
        depth <= MAX_DEPTH
            && nodes.iter().any(|n| match n {
                Node::Subform(sf) => any(&sf.scripts) || walk(&sf.children, depth + 1),
                Node::Area(a) => walk(&a.children, depth + 1),
                Node::Field(f) => field(f),
                Node::ExclGroup(g) => any(&g.scripts) || g.fields.iter().any(field),
                Node::Draw(_) => false,
            })
    }
    any(&tpl.root.scripts) || walk(&tpl.root.children, 1) || tpl.root.page_set.as_ref().is_some_and(|ps| ps.areas.iter().any(|a| walk(&a.items, 1)))
}

/// Does any field of the template (in the body, an exclusion group or a master page) have an
/// `enter` or `exit` script? Forms without one have nothing to run when the focus moves.
pub fn has_focus_scripts(tpl: &Template) -> bool {
    /// Has field `f` a non-blank enter or exit script?
    fn field(f: &Field) -> bool {
        f.scripts.iter().any(|s| matches!(s.activity.as_str(), "enter" | "exit") && !s.text.trim().is_empty())
    }
    /// Has any field among `nodes` (and their containers, `depth` levels down) one?
    fn walk(nodes: &[Node], depth: usize) -> bool {
        depth <= MAX_DEPTH
            && nodes.iter().any(|n| match n {
                Node::Subform(sf) => walk(&sf.children, depth + 1),
                Node::Area(a) => walk(&a.children, depth + 1),
                Node::Field(f) => field(f),
                Node::ExclGroup(g) => g.fields.iter().any(field),
                Node::Draw(_) => false,
            })
    }
    walk(&tpl.root.children, 1) || tpl.root.page_set.as_ref().is_some_and(|ps| ps.areas.iter().any(|a| walk(&a.items, 1)))
}

/// Set the presence `ov` gives each of `nodes` (children of `parent_som`) and their descendants,
/// down to [`MAX_DEPTH`], and the access it gives a field outside an exclusion group. An unnamed
/// draw, area or subform shares its parent's SOM path, so it takes no override of its own.
pub(crate) fn apply_overrides_to(nodes: &mut [Node], parent_som: &str, ov: &Overrides, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    let sibs = SomIndices::of(nodes);
    for (i, n) in nodes.iter_mut().enumerate() {
        let sib = sibs.at(i);
        let name_default = match n {
            Node::Field(_) => Some("field"),
            Node::ExclGroup(_) => Some("group"),
            _ => None,
        };
        let name = n.common().name.as_deref().or(name_default);
        let som = child_som(parent_som, name, sib);
        // An unnamed draw, area or subform has no SOM name: `som` is its parent's, and so are
        // the overrides under it.
        let presence = name.and_then(|_| ov.presence.get(&som)).map(|p| Presence::parse(Some(p)));
        let access = name.and_then(|_| ov.access.get(&som)).cloned();
        match n {
            Node::Subform(s) => {
                if let Some(p) = presence {
                    s.common.presence = p;
                }
                apply_overrides_to(&mut s.children, &som, ov, depth + 1);
            }
            Node::Area(a) => {
                if let Some(p) = presence {
                    a.common.presence = p;
                }
                apply_overrides_to(&mut a.children, &som, ov, depth + 1);
            }
            Node::Field(f) => {
                if let Some(p) = presence {
                    f.common.presence = p;
                }
                if let Some(a) = access {
                    f.access = match a.as_str() {
                        "readOnly" => Access::ReadOnly,
                        "protected" => Access::Protected,
                        "nonInteractive" => Access::NonInteractive,
                        _ => Access::Open,
                    };
                }
            }
            Node::Draw(d) => {
                if let Some(p) = presence {
                    d.common.presence = p;
                }
            }
            Node::ExclGroup(g) => {
                if let Some(p) = presence {
                    g.common.presence = p;
                }
                let fields: Vec<Node> = g.fields.iter().map(|f| Node::Field(Box::new(f.clone()))).collect();
                let fsibs = SomIndices::of(&fields);
                for (fi, f) in g.fields.iter_mut().enumerate() {
                    let fsom = child_som(&som, f.common.name.as_deref().or(Some("field")), fsibs.at(fi));
                    if let Some(p) = ov.presence.get(&fsom) {
                        f.common.presence = Presence::parse(Some(p));
                    }
                }
            }
        }
    }
}

/// The template with `ov` applied to its objects (instance 0 of each; scripts that hide one
/// instance of a repeating subform hide them all). Page-master content is left as it is: a page
/// area makes many pages, each with its own SOM path, so `ov` is applied to it page by page as
/// the pages are laid out ([`crate::layout::layout_with_overrides`]).
pub fn apply_overrides(tpl: &Template, ov: &Overrides) -> Template {
    let mut t = tpl.clone();
    if !ov.is_empty() {
        let mut root = vec![Node::Subform(Box::new(t.root.clone()))];
        apply_overrides_to(&mut root, "", ov, 0);
        if let Some(Node::Subform(r)) = root.pop() {
            t.root = *r;
        }
    }
    t
}

/// The generated fields of the AcroForm by SOM path: `som → (field name, is a radio group)`.
pub fn fields_by_som(doc: &Document) -> HashMap<String, String> {
    field_objects_by_som(doc).into_iter().map(|(som, (name, _))| (som, name)).collect()
}

/// Resolve each generated SOM path to its AcroForm name and exact field dictionary.
pub fn field_objects_by_som(doc: &Document) -> HashMap<String, (String, pdfcraft_cos::ObjRef)> {
    // Each field is read once: a field listed twice in `/Kids` (or among its own kids) would
    // otherwise be walked again for every path to it, doubling the work at each level. Fields
    // are told apart by object number, as `Document::get` finds them, so `5 0 R` and `5 1 R`
    // are one. A field is read again only when it is reached shallower than before: first reached
    // at `MAX_DEPTH`, its kids would otherwise never be read. `steps` counts every entry looked at, references or not, so fields sharing one
    // long `/Kids` array stay bounded too; `walk_all` returns false once it is spent, and every
    // loop then stops.
    struct Walk {
        out: HashMap<String, (String, pdfcraft_cos::ObjRef)>,
        /// The shallowest depth each object number was read at.
        seen: HashMap<u32, usize>,
        steps: usize,
    }
    fn walk_all(doc: &Document, kids: &[Object], prefix: &str, w: &mut Walk, depth: usize) -> bool {
        kids.iter().all(|k| {
            w.steps += 1;
            if w.steps > MAX_FIELD_STEPS || w.out.len() > 100_000 {
                return false;
            }
            k.as_ref().is_none_or(|r| walk(doc, r, prefix, w, depth))
        })
    }
    fn walk(doc: &Document, r: pdfcraft_cos::ObjRef, prefix: &str, w: &mut Walk, depth: usize) -> bool {
        if depth > MAX_DEPTH || w.seen.get(&r.num).is_some_and(|&read| read <= depth) {
            return true;
        }
        w.seen.insert(r.num, depth);
        let o = doc.get(r);
        let Some(d) = o.as_dict() else { return true };
        let t = d.get(b"T").map(|t| doc.resolve(t)).and_then(|t| t.as_string().map(|s| s.to_text()));
        let name = match (&t, prefix.is_empty()) {
            (Some(t), true) => t.clone(),
            (Some(t), false) => format!("{prefix}.{t}"),
            (None, _) => prefix.to_string(),
        };
        if let Some(som) = d.get(crate::pdf::SOM_KEY).map(|s| doc.resolve(s)).and_then(|s| s.as_string().map(|s| s.to_text()))
            && t.is_some()
        {
            w.out.insert(som, (name.clone(), r));
        }
        // Read in place: a copy of the array at every level would cost its length each time.
        let kids = d.get(b"Kids").map(|k| doc.resolve(k));
        walk_all(doc, kids.as_deref().and_then(Object::as_array).map(Vec::as_slice).unwrap_or_default(), &name, w, depth + 1)
    }
    let Some((_, acro)) = acroform(doc) else { return HashMap::new() };
    let fields = acro.get(b"Fields").map(|f| doc.resolve(f));
    let mut w = Walk { out: HashMap::new(), seen: HashMap::new(), steps: 0 };
    walk_all(doc, fields.as_deref().and_then(Object::as_array).map(Vec::as_slice).unwrap_or_default(), "", &mut w, 0);
    w.out
}

/// What a reset gives the field or exclusion group at `som` in the data: its template default
/// as saved (a choice list's item value, not its shown text, as [`Field::saved_value`] gives
/// it), or nothing when it has none. A group's default is the on value of the first of its
/// buttons whose own default is that on value. `None` for an object a reset restores no value
/// of: not a field or group of the template, or a button, signature or picture field.
pub fn reset_default(tpl: &Template, som: &str) -> Option<String> {
    match crate::data::template_object(tpl, som)? {
        Node::Field(f) => {
            if matches!(f.ui, crate::model::Ui::Button | crate::model::Ui::Signature | crate::model::Ui::ImageEdit) {
                return None;
            }
            Some(f.value.plain().map(|v| f.saved_value(v.trim())).unwrap_or_default())
        }
        Node::ExclGroup(g) => Some(
            g.fields
                .iter()
                .find_map(|f| {
                    let on = f.items.first().map(|s| s.trim()).filter(|s| !s.is_empty())?;
                    (f.value.plain()?.trim() == on).then(|| on.to_string())
                })
                .unwrap_or_default(),
        ),
        _ => None,
    }
}

/// How many pages the layout made from each named page area of `tpl`: the master content of the
/// n-th page from area `master` is `master[n-1]`. Each page the layout wrote names its area
/// ([`crate::AREA_KEY`]), so a page whose master fields are all hidden still counts; a file laid
/// out before pages were named shows it by its generated fields. Areas neither shows are left out
/// (one page's worth, to [`form_tree_paged`]).
pub fn page_area_uses(doc: &Document, tpl: &Template) -> HashMap<String, usize> {
    let mut out: HashMap<String, usize> = HashMap::new();
    let Some(ps) = &tpl.root.page_set else { return out };
    let area_names: std::collections::HashSet<&str> = ps.areas.iter().filter_map(|a| a.name.as_deref()).collect();
    let is_area = |name: &str| tpl.root.common.name.as_deref() != Some(name) && area_names.contains(name);
    // The flat page list laying the form out writes.
    let pages = doc.root().and_then(|r| doc.get(r).as_dict().and_then(|c| c.get(b"Pages")).map(|p| doc.resolve(p)));
    let kids =
        pages.and_then(|p| p.as_dict().and_then(|d| d.get(b"Kids")).map(|k| doc.resolve(k))).and_then(|k| k.as_array().cloned()).unwrap_or_default();
    for page in kids.iter().filter_map(Object::as_ref).take(crate::layout::MAX_PAGES) {
        let page = doc.get(page);
        let Some(name) = page.as_dict().and_then(|d| d.get(crate::AREA_KEY)).and_then(Object::as_string).map(PdfString::to_text) else { continue };
        if is_area(&name) {
            let pages = out.entry(name).or_insert(0);
            *pages = pages.saturating_add(1).min(crate::layout::MAX_PAGES);
        }
    }
    for som in fields_by_som(doc).keys() {
        let first = som.split('.').next().unwrap_or_default();
        let Some((name, rest)) = first.split_once('[') else { continue };
        let Some(index) = rest.strip_suffix(']').and_then(|i| i.parse::<usize>().ok()) else { continue };
        if !is_area(name) {
            continue;
        }
        let pages = out.entry(name.to_string()).or_insert(1);
        *pages = (*pages).max(index.saturating_add(1)).min(crate::layout::MAX_PAGES);
    }
    out
}

/// Lay the form out again from its template, data and overrides, replacing the pages and the
/// generated fields (a script added a row or hid a subform).
pub fn rerender(doc: &mut Document, tpl: &Template) -> Result<Report, XfaError> {
    let packets = crate::read_packets(doc)?.ok_or(XfaError::NotXfa)?;
    let data = parse_datasets(&packets.xdp);
    let ov = overrides(doc);
    let laid = apply_overrides(tpl, &ov);
    let form = crate::layout::layout_with_overrides(&laid, data.as_ref(), &ov)?;
    if form.pages.is_empty() {
        return Err(XfaError::Malformed("the template laid out to no pages".into()));
    }
    // The fields an earlier pass generated give way to the new layout's, after it is written: it
    // keeps a signature one of them holds. The AcroForm keeps every field PdfCraft did not generate.
    let Some(root) = doc.root() else { return Err(XfaError::NotXfa) };
    let top = |doc: &Document| -> Vec<Object> {
        acroform(doc).and_then(|(_, acro)| acro.get(b"Fields").map(|f| doc.resolve(f)).and_then(|f| f.as_array().cloned())).unwrap_or_default()
    };
    let generated: std::collections::HashSet<pdfcraft_cos::ObjRef> = top(doc)
        .iter()
        .filter_map(Object::as_ref)
        .filter(|r| doc.get(*r).as_dict().is_some_and(|d| d.contains(crate::pdf::SOM_KEY) || d.contains(crate::pdf::NODE_KEY)))
        .collect();
    let written = crate::pdf::write_form(doc, &form)?;
    if !generated.is_empty()
        && let Some((acro_ref, mut acro)) = acroform(doc)
    {
        let kept: Vec<Object> = top(doc).into_iter().filter(|f| f.as_ref().is_none_or(|r| !generated.contains(&r))).collect();
        acro.set(b"Fields".to_vec(), Object::Array(kept));
        match acro_ref {
            Some(r) => doc.set(r, Object::Dict(acro)),
            None => doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(acro)))?,
        }
        // A generated field edited in this overlay is freed with its appearance and widget kids,
        // so a replaced password widget's value or masked appearance cannot stay in the overlay.
        // Signature fields, and the fields that name them by their SOM path, stay: the new
        // layout's signature field took their value and appearance.
        let free_ap = |doc: &mut Document, d: &Dict| {
            if let Some(ap) = d.get(b"AP").map(|a| doc.resolve(a)).and_then(|a| a.as_dict().cloned())
                && let Some(n) = ap.get(b"N").and_then(Object::as_ref)
                && doc.is_edited(n.num)
            {
                doc.free(n);
            }
        };
        let signature = |d: &Dict| d.name(b"FT") == Some(b"Sig".as_slice()) || d.contains(crate::pdf::NODE_KEY);
        for r in generated {
            let Some(d) = doc.get(r).as_dict().cloned().filter(|d| !signature(d)) else { continue };
            free_ap(doc, &d);
            if let Some(kids) = d.get(b"Kids").map(|k| doc.resolve(k)).and_then(|k| k.as_array().cloned()) {
                for k in kids.iter().filter_map(Object::as_ref) {
                    if let Some(kd) = doc.get(k).as_dict().cloned() {
                        if signature(&kd) {
                            continue;
                        }
                        free_ap(doc, &kd);
                    }
                    if doc.is_edited(k.num) {
                        doc.free(k);
                    }
                }
            }
            if doc.is_edited(r.num) {
                doc.free(r);
            }
        }
    }
    let mut warnings = form.warnings;
    warnings.extend(written.warnings);
    if written.usage_rights {
        warnings.push(crate::pdf::USAGE_RIGHTS_REMOVED.into());
    }
    warnings.dedup();
    Ok(Report { pages: written.pages, fields: written.fields, template_bytes: packets.xdp.len(), warnings })
}

/// The parsed template of a document's XFA packets.
pub fn template_of(doc: &Document) -> Result<Template, XfaError> {
    let packets = crate::read_packets(doc)?.ok_or(XfaError::NotXfa)?;
    if packets.xdp.trim().is_empty() {
        return Err(XfaError::Malformed("the XFA packets hold no template".into()));
    }
    let (mut tpl, _) = crate::parse(&packets.xdp)?;
    crate::linked_images::resolve(&mut tpl, doc);
    Ok(tpl)
}

/// Whether the template field at `som` is multiline text without a fixed height.
/// A change to its value can require a new layout, including new continuation pages.
pub fn field_grows_with_text(tpl: &Template, som: &str) -> bool {
    crate::data::template_field(tpl, som).is_some_and(Field::grows_with_text)
}

/// Is the field at `som` embedded in rich text (a floating field, XFA 3.3 p. 1222)? Its value
/// is shown in that text, so a new one needs the form laid out again. A page area's fields count
/// too, and so does any field bound to the same data as an embedded one.
pub fn field_is_embedded(tpl: &Template, som: &str) -> bool {
    !tpl.embedded_paths.is_empty() && path_is_embedded(tpl, &data_path(tpl, som))
}

/// The fields rich text embeds, by the SOM path the layout gives them (a repeating subform's
/// first instance), with their template defaults: what a reset gives a floating field that has
/// no widget of its own.
pub fn embedded_fields(tpl: &Template) -> Vec<(String, String)> {
    crate::data::fields_with_ids(tpl)
        .into_iter()
        .filter(|(id, _, _)| tpl.embedded.contains(*id))
        .map(|(_, som, f)| (som, f.value.plain().unwrap_or_default()))
        .collect()
}

/// Does `path` hold the data of a field embedded in rich text, in any instance of a repeating
/// subform? See [`field_is_embedded`].
pub fn path_is_embedded(tpl: &Template, path: &crate::DataPath) -> bool {
    !tpl.embedded_paths.is_empty() && tpl.embedded_paths.contains(&path.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>())
}

/// Give the field at `som` in `live`, and every other field bound to the same data node (a
/// field inside an area shares its node with one outside, since areas are left out of data
/// paths), the value [`form_tree`] would give it from `data` now, so a value change needs no
/// rebuild of the tree. The walk follows the data path only (through areas and unnamed
/// containers, which have no data segment), so it costs the depth, not the form. `None`: a
/// node bound there is not a plain field the tree can refresh alone (a radio button, an
/// exclusion group, an object the template doesn't have): rebuild the tree.
pub fn refresh_value(live: &mut FormNode, tpl: &Template, data: Option<&DataNode>, som: &str) -> Option<bool> {
    crate::data::template_field(tpl, som)?;
    let path = data_path(tpl, som);
    if path.is_empty() {
        return None;
    }
    /// Down the one branch of `n` that `path` leads to from segment `pos`, giving each field
    /// bound there its value from `data`; `None` when something there needs a rebuild.
    fn walk(
        n: &mut FormNode,
        tpl: &Template,
        data: Option<&DataNode>,
        path: &[(String, usize)],
        pos: usize,
        changed: &mut bool,
        depth: usize,
    ) -> Option<()> {
        if depth > MAX_DEPTH {
            return Some(());
        }
        for c in n.children.iter_mut() {
            // No data segment of their own: looked through.
            let transparent = matches!(c.kind, Some(NodeKind::Area)) || (matches!(c.kind, Some(NodeKind::Subform)) && c.name.starts_with('#'));
            if transparent {
                walk(c, tpl, data, path, pos, changed, depth + 1)?;
                continue;
            }
            let Some((name, index)) = path.get(pos) else { continue };
            if c.name != *name || c.index != *index {
                continue;
            }
            if pos + 1 < path.len() {
                walk(c, tpl, data, path, pos + 1, changed, depth + 1)?;
                continue;
            }
            // Bound to the node.
            if c.kind != Some(NodeKind::Field) {
                return None;
            }
            let f = crate::data::template_field(tpl, &c.som)?;
            let value = Walker::plain_field_value(tpl, data, f, &c.som);
            if c.value != value {
                c.value = value;
                *changed = true;
            }
        }
        Some(())
    }
    let mut changed = false;
    // The root subform is the path's first segment.
    let (first, rest) = path.split_first()?;
    if live.name != first.0 || live.index != first.1 {
        return Some(false);
    }
    if rest.is_empty() {
        return None;
    }
    walk(live, tpl, data, &path, 1, &mut changed, 0)?;
    Some(changed)
}

/// The data tree of a document's datasets packet.
pub fn data_of(doc: &Document) -> Option<DataNode> {
    crate::read_packets(doc).ok().flatten().and_then(|p| parse_datasets(&p.xdp))
}

#[cfg(test)]
mod cov_tests {
    use super::{Overrides, access_name, apply_overrides, form_tree, overrides, presence_name, refresh_value, set_overrides};
    use crate::model::{Access, Presence};
    use pdfcraft_cos::{Dict, Document, Object};

    #[test]
    fn script_names_overrides_and_refresh_edges() {
        assert_eq!(presence_name(Presence::Inactive), "inactive");
        assert_eq!(access_name(Access::NonInteractive), "nonInteractive");

        // Indirect /AcroForm with non-string entry in overrides dict.
        let mut doc = Document::new_empty();
        let mut bad_ov = Dict::new();
        bad_ov.set(b"k".to_vec(), Object::Int(1));
        let mut af = Dict::new();
        af.set(b"PCXfaPresence".to_vec(), Object::Dict(bad_ov));
        let af_ref = doc.add(Object::Dict(af));
        let root = doc.root().unwrap();
        doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Ref(af_ref))).unwrap();
        assert!(overrides(&doc).presence.is_empty());
        let mut ov = Overrides::default();
        ov.presence.insert("f[0].a[0]".into(), "hidden".into());
        set_overrides(&mut doc, &ov).unwrap();

        // apply_overrides on Area, Draw, ExclGroup (and its member), and Field access variants (protected, nonInteractive).
        let xml = r#"<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
            <subform name="f">
                <pageSet><pageArea name="p"><contentArea w="200pt" h="200pt"/></pageArea></pageSet>
                <area name="a">
                    <field name="f1" w="40pt" h="12pt"><ui><textEdit/></ui><event activity="click"><script>   </script></event></field>
                    <field name="f2" w="40pt" h="12pt"><ui><textEdit/></ui></field>
                </area>
                <draw name="d" w="20pt" h="10pt"><value><text>x</text></value></draw>
                <exclGroup name="eg">
                    <field name="opt" w="12pt" h="12pt"><ui><checkButton/></ui></field>
                </exclGroup>
            </subform>
        </template>"#;
        let (tpl, _) = crate::parse::parse(xml).unwrap();
        let mut ov2 = Overrides::default();
        ov2.presence.insert("f[0].a[0]".into(), "hidden".into());
        ov2.presence.insert("f[0].d[0]".into(), "invisible".into());
        ov2.presence.insert("f[0].eg[0]".into(), "hidden".into());
        ov2.presence.insert("f[0].eg[0].opt[0]".into(), "invisible".into());
        ov2.access.insert("f[0].a[0].f1[0]".into(), "protected".into());
        ov2.access.insert("f[0].a[0].f2[0]".into(), "nonInteractive".into());
        let applied = apply_overrides(&tpl, &ov2);
        let mut live = form_tree(&applied, None, &ov2);
        // refresh_value: empty SOM -> None, mismatched root -> Some(false), single-segment path -> None.
        assert_eq!(refresh_value(&mut live.root, &applied, None, ""), None);
        assert_eq!(refresh_value(&mut live.root, &applied, None, "f[0]"), None);
        live.root.name = "other".into();
        assert_eq!(refresh_value(&mut live.root, &applied, None, "f[0].a[0].f1[0]"), Some(false));
    }

    #[test]
    fn overrides_skip_values_that_are_not_strings() {
        let mut doc = Document::new_empty();
        let mut presence = Dict::new();
        presence.set(b"f[0].n[0]".to_vec(), Object::Int(1));
        presence.set(b"f[0].s[0]".to_vec(), Object::String(pdfcraft_cos::PdfString::text("hidden")));
        let mut stored = Dict::new();
        stored.set(b"Presence".to_vec(), Object::Dict(presence));
        let mut af = Dict::new();
        af.set(super::OVERRIDES_KEY.to_vec(), Object::Dict(stored));
        let root = doc.root().unwrap();
        doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af))).unwrap();
        let read = overrides(&doc);
        assert_eq!(read.presence.len(), 1);
        assert_eq!(read.presence.get("f[0].s[0]").map(String::as_str), Some("hidden"));
    }

    #[test]
    fn unnamed_page_areas_focus_scripts_in_areas_and_containers_without_overrides() {
        let xml = r#"<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
            <subform name="f">
                <pageSet><pageArea><contentArea w="200pt" h="200pt"/></pageArea></pageSet>
                <area name="a">
                    <field name="f1" w="40pt" h="12pt"><ui><textEdit/></ui><event activity="enter"><script>1</script></event></field>
                </area>
                <area name="b"/>
                <exclGroup name="eg">
                    <field name="opt" w="12pt" h="12pt"><ui><checkButton/></ui></field>
                </exclGroup>
            </subform>
        </template>"#;
        let (tpl, _) = crate::parse::parse(xml).unwrap();
        assert!(super::has_focus_scripts(&tpl));
        // An unnamed page area with nothing on it takes one page and adds no node.
        let live = form_tree(&tpl, None, &Overrides::default());
        assert!(live.root.children.iter().all(|c| !c.som.starts_with("#pageArea")));
        // An override elsewhere leaves the areas, the group and its member as they were.
        let mut ov = Overrides::default();
        ov.presence.insert("f[0].a[0].f1[0]".into(), "hidden".into());
        let applied = apply_overrides(&tpl, &ov);
        let kept: Vec<Presence> = applied.root.children.iter().skip(1).map(|n| n.common().presence).collect();
        assert_eq!(kept, vec![Presence::Visible, Presence::Visible]);
        let crate::model::Node::ExclGroup(g) = &applied.root.children[2] else { panic!("the group comes third") };
        assert!(g.fields.iter().all(|f| f.common.presence == Presence::Visible));
        let crate::model::Node::Area(a) = &applied.root.children[0] else { panic!("the area comes first") };
        let crate::model::Node::Field(f1) = &a.children[0] else { panic!("the field is in the area") };
        assert_eq!(f1.common.presence, Presence::Hidden);
    }

    #[test]
    fn walker_depth_and_budget_limits_and_page_area_uses_unknown_area() {
        let (tpl, _) = crate::parse::parse(
            r#"<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
                <subform name="f">
                    <pageSet><pageArea name="p1"><contentArea w="200pt" h="200pt"/></pageArea></pageSet>
                    <exclGroup name="eg">
                        <field name="o1" w="10pt" h="10pt"><ui><checkButton/></ui></field>
                        <field name="o2" w="10pt" h="10pt"><ui><checkButton/></ui></field>
                    </exclGroup>
                </subform>
            </template>"#,
        )
        .unwrap();
        let ov = Overrides::default();
        let mut w = super::Walker {
            tpl: &tpl,
            data: None,
            ov: &ov,
            events: Vec::new(),
            suppress_events: false,
            script_bytes: 0,
            nodes: super::MAX_FORM_NODES - 1,
            truncated: false,
        };
        assert!(w.children(&tpl.root.children, "f[0]", super::MAX_DEPTH + 1).is_empty());
        let built = w.children(&tpl.root.children, "f[0]", 0);
        assert_eq!(built.len(), 1);
        assert!(built[0].children.is_empty());
        assert!(w.truncated);

        // apply_overrides_to stops past MAX_DEPTH.
        let mut nodes = tpl.root.children.clone();
        super::apply_overrides_to(&mut nodes, "f[0]", &ov, super::MAX_DEPTH + 1);

        // page_area_uses ignores a page naming an area absent from the template.
        let mut doc = Document::new_empty();
        let mut page = Dict::new();
        page.set(crate::AREA_KEY.to_vec(), Object::String(pdfcraft_cos::PdfString::text("other")));
        let page_ref = doc.add(Object::Dict(page));
        let mut pages = Dict::new();
        pages.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(page_ref)]));
        let pages_ref = doc.add(Object::Dict(pages));
        let root = doc.root().unwrap();
        doc.update_dict(root, |c| c.set(b"Pages".to_vec(), Object::Ref(pages_ref))).unwrap();
        assert!(super::page_area_uses(&doc, &tpl).is_empty());
    }

    #[test]
    fn rerender_indirect_acroform_kids_cleanup_and_usage_rights_warning() {
        let xdp = r#"<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
            <template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
                <subform name="f" layout="tb">
                    <pageSet><pageArea name="p"><contentArea w="200pt" h="200pt"/></pageArea></pageSet>
                    <field name="a" w="60pt" h="14pt"><ui><textEdit/></ui></field>
                </subform>
            </template>
        </xdp:xdp>"#;
        let (tpl, _) = crate::parse::parse(xdp).unwrap();
        let mut doc = Document::open(std::sync::Arc::new(crate::fixtures::shell(xdp))).unwrap();
        let root = doc.root().unwrap();

        // Replace /AcroForm with an indirect dictionary containing an edited generated parent
        // with a signature kid (skipped) and a non-dict kid (freed), plus /Perms /UR3.
        let xfa =
            doc.get(root).as_dict().unwrap().get(b"AcroForm").and_then(|a| doc.resolve(a).as_dict().and_then(|d| d.get(b"XFA").cloned())).unwrap();
        let mut sig_kid = Dict::new();
        sig_kid.set(b"FT".to_vec(), Object::name("Sig"));
        let sig_kid_ref = doc.add(Object::Dict(sig_kid));
        let null_kid_ref = doc.add(Object::Null);
        let mut gen_parent = Dict::new();
        gen_parent.set(crate::pdf::SOM_KEY.to_vec(), Object::String(pdfcraft_cos::PdfString::text("f[0].old[0]")));
        gen_parent.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(sig_kid_ref), Object::Ref(null_kid_ref)]));
        let gen_ref = doc.add(Object::Dict(gen_parent));
        let mut af = Dict::new();
        af.set(b"XFA".to_vec(), xfa);
        af.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(gen_ref)]));
        let af_ref = doc.add(Object::Dict(af));
        let mut perms = Dict::new();
        perms.set(b"UR3".to_vec(), Object::Dict(Dict::new()));
        doc.update_dict(root, |c| {
            c.set(b"AcroForm".to_vec(), Object::Ref(af_ref));
            c.set(b"Perms".to_vec(), Object::Dict(perms));
        })
        .unwrap();

        let rep = super::rerender(&mut doc, &tpl).unwrap();
        assert_eq!(rep.pages, 1);
        assert!(rep.warnings.iter().any(|w| w == crate::pdf::USAGE_RIGHTS_REMOVED));
    }

    #[test]
    fn refresh_value_deep_areas_non_field_child_and_area_shadowed_field() {
        // Area and Field sharing name "x": template_field resolves x[1], while data_path maps "x"
        // to the area and returns only [("f", 0)], exercising empty rest -> None.
        let xml = r#"<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
            <subform name="f">
                <pageSet><pageArea name="p"><contentArea w="200pt" h="200pt"/></pageArea></pageSet>
                <area name="x"/>
                <field name="x" w="40pt" h="12pt"><ui><textEdit/></ui></field>
                <field name="target" w="40pt" h="12pt"><ui><textEdit/></ui></field>
            </subform>
        </template>"#;
        let (tpl, _) = crate::parse::parse(xml).unwrap();
        let mut live = form_tree(&tpl, None, &Overrides::default());
        assert_eq!(refresh_value(&mut live.root, &tpl, None, "f[0].x[1]"), None);

        // Bound child that is not a Field forces a rebuild (returns None).
        live.root.children.iter_mut().find(|c| c.name == "target").unwrap().kind = Some(super::NodeKind::ExclGroup);
        assert_eq!(refresh_value(&mut live.root, &tpl, None, "f[0].target[0]"), None);

        // Chain of transparent areas deeper than MAX_DEPTH stops cleanly.
        let mut deep_area = super::FormNode { name: "a".into(), kind: Some(super::NodeKind::Area), ..Default::default() };
        for _ in 0..=super::MAX_DEPTH + 1 {
            deep_area = super::FormNode { name: "a".into(), kind: Some(super::NodeKind::Area), children: vec![deep_area], ..Default::default() };
        }
        let mut deep_root =
            super::FormNode { name: "f".into(), kind: Some(super::NodeKind::Subform), children: vec![deep_area], ..Default::default() };
        assert_eq!(refresh_value(&mut deep_root, &tpl, None, "f[0].target[0]"), Some(false));
    }

    #[test]
    fn unnamed_inactive_subforms_and_areas_suppress_descendant_events() {
        let xml = r#"<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
            <subform name="f">
                <pageSet><pageArea name="p"><contentArea w="200pt" h="200pt"/></pageArea></pageSet>
                <subform presence="inactive">
                    <event activity="initialize"><script>suppress_sub_self</script></event>
                    <subform presence="inactive">
                        <field name="nestedSub" w="20pt" h="10pt"><ui><textEdit/></ui>
                            <event activity="initialize"><script>suppress_sub_nested</script></event></field>
                    </subform>
                </subform>
                <subform>
                    <field name="activeUnnamedSub" w="20pt" h="10pt"><ui><textEdit/></ui>
                        <event activity="initialize"><script>keep_active_unnamed_sub</script></event></field>
                </subform>
                <subform name="namedInactiveSub" presence="inactive">
                    <field name="namedSubChild" w="20pt" h="10pt"><ui><textEdit/></ui>
                        <event activity="initialize"><script>keep_named_inactive_sub</script></event></field>
                </subform>
                <area presence="inactive">
                    <area presence="inactive">
                        <field name="nestedArea" w="20pt" h="10pt"><ui><textEdit/></ui>
                            <event activity="initialize"><script>suppress_area_nested</script></event></field>
                    </area>
                    <field name="directArea" w="20pt" h="10pt"><ui><textEdit/></ui>
                        <event activity="initialize"><script>suppress_area_direct</script></event></field>
                </area>
                <area>
                    <field name="activeUnnamedArea" w="20pt" h="10pt"><ui><textEdit/></ui>
                        <event activity="initialize"><script>keep_active_unnamed_area</script></event></field>
                </area>
                <area name="namedInactiveArea" presence="inactive">
                    <field name="namedAreaChild" w="20pt" h="10pt"><ui><textEdit/></ui>
                        <event activity="initialize"><script>keep_named_inactive_area</script></event></field>
                </area>
                <field name="afterAll" w="20pt" h="10pt"><ui><textEdit/></ui>
                    <event activity="initialize"><script>keep_after_all</script></event></field>
            </subform>
        </template>"#;
        let (tpl, _) = crate::parse::parse(xml).unwrap();
        let live = form_tree(&tpl, None, &Overrides::default());
        let scripts: Vec<&str> = live.events.iter().map(|e| e.script.as_str()).collect();
        for suppressed in ["suppress_sub_self", "suppress_sub_nested", "suppress_area_nested", "suppress_area_direct"] {
            assert!(!scripts.contains(&suppressed), "unexpected suppressed script {suppressed}: {scripts:?}");
        }
        for kept in ["keep_active_unnamed_sub", "keep_named_inactive_sub", "keep_active_unnamed_area", "keep_named_inactive_area", "keep_after_all"] {
            assert!(scripts.contains(&kept), "missing expected script {kept}: {scripts:?}");
        }

        // form_tree_paged expands uniquely named page areas to their page count while duplicate names stay at 1 node each.
        let pa_xml = r#"<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
            <subform name="f">
                <pageSet>
                    <pageArea name="uniq"><contentArea w="200pt" h="200pt"/>
                        <field name="u" w="20pt" h="10pt"><ui><textEdit/></ui></field>
                    </pageArea>
                    <pageArea name="dup"><contentArea w="200pt" h="200pt"/>
                        <field name="d1" w="20pt" h="10pt"><ui><textEdit/></ui></field>
                    </pageArea>
                    <pageArea name="dup"><contentArea w="200pt" h="200pt"/>
                        <field name="d2" w="20pt" h="10pt"><ui><textEdit/></ui></field>
                    </pageArea>
                </pageSet>
            </subform>
        </template>"#;
        let (pa_tpl, _) = crate::parse::parse(pa_xml).unwrap();
        let mut uses = std::collections::HashMap::new();
        uses.insert("uniq".to_string(), 2);
        uses.insert("dup".to_string(), 2);
        let paged = super::form_tree_paged(&pa_tpl, None, &Overrides::default(), &uses);
        let area_soms: Vec<&str> = paged.root.children.iter().filter(|c| c.kind == Some(super::NodeKind::Area)).map(|c| c.som.as_str()).collect();
        assert_eq!(area_soms, vec!["uniq[0]", "uniq[1]", "dup[0]", "dup[0]"]);
    }
}
