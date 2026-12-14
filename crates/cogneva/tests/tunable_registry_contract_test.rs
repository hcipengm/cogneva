// reads: deploy/helm/cogneva/values.yaml subject
//! principle: feedback_a_whole_tree_census_reads_shapes_so_new_artifacts_must_declare_themselves
//! principle: feedback_a_chart_value_without_a_registry_row_stops_every_later_rev_not_just_its_own
//! Every number a deployment ships is one of three things: something a
//! measurement sets, something a deployment names, or something that is not a
//! dial at all. Only the first moves when the world it reads moves -- and the
//! other two look exactly like it, because a number a loop computed and a number
//! somebody typed are the same number on the page.
//!
//! The judgement is written down **on the leaf itself**, as a comment block
//! directly above it in `values.yaml` -- the same shape the Rust half uses, where
//! a numeric `const` carries its `// cap:` line in the comment block above it.
//! There is no second file: a hand-kept table is a list somebody has to remember
//! to update, and the leaf would then be judged by a file that drifts away from
//! it. A comment block that is not attached to a leaf is red (a renamed key
//! leaves its judgement behind), and a leaf with no block is red (a new dial
//! nobody has judged). This test holds the blocks to the chart and to the code
//! in five directions:
//! - every numeric leaf has exactly one block, and every block sits on a numeric
//!   leaf. The set is read from `values.yaml` on every run, so a value that is
//!   added without a block is a hole this test names rather than an absence
//!   nobody notices -- "nobody has looked at this yet" has to be a missing block,
//!   not a silently unjudged number.
//! - **the block carries no class word.** `# tunable:` is the whole first line.
//!   The class is computed: a block with a `proof:` line is a value somebody is
//!   measuring; a block without one is a decision the deployment owns. A word
//!   typed on the line is reported, because a word is the entry that used to let
//!   a row shed its obligations by being edited -- `derived` becoming `fixed`
//!   deleted the reading it had to name and the test it had to point at, and the
//!   two rows read identically afterwards.
//! - every block says something: the reading a measured value follows, or the
//!   agreement a chosen value is.
//! - a block with a proof names the reading its number lands on, a test that
//!   shows the number following its input, and that test says `// proves:
//!   <key>` back. A comment claiming a value tracks the world is not evidence
//!   that it does; the test is the part of the claim a machine can refuse, and
//!   two ends naming each other is what keeps a rename from leaving one behind.
//! - a block that lands on a reading uses a word the reading can carry, and the
//!   file it names publishes that metric and that label. A value registered as
//!   measured while its publisher never says so reads as a number that tracks the
//!   world and is not one -- the failure this is here to catch, since a cap that
//!   stopped tracking its volume is a steady number either way.
//!
//! What this test does not judge: the delivered document. `values.yaml` is the
//! chart's dials; `deploy/helm/cogneva/files/cogneva.json` is the application
//! document, and its leaves are asked for a same-place `_comment_<key>` note by
//! `crates/cogneva/tests/shipped_config_numbers_are_registered_test.rs`. A
//! number can pass here and be a hand-picked one there: the two surfaces answer
//! for different documents, and neither exempts the other.
//!
//! A key with no block is the same hole as a key with no loop. A numeric leaf of
//! `values.yaml` with no block is a number nobody has said a measurement should
//! move; a block with a proof whose test is missing, or names something that is
//! not a test, is a number that claims a loop and has none. Both read as the same
//! number on the page, and both are refused by the same test below -- a ledger
//! that answered them in two voices would let a reader believe the half that
//! happened to be checked.
//!
//! The Rust half is the same hole written the other way: a numeric `const` in
//! production code with no `// cap:` line above it is a number that never went
//! through the chart, and `rust_capacity_constants_registry_test.rs` is where
//! that is judged. What "has a loop" means is a fact about one row rather than a
//! slogan: `evolution.buildGate.maxConcurrent` is the dial whose block carries
//! both ends in place -- a `proof:`, published as `BUILD_GATE_CEILING` under the
//! label `dimension`, proven by `the_ceiling_is_the_tightest_dimension` in
//! `crates/cog-reflection/src/build_gate/mod.rs`, whose `// proves:` lines name
//! this leaf and its siblings, and where the gate takes the tightest of the
//! host's dimensions and names the one that decided it.

use crate::common;

use common::routes::{read, walk_all};

use common::routes::repo_root;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use cog_core::build_cache_readings::{
    BuildCacheReadings, CapSource, BUILD_TARGET_CAP_METRIC, SOURCE_LABEL,
};
use cog_core::Observable;

/// The chart whose numeric leaves each carry their own judgement.
const VALUES: &str = "deploy/helm/cogneva/values.yaml";

/// The metric identifier the `source`-labelled cache readings are published
/// under. Rows that name it are the ones a bounded cache can be checked against.
const CAP_METRIC: &str = "BUILD_TARGET_CAP_METRIC";

/// Where a value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// A measurement loop sets it, so it moves when the input it reads moves.
    Derived,
    /// Not a dial: a protocol number or a practice, which no measurement should
    /// move. Registered so that "fixed by agreement" and "nobody has derived
    /// this yet" are told apart by the row rather than by whoever reads it next.
    Fixed,
}

impl Source {
    /// The word this source is published under, or `None` for a value that
    /// reaches no reading.
    ///
    /// These are the label's words, not this enum's names: the domain of the
    /// label is the subset of these that can appear on a reading, and a value
    /// that lands on none never says anything.
    fn as_label(self) -> Option<&'static str> {
        match self {
            Source::Derived => Some("derived"),
            Source::Fixed => None,
        }
    }
}

/// Every judgement written on a leaf of the chart, and every comment block that
/// claims to be one but is not attached to a numeric leaf.
#[derive(Debug, Default)]
struct Accounts {
    rows: Vec<Row>,
    /// Blocks that are not directly above a numeric leaf, with the line they
    /// start on: a renamed key leaves its judgement behind, and that block must
    /// not be read as judging whatever leaf moved into its place.
    stray: Vec<String>,
}

/// One dial this repository ships.
#[derive(Debug)]
struct Row {
    /// The chart key a deployment sets, spelled as a dotted path into
    /// `values.yaml`.
    key: String,
    /// Where the value comes from today.
    source: Source,
    /// Why it is not derived. A derived row says what input it reads instead.
    why: String,
    /// The publisher and the reading, for a value whose number reaches one.
    published: Option<Published>,
    /// For a derived row: the test that shows the value following its input.
    proof: Option<Proof>,
    /// For a number taken from one measurement rather than a loop: which
    /// reading it came from, when it was taken, and what it read.
    measured_once: Option<MeasuredOnce>,
}

/// A number whose basis is a reading somebody took once.
///
/// This is the shape between the other two: a `proof:` row is one a loop
/// re-takes, and a row with neither line is a decision that never rested on a
/// reading at all. A one-off measurement is neither -- the value really did
/// come off the machine, so calling it a decision hides that, and there is no
/// loop, so calling it derived would promise a re-take nobody runs. Naming the
/// series, the day and the number read keeps the debt in a form a reader can
/// check: the series must exist on the recorded producer surface, so the day
/// the exporter stops emitting it this line goes red instead of reading as a
/// measurement forever.
#[derive(Debug)]
struct MeasuredOnce {
    /// The series the measurement was read off.
    series: String,
    /// `YYYY-MM-DD`: when it was taken. A bound with no date reads as a fact
    /// that was always true.
    date: String,
    /// What the reading said, which is the observation the number rests on.
    found: String,
}

#[derive(Debug)]
struct Published {
    /// The file that builds the value for this key.
    owner: String,
    /// The file that publishes the reading.
    file: String,
    /// The metric constant the reading is published under.
    metric: String,
    /// The label on that reading that carries where the value came from.
    label: String,
    /// For a derived row: what makes the loop compute the number again --
    /// `periodic` (a timer) or `event` (a request or a pass that carries it).
    /// Absent on a fixed row, which has no loop to tick.
    cadence: Option<String>,
}

