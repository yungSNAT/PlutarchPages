use super::{Dict, Document, HashSet, ObjRef, Object, Op, Scope};

impl<'a> Scope<'a> {
    /// Is this optional-content reference (an OCG or OCMD) hidden?
    fn layer_hidden(&mut self, doc: &Document, o: &Object) -> bool {
        if !self.layers_enabled {
            return false;
        }
        let reference = o.as_ref();
        if let Some(r) = reference {
            if let Some(hidden) = self.ocmd_cache.get(&r) {
                return *hidden;
            }
            if self.hidden_layers.contains(&r) {
                self.ocmd_cache.insert(r, true);
                return true;
            }
        }
        // Evaluate the policy against the same default configuration used to select hidden
        // groups. A membership dictionary's default policy is AnyOn.
        let d = doc.resolve(o);
        let Some(d) = d.as_dict() else { return false };
        if !has_type(doc, d, b"OCMD") {
            return false;
        }
        let groups: Vec<ObjRef> = match d.get(b"OCGs").map(|g| (*doc.resolve(g)).clone()) {
            Some(Object::Array(a)) => a.iter().filter_map(Object::as_ref).collect(),
            Some(_) => d.get(b"OCGs").and_then(Object::as_ref).into_iter().collect(),
            None => Vec::new(),
        };
        let fail_closed = || groups.iter().any(|g| self.hidden_layers.contains(g));
        let hidden = if let Some(expression) = d.get(b"VE") {
            let visible = self.visibility_expression(doc, expression, 0, &mut HashSet::new(), &mut 4096);
            match visible {
                Some(visible) => !visible,
                None => fail_closed() || self.expression_mentions_hidden(doc, expression, 0, &mut HashSet::new(), &mut 4096),
            }
        } else if groups.is_empty() {
            false
        } else {
            let any_on = groups.iter().any(|g| !self.hidden_layers.contains(g));
            let all_on = groups.iter().all(|g| !self.hidden_layers.contains(g));
            let policy = d.get(b"P").map(|p| doc.resolve(p)).and_then(|p| p.as_name().map(|name| name.to_vec()));
            match (d.get(b"P"), policy.as_deref()) {
                (None, _) | (Some(_), Some(b"AnyOn")) => !any_on,
                (Some(_), Some(b"AllOn")) => !all_on,
                (Some(_), Some(b"AnyOff")) => all_on,
                (Some(_), Some(b"AllOff")) => any_on,
                // An invalid policy must not make a candidate hidden block survive sanitization.
                _ => fail_closed(),
            }
        };
        if !hidden {
            self.retained_off_layers.extend(groups.iter().filter(|g| self.hidden_layers.contains(g)).copied());
            if let Some(expression) = d.get(b"VE") {
                let mut referenced = HashSet::new();
                if Self::collect_hidden_expression_groups(doc, expression, &self.hidden_layers, 0, &mut HashSet::new(), &mut 4096, &mut referenced) {
                    self.retained_off_layers.extend(referenced);
                } else {
                    // If an expression cannot be fully walked, preserve every off group so that
                    // the content we kept does not change visibility after configuration cleanup.
                    self.retained_off_layers.extend(self.hidden_layers.iter().copied());
                }
            }
        }
        if let Some(r) = reference {
            self.ocmd_cache.insert(r, hidden);
        }
        hidden
    }

    pub(super) fn xobject_layer_hidden(&mut self, doc: &Document, xobject: ObjRef, oc: &Object) -> bool {
        if oc.as_ref().is_some() {
            return self.layer_hidden(doc, oc);
        }
        if let Some(hidden) = self.xobject_oc_cache.get(&xobject) {
            return *hidden;
        }
        let hidden = self.layer_hidden(doc, oc);
        self.xobject_oc_cache.insert(xobject, hidden);
        hidden
    }

    fn collect_hidden_expression_groups(
        doc: &Document,
        expression: &Object,
        hidden_layers: &HashSet<ObjRef>,
        depth: usize,
        path: &mut HashSet<ObjRef>,
        budget: &mut usize,
        found: &mut HashSet<ObjRef>,
    ) -> bool {
        if depth > 64 || *budget == 0 {
            return false;
        }
        *budget -= 1;
        let reference = expression.as_ref();
        if let Some(r) = reference
            && !path.insert(r)
        {
            return false;
        }
        let resolved = doc.resolve(expression);
        let complete = match &*resolved {
            Object::Dict(d) if has_type(doc, d, b"OCG") => {
                if let Some(r) = reference
                    && hidden_layers.contains(&r)
                {
                    found.insert(r);
                }
                reference.is_some()
            }
            Object::Array(items) => {
                let Some(Object::Name(operator)) = items.first() else { return false };
                let operands = match operator.as_slice() {
                    b"And" | b"Or" if (2..=4097).contains(&items.len()) => items.get(1..),
                    b"Not" if items.len() == 2 => items.get(1..),
                    _ => None,
                };
                operands.is_some_and(|operands| {
                    operands.iter().all(|item| Self::collect_hidden_expression_groups(doc, item, hidden_layers, depth + 1, path, budget, found))
                })
            }
            _ => false,
        };
        if let Some(r) = reference {
            path.remove(&r);
        }
        complete
    }

