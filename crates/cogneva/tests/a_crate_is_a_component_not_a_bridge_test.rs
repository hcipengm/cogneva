//! principle: feedback_no_glue_layers
//! Gate: the workspace carries components, not a layer between them.
//!
//! 用户明确反对 bridge/胶水层代码，要求架构干净整洁。
//!
//! `core_boundary_contract_test` and `crate_dependency_contract_test` already
//! forbid one component reaching into another, so a layer cannot enter this
//! workspace as an edge. The one shape left to it is a crate: a member whose
//! purpose is to be a second name for code that already exists. That is glue at
//! crate granularity -- every call site goes through it, it owns nothing, and a
//! change to the thing behind it is a change to it as well.
//!
//! Three sentences, each read off the tree:
//!
//! 1. no member directory carries a layer word as one of its name segments;
//! 2. every member declares items of its own in its production sources -- one
//!    of `fn`, `struct`, `enum`, `trait`, `type`, `const`, `static`, `impl`,
//!    `macro_rules!`, `union` -- and not only `use` / `pub use` lines;
//! 3. the census read every member the manifest named, and at least
//!    `MIN_MEMBERS` of them, so neither rule above passes over the empty set.
//!
//! What this does not judge: whether a given function forwards its arguments.
//! That is a judgement about code, and a decorator that forwards deliberately is
//! not this rule's target. Only the crate-shaped layer is, because a crate is
//! the shape a layer is actually added in.

use crate::common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use common::lex::{blank, Dialect};
use common::routes::{read, read_repo, repo_root};
use common::rust_production::{production_sources, production_text, relative_name};

/// A census that named fewer members than this has read the wrong thing, and
/// both rules below would then be judging an empty set.
const MIN_MEMBERS: usize = 20;

/// The words no member may be named after. A layer sits between two pieces and
/// owns neither, so a crate carrying one of these as a name segment is
/// announcing that shape.
const LAYER_WORDS: [&str; 6] = [
    "bridge",
    "glue",
    "shim",
    "facade",
    "middleman",
    "passthrough",
];

/// The keywords that make a crate own something, as opposed to re-exporting
/// names it did not define. Deliberately generous: over-counting makes this
/// rule quieter, and a gate that reads too little is the failure it cannot
/// afford.
const ITEM_KEYWORDS: [&str; 10] = [
    "fn ",
    "struct ",
    "enum ",
    "trait ",
    "type ",
    "const ",
    "static ",
    "impl ",
    "macro_rules!",
    "union ",
];

/// What the workspace looks like from the manifest and from the sources.
struct Census {
    /// The member directories the root manifest names.
    named: BTreeSet<String>,
    /// The members the source walk actually read a file for.
    reached: BTreeSet<String>,
    /// The members whose whole production surface is `use` / `pub use` lines.
    forwarded: Vec<String>,
}

/// The members the root manifest names, as `(directory, directory name)`.
///
/// A line reader rather than a TOML parser: this gate reads one array of quoted
/// paths, and the workspace carries no TOML dependency for its tests to borrow.
fn members_from_manifest(manifest: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut inside = false;
    for line in manifest.lines() {
        let text = line.split('#').next().unwrap_or_default().trim();
        if !inside {
            inside = text.starts_with("members") && text.contains('[');
            continue;
        }
        if text.starts_with(']') {
            break;
        }
        if let Some(path) = text.split('"').nth(1) {
            let name = path.rsplit('/').next().unwrap_or(path);
            out.push((path.to_string(), name.to_string()));
        }
    }
    out
}

/// The layer word a member's directory name carries, if it carries one.
///
/// Segments, not substrings: `cog-gateway` and `abridged` stay green, while a
/// crate that does mean to be the layer has to spell the word out.
fn layer_word_in(name: &str) -> Option<&'static str> {
    let segments: Vec<&str> = name
        .split(['-', '_'])
        .filter(|segment| !segment.is_empty())
        .collect();
    LAYER_WORDS.into_iter().find(|&word| {
        segments
            .iter()
            .any(|segment| segment.eq_ignore_ascii_case(word))
    })
}