#[derive(Debug)]
struct Proof {
    file: String,
    test: String,
    /// The test that shows the loop computing the number again in the same
    /// process, rather than measuring it once at start-up.
    beat: String,
    /// The counter or last-beat reading the beat test reads, and the published
    /// file carries. A claim that a loop runs is worth nothing if nothing
    /// counts the beats.
    evidence: String,
}

/// Read every judgement off the leaves of `values.yaml`.
///
/// The block is a run of comment lines whose first line is `# tunable:`, sitting
/// directly above the leaf it judges. Nothing here knows a list of keys: the
/// population is whatever the chart ships, and a leaf with no block is reported
/// by the caller as a hole rather than as an unknown row.
fn accounts() -> Accounts {
    accounts_from(&read(&repo_root().join(VALUES)))
}

/// 同一套判读，作用在**给的那份 `values.yaml` 文本**上。
///
/// 拆出这一层是为了能读基分支上的那一份：判据要问「这一笔有没有多出一个界形却
/// 没有证明的数」，那要拿基分支的叶子过同一台判读机，而不是在这里留一份豁免名单。
fn accounts_from(text: &str) -> Accounts {
    let lines: Vec<&str> = text.lines().collect();
    let leaves = leaf_lines(&lines);

    let mut accounts = Accounts::default();
    let mut index = 0;
    while index < lines.len() {
        let trimmed = lines[index].trim_start();
        let Some(rest) = trimmed.strip_prefix("# tunable:") else {
            index += 1;
            continue;
        };
        let start = index;
        let mut why = String::new();
        let mut published = None;
        let mut proof = None;
        let mut measured_once = None;
        // The class is not a word on this line: it is whether the block carries
        // the evidence. A word typed here is a judgement nobody reads, which is
        // the shape this registry is here to take away -- so it is reported
        // instead of honoured.
        let word = rest.trim().to_string();
        if !word.is_empty() {
            accounts.stray.push(format!(
                "{}:{}: `# tunable: {word}` 带着一个分类词。这一行的分类由证据算出——\
                 块里有 `proof:` 就是 `derived`，没有就是部署自己的决定；词本身不再是入口",
                VALUES,
                start + 1
            ));
        }
        // The block is contiguous; anything else ends it.
        while index < lines.len() {
            let line = lines[index].trim_start();
            let Some(body) = line.strip_prefix('#') else {
                break;
            };
            let body = body.trim();
            if index == start {
                // 第一行只有 `tunable:` 本身，词已在上面判过。
            } else if let Some(text) = body.strip_prefix("why:") {
                if !why.is_empty() {
                    why.push(' ');
                }
                why.push_str(text.trim());
            } else if let Some(text) = body.strip_prefix("published:") {
                published = Some(published_from(field_map(text, start + 1)));
            } else if let Some(text) = body.strip_prefix("proof:") {
                proof = Some(proof_from(field_map(text, start + 1)));
            } else if let Some(text) = body.strip_prefix("measured-once:") {
                measured_once = Some(measured_once_from(field_map(text, start + 1)));
            }
            index += 1;
        }

        let Some(key) = leaves.get(&index) else {
            accounts.stray.push(format!(
                "{}:{}: this judgement is not attached to a numeric leaf",
                VALUES,
                start + 1
            ));
            continue;
        };
        // 分类由证据算出：块里点了证明的那一行，就是「有人在量它」；没有这一行，
        // 它就是部署自己的一个决定。两者都不是的（没人量、也没理由）由
        // `every_row_says_why_it_is_not_derived` 判。
        let source = if proof.is_some() {
            Source::Derived
        } else {
            Source::Fixed
        };
        accounts.rows.push(Row {
            key: key.clone(),
            source,
            why,
            published,
            proof,
            measured_once,
        });
    }
    accounts
}

/// The `key=value` fields of a `# published:` / `# proof:` line.
fn field_map(text: &str, line: usize) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for field in text.split_whitespace() {
        let Some((key, value)) = field.split_once('=') else {
            panic!(
                "{VALUES}:{line}: `{field}` is not a `key=value` field; the block's \
                 fields are read positionally and a bare word would be dropped in \
                 silence"
            );
        };
        map.insert(key.to_string(), value.to_string());
    }
    map
}

fn published_from(mut fields: BTreeMap<String, String>) -> Published {
    let take = |fields: &mut BTreeMap<String, String>, name: &str| {
        fields.remove(name).unwrap_or_else(|| {
            panic!("{VALUES}: a `# published:` line is missing `{name}=`, and a reading nobody can find is not one")
        })
    };
    let cadence = fields.remove("cadence");
    Published {
        owner: take(&mut fields, "owner"),
        file: take(&mut fields, "file"),
        metric: take(&mut fields, "metric"),
        label: take(&mut fields, "label"),
        cadence,
    }
}

fn proof_from(mut fields: BTreeMap<String, String>) -> Proof {
    let take = |fields: &mut BTreeMap<String, String>, name: &str| {
        fields.remove(name).unwrap_or_else(|| {
            panic!("{VALUES}: a `# proof:` line is missing `{name}=`, and a proof nobody can find is not one")
        })
    };
    Proof {
        file: take(&mut fields, "file"),
        test: take(&mut fields, "test"),
        beat: take(&mut fields, "beat"),
        evidence: take(&mut fields, "evidence"),
    }
}

fn measured_once_from(mut fields: BTreeMap<String, String>) -> MeasuredOnce {
    let take = |fields: &mut BTreeMap<String, String>, name: &str| {
        fields.remove(name).unwrap_or_else(|| {
            panic!(
                "{VALUES}: a `# measured-once:` line is missing `{name}=`; a measurement \
                 that names neither its reading nor its day cannot be checked later"
            )
        })
    };
    MeasuredOnce {
        series: take(&mut fields, "series"),
        date: take(&mut fields, "date"),
        found: take(&mut fields, "found"),
    }
}

/// The series the postgres exporter was measured emitting, one per line under
/// `series:` in its inventory. A trailing `*` is a prefix, as the inventory
/// uses it (`pg_settings_*`).
fn exporter_series() -> Vec<String> {
    let path = repo_root().join("deploy/images/postgres-exporter.series.yaml");
    let text = read(&path);
    let mut series = Vec::new();
    let mut in_list = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed == "series:" {
            in_list = true;
            continue;
        }
        if let Some(item) = trimmed.strip_prefix("- ") {
            if in_list {
                series.push(item.trim().trim_matches('"').to_string());
            }
            continue;
        }
        in_list = false;
    }
    assert!(
        !series.is_empty(),
        "{} names no series: the one-off measurements below cannot be checked",
        path.display()
    );
    series
}

