//! What the bindings declare, read from the source of `src/ffi.rs` with `syn`
//! (never from the compiled crate, so a binding cannot hide from a check).

use std::collections::BTreeMap;
use std::sync::OnceLock;
use syn::parse::{Parse, ParseStream};
use syn::visit::Visit;
use syn::{Expr, ForeignItem, Item, Lit, Token, Type};

/// The text of `src/ffi.rs`.
pub fn ffi_source() -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ffi.rs");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// `src/ffi.rs`, parsed once per test thread (`syn` trees are not `Sync`).
pub fn ffi_file() -> &'static syn::File {
    thread_local! {
        static FILE: &'static syn::File =
            Box::leak(Box::new(syn::parse_file(&ffi_source()).expect("src/ffi.rs parses")));
    }
    FILE.with(|f| *f)
}

/// Every item of the file, modules (`mod tests`) included.
pub fn all_items() -> Vec<&'static Item> {
    fn walk(items: &'static [Item], out: &mut Vec<&'static Item>) {
        for item in items {
            out.push(item);
            if let Item::Mod(m) = item {
                if let Some((_, inner)) = &m.content {
                    walk(inner, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(&ffi_file().items, &mut out);
    out
}

/// `type X = <primitive>;` aliases, which canonical spelling expands.
fn prim_aliases() -> &'static BTreeMap<String, String> {
    static CELL: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    CELL.get_or_init(|| {
        let mut map = BTreeMap::new();
        for item in all_items() {
            if let Item::Type(t) = item {
                if let Type::Path(p) = &*t.ty {
                    let rhs = p.path.segments.last().expect("path").ident.to_string();
                    let canon = normalize_ident(&rhs);
                    if is_primitive(&canon) {
                        map.insert(t.ident.to_string(), canon);
                    }
                }
            }
        }
        map
    })
}

fn is_primitive(name: &str) -> bool {
    matches!(
        name,
        "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64" | "f32" | "f64" | "bool"
    )
}

fn normalize_ident(id: &str) -> String {
    match id {
        "usize" => "u64",
        "isize" => "i64",
        "c_int" => "i32",
        "c_uint" => "u32",
        other => other,
    }
    .to_owned()
}

/// The canonical spelling of a Rust type (same form as [`crate::manifest`]).
pub fn canon_rust(ty: &Type) -> String {
    match ty {
        Type::Path(p) => {
            let seg = p.path.segments.last().expect("path");
            let id = seg.ident.to_string();
            if let syn::PathArguments::AngleBracketed(args) = &seg.arguments {
                let inner: Vec<String> = args
                    .args
                    .iter()
                    .filter_map(|a| match a {
                        syn::GenericArgument::Type(t) => Some(canon_rust(t)),
                        _ => None,
                    })
                    .collect();
                return format!("{id}<{}>", inner.join(","));
            }
            let id = normalize_ident(&id);
            prim_aliases().get(&id).cloned().unwrap_or(id)
        }
        Type::Ptr(p) => {
            let constness = if p.mutability.is_some() {
                "*mut "
            } else {
                "*const "
            };
            format!("{constness}{}", canon_rust(&p.elem))
        }
        Type::Array(a) => format!("[{};{}]", canon_rust(&a.elem), expr_text(&a.len)),
        Type::Tuple(t) if t.elems.is_empty() => "()".to_owned(),
        Type::Paren(p) => canon_rust(&p.elem),
        Type::Group(g) => canon_rust(&g.elem),
        Type::BareFn(f) => {
            let params: Vec<String> = f.inputs.iter().map(|a| canon_rust(&a.ty)).collect();
            format!("fn({})->{}", params.join(","), canon_ret(&f.output))
        }
        other => format!("?{}", type_tag(other)),
    }
}

fn type_tag(ty: &Type) -> &'static str {
    match ty {
        Type::Reference(_) => "reference",
        Type::Slice(_) => "slice",
        Type::ImplTrait(_) => "impl",
        _ => "other",
    }
}

fn canon_ret(output: &syn::ReturnType) -> String {
    match output {
        syn::ReturnType::Default => "()".to_owned(),
        syn::ReturnType::Type(_, t) => canon_rust(t),
    }
}

fn expr_text(e: &Expr) -> String {
    match eval_int(e, &BTreeMap::new()) {
        Some(v) => v.to_string(),
        None => "?len".to_owned(),
    }
}

/// An `extern "C"` function declared in `ffi.rs`.
pub struct ExternFn {
    pub name: String,
    pub params: Vec<String>,
    pub ret: String,
}

pub fn extern_fns() -> Vec<ExternFn> {
    let mut out = Vec::new();
    for item in all_items() {
        let Item::ForeignMod(block) = item else {
            continue;
        };
        for f in &block.items {
            let ForeignItem::Fn(f) = f else { continue };
            let params = f
                .sig
                .inputs
                .iter()
                .map(|a| match a {
                    syn::FnArg::Typed(t) => canon_rust(&t.ty),
                    syn::FnArg::Receiver(_) => "self".to_owned(),
                })
                .collect();
            out.push(ExternFn {
                name: f.sig.ident.to_string(),
                params,
                ret: canon_ret(&f.sig.output),
            });
        }
    }
    out
}

/// A callback typedef (`pub type X = unsafe extern "C" fn(..)`), canonical params and return.
pub fn callback_aliases() -> Vec<(String, Vec<String>, String)> {
    let mut out = Vec::new();
    for item in all_items() {
        let Item::Type(t) = item else { continue };
        let Type::BareFn(f) = &*t.ty else { continue };
        out.push((
            t.ident.to_string(),
            f.inputs.iter().map(|a| canon_rust(&a.ty)).collect(),
            canon_ret(&f.output),
        ));
    }
    out
}

/// Evaluates the integer expressions constants are written with.
pub fn eval_int(e: &Expr, env: &BTreeMap<String, i128>) -> Option<i128> {
    match e {
        Expr::Lit(l) => match &l.lit {
            Lit::Int(i) => i.base10_parse::<i128>().ok(),
            Lit::Bool(b) => Some(i128::from(b.value)),
            _ => None,
        },
        Expr::Unary(u) if matches!(u.op, syn::UnOp::Neg(_)) => Some(-eval_int(&u.expr, env)?),
        Expr::Paren(p) => eval_int(&p.expr, env),
        Expr::Group(g) => eval_int(&g.expr, env),
        Expr::Cast(c) => eval_int(&c.expr, env),
        Expr::Path(p) => env.get(&p.path.segments.last()?.ident.to_string()).copied(),
        Expr::Binary(b) => {
            let (l, r) = (eval_int(&b.left, env)?, eval_int(&b.right, env)?);
            match b.op {
                syn::BinOp::Shl(_) => Some(l << r),
                syn::BinOp::BitOr(_) => Some(l | r),
                syn::BinOp::Add(_) => Some(l + r),
                _ => None,
            }
        }
        Expr::Call(c) => {
            let Expr::Path(p) = &*c.func else { return None };
            if p.path.segments.last()?.ident != "ghostty_mode_new" || c.args.len() != 2 {
                return None;
            }
            let value = eval_int(&c.args[0], env)?;
            let ansi = eval_int(&c.args[1], env)?;
            Some((value & 0x7FFF) | (ansi << 15))
        }
        _ => None,
    }
}

/// A `GHOSTTY_*` constant of `ffi.rs` with its evaluated value.
pub struct RustConst {
    pub name: String,
    pub value: Option<i128>,
}

pub fn ghostty_consts() -> Vec<RustConst> {
    let mut env = BTreeMap::new();
    let mut out = Vec::new();
    for item in all_items() {
        let Item::Const(c) = item else { continue };
        let name = c.ident.to_string();
        if !name.starts_with("GHOSTTY_") {
            continue;
        }
        let value = eval_int(&c.expr, &env);
        if let Some(v) = value {
            env.insert(name.clone(), v);
        }
        out.push(RustConst { name, value });
    }
    out
}

/// A `#[repr(C)]` struct or union with its field names.
pub struct ReprC {
    pub name: String,
    pub fields: Vec<String>,
}

pub fn repr_c_types() -> Vec<ReprC> {
    fn is_repr_c(attrs: &[syn::Attribute]) -> bool {
        attrs.iter().any(|a| {
            a.path().is_ident("repr")
                && a.parse_args_with(
                    syn::punctuated::Punctuated::<syn::Ident, Token![,]>::parse_terminated,
                )
                .is_ok_and(|ids| ids.iter().any(|i| i == "C"))
        })
    }
    let names = |f: &syn::Fields| -> Vec<String> {
        f.iter()
            .filter_map(|f| f.ident.as_ref().map(ToString::to_string))
            .collect()
    };
    let mut out = Vec::new();
    for item in all_items() {
        match item {
            Item::Struct(s) if is_repr_c(&s.attrs) => out.push(ReprC {
                name: s.ident.to_string(),
                fields: names(&s.fields),
            }),
            Item::Union(u) if is_repr_c(&u.attrs) => out.push(ReprC {
                name: u.ident.to_string(),
                fields: u
                    .fields
                    .named
                    .iter()
                    .filter_map(|f| f.ident.as_ref().map(ToString::to_string))
                    .collect(),
            }),
            _ => {}
        }
    }
    out
}

/// How a typed helper hands its value to the library.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Mode {
    /// `typed_get!`: the library writes the value.
    Get,
    /// `typed_set!(.., &T)`: a pointer to the value.
    Ref,
    /// `typed_set!(.., Option<&T>)`: a pointer to the value, or NULL.
    OptRef,
    /// `typed_set!(.., ptr T)`: the value is itself the pointer (callbacks, userdata).
    Ptr,
}

/// One `typed_get!` / `typed_set!` invocation.
pub struct TypedRow {
    pub macro_name: String,
    pub helper: String,
    pub ext: String,
    pub key: String,
    pub mode: Mode,
    /// Canonical Rust spelling of the value type.
    pub ty: String,
}

struct RowTokens {
    helper: syn::Ident,
    seed: Option<Type>,
    set_mode: Option<(Mode, Type)>,
    ext: syn::Ident,
    key: syn::Ident,
    ret: Option<Type>,
}

impl Parse for RowTokens {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        input.call(syn::Attribute::parse_outer)?;
        input.parse::<Token![fn]>()?;
        let helper = input.parse()?;
        let inner;
        syn::parenthesized!(inner in input);
        let (mut seed, mut set_mode) = (None, None);
        let handle_less = inner.fork().parse::<syn::Ident>().is_ok_and(|i| i == "ptr")
            && !inner.peek2(Token![,])
            && !inner.peek2(Token![<]);
        if handle_less {
            inner.parse::<syn::Ident>()?;
            set_mode = Some((Mode::Ptr, inner.parse()?));
        } else {
            let _handle: Type = inner.parse()?;
        }
        if !handle_less && inner.parse::<Option<Token![,]>>()?.is_some() && !inner.is_empty() {
            if inner.peek(Token![&]) {
                inner.parse::<Token![&]>()?;
                set_mode = Some((Mode::Ref, inner.parse()?));
            } else if inner.peek(syn::Ident) && inner.peek2(Token![:]) {
                inner.parse::<syn::Ident>()?;
                inner.parse::<Token![:]>()?;
                seed = Some(inner.parse()?);
            } else if inner.fork().parse::<syn::Ident>().is_ok_and(|i| i == "ptr")
                && !inner.peek2(Token![<])
            {
                inner.parse::<syn::Ident>()?;
                set_mode = Some((Mode::Ptr, inner.parse()?));
            } else {
                let ty: Type = inner.parse()?;
                let Type::Path(p) = &ty else {
                    return Err(inner.error("expected `Option<&T>`"));
                };
                let seg = p.path.segments.last().expect("segment");
                let syn::PathArguments::AngleBracketed(args) = &seg.arguments else {
                    return Err(inner.error("expected `Option<&T>`"));
                };
                let Some(syn::GenericArgument::Type(Type::Reference(r))) = args.args.first() else {
                    return Err(inner.error("expected `Option<&T>`"));
                };
                set_mode = Some((Mode::OptRef, (*r.elem).clone()));
            }
        }
        input.parse::<Token![=]>()?;
        let ext = input.parse()?;
        input.parse::<Token![,]>()?;
        let key = input.parse()?;
        let mut ret = None;
        if input.peek(Token![->]) {
            input.parse::<Token![->]>()?;
            ret = Some(input.parse()?);
        }
        if input.peek(Token![,]) {
            // `, raw`: the helper also returns the value on failure.
            input.parse::<Token![,]>()?;
            let word: syn::Ident = input.parse()?;
            if word != "raw" {
                return Err(syn::Error::new(word.span(), "expected `raw`"));
            }
        }
        let _ = input.parse::<Option<Token![;]>>()?;
        Ok(Self {
            helper,
            seed,
            set_mode,
            ext,
            key,
            ret,
        })
    }
}