/// Whether a member's production surface declares anything of its own.
///
/// The `#[cfg(test)]` half is dropped first, because a fixture is not the crate
/// carrying production code; comments and string literals are blanked next,
/// because a `struct` written in a doc comment is not an item.
fn declares_its_own_code(text: &str) -> bool {
    let code = blank(&production_text(text), Dialect::Rust);
    ITEM_KEYWORDS.iter().any(|keyword| code.contains(keyword))
}

/// Read every member's production sources into one text per member.
fn census(root: &Path, members: &[(String, String)]) -> Census {
    let mut per_member: BTreeMap<String, String> = BTreeMap::new();
    for path in production_sources(root) {
        let name = relative_name(root, path.as_path());
        let found = members.iter().find(|(dir, _)| {
            name.strip_prefix(dir.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        });
        let Some((dir, _)) = found else {
            continue;
        };
        per_member
            .entry(dir.clone())
            .or_default()
            .push_str(read(path.as_path()).as_str());
    }
    let named: BTreeSet<String> = members.iter().map(|(dir, _)| dir.clone()).collect();
    let reached: BTreeSet<String> = per_member.keys().cloned().collect();
    let mut forwarded: Vec<String> = per_member
        .iter()
        .filter(|(_, text)| !declares_its_own_code(text))
        .map(|(dir, _)| dir.clone())
        .collect();
    forwarded.sort();
    Census {
        named,
        reached,
        forwarded,
    }
}

#[test]
fn no_member_is_named_after_a_layer() {
    let members = members_from_manifest(&read_repo("Cargo.toml"));
    let count = members.len();
    assert!(
        count >= MIN_MEMBERS,
        "the manifest named {count} members (floor {MIN_MEMBERS}): the reader did not reach the \
         list, and the rule below would be judging nothing"
    );
    let mut named: Vec<String> = Vec::new();
    for (dir, name) in &members {
        if let Some(word) = layer_word_in(name) {
            named.push(format!("{dir} ({word})"));
        }
    }
    assert!(
        named.is_empty(),
        "these members are named after a layer: {named:?}. A bridge or glue crate is a second \
         name for code that already exists: every call site goes through it, it owns nothing, \
         and the component on either side of it stops being the component a reader can follow."
    );
}

#[test]
fn a_layer_word_is_a_segment_and_not_a_substring() {
    for red in [
        "cog-bridge",
        "cog-glue",
        "cog-shim",
        "cog-facade",
        "cog-middleman",
        "cog-passthrough",
        "bridge_water",
        "glue-layer",
    ] {
        assert!(
            layer_word_in(red).is_some(),
            "{red} carries a layer word as a name segment and has to be reported"
        );
    }
    for green in ["cog-gateway", "abridged", "cog-core", "cog-bridging"] {
        assert!(
            layer_word_in(green).is_none(),
            "{green} carries a layer word only as part of a segment, which is not this rule"
        );
    }
}

#[test]
fn no_member_is_only_a_name_for_another_crates_code() {
    let root = repo_root();
    let members = members_from_manifest(&read_repo("Cargo.toml"));
    let found = census(&root, &members);
    let count = found.named.len();
    assert!(
        count >= MIN_MEMBERS,
        "the manifest named {count} members (floor {MIN_MEMBERS}): the census did not reach the \
         list"
    );
    let unreached: Vec<&String> = found.named.difference(&found.reached).collect();
    assert!(
        unreached.is_empty(),
        "these members were named by the manifest and no production source was read for them: \
         {unreached:?}. A member whose directory the walk skipped and a clean crate read the \
         same way, so the rule below cannot claim to have judged them."
    );
    assert!(
        found.forwarded.is_empty(),
        "these members declare nothing of their own -- their whole production surface is `use` \
         and `pub use` lines: {:?}. That is a glue layer at crate granularity: a second name for \
         code that already exists, with nothing inside it that a change could be about.",
        found.forwarded
    );
}

#[test]
fn a_crate_of_reexports_is_reported_and_a_crate_with_an_item_is_not() {
    let forwarder = "pub use cog_core::error::*;\n\
                     pub use cog_core::AgentId;\n\
                     use std::path::Path;\n";
    let owner = "pub use cog_core::error::*;\n\
                 pub fn route() {}\n";
    assert!(
        !declares_its_own_code(forwarder),
        "a crate of re-exports read as a crate with code in it"
    );
    assert!(
        declares_its_own_code(owner),
        "a crate with a `fn` of its own has to count as owning something"
    );
}

fn is_ident(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_')
}

/// Every module path `cog-core` exposes, read out of its own `pub mod` tree.
fn core_module_paths(root: &Path) -> BTreeSet<String> {
    fn walk(root: &Path, file: &Path, prefix: &str, out: &mut BTreeSet<String>) {
        let raw = read(file);
        let text = production_text(&raw);
        for line in text.lines() {
            let line = line.trim();
            let Some(rest) = line.strip_prefix("pub mod ") else {
                continue;
            };
            let Some(name) = rest.strip_suffix(';') else {
                continue;
            };
            let name = name.trim();
            if !is_ident(name) {
                continue;
            }
            let path = if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}::{name}")
            };
            out.insert(path.clone());
            let base = root.join("crates/cog-core/src");
            let dir = path.replace("::", "/");
            for candidate in [
                base.join(format!("{dir}.rs")),
                base.join(&dir).join("mod.rs"),
            ] {
                if candidate.is_file() {
                    walk(root, &candidate, &path, out);
                    break;
                }
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(root, &root.join("crates/cog-core/src/lib.rs"), "", &mut out);
    out
}

/// The `use` statements in a file, as `(is_pub, tree)`.
///
/// The text has already been lexed: comments, string literals and `#[cfg(test)]`
/// halves are gone, so a `use` line is code and only code.
fn use_statements(code: &str) -> Vec<(bool, String)> {
    let prefix = |line: &str| -> Option<(bool, &str)> {
        if let Some(rest) = line.strip_prefix("pub use ") {
            return Some((true, rest));
        }
        if let Some(rest) = line.strip_prefix("use ") {
            return Some((false, rest));
        }
        if let Some(rest) = line.strip_prefix("pub(") {
            if let Some(at) = rest.find(") use ") {
                return Some((true, &rest[at + ") use ".len()..]));
            }
        }
        None
    };
    let mut out = Vec::new();
    let mut acc = String::new();
    let mut public = false;
    for line in code.lines() {
        let line = line.trim();
        if acc.is_empty() {
            let Some((is_pub, rest)) = prefix(line) else {
                continue;
            };
            public = is_pub;
            acc.push_str(rest);
        } else {
            acc.push(' ');
            acc.push_str(line);
        }
        if let Some(end) = acc.find(';') {
            out.push((public, acc[..end].trim().to_owned()));
            acc.clear();
        }
    }
    out
}

fn split_top_level_commas(body: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (at, ch) in body.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(&body[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    out.push(&body[start..]);
    out
}

/// Expand one use tree into `(full path, local name)` pairs.
fn flatten_use_tree(tree: &str) -> Vec<(String, String)> {
    let tree = tree.trim();
    if let Some(open) = tree.find('{') {
        let mut depth = 0usize;
        let mut close = None;
        for (at, ch) in tree[open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(open + at);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(close) = close else {
            return Vec::new();
        };
        let prefix = tree[..open].trim().trim_end_matches("::");
        let mut out = Vec::new();
        for part in split_top_level_commas(&tree[open + 1..close]) {
            for (path, name) in flatten_use_tree(part.trim()) {
                if path == "self" {
                    let local = if name == "self" {
                        prefix.rsplit("::").next().unwrap_or(prefix).to_owned()
                    } else {
                        name
                    };
                    out.push((prefix.to_owned(), local));
                    continue;
                }
                let full = if prefix.is_empty() {
                    path
                } else {
                    format!("{prefix}::{path}")
                };
                out.push((full, name));
            }
        }
        return out;
    }
    let (body, alias) = match tree.rsplit_once(" as ") {
        Some((body, alias)) => (body.trim(), Some(alias.trim())),
        None => (tree, None),
    };
    let path = body.trim().trim_start_matches("::").to_owned();
    if path.is_empty() {
        return Vec::new();
    }
    let name = if path.ends_with("::*") || path == "*" {
        "*".to_owned()
    } else {
        alias
            .unwrap_or_else(|| path.rsplit("::").next().unwrap_or_default())
            .to_owned()
    };
    vec![(path, name)]
}

/// Roundabout references a component file makes to `cog_core`: a public
/// re-export of core's surface, or a `use` alias that makes a core module look
/// like a local module.
fn cog_core_reference_offences(rel: &str, code: &str, modules: &BTreeSet<String>) -> Vec<String> {
    let statements = use_statements(code);
    let mut imported_from_core: BTreeSet<String> = BTreeSet::new();
    for (_, tree) in &statements {
        for (path, name) in flatten_use_tree(tree) {
            if path == "cog_core" || path.starts_with("cog_core::") {
                if name != "*" {
                    imported_from_core.insert(name);
                }
            }
        }
    }

    let mut out = Vec::new();
    for (public, tree) in &statements {
        for (path, name) in flatten_use_tree(tree) {
            let is_core = path == "cog_core" || path.starts_with("cog_core::");
            if is_core {
                if *public {
                    out.push(format!("{rel}: `pub use {path};` re-exports cog_core"));
                } else if let Some(rest) = path.strip_prefix("cog_core::") {
                    if modules.contains(rest) {
                        out.push(format!(
                            "{rel}: `use cog_core::{rest};` aliases a core module"
                        ));
                    }
                }
                continue;
            }
            if !*public {
                continue;
            }
            let leaf = path.rsplit("::").next().unwrap_or(&path);
            let local_alias = path == leaf || path == format!("self::{leaf}");
            if local_alias
                && (imported_from_core.contains(leaf) || imported_from_core.contains(&name))
            {
                out.push(format!(
                    "{rel}: `pub use {path};` re-exports a name imported from cog_core"
                ));
            }
        }
    }
    out
}

/// A component reaches `cog_core` by its own path, never by aliasing a module
/// into its namespace or re-exporting core's surface as its own.
#[test]
fn no_component_reexports_or_aliases_cog_core() {
    let root = repo_root();
    let modules = core_module_paths(&root);
    assert!(
        modules.len() >= 20,
        "read {} module paths out of `cog-core`: the scan did not reach the crate and every \
         rule below would be measuring an empty set",
        modules.len()
    );
    let mut offenders = Vec::new();
    for path in production_sources(&root) {
        let rel = relative_name(&root, &path);
        let parts: Vec<&str> = rel.split('/').collect();
        let (Some("crates"), Some(dir)) = (parts.first().copied(), parts.get(1).copied()) else {
            continue;
        };
        if dir == "cog-core" {
            continue;
        }
        let raw = read(path.as_path());
        let code = blank(&production_text(&raw), Dialect::Rust);
        offenders.extend(cog_core_reference_offences(&rel, &code, &modules));
    }
    assert!(
        offenders.is_empty(),
        "components are reaching cog_core through a second name:\n  {}\n\
         A component depends on cog_core directly and names it at the call site. `pub use \
         cog_core::...` turns the component into a bridge for core's surface; `use \
         cog_core::<module>;` makes a core module look like the component's own (`crate::\
         <module>`), so a reader follows a path that is not where the code lives. Import the \
         item you need, or spell `cog_core::<module>::...` at the call site.",
        offenders.join("\n  ")
    );
}

#[test]
fn the_cog_core_reexport_scan_separates_direct_uses_from_roundabout_ones() {
    let modules: BTreeSet<String> = ["contract", "metric_names", "build_cache_readings"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let bad = [
        "pub use cog_core::error::*;",
        "use cog_core::Foo;\npub use Foo;",
        "use cog_core::metric_names;",
        "use cog_core::build_cache_readings as readings;",
        "use cog_core::{contract, SFError};",
    ];
    for code in bad {
        assert!(
            !cog_core_reference_offences("x.rs", code, &modules).is_empty(),
            "a roundabout reference was not reported: {code}"
        );
    }
    let good = [
        "use cog_core::SFError;",
        "use cog_core::metric_names::KUMA;",
        "use cog_core::contract::eval_case_job::{QueuedCase, Isolation};",
        "pub fn route() {}",
    ];
    for code in good {
        assert!(
            cog_core_reference_offences("x.rs", code, &modules).is_empty(),
            "a direct use of a cog_core item was reported: {code}"
        );
    }
}