/// The dotted path of every numeric leaf, keyed by the line it is written on.
fn leaf_lines(lines: &[&str]) -> BTreeMap<usize, String> {
    let mut stack: Vec<(usize, String)> = Vec::new();
    let mut out = BTreeMap::new();
    let mut skip_until: Option<usize> = None;
    for (index, line) in lines.iter().enumerate() {
        if let Some(indent) = skip_until {
            if line.trim().is_empty() || indent_of(line) > indent {
                continue;
            }
            skip_until = None;
        }
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("- ") {
            continue;
        }
        let Some((indent, key, value)) = split_key_line(line) else {
            continue;
        };
        while stack.last().is_some_and(|(higher, _)| *higher >= indent) {
            stack.pop();
        }
        if value == "|" || value == "|-" || value == ">" || value == ">-" {
            skip_until = Some(indent);
            stack.push((indent, key));
            continue;
        }
        if value.is_empty() {
            stack.push((indent, key));
            continue;
        }
        if is_quantity(&value) || value.eq_ignore_ascii_case("auto") {
            let path = stack
                .iter()
                .map(|(_, key)| key.as_str())
                .chain(std::iter::once(key.as_str()))
                .collect::<Vec<_>>()
                .join(".");
            out.insert(index, path);
        }
    }
    out
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// `(indent, key, value)` for a `key: value` line of the chart.
fn split_key_line(line: &str) -> Option<(usize, String, String)> {
    let indent = indent_of(line);
    let rest = line.trim_start();
    let (key, value) = rest.split_once(':')?;
    let key = key.trim();
    if key.is_empty() || key.contains(' ') || key.contains('"') || key.contains('\'') {
        return None;
    }
    let value = value.trim();
    let value = match value.split_once(" #") {
        Some((before, _)) => before.trim(),
        None => value,
    };
    let value = value.trim_matches(|c| c == '"' || c == '\'');
    Some((indent, key.to_string(), value.to_string()))
}

/// `text` without its line comments.
///
/// A call is being searched for, and a file that mentions one in prose without
/// making it would answer for code it does not have, so what is searched is the
/// code. Cutting at the first `//` on a line is enough here: what it gets wrong
/// is a `//` inside a string literal, which would have to be a URL for a call to
/// hide behind it.
fn without_line_comments(text: &str) -> String {
    text.lines()
        .map(|line| line.split_once("//").map_or(line, |(code, _)| code))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether the code in `file` says the cap it publishes came from a loop.
fn says_the_cap_is_derived(file: &str) -> bool {
    without_line_comments(&read(&repo_root().join(file)))
        .contains(".with_cap_source(CapSource::Derived)")
}

/// Whether `text` holds `fn <name>(` and the attribute immediately above it is a
/// test attribute. A function doesn't prove anything unless something runs it.
fn has_test(text: &str, name: &str) -> bool {
    let needle = format!("fn {name}(");
    let Some(at) = text.find(&needle) else {
        return false;
    };
    let above = &text[..at];
    above
        .rsplit_once('\n')
        .map(|(_, line)| line.trim())
        .is_some_and(|line| line == "#[test]" || line == "#[tokio::test]")
        || above
            .rsplit('\n')
            .take(2)
            .any(|line| line.trim() == "#[test]" || line.trim() == "#[tokio::test]")
}

/// The body of `fn <name>(...)` in `text`, braces matched, comments and string
/// literals skipped.
///
/// The proof check is about what a test *does*, and a name in a comment or in a
/// message is not a call. Cutting the body out is the only way to ask that
/// without running the test here. The scanner is deliberately small: it tracks
/// double-quoted strings, escapes and line comments, which is every form a
/// brace can hide behind in these test bodies. A file it cannot parse answers
/// `None`, and the caller reports that rather than passing the row.
fn test_body(text: &str, name: &str) -> Option<String> {
    let at = text.find(&format!("fn {name}("))?;
    let body = &text[at..];
    let bytes = body.as_bytes();
    let mut index = bytes.iter().position(|b| *b == b'{')?;
    let start = index;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut in_line_comment = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if in_line_comment {
            if byte == b'\n' {
                in_line_comment = false;
            }
        } else if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
        } else if byte == b'"' {
            in_string = true;
        } else if byte == b'/' && bytes.get(index + 1) == Some(&b'/') {
            in_line_comment = true;
        } else if byte == b'{' {
            depth += 1;
        } else if byte == b'}' {
            depth -= 1;
            if depth == 0 {
                return Some(body[start..=index].to_string());
            }
        }
        index += 1;
    }
    None
}

/// Whether `text` is a number the chart would read as a value: `123`, `0.5`,
/// `500m`, `80Gi`, with the decimal and binary suffixes Kubernetes accepts.
fn is_quantity(text: &str) -> bool {
    let text = text.trim();
    let text = text.strip_prefix('-').unwrap_or(text);
    const SUFFIXES: [&str; 11] = ["Ki", "Mi", "Gi", "Ti", "Pi", "k", "M", "G", "T", "P", "m"];
    let core = SUFFIXES
        .iter()
        .find_map(|suffix| text.strip_suffix(suffix))
        .unwrap_or(text);
    let mut parts = core.split('.');
    let Some(whole) = parts.next() else {
        return false;
    };
    let fraction = parts.next();
    if parts.next().is_some() {
        return false;
    }
    let digits = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
    digits(whole) && fraction.is_none_or(digits)
}

/// Collect the dotted path of every numeric leaf under `value`.
fn numeric_leaves(value: &serde_yaml::Value, path: &mut Vec<String>, out: &mut BTreeSet<String>) {
    match value {
        serde_yaml::Value::Mapping(map) => {
            for (key, child) in map {
                let key = match key {
                    serde_yaml::Value::String(s) => s.clone(),
                    other => format!("{other:?}"),
                };
                path.push(key);
                numeric_leaves(child, path, out);
                path.pop();
            }
        }
        serde_yaml::Value::Sequence(items) => {
            for (index, child) in items.iter().enumerate() {
                path.push(index.to_string());
                numeric_leaves(child, path, out);
                path.pop();
            }
        }
        serde_yaml::Value::Number(_) => {
            out.insert(path.join("."));
        }
        // `auto` is a number written as a word: a cap the walks derive is still
        // a number the deployment ships, and a value that dropped out of the
        // numeric set would read as prose rather than as a dial.
        serde_yaml::Value::String(s) if is_quantity(s) || s.trim().eq_ignore_ascii_case("auto") => {
            out.insert(path.join("."));
        }
        _ => {}
    }
}