/// Every typed-helper invocation in the file, with the problems found parsing them.
pub fn typed_rows() -> (Vec<TypedRow>, Vec<String>) {
    let (mut rows, mut errors) = (Vec::new(), Vec::new());
    for item in all_items() {
        let Item::Macro(m) = item else { continue };
        let Some(macro_name) = m.mac.path.get_ident().map(ToString::to_string) else {
            continue;
        };
        if macro_name != "typed_get" && macro_name != "typed_set" {
            continue;
        }
        match syn::parse2::<RowTokens>(m.mac.tokens.clone()) {
            Err(e) => errors.push(format!("{macro_name}!: cannot parse ({e})")),
            Ok(t) => {
                let (mode, ty) = if macro_name == "typed_get" {
                    match (&t.ret, &t.seed) {
                        (Some(ret), _) => (Mode::Get, canon_rust(ret)),
                        (None, Some(seed)) => (Mode::Get, canon_rust(seed)),
                        (None, None) => {
                            errors.push(format!(
                                "typed_get! {}: neither `-> Type` nor a seed",
                                t.helper
                            ));
                            continue;
                        }
                    }
                } else {
                    match &t.set_mode {
                        Some((mode, ty)) => (*mode, canon_rust(ty)),
                        None => {
                            errors.push(format!("typed_set! {}: no value type", t.helper));
                            continue;
                        }
                    }
                };
                if let (Some(seed), Mode::Get) = (&t.seed, mode) {
                    if canon_rust(seed) != ty {
                        errors.push(format!(
                            "typed_get! {}: seed type differs from the result",
                            t.helper
                        ));
                    }
                }
                rows.push(TypedRow {
                    macro_name,
                    helper: t.helper.to_string(),
                    ext: t.ext.to_string(),
                    key: t.key.to_string(),
                    mode,
                    ty,
                });
            }
        }
    }
    (rows, errors)
}