    /// Evaluate an optional-content visibility expression (`/VE`) against the default config.
    /// Malformed, cyclic, or excessive expressions return `None` so the caller can fail closed.
    fn visibility_expression(
        &self,
        doc: &Document,
        expression: &Object,
        depth: usize,
        path: &mut HashSet<ObjRef>,
        budget: &mut usize,
    ) -> Option<bool> {
        if depth > 64 || *budget == 0 {
            return None;
        }
        *budget -= 1;
        let reference = expression.as_ref();
        // A reference to a reference is no listed group: the renderer rejects the alias, so it
        // is not taken as visible because the object it names isn't hidden.
        if reference.is_some_and(|r| matches!(*doc.get(r), Object::Ref(_))) {
            return None;
        }
        if let Some(r) = reference
            && !path.insert(r)
        {
            return None;
        }
        let resolved = doc.resolve(expression);
        let result = match &*resolved {
            Object::Dict(d) if has_type(doc, d, b"OCG") => reference.map(|r| !self.hidden_layers.contains(&r)),
            Object::Array(items) if (2..=4097).contains(&items.len()) => {
                let operator = match items.first() {
                    Some(Object::Name(n)) => n.as_slice(),
                    _ => return None,
                };
                match operator {
                    b"And" if items.len() >= 2 => {
                        let mut visible = true;
                        for item in items.iter().skip(1) {
                            visible &= self.visibility_expression(doc, item, depth + 1, path, budget)?;
                        }
                        Some(visible)
                    }
                    b"Or" if items.len() >= 2 => {
                        let mut visible = false;
                        for item in items.iter().skip(1) {
                            visible |= self.visibility_expression(doc, item, depth + 1, path, budget)?;
                        }
                        Some(visible)
                    }
                    b"Not" if items.len() == 2 => Some(!self.visibility_expression(doc, &items[1], depth + 1, path, budget)?),
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some(r) = reference {
            path.remove(&r);
        }
        result
    }

    /// Conservatively find hidden groups in an expression that could not be evaluated. Unknown
    /// syntax, cycles, and exhausted budgets count as a possible hidden reference.
    fn expression_mentions_hidden(&self, doc: &Document, expression: &Object, depth: usize, path: &mut HashSet<ObjRef>, budget: &mut usize) -> bool {
        if depth > 64 || *budget == 0 {
            return true;
        }
        *budget -= 1;
        if let Some(r) = expression.as_ref() {
            if self.hidden_layers.contains(&r) {
                return true;
            }
            if matches!(*doc.get(r), Object::Ref(_)) {
                return true;
            }
            if !path.insert(r) {
                return true;
            }
        }
        let resolved = doc.resolve(expression);
        let found = match &*resolved {
            Object::Array(items) => items.iter().any(|item| self.expression_mentions_hidden(doc, item, depth + 1, path, budget)),
            Object::Dict(d) if has_type(doc, d, b"OCG") => expression.as_ref().is_none_or(|r| self.hidden_layers.contains(&r)),
            Object::Dict(_) => true,
            _ => false,
        };
        if let Some(r) = expression.as_ref() {
            path.remove(&r);
        }
        found
    }
}

/// Remove marked-content blocks of hidden layers (`/OC /name BDC … EMC`, nested blocks
/// included). Returns the remaining operators and how many blocks went.
pub(super) fn strip_hidden_layers(doc: &Document, scope: &mut Scope<'_>, ops: Vec<Op>, props: &Dict) -> (Vec<Op>, usize) {
    let mut out = Vec::with_capacity(ops.len());
    // For each open marked-content block: does it hide its contents?
    let mut stack: Vec<bool> = Vec::new();
    let mut removed = 0;
    for op in ops {
        let hidden_now = stack.last().copied().unwrap_or(false);
        match op.op.as_slice() {
            b"BDC" | b"BMC" => {
                let this = op.is("BDC")
                    // The tag and the property list are the last two operands, as the renderer
                    // reads them: `(x) /OC /MC0 BDC` is a layer's block too.
                    && op.name_back(1) == Some(b"OC")
                    && op.back(0).is_some_and(|o| match o {
                        Object::Name(n) => props.get(n).is_some_and(|p| scope.layer_hidden(doc, p)),
                        _ => scope.layer_hidden(doc, o),
                    });
                if this && !hidden_now {
                    removed += 1;
                }
                stack.push(hidden_now || this);
                if !(hidden_now || this) {
                    out.push(op);
                }
            }
            b"EMC" => {
                let was = stack.pop().unwrap_or(false);
                if !was {
                    out.push(op);
                }
            }
            _ => {
                if !hidden_now {
                    out.push(op);
                }
            }
        }
    }
    (out, removed)
}

/// Is this dictionary's `/Type` the given name? An indirect `/Type` is followed, as a viewer
/// follows it: a group or membership dictionary must not escape classification through one.
fn has_type(doc: &Document, d: &Dict, name: &[u8]) -> bool {
    d.get(b"Type").is_some_and(|t| crate::resolve_chain(doc, t).as_name() == Some(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interp::Mode;

    fn make_scope<'a>(rep: &'a mut crate::Report, images: &'a mut pdfcraft_cos::ImageBudget, hidden: ObjRef) -> Scope<'a> {
        let mut s = Scope::new(&[], Mode::Verify, rep, pdfcraft_cos::DecodeBudget::page(), images);
        s.layers_enabled = true;
        s.hidden_layers.insert(hidden);
        s
    }

    #[test]
    fn layer_hidden_and_expression_edge_cases() {
        let mut doc = Document::new_empty();
        let off_ocg = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("OCG"))])));
        let on_ocg = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("OCG"))])));
        let alias = doc.add(Object::Ref(on_ocg));
        let non_ocg = doc.add(Object::Dict(Dict::new()));

        let mut rep = crate::Report::default();
        let mut images = pdfcraft_cos::ImageBudget::with_work(0);
        let mut scope = make_scope(&mut rep, &mut images, off_ocg);

        // Single /OCGs ref (not an array).
        let single_ocmd = Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("OCMD")), (b"OCGs".to_vec(), Object::Ref(off_ocg))]));
        assert!(scope.layer_hidden(&doc, &single_ocmd));

        // OCMD with no /OCGs and no /VE -> false.
        let empty_ocmd = Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("OCMD"))]));
        assert!(!scope.layer_hidden(&doc, &empty_ocmd));

        // OCMD with /VE that fails visibility_expression (non-name op) and mentions no hidden -> retains all hidden.
        let bad_ve_ocmd = Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("OCMD")),
            (b"VE".to_vec(), Object::Array(vec![Object::Int(1), Object::Int(2)])),
        ]));
        assert!(!scope.layer_hidden(&doc, &bad_ve_ocmd));
        assert!(scope.retained_off_layers.contains(&off_ocg));

        // collect_hidden_expression_groups edge cases: budget 0, cycle, unknown op, non-dict/array.
        let mut found = HashSet::new();
        assert!(!Scope::collect_hidden_expression_groups(
            &doc,
            &Object::Ref(on_ocg),
            &scope.hidden_layers,
            0,
            &mut HashSet::new(),
            &mut 0,
            &mut found
        ));
        let mut path = HashSet::from([on_ocg]);
        assert!(!Scope::collect_hidden_expression_groups(&doc, &Object::Ref(on_ocg), &scope.hidden_layers, 0, &mut path, &mut 10, &mut found));
        let xor_ve = Object::Array(vec![Object::name("Xor"), Object::Ref(on_ocg)]);
        assert!(!Scope::collect_hidden_expression_groups(&doc, &xor_ve, &scope.hidden_layers, 0, &mut HashSet::new(), &mut 10, &mut found));
        assert!(!Scope::collect_hidden_expression_groups(&doc, &Object::Int(1), &scope.hidden_layers, 0, &mut HashSet::new(), &mut 10, &mut found));

        // visibility_expression edge cases: budget 0, cycle, non-name op, non-dict/array.
        assert_eq!(scope.visibility_expression(&doc, &Object::Ref(on_ocg), 0, &mut HashSet::new(), &mut 0), None);
        let mut path = HashSet::from([on_ocg]);
        assert_eq!(scope.visibility_expression(&doc, &Object::Ref(on_ocg), 0, &mut path, &mut 10), None);
        assert_eq!(scope.visibility_expression(&doc, &Object::Int(1), 0, &mut HashSet::new(), &mut 10), None);

        // expression_mentions_hidden edge cases: budget 0, ref-to-ref, cycle, visible OCG, non-OCG dict.
        assert!(scope.expression_mentions_hidden(&doc, &Object::Ref(on_ocg), 0, &mut HashSet::new(), &mut 0));
        assert!(scope.expression_mentions_hidden(&doc, &Object::Ref(alias), 0, &mut HashSet::new(), &mut 10));
        let mut path = HashSet::from([on_ocg]);
        assert!(scope.expression_mentions_hidden(&doc, &Object::Ref(on_ocg), 0, &mut path, &mut 10));
        assert!(!scope.expression_mentions_hidden(&doc, &Object::Ref(on_ocg), 0, &mut HashSet::new(), &mut 10));
        assert!(scope.expression_mentions_hidden(&doc, &Object::Ref(non_ocg), 0, &mut HashSet::new(), &mut 10));

        // strip_hidden_layers with direct dict operand to BDC.
        let ops = pdfcraft_content::parse(b"/OC << /Type /OCMD >> BDC EMC").ops;
        let (kept, removed) = strip_hidden_layers(&doc, &mut scope, ops, &Dict::new());
        assert_eq!(kept.len(), 2);
        assert_eq!(removed, 0);
    }
}