/// A key with no row is the same hole as a key with no loop.
///
/// The two ends are read here so that "which end is missing" is answered in one
/// voice: the census of `values.yaml`'s numeric leaves against the rows
/// (`missing`, `unknown`), then the `derived` rows against the proof they name
/// (`wrong`). Each list is asserted on its own, with the words it had when the
/// two were separate tests -- the population judged is the same either way, and
/// reading them together is what stops the two ends drifting into two accounts.
#[test]
fn a_key_with_no_row_is_the_same_hole_as_a_key_with_no_loop() {
    let values: serde_yaml::Value = serde_yaml::from_str(&read(&repo_root().join(VALUES)))
        .unwrap_or_else(|e| panic!("{VALUES} does not parse: {e}"));
    let mut leaves = BTreeSet::new();
    numeric_leaves(&values, &mut Vec::new(), &mut leaves);

    let accounts = accounts();
    let mut rows: BTreeMap<&str, usize> = BTreeMap::new();
    for row in &accounts.rows {
        *rows.entry(row.key.as_str()).or_default() += 1;
    }

    let mut missing = Vec::new();
    for leaf in &leaves {
        if !rows.contains_key(leaf.as_str()) {
            missing.push(leaf.as_str());
        }
    }
    let mut unknown = Vec::new();
    for (key, count) in &rows {
        if *count > 1 {
            unknown.push(format!("`{key}` has {count} rows"));
        } else if !leaves.contains(*key) {
            unknown.push(format!("`{key}` is not a numeric leaf of {VALUES}"));
        }
    }

    assert!(
        missing.is_empty(),
        "these chart values have no row, so nobody has said whether a measurement \
         should move them: {missing:#?}"
    );
    assert!(
        unknown.is_empty(),
        "these judgements describe something the chart does not ship as a number: \
         {unknown:#?}"
    );
    assert!(
        accounts.stray.is_empty(),
        "these judgements are not attached to a leaf: {}",
        accounts.stray.join("\n")
    );

    let mut wrong = Vec::new();
    for row in &accounts.rows {
        if row.source != Source::Derived {
            continue;
        }
        if row.published.is_none() {
            wrong.push(format!(
                "`{}` is registered as derived and names no reading, so a reader \
                 cannot see where the number went",
                row.key
            ));
        }
        let Some(proof) = &row.proof else {
            wrong.push(format!(
                "`{}` is registered as derived and names no test, so nothing shows \
                 the value following the input it claims to read",
                row.key
            ));
            continue;
        };
        let text = read(&repo_root().join(&proof.file));
        if !has_test(&text, &proof.test) {
            wrong.push(format!(
                "`{}` is registered as derived and its proof `{}` is not a test in \
                 `{}`",
                row.key, proof.test, proof.file
            ));
        }
        // The value following its input is one half. A number measured once at
        // start-up follows its input just as well as one recomputed every
        // window, and the difference is only visible in a second test: the loop
        // running again with the target unchanged, and the reading that counts
        // the beats moving anyway.
        if !has_test(&text, &proof.beat) {
            wrong.push(format!(
                "`{}` is registered as derived and its beat proof `{}` is not a \
                 test in `{}`, so nothing shows the loop running rather than \
                 measuring once",
                row.key, proof.beat, proof.file
            ));
        } else {
            match test_body(&text, &proof.beat) {
                Some(body) if body.contains(&proof.evidence) => {}
                Some(_) => wrong.push(format!(
                    "`{}` names `{}` as the reading that counts its beats, and its \
                     beat test `{}` never reads it",
                    row.key, proof.evidence, proof.beat
                )),
                None => wrong.push(format!(
                    "`{}` has a beat test `{}` whose body could not be read in `{}`",
                    row.key, proof.beat, proof.file
                )),
            }
        }
        // The evidence has to be something the publisher actually writes: a
        // counter named in the registry and nowhere in the code counts nothing,
        // and the row would read as proof while the reading had no beat cell.
        if let Some(published) = &row.published {
            let publisher = without_line_comments(&read(&repo_root().join(&published.file)));
            if !publisher.contains(&proof.evidence) {
                wrong.push(format!(
                    "`{}` names `{}` as its beat evidence, and `{}` does not carry \
                     that reading",
                    row.key, proof.evidence, published.file
                ));
            }
            match published.cadence.as_deref() {
                Some("periodic") | Some("event") => {}
                other => wrong.push(format!(
                    "`{}` is registered as derived and its reading says the loop \
                     ticks on {:?}; a derived number has to say whether a timer or \
                     an event recomputes it (`periodic` or `event`)",
                    row.key, other
                )),
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "a value registered as derived without a test that moves its input, and a \
         beat test that reads the count, is a constant with a comment: {wrong:#?}"
    );
}

/// The registry is only as wide as the file it enumerates: it reads
/// `values.yaml`. A container's `resources:` block written straight into a
/// template is the same dial with no row anywhere, and no reading built on the
/// registry can see it -- which is how a memory limit below the data the store
/// already held reached the cluster without any account being wrong.
///
/// The check is scoped by shape, because other things called `resources:` are
/// legitimate literals: a PersistentVolumeClaim's `resources:` holds `storage`,
/// and a Role's holds an inline list. A block that carries `cpu:` or `memory:`
/// is a container bound, and that block has to come from values.
#[test]
fn container_resource_bounds_in_templates_come_from_values() {
    let dir = repo_root().join("deploy/helm/cogneva/templates");
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.expect("template directory entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "yaml"))
        .collect();
    entries.sort();

    let mut literals = Vec::new();
    for path in entries {
        let text = read(&path);
        let lines: Vec<&str> = text.lines().collect();
        for (index, line) in lines.iter().enumerate() {
            if line.trim() != "resources:" {
                continue;
            }
            let indent = line.len() - line.trim_start().len();
            let mut block = Vec::new();
            let mut next = index + 1;
            while next < lines.len() {
                let child = lines[next];
                if child.trim().is_empty() {
                    next += 1;
                    continue;
                }
                if child.len() - child.trim_start().len() <= indent {
                    break;
                }
                block.push(child.trim());
                next += 1;
            }
            let carries_bounds = block
                .iter()
                .any(|child| child.starts_with("cpu:") || child.starts_with("memory:"));
            if !carries_bounds {
                continue;
            }
            // A bound may also come from values through an explicit lookup: the
            // governance projection writes the live workload resources into
            // `resourceGovernance.workloads`, and the templates fall back to
            // `limitRange` defaults first-boot. Those are still references to a
            // values leaf; only a typed literal (cpu: 100m) has no judgement.
            let by_reference = block.iter().any(|child| {
                child.contains("toYaml")
                    || child.contains("include")
                    || (child.contains("{{")
                        && (child.contains("$wreq")
                            || child.contains("$wlim")
                            || child.contains("$lr.")
                            || child.contains(".Values")))
            });
            if !by_reference {
                let shown = path
                    .strip_prefix(repo_root())
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|_| path.clone());
                literals.push(format!("{}:{}", shown.display(), index + 1));
            }
        }
    }

    assert!(
        literals.is_empty(),
        "these container resource bounds are written into the template, so they \
         are dials with no judgement on their leaf and no reading can see them: {literals:#?}"
    );
}

#[test]
fn every_row_says_why_it_is_not_derived() {
    let mut silent = Vec::new();
    for row in &accounts().rows {
        if row.why.trim().is_empty() {
            silent.push(format!("`{}` ({:?})", row.key, row.source));
        }
    }
    assert!(
        silent.is_empty(),
        "these values are registered without a reason, which leaves a reader \
         unable to tell a value fixed by agreement from one nobody has derived \
         yet: {silent:#?}"
    );
}

#[test]
fn a_value_that_lands_on_a_reading_has_a_word_the_reading_can_carry() {
    let accounts = accounts();
    let mut unnameable = Vec::new();
    for row in &accounts.rows {
        if row.published.is_some() && row.source.as_label().is_none() {
            unnameable.push(row.key.as_str());
        }
    }
    assert!(
        unnameable.is_empty(),
        "these values are registered as landing on a reading, and the source \
         they are registered with is one the reading's label cannot take, so the \
         reading would have to say something else about where the number came \
         from: {unnameable:#?}"
    );
}

#[test]
fn a_published_row_names_a_file_that_publishes_its_metric_and_label() {
    let mut wrong = Vec::new();
    for row in &accounts().rows {
        let Some(published) = &row.published else {
            continue;
        };
        let text = without_line_comments(&read(&repo_root().join(&published.file)));
        if !text.contains(&published.metric) {
            wrong.push(format!(
                "`{}` lands on `{}`, and `{}` never mentions it",
                row.key, published.metric, published.file
            ));
        }
        let quoted = format!("\"{}\"", published.label);
        let constant = format!("{}_LABEL", published.label.to_uppercase());
        if !text.contains(&quoted) && !text.contains(&constant) {
            wrong.push(format!(
                "`{}` lands on a reading labelled `{}`, and `{}` carries neither \
                 the word nor `{constant}`",
                row.key, published.label, published.file
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "a row naming a reading that does not publish it is a claim about a \
         number nobody can look up: {wrong:#?}"
    );
}

/// The leaves a proof test says it proves: `// proves: <values path>` lines.
///
/// The declaration lives in the test rather than only in `values.yaml` because
/// the two ends then have to agree in both directions: a test that stops
/// proving a leaf leaves the row claiming a loop nobody runs, and a leaf that
/// claims a loop has to point at a test that says so when you open the file.
fn proves_declarations(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            let rest = line.strip_prefix("// proves:")?;
            Some(rest.trim().to_string())
        })
        .filter(|key| !key.is_empty())
        .collect()
}

/// A `derived` row and the test it names have to name each other.
///
/// `values.yaml` says "a loop sets this, here is the test"; the test says "I
/// prove this leaf". One direction alone is the shape that rots quietly: rename
/// the leaf and the test keeps proving the old string, delete the test and the
/// row keeps its proof line until somebody happens to read it. Both directions
/// are read here, and the population is whatever the chart ships.
#[test]
fn a_derived_row_and_its_proof_test_name_each_other() {
    let accounts = accounts();
    let mut silent = Vec::new();
    let mut orphans = Vec::new();
    let mut declared_total = 0;
    for row in &accounts.rows {
        if row.source != Source::Derived {
            continue;
        }
        let Some(proof) = &row.proof else {
            continue;
        };
        let text = read(&repo_root().join(&proof.file));
        let declared = proves_declarations(&text);
        declared_total += declared.len();
        if !declared.iter().any(|key| key == &row.key) {
            silent.push(format!(
                "`{}` names `{}::{}` as its proof, and that file has no \
                 `// proves: {}` line",
                row.key, proof.file, proof.test, row.key
            ));
        }
    }
    let derived: BTreeSet<&str> = accounts
        .rows
        .iter()
        .filter(|row| row.source == Source::Derived)
        .map(|row| row.key.as_str())
        .collect();
    let mut sources = Vec::new();
    walk_all(&repo_root().join("crates"), &mut sources);
    for path in &sources {
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        for key in proves_declarations(&read(path)) {
            if !derived.contains(key.as_str()) {
                orphans.push(format!(
                    "{}: `// proves: {}` 指向的叶子没有一条 `derived` 行",
                    path.display(),
                    key
                ));
            }
        }
    }
    assert!(
        declared_total > 0,
        "一份 `// proves:` 都没读到：读法坏了，下面两条都会在空集上通过"
    );
    assert!(
        silent.is_empty(),
        "these rows claim a loop and the test they name does not say it proves \
         them: {silent:#?}"
    );
    assert!(
        orphans.is_empty(),
        "these proof declarations point at a leaf that is not registered as \
         derived, so the test proves something the chart does not ship: {orphans:#?}"
    );
}

/// The value at a dotted path, if the chart has one.
fn leaf_at<'a>(value: &'a serde_yaml::Value, key: &str) -> Option<&'a serde_yaml::Value> {
    let mut current = value;
    for part in key.split('.') {
        current = match current {
            serde_yaml::Value::Mapping(map) => {
                map.get(serde_yaml::Value::String(part.to_string()))?
            }
            serde_yaml::Value::Sequence(items) => items.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

#[test]
fn a_cap_rows_owner_does_not_publish_it_as_derived_unless_it_says_so() {
    let values: serde_yaml::Value = serde_yaml::from_str(&read(&repo_root().join(VALUES)))
        .unwrap_or_else(|e| panic!("{VALUES} does not parse: {e}"));
    let mut wrong = Vec::new();
    for row in &accounts().rows {
        let Some(published) = &row.published else {
            continue;
        };
        if published.metric != CAP_METRIC {
            continue;
        }
        let owner = without_line_comments(&read(&repo_root().join(&published.owner)));
        if !owner.contains(".with_cap(") {
            wrong.push(format!(
                "`{}` names `{}` as the file that builds the cap, and that file \
                 never sets one",
                row.key, published.owner
            ));
        }
        // Which of the two the reading says is decided by what the chart
        // ships: `auto` makes the publisher derive the cap and say so, a number
        // makes it publish the number. The row has to describe the reading the
        // shipped chart actually produces, and a publisher that cannot read
        // `auto` would ignore the sentinel in silence.
        let ships_auto = leaf_at(&values, &row.key)
            .is_some_and(|v| matches!(v, serde_yaml::Value::String(s) if s.trim() == "auto"));
        if ships_auto && !says_the_cap_is_derived(&published.owner) {
            wrong.push(format!(
                "`{}` ships `auto`, and `{}` has no branch that derives a cap, so \
                 the sentinel would be read as a value nobody configured",
                row.key, published.owner
            ));
        }
        if ships_auto != (row.source == Source::Derived) {
            wrong.push(format!(
                "`{}` is registered as {:?}, and the chart ships {}, so the reading \
                 would carry the other word",
                row.key,
                row.source,
                if ships_auto { "`auto`" } else { "a number" }
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "a value registered as one thing and published as another reads as \
         derived to everyone who only sees the reading: {wrong:#?}"
    );
}

/// 分类不再是一个词：`# tunable:` 后面带任何词都是红。
///
/// 这个词是这套登记面最薄的一处：把一格从 `derived` 写成 `fixed`，就卸掉了
/// 「点名读数、点名证明测试」两条义务，而两行字长得一样。现在块自己不分类——
/// 有 `proof:` 就是有人在量它，没有就是部署自己的决定——所以卸义务没有入口：
/// 想让它不算被量，得把证据删掉，而删掉证据的那一格随后要由「值等于代码默认值」
/// 与「模板里没有读者」两条判据接着问。
#[test]
fn the_tunable_line_carries_no_word_of_its_own() {
    let text = read(&repo_root().join(VALUES));
    let mut blocks = 0;
    let mut offenders = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let Some(rest) = line.trim_start().strip_prefix("# tunable:") else {
            continue;
        };
        blocks += 1;
        if !rest.trim().is_empty() {
            offenders.push(format!(
                "{VALUES}:{}: `# tunable: {}`",
                index + 1,
                rest.trim()
            ));
        }
    }
    assert!(
        blocks > 0,
        "{VALUES} 里一个 `# tunable:` 块都没读到：下面那条判据会在空集上通过"
    );
    assert!(
        offenders.is_empty(),
        "这些块的 `# tunable:` 后面还带着分类词：\n{}\n\
         分类由证据算出（有 `proof:` 行就是有人在量它），词本身不再是入口——\
         写一个词既不能把一格变成闭环，也不能把它从闭环里放出来",
        offenders.join("\n")
    );
}

/// 一次实测支撑的数，要点名读的是哪条序列、哪天量的、量到多少。
///
/// 这是三种来源里最容易被读成另一种的一种：块里没有 `proof:`，所以它落在「部署
/// 自己的决定」那一格；可它的数字**确实是从机器上量下来的**。只写散文（「2026-11-17
/// 实测到 100」）时，这句话在读数面上与「随手拍的 200」一模一样，而且它永远读作
/// 「量过」——哪怕那条读数早已没人发。所以它要有自己的一行：序列、日期、读数。
///
/// 三条判据：
/// 1. 序列必须在 `deploy/images/postgres-exporter.series.yaml` 的清单里。那份清单是
///    从镜像身上量出来的；镜像某天不再发它时，这条线先红，而不是那个数继续读作实测。
/// 2. 日期是 `YYYY-MM-DD`。没有日期的实测读作一直成立的事实。
/// 3. 同一块里不许同时有 `proof:`：有闭环就由闭环重取，一次性的读数再挂着，
///    读者分不清哪个在管这一格。
#[test]
fn a_one_off_measurement_names_its_reading_its_day_and_what_it_found() {
    let series = exporter_series();
    let emitted = |name: &str| {
        series.iter().any(|listed| match listed.strip_suffix('*') {
            Some(prefix) => name.starts_with(prefix),
            None => listed == name,
        })
    };
    let mut wrong = Vec::new();
    for row in &accounts().rows {
        let Some(once) = &row.measured_once else {
            continue;
        };
        if row.proof.is_some() {
            wrong.push(format!(
                "`{}` 同时带着 `proof:` 与 `measured-once:`：有闭环就由闭环重取，\
                 一次性的读数与它只有一个能管这一格",
                row.key
            ));
        }
        if !emitted(&once.series) {
            wrong.push(format!(
                "`{}` 说它的数来自 `{}`，而 postgres-exporter 的清单里没有这条序列\
                 ——那条读数要么改了名，要么已经没人发它",
                row.key, once.series
            ));
        }
        let day = once.date.as_bytes();
        let dated = day.len() == 10
            && day[4] == b'-'
            && day[7] == b'-'
            && day
                .iter()
                .enumerate()
                .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit());
        if !dated {
            wrong.push(format!(
                "`{}` 的实测日期 `{}` 不是 `YYYY-MM-DD`",
                row.key, once.date
            ));
        }
        if once.found.trim().is_empty() {
            wrong.push(format!("`{}` 的实测没有写下量到的数", row.key));
        }
    }
    assert!(
        wrong.is_empty(),
        "这些一次性实测说不清自己的来处：\n{}",
        wrong.join("\n")
    );
}

/// 界形的数字，不许是一格没人量着的值。
///
/// 一个**界**——副本数、重试上限、历史保留条数、失败阈值——既不是「实测让它动」，
/// 也不是「约定不动的协议常数」；它是一条把未发生的事拦在外面的规则。这种数只有
/// 两种合法归宿：被一条读数导出（块里带 `proof:` 行，证明「换输入值就变」），或者
/// **不存在**（那个界被删掉，改用进度检测与事实反馈）。
///
/// `override` 曾经是第三条路：部署把这个数钉住。它已经没了——钉一个数不是一种
/// 来源；块里今天也不写词，分类由证据算出，所以一份没有 `proof:` 的块与一份带着
/// 词的块在页面上一样普通。这条判据点名的因此不是「标着某个词的那一条」，而是
/// 「没有证明的界形数字」。
///
/// 界形的最后一段名字。
const BOUND_SHAPED_SEGMENTS: &[&str] = &[
    "replicas",
    "backofflimit",
    "successfuljobshistorylimit",
    "failedjobshistorylimit",
    "failurethreshold",
    "succthreshold",
    "max",
    "min",
    "cap",
    "limit",
    "retries",
    "timeout",
];

/// 界形、又没有证明的那些叶子。
///
/// 这一问的两个来源（今天这棵树、基分支）共用同一个函数：基线用一套判据、今天用
/// 另一套，两个数就没有可比性了。
fn bound_shaped_without_proof(accounts: &Accounts) -> Vec<String> {
    let mut flagged: Vec<String> = Vec::new();
    for row in &accounts.rows {
        let segment = row
            .key
            .rsplit('.')
            .next()
            .unwrap_or(&row.key)
            .to_ascii_lowercase();
        if row.source == Source::Fixed
            && BOUND_SHAPED_SEGMENTS
                .iter()
                .any(|bound| segment.ends_with(bound))
        {
            flagged.push(row.key.clone());
        }
    }
    flagged
}

/// 基分支上的那份 `values.yaml`，过同一台判读机——豁免的名额就是它量出来的
/// 那一组界形叶子。
fn base_accounts() -> Accounts {
    let root = repo_root();
    let rev = crate::common::base_tree::base_rev(&root);
    let text = crate::common::base_tree::base_text(&root, &rev, VALUES).unwrap_or_else(|| {
        panic!("{VALUES} 在基分支 {rev} 上读不到：这一问的基线就是它，读不到就不能判")
    });
    accounts_from(&text)
}

#[test]
fn a_bound_shaped_number_is_never_fixed() {
    let flagged = bound_shaped_without_proof(&accounts());
    let known: BTreeSet<String> = bound_shaped_without_proof(&base_accounts())
        .into_iter()
        .collect();
    let new: Vec<&String> = flagged
        .iter()
        .filter(|key| !known.contains(key.as_str()))
        .collect();
    assert!(
        new.is_empty(),
        "这几条是界形的数字（副本数 / 重试上限 / 失败阈值 / 历史条数），块里却没有证明，\
         而基分支上也没有它们：\n{}\n\
         界不是约定：它要么由一条读数导出（`proof:` 行，带「换输入值就变」的证明），\
         要么被删掉，改用进度检测与事实反馈。",
        new.iter()
            .map(|key| format!("  {key}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[tokio::test]
async fn every_reading_a_tunable_lands_on_says_where_its_value_came_from() {
    // A bounded cache, which is the state the cap family describes: a cache with
    // no cap publishes no cap reading at all, so the reading a row names is only
    // there to be checked while one is in force.
    let dir = tempfile::tempdir().unwrap();
    let bounded = || BuildCacheReadings::new(dir.path()).with_cap(4096, 300);
    let words = [CapSource::Derived.as_str(), CapSource::Override.as_str()];

    let mut wrong = Vec::new();

    // The label has to be able to say both words, or a row registering one the
    // reading cannot take would pass the structural check and mean nothing.
    for (built, expected) in [
        (bounded(), CapSource::Override),
        (
            bounded().with_cap_source(CapSource::Derived),
            CapSource::Derived,
        ),
    ] {
        let metrics = built.collect_metrics("").await.unwrap();
        let Some(cap) = metrics.iter().find(|m| m.name == BUILD_TARGET_CAP_METRIC) else {
            wrong.push(format!(
                "a bounded cache publishes no `{BUILD_TARGET_CAP_METRIC}` reading, so \
                 nothing says which cache a cap belongs to or where it came from"
            ));
            continue;
        };
        match cap.labels.get(SOURCE_LABEL) {
            Some(value) if value == expected.as_str() => {}
            Some(value) => wrong.push(format!(
                "a cap published from {expected:?} reads `{SOURCE_LABEL}=\"{value}\"`, \
                 outside the words this registry registers {words:?}"
            )),
            None => wrong.push(format!(
                "the cap reading carries no `{SOURCE_LABEL}` label, so a number that \
                 stopped tracking the volume it sits on reads like one that never \
                 tracked anything"
            )),
        }
    }

    // And the reading each cap row names is one of those. A row that lands on a
    // reading this test cannot build is not checked here; the file-level test
    // above is what holds those.
    let mut checked = 0;
    let metrics = bounded().collect_metrics("").await.unwrap();
    for row in &accounts().rows {
        let Some(published) = &row.published else {
            continue;
        };
        if published.metric != CAP_METRIC {
            continue;
        }
        if !metrics.iter().any(|m| m.name == BUILD_TARGET_CAP_METRIC) {
            wrong.push(format!(
                "`{}` lands on `{}`, which a bounded cache does not publish",
                row.key, published.metric
            ));
            continue;
        }
        checked += 1;
    }

    assert!(wrong.is_empty(), "{wrong:#?}");
    // 这份 chart 现在不声明任何 derived 行：盖子的目标由 build-cache 回路在运行期
    // 写回，不在 values 里。空集是当前的正本，不是读法坏了——所以这里只需要
    // 说清楚这一点；往 chart 里加一条落在这条读数上的行，`checked` 会立刻大于 0，
    // 上面那段逐行核对就开始判它了。
    if checked == 0 {
        eprintln!(
            "this chart ships no row landing on {CAP_METRIC}; the loop owns the cap at run time"
        );
    }
}

/// Ports a script outside the chart names, and where the chart keeps the same
/// number.
///
/// `restore-from-package.sh` builds a Job of its own rather than rendering the
/// chart, so it carries the data-plane ports a second time. A deployment that
/// moves postgres's port leaves this path dialling the old one, and the failure
/// it gets -- connection refused -- reads the same as a broken backup package.
/// The script takes the port from an env var with the chart's value as the
/// default; this test reads both so the default cannot drift away from the
/// chart while every other gate stays green.
#[test]
fn a_script_outside_the_chart_defaults_to_the_charts_port() {
    const SCRIPT: &str = "deploy/scripts/restore-from-package.sh";
    let values: serde_yaml::Value = serde_yaml::from_str(&read(&repo_root().join(VALUES)))
        .unwrap_or_else(|e| panic!("{VALUES} does not parse: {e}"));
    let script = read(&repo_root().join(SCRIPT));

    // The env var the script reads, and the chart leaf holding the same port.
    let pairs = [
        ("COGNEVA_PG_PORT", "backends.postgres.port"),
        ("COGNEVA_QDRANT_PORT", "backends.qdrant.port"),
    ];
    let mut wrong = Vec::new();
    for (var, key) in pairs {
        let Some(expected) = leaf_at(&values, key).and_then(serde_yaml::Value::as_u64) else {
            wrong.push(format!("{key} is not a numeric leaf of {VALUES}"));
            continue;
        };
        // `VAR="${VAR:-5432}"` in any formatting: the default is what has to
        // agree, and the script is free to write the assignment its own way.
        let marker = format!("{var}:-");
        let default = script.lines().find_map(|line| {
            let rest = line.split(marker.as_str()).nth(1)?;
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            digits.parse::<u64>().ok()
        });
        match default {
            Some(port) if port == expected => {}
            Some(port) => wrong.push(format!(
                "{SCRIPT}: {var} defaults to {port} while {key} is {expected} -- a \
                 deployment that moves the port would restore through the old one"
            )),
            None => wrong.push(format!(
                "{SCRIPT}: {var} no longer reads a `${{VAR:-<port>}}` default, so \
                 nothing here can tell whether it still points at {key} ({expected})"
            )),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The three places a listened-on port has to agree: the process that binds it,
/// the chart that opens it, and the static manifests that mirror the chart.
const GATEWAY_CODE: &str = "crates/cog-gateway/src/security_gateway.rs";
const GATEWAY_TEMPLATE: &str = "deploy/helm/cogneva/templates/security-gateway.yaml";
const GATEWAY_K3S: &str = "deploy/k3s/gateway-deployment.yaml";

/// The value written on the line after `- name: <env>` in `text`, if the entry
/// reads a chart key. `None` means the entry is absent or writes a literal.
fn env_value_line<'a>(text: &'a str, env: &str) -> Option<&'a str> {
    let needle = format!("- name: {env}");
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if line.trim() != needle {
            continue;
        }
        // `value:`, `valueFrom:`, or a comment above the value: the entry is a
        // handful of lines at most, and reading further would let a neighbouring
        // entry answer for this one.
        return lines
            .by_ref()
            .take(3)
            .find(|candidate| candidate.trim_start().starts_with("value:"));
    }
    None
}

/// The dotted `values.yaml` path an env entry reads, e.g. `.Values.gateway.httpPort`.
fn values_path(value_line: &str) -> Option<String> {
    let rest = value_line.split(".Values.").nth(1)?;
    let path: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.')
        .collect();
    let path = path.trim_end_matches('.').to_string();
    (!path.is_empty()).then_some(path)
}

/// A port the process listens on is opened by the chart and bound by the
/// process, and those are two different numbers in two different places: the
/// container port, the Service and the network policy are chart facts, while the
/// binding is whatever the process is told. Moving the chart side alone leaves
/// every connection refused by a gateway that is running perfectly -- the
/// failure reads as "the gateway is down", and nothing on the page says the
/// process never heard about the move.
///
/// So: every port the security gateway can be told about has to be told about,
/// from a `values.yaml` key -- a literal in the template would just move the
/// disagreement inside the chart -- and the static manifest has to carry the
/// same number, because it is the parity baseline.
#[test]
fn a_port_the_gateway_listens_on_is_told_to_the_process_and_not_only_opened() {
    let values: serde_yaml::Value = serde_yaml::from_str(&read(&repo_root().join(VALUES)))
        .unwrap_or_else(|e| panic!("{VALUES} does not parse: {e}"));
    let code = read(&repo_root().join(GATEWAY_CODE));
    let template = read(&repo_root().join(GATEWAY_TEMPLATE));
    let k3s = read(&repo_root().join(GATEWAY_K3S));

    // Every port the process reads from the environment, with the default it
    // falls back to when the chart says nothing.
    let mut wrong = Vec::new();
    let mut seen = 0;
    for line in code.lines() {
        let Some(rest) = line.split("env_u16(\"").nth(1) else {
            continue;
        };
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if !name.starts_with("COGNEVA_") {
            continue;
        }
        seen += 1;
        let Some(value_line) = env_value_line(&template, &name) else {
            wrong.push(format!(
                "{GATEWAY_TEMPLATE} never passes {name}: the process binds its code \
                 default, so a values key that moves this port moves the Service and \
                 the policy and leaves the listener behind"
            ));
            continue;
        };
        let Some(key) = values_path(value_line) else {
            wrong.push(format!(
                "{GATEWAY_TEMPLATE}: {name} is passed as the literal `{}` rather than \
                 read from {VALUES} -- the chart would then disagree with itself, \
                 opening the container port from a key and binding a different number",
                value_line.trim()
            ));
            continue;
        };
        let Some(port) = leaf_at(&values, &key).and_then(serde_yaml::Value::as_u64) else {
            wrong.push(format!(
                "{GATEWAY_TEMPLATE}: {name} reads `{key}`, which is not a numeric leaf \
                 of {VALUES}"
            ));
            continue;
        };
        match env_value_line(&k3s, &name) {
            Some(line) if line.trim() == format!("value: \"{port}\"") => {}
            Some(line) => wrong.push(format!(
                "{GATEWAY_K3S}: {name} is `{}` while {key} is {port} -- the parity \
                 baseline would deploy a gateway listening somewhere else",
                line.trim()
            )),
            None => wrong.push(format!(
                "{GATEWAY_K3S} never passes {name}, so the static manifests bind \
                 whatever the image defaults to while the chart binds {key}"
            )),
        }
    }

    assert!(
        seen > 0,
        "{GATEWAY_CODE} no longer reads a port from the environment, so this test \
         stopped reading anything -- check that the ports are still env-driven \
         before deleting it"
    );
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An endpoint the process cannot run without, where it is read, and the values
/// leaf the chart has to fill it from.
///
/// These are the envs whose absence is now an error rather than a guess: the code
/// stopped carrying a default address, because a wrong guess and "nothing there"
/// answer identically on every surface that reads them. That makes the chart the
/// only thing that can turn them on -- delete an entry from the ConfigMap and the
/// board reports `not_configured` in production while every gate stays green.
const REQUIRED_ENDPOINTS: &[(&str, &str, &str)] = &[
    (
        "crates/cog-gateway/src/readings.rs",
        "COGNEVA_PROMETHEUS_URL",
        "observability.infraWatch.prometheusUrl",
    ),
    (
        "crates/cog-gateway/src/contribution_admin.rs",
        "COGNEVA_SECURITY_GATEWAY_BASE",
        "securityGateway.llmProxyPort",
    ),
];

/// The env ConfigMap the workloads take through `envFrom`.
const ENV_CONFIGMAP: &str = "deploy/helm/cogneva/templates/configmap.yaml";

/// The static copy of that ConfigMap, which is the parity baseline.
const ENV_CONFIGMAP_K3S: &str = "deploy/k3s/configmap.yaml";

/// The value written for `env` in a ConfigMap whose entries are `KEY: value`.
fn configmap_value<'a>(text: &'a str, env: &str) -> Option<&'a str> {
    let needle = format!("{env}:");
    text.lines()
        .find(|line| line.trim_start().starts_with(&needle))
        .map(str::trim)
}

/// An endpoint with no default in the code has to be declared by the chart, from
/// a values leaf, and the static baseline has to carry the same address: the two
/// paths are the same deployment fact, and only one of them is rendered.
#[test]
fn an_endpoint_the_code_requires_is_filled_by_the_chart() {
    let values: serde_yaml::Value = serde_yaml::from_str(&read(&repo_root().join(VALUES)))
        .unwrap_or_else(|e| panic!("{VALUES} does not parse: {e}"));
    let template = read(&repo_root().join(ENV_CONFIGMAP));
    let k3s = read(&repo_root().join(ENV_CONFIGMAP_K3S));

    let mut wrong = Vec::new();
    for (code_path, env, leaf) in REQUIRED_ENDPOINTS {
        let code = read(&repo_root().join(code_path));
        // 读名字有两种合法写法：拼一个字面量，或者读 `cog_core::env` 里声明过的常量
        // ——后者是「一个名字只写一处」那条门要求的那一种。判据认两种，否则它会把
        // 一件被另一个门要求的事报成「这一行过期了」。
        let declared_as_constant = read(&repo_root().join("crates/cog-core/src/env.rs"))
            .lines()
            .find(|line| line.contains(&format!(": &str = \"{env}\"")))
            .and_then(|line| line.split("pub const ").nth(1))
            .and_then(|rest| rest.split(':').next())
            .map(|name| code.contains(&format!("env::var(cog_core::env::{name}")))
            .unwrap_or(false);
        if !(code.contains(&format!("env::var(\"{env}\")")) || declared_as_constant) {
            wrong.push(format!(
                "{code_path} no longer reads {env}, so this row is stale -- either the \
                 endpoint is declared somewhere else now (point this table at it) or the \
                 requirement went away (delete the row)"
            ));
            continue;
        }
        let Some(value_line) = configmap_value(&template, env) else {
            wrong.push(format!(
                "{ENV_CONFIGMAP} never passes {env}: {code_path} treats its absence as an \
                 error, so every Pod with this ConfigMap answers `not_configured`"
            ));
            continue;
        };
        if !value_line.contains(&format!(".Values.{leaf}")) {
            wrong.push(format!(
                "{ENV_CONFIGMAP}: {env} is `{value_line}` rather than a read of \
                 `{leaf}` -- moving the values key would then move one reader and not \
                 the other"
            ));
            continue;
        }
        let Some(declared) = leaf_at(&values, leaf) else {
            wrong.push(format!(
                "{VALUES} has no `{leaf}`, which {ENV_CONFIGMAP} reads for {env}"
            ));
            continue;
        };
        let Some(static_value) = configmap_value(&k3s, env) else {
            wrong.push(format!(
                "{ENV_CONFIGMAP_K3S} never passes {env}, so the static path leaves the \
                 process with no endpoint at all -- it is the baseline parity compares, \
                 not a manifest that can skip the key"
            ));
            continue;
        };
        // The static file carries the value, not an expression: it has to spell out
        // what the chart computes from the leaf, and a mismatch here is exactly the
        // drift parity cannot see (it compares the chart to this file).
        let expected = match declared {
            serde_yaml::Value::String(url) => url.clone(),
            serde_yaml::Value::Number(port) => format!(":{port}"),
            other => {
                wrong.push(format!(
                    "{VALUES}: `{leaf}` is {other:?}, which this test does not know how \
                     to compare with the static manifest"
                ));
                continue;
            }
        };
        let trimmed = static_value
            .trim_start_matches(&format!("{env}:"))
            .trim()
            .trim_matches('"');
        let agrees = match declared {
            serde_yaml::Value::String(_) => trimmed == expected,
            _ => trimmed.ends_with(&expected),
        };
        if !agrees {
            wrong.push(format!(
                "{ENV_CONFIGMAP_K3S}: {env} is `{trimmed}` while {VALUES} gives `{expected}` \
                 for `{leaf}` -- the static path would point the process somewhere the \
                 chart does not"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The profile values files: what each deployment形态 changes relative to the
/// chart's defaults.
const PROFILES: &str = "deploy/helm/cogneva/profiles";

/// Where a values leaf may be read from when no template names it: the scripts
/// that consume the chart directly (the resource governance projection reads the
/// LimitRange strategy by hand, and no manifest can).
const DEPLOY_SCRIPTS: &str = "deploy/scripts";

/// Every dotted path a template reads through `.Values.`.
fn paths_the_templates_read() -> BTreeSet<String> {
    let mut files = Vec::new();
    walk_all(
        &repo_root().join("deploy/helm/cogneva/templates"),
        &mut files,
    );
    let mut out = BTreeSet::new();
    for path in files {
        let text = read(&path);
        let mut rest = text.as_str();
        while let Some(at) = rest.find(".Values.") {
            rest = &rest[at + ".Values.".len()..];
            let leaf: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.')
                .collect();
            let leaf = leaf.trim_end_matches('.').to_string();
            if !leaf.is_empty() {
                out.insert(leaf);
            }
        }
    }
    out
}

/// Every leaf path of a parsed values document, empty mappings included.
fn leaf_paths(value: &serde_yaml::Value, prefix: &mut Vec<String>, out: &mut BTreeSet<String>) {
    match value {
        serde_yaml::Value::Mapping(map) => {
            if map.is_empty() && !prefix.is_empty() {
                out.insert(prefix.join("."));
            }
            for (key, child) in map {
                let key = match key {
                    serde_yaml::Value::String(s) => s.clone(),
                    other => format!("{other:?}"),
                };
                prefix.push(key);
                leaf_paths(child, prefix, out);
                prefix.pop();
            }
        }
        _ => {
            if !prefix.is_empty() {
                out.insert(prefix.join("."));
            }
        }
    }
}

/// The text of the scripts that may read a chart value the templates do not.
fn deploy_scripts_text() -> String {
    let mut out = String::new();
    let dir = repo_root().join(DEPLOY_SCRIPTS);
    let entries = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    for entry in entries {
        let entry = entry.expect("a script directory entry");
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if !matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("sh" | "py" | "bash")
        ) {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            out.push_str(&text);
            out.push('\n');
        }
    }
    out
}

/// A profile's job is to say what changes; a key nothing reads changes nothing.
///
/// Helm is silent about this in both directions: a `--set` of a path no template
/// reads creates the path and renders as if it had not been given, and a profile
/// carrying a stale key is simply carried. The deployment then reads as
/// configured ("we set the address, the logs must be going there") while the
/// value sits in the merge result and moves nothing.
///
/// Templates are the readers here, matched by path prefix so that a `toYaml` of
/// a parent covers its subtree. The projection scripts are the other reader: a
/// number that sizes a quota is not in any manifest and cannot be read by one,
/// so a leaf whose last segment a script names by hand counts as read.
#[test]
fn a_profile_leaf_nobody_reads_is_a_knob_the_deployment_cannot_turn() {
    let read_ = paths_the_templates_read();
    let scripts = deploy_scripts_text();
    assert!(
        !read_.is_empty() && !scripts.is_empty(),
        "nothing was read from the chart templates or the deploy scripts, so this \
         test would pass on any profile -- the paths moved"
    );

    let dir = repo_root().join(PROFILES);
    let mut unread = Vec::new();
    let mut checked = 0;
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.expect("a profile directory entry").path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("yaml"))
        .collect();
    files.sort();
    for file in files {
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let parsed: serde_yaml::Value = serde_yaml::from_str(
            &std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display())),
        )
        .unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        let mut leaves = BTreeSet::new();
        leaf_paths(&parsed, &mut Vec::new(), &mut leaves);
        for leaf in leaves {
            checked += 1;
            let read_by_template = read_
                .iter()
                .any(|read| leaf == *read || leaf.starts_with(&format!("{read}.")));
            let last = leaf.rsplit('.').next().unwrap_or(&leaf);
            let read_by_script = ["\"", "'"]
                .iter()
                .any(|quote| scripts.contains(&format!("{quote}{last}{quote}")));
            if !read_by_template && !read_by_script {
                unread.push(format!("{name}: {leaf}"));
            }
        }
    }

    assert!(checked > 0, "{PROFILES} holds no key at all");
    assert!(
        unread.is_empty(),
        "these profile keys are set by a deployment and read by nothing -- no \
         template, no projection script -- so the value is carried in the merge \
         result and changes nothing while the deployment reads as configured: \
         {unread:#?}"
    );
}

/// The registry endpoints the deployer pushes to and the node pulls from are
/// one pair of facts, declared from `clusterRegistry.port` / `nodePort`. Both
/// halves have to be on both paths: code reads them through
/// `registry_endpoint`, treats a missing one as an error when the deployer is
/// enabled, and the static file is what the plain-apply path installs.
#[test]
fn the_registry_endpoints_the_code_reads_are_declared_on_both_paths() {
    const CODE: &str = "crates/cog-reflection/src/registry_endpoint.rs";
    // 共用 env：镜像引用的产出端在主应用 Pod，只有进化 Pod 能读到的那份够不着它。
    const CHART: &str = "deploy/helm/cogneva/templates/configmap.yaml";
    const STATIC: &str = "deploy/k3s/configmap.yaml";
    const DECLARED: &[(&str, &str)] = &[
        ("COGNEVA_MAINLINE_DEPLOYER_REGISTRY", "clusterRegistry.port"),
        (
            "COGNEVA_MAINLINE_DEPLOYER_LOCAL_REGISTRY",
            "clusterRegistry.nodePort",
        ),
    ];

    let code = read(&repo_root().join(CODE));
    let chart = read(&repo_root().join(CHART));
    let statically = read(&repo_root().join(STATIC));

    let mut wrong = Vec::new();
    for (env, leaf) in DECLARED {
        if !code.contains(&format!("\"{env}\"")) {
            wrong.push(format!(
                "{CODE} no longer reads {env}: is it still declared anywhere the process can see?"
            ));
        }
        let Some(line) = configmap_value(&chart, env) else {
            wrong.push(format!(
                "{CHART} never passes {env}: the process reads it, so a Pod without it \
                 fails its registry step instead of using a guessed address"
            ));
            continue;
        };
        if !line.contains(&format!(".Values.{leaf}")) {
            wrong.push(format!(
                "{CHART}: {env} is `{line}` rather than a read of `{leaf}` -- the \
                 registry's port would then live in two places"
            ));
        }
        if configmap_value(&statically, env).is_none() {
            wrong.push(format!(
                "{STATIC} never passes {env}, so the apply path leaves the deployer \
                 without an endpoint while the chart path has one"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