/// Finds calls to `names` made outside the typed macros.
pub struct CallScan<'a> {
    pub names: &'a std::collections::BTreeSet<String>,
    stack: Vec<String>,
    pub hits: Vec<String>,
}

impl<'a> CallScan<'a> {
    pub fn new(names: &'a std::collections::BTreeSet<String>) -> Self {
        Self {
            names,
            stack: Vec::new(),
            hits: Vec::new(),
        }
    }

    fn here(&self) -> String {
        self.stack
            .last()
            .cloned()
            .unwrap_or_else(|| "<module level>".to_owned())
    }

    fn scan_tokens(&mut self, tokens: proc_macro2::TokenStream) {
        for tt in tokens {
            match tt {
                proc_macro2::TokenTree::Ident(i) if self.names.contains(&i.to_string()) => {
                    let hit = format!("{} mentions {i} inside a macro", self.here());
                    self.hits.push(hit);
                }
                proc_macro2::TokenTree::Group(g) => self.scan_tokens(g.stream()),
                _ => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for CallScan<'_> {
    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        self.stack.push(f.sig.ident.to_string());
        syn::visit::visit_item_fn(self, f);
        self.stack.pop();
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        self.stack.push(f.sig.ident.to_string());
        syn::visit::visit_impl_item_fn(self, f);
        self.stack.pop();
    }

    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let Expr::Path(p) = &*c.func {
            if let Some(last) = p.path.segments.last() {
                if self.names.contains(&last.ident.to_string()) {
                    let hit = format!("{} calls {}", self.here(), last.ident);
                    self.hits.push(hit);
                }
            }
        }
        syn::visit::visit_expr_call(self, c);
    }

    fn visit_item_macro(&mut self, m: &'ast syn::ItemMacro) {
        // `macro_rules!` definitions and the typed helpers are the allowed places.
        let allowed = m.ident.is_some()
            || m.mac.path.is_ident("typed_get")
            || m.mac.path.is_ident("typed_set");
        if !allowed {
            self.scan_tokens(m.mac.tokens.clone());
        }
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        if !(m.path.is_ident("typed_get") || m.path.is_ident("typed_set")) {
            self.scan_tokens(m.tokens.clone());
        }
    }
}
