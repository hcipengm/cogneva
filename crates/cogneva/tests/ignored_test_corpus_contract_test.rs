//! principle: feedback_a_consumer_that_reads_literal_shape_needs_the_text_kept_in_that_shape_not_an_exception
//! The `--ignored` commands (in the workflow and in the live-check list) and
//! the workspace's ignore-marked tests have to name each other.
//!
//! A test that needs something the default run does not have -- most often a
//! server -- is marked so that `cargo test` skips it, and the only thing that
//! ever runs it is a command naming its binary. Those commands are written in
//! two places and this contract reads both: a `run:` line in
//! `.github/workflows/ci.yml`, and a `live_check` line in
//! `deploy/scripts/check-live-services.sh`, which is where the live-service
//! checks moved on 2026-11-06 so that the workflow job and the sandbox's own
//! verification run the same list. Reading one of the two would report the
//! other's tests as unread, and then be repaired by adding excuses rather than
//! by restoring the read.
//!
//! Both directions of that pairing fail silently, and both have failed here:
//!
//! - The step outlives its tests. `--test <name>` fails when the file is
//!   renamed or deleted, but not when the tests inside it are deleted, renamed,
//!   or lose the marker; the step then passes having run nothing. A step that
//!   carries a test-name filter instead of a whole binary is worse: cargo
//!   accepts a filter that matches nothing and exits 0.
//! - The test is written and the step never is. `metrics_latest_reading.rs` and
//!   `metrics_retirement.rs` were written, reviewed and marked ignored, and were
//!   run by nothing at all until they were noticed in a hand census on
//!   2026-09-28. Marked-ignored looks in every output like a deliberate choice,
//!   so nothing asks again whether anyone runs it.
//!
//! The second direction is the expensive one: the corpus is exactly the tests
//! whose subject cannot be reached without a server, which is where the defects
//! that no fixture catches live. So the check is written down here instead of
//! being redone by hand: the ignore-marked set is read from the tree, the
//! naming set is read from both sources, and a site that is in neither a command
//! nor the excused list below fails.
//!
//! The excused list is the place a decision goes, one line per site with its
//! reason. It is not an escape hatch: an excuse for a site that has since been
//! named by a step, or that no longer holds an ignored test, fails as well -- a
//! list that only ever licenses is a list that stops describing the tree.

// 这几个目标各自 `mod common;` 一次，`common/` 下的每一份因此被编进好几个二进制——
// clippy 报 `duplicate_mod`。它建议的改法（留一个 `mod`，其余 `use`）在这里不成立：
// 测试二进制之间没有共享的模块树，`use` 够不着别的目标里那一份。编两次是安全的，
// 这些文件只放自由函数与夹具，不定义需要在副本之间保持同一身份的类型。
#[allow(clippy::duplicate_mod)]
mod common;

use common::routes::{read_repo, repo_root, walk_files};

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The workflow whose `run:` lines name part of the corpus.
const WORKFLOW: &str = ".github/workflows/ci.yml";

/// The list that names the rest: every live-service check, one line each,
/// called by the workflow's `live` job and by the sandbox's own gates.
const LIVE_CHECKS: &str = "deploy/scripts/check-live-services.sh";

/// The wrapper a step hands its command to, so a red one says which test broke.
///
/// The wrapper does not change the command -- it runs it, keeps its exit code,
/// and writes the failing names into an annotation, because the job log is
/// behind a token and a red step otherwise reads as `Process completed with
/// exit code 101` with the service container's teardown behind it. It does
/// change the first word of the line, so the read below has to take it off
/// before it can recognise `cargo test`. Left on, every one of these steps
/// would look like a shape this contract does not understand, and the census
/// would lose the whole corpus rather than gain a reason for it.
const STEP_WRAPPER: &str = "bash deploy/scripts/run-a-ci-step.sh ";

/// The attribute that marks a test as not part of the default run, spelled in
/// two pieces on purpose.
///
/// This file searches the tree for the marker, and its own text is part of the
/// tree: written whole, the needle would match the scanner, and the scanner
/// would report itself as an ignored test binary that no step names.
const IGNORE_MARKER: &str = concat!("#[ig", "nore");

/// Ignore-marked sites no step names, each with the reason it is left out.
///
/// An entry here says "this one is deliberately unread", which is a decision; a
/// site that is absent from both this list and the workflow is a decision nobody
/// made, which is the failure the test below exists to catch.
const UNNAMED: &[(&str, &str)] = &[
    (
        "crates/cog-storage/tests/outbox_relay_is_idempotent.rs",
        "The P2 replay probe needs a throwaway PostgreSQL because it writes a
         task_defined projection and its event in one transaction. The node that
         wrote the probe has no database credential by design, and the CI service
         containers do not carry this database. Run it manually on a host with
         COGNEVA_TEST_DATABASE_URL; the local outbox and cursor tests run without
         a database in the normal suite.",
    ),
    (
        "crates/cog-storage/src/db_surface.rs",
        "这条用例要连一个真库并把库面的读数逐项对一遍；它跑在 live 那一档，\n         \
         而那一档的步骤是按**测试目标**点名的，单元测试没有自己的目标，\n         \
         点不到。留在这里是明写的一条决定，不是没人发现。",
    ),
    (
        "crates/cog-storage/src/redis/connect.rs",
        "The one test here asserts that the default configuration stalls the \
         driver for over a minute, and the waiting is the finding; running it \
         would add minutes to every CI run to re-establish a number nobody acts \
         on. Its own comment says as much.",
    ),
    (
        "crates/cog-memory/tests/reranker_boundary.rs",
        "Needs the reranker weights fetched first, so it is a manual reading \
         against a materialised model rather than a step. Same reasoning as the \
         stall above: the cost is a download per run, and the question it asks \
         is about a model that is not in the repository.",
    ),
    (
        "crates/cog-memory/tests/embedding_boundary.rs",
        "Same shape as the reranker entry above it, and for the same reason: \
         what it establishes is that the loader reads the weights from the \
         directory it was given rather than reaching for a hub, and that the \
         one session now built produces the terms and weights the second \
         session used to produce -- neither has an answer where no weight \
         directory exists. It is not a step here, but it is no longer a \
         reading someone has to remember to take either: the host unit \
         `cogneva-model-dependent-tests` runs this binary daily against the \
         directory the live deployment loads, and treats a 0-test run as red.",
    ),
    (
        "crates/cogneva/tests/swe_pro_container.rs",
        "These two ask whether the container backend can actually be run, and \
         each needs three things a CI runner does not have: a host with a \
         container engine on it, the ~1 GB per-instance image pulled from the \
         registry, and an `npm install` inside that container -- about three \
         minutes of run per case once the image is local. What they pin is a \
         measurement of one instance rather than a regression guard, so they \
         are a manual reading taken where a container machine exists: `cargo \
         test -p cogneva --test swe_pro_container -- --ignored --nocapture \
         --test-threads=1`.",
    ),
    (
        "crates/cogneva/src/eval_container.rs",
        "The one test here asks whether the run it starts really gets its own \
         namespaces and cannot see the host process's environment, and it needs \
         the same three things the container harness above needs: a host with a \
         container engine on it, a store with the instance image already pulled, \
         and a live run to read the namespace off. It pins a measurement of one \
         run rather than a regression guard, so it is a manual reading taken \
         where a container machine exists: `cargo test -p cogneva --lib \
         eval_container::tests::the_foreign_run_gets_its_own_namespaces -- \
         --ignored --nocapture`.",
    ),
    (
        "crates/cogneva/src/eval_toolathlon_local.rs",
        "The one test here runs a local tool inside a real toolathlon pack pod \
         -- the code has to reach the container, run in the task's workspace, \
         and read a paged file back. It needs a pod created by hand from an \
         image built into this host's registry, which a CI runner has neither \
         of, and its own doc comment carries the one-line way to run it where \
         such a pod exists.",
    ),
    (
        "crates/cogneva/tests/store_derived_reading.rs",
        "The probe compares what two live processes report for the series the \
         registry calls store-derived, so it needs addresses CI does not have: \
         a running cluster with the app and evolution pods, port-forwarded. Its \
         subject is the live system, not the tree — the tree-side gate next to \
         it (`observability_alert_rule_contract_test`) \
         runs in CI. Manual reading: `COGNEVA_METRICS_URLS=<a>/metrics,<b>/metrics \
         cargo test -p cogneva --test store_derived_reading -- --ignored --nocapture`.",
    ),
    (
        "crates/cogneva/tests/scale_capacity_reading.rs",
        "The probe judges whether a live deployment scales wide enough to cover \
         its queue: it scrapes the capacity, slot, holding and waiting series the \
         workload loop publishes and fails when capacity does not cover demand. \
         CI has no cluster, so the tree side of the same numbers lives in \
         `cog_reflection::workload_resources` tests. Manual reading: \
         `COGNEVA_METRICS_URLS=<app-pod>/metrics cargo test -p cogneva --test \
         scale_capacity_reading -- --ignored --nocapture`.",
    ),
    (
        "crates/cogneva/src/eval_mcp_in_pod.rs",
        "Same shape as the local-tools entry above it: read a real pack pod's \
         server config, start the server, list its tools and call one. What it \
         establishes -- that NUL framing survives `kubectl exec -i` and that the \
         `${local_servers_paths}` placeholder points at the compiled tree -- \
         only has an answer where the pack image is running, so it is a manual \
         reading against a hand-built pod rather than a step.",
    ),
    (
        "crates/cog-storage/tests/the_ledger_can_be_uninstalled_and_reinstalled.rs",
        "It runs the down migration -- which drops the four ledger tables and \
         rebuilds the old document table from them -- and then the up migration \
         again. That is only a reading on a database nobody depends on: as a \
         step it would be a rollback performed by CI against the deployment's \
         own ledger. Its header carries the one-line way to run it against a \
         scratch database.",
    ),
];

/// What a step selects, as far as naming tests goes.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    /// `--test <name>`: the integration binary `crates/<crate>/tests/<name>.rs`.
    Binary(String),
    /// `--lib`: the crate's library target, so everything under its `src/`.
    Library,
    /// Neither: every target the crate has.
    Every,
}

/// One `cargo test ... -- --ignored` command in one of the two sources.
#[derive(Debug)]
struct Step {
    /// `file:line`, so a failure points at the command rather than at a name.
    at: String,
    krate: String,
    target: Target,
}

/// An ignore-marked site in the tree, and the step shape that would name it.
#[derive(Debug)]
struct Ignored {
    /// Workspace-relative path, as written in `UNNAMED`.
    path: String,
    krate: String,
    site: Site,
}

#[derive(Debug)]
enum Site {
    /// A top-level file under `tests/` -- its own binary, named by its stem.
    Binary(String),
    /// Anywhere under `src/`, reached by naming the crate's library target.
    Library,
}

/// Every command that asks for ignored tests, with where it is written.
///
/// Two sources, two shapes. The workflow writes `run:` lines; the live-check
/// list writes `live_check <service> '<name>' <command>` lines, because the
/// name is what a reader of a red job summary needs and the service is what
/// decides which of the two variables the script must find before it runs. The
/// command is the same command either way -- the list does not add flags, it
/// only moves the text.
fn ignored_commands() -> Vec<(String, String)> {
    let mut commands = Vec::new();
    for (file, text) in [
        (WORKFLOW, workflow()),
        (LIVE_CHECKS, read_repo(LIVE_CHECKS)),
    ] {
        for (index, line) in text.lines().enumerate() {
            let at = format!("{file}:{}", index + 1);
            let command = if file == WORKFLOW {
                let Some(command) = line.trim().strip_prefix("run:") else {
                    continue;
                };
                let command = command.trim();
                command
                    .strip_prefix(STEP_WRAPPER)
                    .unwrap_or(command)
                    .trim()
                    .to_string()
            } else {
                let Some(rest) = line.strip_prefix("live_check ") else {
                    continue;
                };
                let Some((_, after)) = rest.split_once('\'') else {
                    panic!("{at} is a `live_check` line with no quoted name, so this contract cannot find the command in it")
                };
                let Some((_, command)) = after.split_once("' ") else {
                    panic!("{at} is a `live_check` line whose quoted name is not followed by a command")
                };
                command.trim().to_string()
            };
            if !command.split_whitespace().any(|word| word == "--ignored") {
                continue;
            }
            commands.push((at, command));
        }
    }
    commands
}

/// The steps that ask for ignored tests, read from both sources.
///
/// Every such command is understood or the read fails: a command this function
/// skipped would be one whose tests nothing checks, which is the hole.
fn ignored_steps() -> Vec<Step> {
    let mut steps = Vec::new();
    for (at, command) in ignored_commands() {
        let command = command.as_str();
        let (selector, flags) = command.split_once(" -- ").unwrap_or_else(|| {
            panic!(
                "{at} runs `{command}`, which asks for ignored tests without \
                 ever separating them from the selector with ` -- `. This contract reads that \
                 boundary, so a step spelled some other way has to be answered here rather \
                 than skipped: skipping it is how its tests leave the census."
            )
        });
        let flags: Vec<&str> = flags.split_whitespace().collect();

        // A positional argument after `--` is a test-name filter. cargo accepts
        // one that matches nothing and exits 0, so a renamed test turns the step
        // green while it runs nothing -- the one shape of this step that can go
        // quiet without anyone editing it.
        if let Some(filter) = flags.iter().find(|word| !word.starts_with('-')) {
            panic!(
                "{at} runs `{command}`, whose arguments after ` -- ` include the \
                 positional `{filter}`. cargo reads that as a test-name filter and exits 0 when \
                 it matches nothing, so renaming the test this step exists for would turn the \
                 step into one that passes having run nothing. Name the whole binary (`--test \
                 <name>` or `--lib`) instead: then a rename fails loudly."
            );
        }

        let words: Vec<&str> = selector.split_whitespace().collect();
        if words.len() < 3 || words[0] != "cargo" || words[1] != "test" {
            panic!(
                "{at} runs `{command}`; this contract understands `cargo test` \
                 invocations, and it has to understand every step that asks for ignored tests \
                 or the ones it does not are its blind spot."
            );
        }
        let mut krate: Option<&str> = None;
        let mut target = Target::Every;
        let mut rest = words[2..].iter();
        while let Some(word) = rest.next() {
            match *word {
                "-p" | "--package" => krate = rest.next().copied(),
                "--test" => {
                    let name = rest.next().copied().unwrap_or_else(|| {
                        panic!("{at} runs `{command}` with `--test` and no name")
                    });
                    target = Target::Binary(name.to_string());
                }
                "--lib" => target = Target::Library,
                other => panic!(
                    "{at} runs `{command}`, and this contract does not know what \
                     `{other}` selects. It judges which tests a step runs, so an argument it \
                     cannot read is one it would quietly ignore -- teach it this shape rather \
                     than let the step be counted while nothing checks it."
                ),
            }
        }
        let krate = krate
            .unwrap_or_else(|| {
                panic!(
                    "{at} runs `{command}` with no `-p <crate>`, so this contract \
                     cannot tell which crate's tests the step names"
                )
            })
            .to_string();
        steps.push(Step { at, krate, target });
    }
    steps
}

/// The workflow, or a failure naming why it could not be read.
///
/// Missing the file is not a pass: a contract that reads nothing agrees with
/// everything.
fn workflow() -> String {
    read_repo(WORKFLOW)
}

/// The crate directory a `-p <crate>` names.
///
/// The package name and the directory name are the same throughout this
/// workspace, and a step naming a package this cannot locate would otherwise be
/// judged against an empty tree and pass.
fn crate_dir(root: &Path, krate: &str) -> PathBuf {
    let dir = root.join("crates").join(krate);
    assert!(
        dir.join("Cargo.toml").is_file(),
        "`-p {krate}` in {WORKFLOW} names no crate directory under crates/; this contract \
         resolves a package to its directory to read the tests the step runs, and one it \
         cannot resolve is one it would judge against nothing"
    );
    dir
}

/// Every `.rs` file under `dir`, with its path relative to `dir` split into
/// segments. `target/` is skipped: it holds copies, not sources.
///
/// A directory that cannot be listed fails rather than being skipped: a subtree
/// this cannot read is a subtree whose ignored tests are missing from the
/// census, and the census is the only thing that says a test is unread.
fn collect_rs(dir: &Path, out: &mut Vec<(PathBuf, Vec<String>)>) {
    let mut files = Vec::new();
    walk_files(dir, &["rs"], &["target"], &mut files);
    out.extend(files.into_iter().map(|path| {
        let rel = path
            .strip_prefix(dir)
            .unwrap_or(&path)
            .components()
            .map(|part| part.as_os_str().to_string_lossy().to_string())
            .collect();
        (path, rel)
    }));
}

/// Whether a file that was just found by a directory walk carries the marker.
///
/// Unreadable is a failure, not a "no": a file this cannot read is a file whose
/// ignored tests are silently absent from the census.
fn contains_marker(path: &Path) -> bool {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("could not read {}: {e}", path.display()));
    carries_marker(&text)
}

/// Whether a line puts the marker in attribute position.
///
/// The census asks where an attribute is, not where the words appear: a comment
/// that spells the attribute out -- and a live-service test's own doc comment
/// does exactly that, to tell a reader how to run it -- is a mention, and
/// counting it reports the file as a test binary no step names. So the marker
/// only counts on a line that begins with `#` after indentation, which is the
/// shape an attribute has in a formatted tree (an attribute never begins a
/// line with anything else) and the shape prose does not have (a comment line
/// begins with its slashes, not with `#`).
///
/// The scan keeps itself out of block comments: a `#[ignore]` written inside a
/// multi-line comment is documentation too, and it can sit at the start of its
/// line. Only a `/*` that opens its line counts as one — the same two bytes
/// turn up inside globs and paths (`configs/*.yaml`), and reading those as a
/// comment would hide every attribute after them, which is the direction that
/// looks like a pass.
fn carries_marker(text: &str) -> bool {
    let mut in_block_comment = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if in_block_comment {
            if trimmed.contains("*/") {
                in_block_comment = false;
            }
            continue;
        }
        if trimmed.starts_with("/*") {
            if !trimmed.contains("*/") {
                in_block_comment = true;
            }
            continue;
        }
        if trimmed.starts_with('#') && trimmed.contains(IGNORE_MARKER) {
            return true;
        }
    }
    false
}

/// The crate directories of the workspace, by directory name.
fn crate_dirs(root: &Path) -> Vec<String> {
    let crates = root.join("crates");
    let entries = std::fs::read_dir(&crates)
        .unwrap_or_else(|e| panic!("could not read {}: {e}", crates.display()));
    let mut names: Vec<String> = entries
        .map(|entry| {
            entry.unwrap_or_else(|e| panic!("could not read an entry of {}: {e}", crates.display()))
        })
        .filter(|entry| entry.path().join("Cargo.toml").is_file())
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    names
}

/// Every ignore-marked site in the workspace, with what could name it.
///
/// A site in a location this contract cannot classify fails rather than being
/// skipped: a scan that silently under-reads is a scan whose census is wrong in
/// the direction that looks like a pass.
fn ignored_sites() -> Vec<Ignored> {
    let root = repo_root();
    let mut sites = Vec::new();
    let mut unreadable = Vec::new();
    for krate in crate_dirs(&root) {
        let dir = root.join("crates").join(&krate);
        let mut files = Vec::new();
        collect_rs(&dir, &mut files);
        for (path, rel) in files {
            if !contains_marker(&path) {
                continue;
            }
            // Relative to the workspace, because that is how the excused list
            // below spells a site and how a failure message has to read: the
            // crate directory is reached through the workspace root, so the
            // unresolved form carries the walk's own `crates/<crate>/../..`.
            let path = path.strip_prefix(&root).unwrap_or(&path);
            let path = path.to_string_lossy().to_string();
            let site = match rel.as_slice() {
                [tests, file] if tests == "tests" && file.ends_with(".rs") => {
                    Site::Binary(file.trim_end_matches(".rs").to_string())
                }
                [first, ..] if first == "src" => Site::Library,
                // A file under `tests/` that is not a top-level one is a module
                // reached through whichever binary includes it, and a marker in
                // a `benches/`, `examples/` or build-script file is reached by
                // something this contract does not model. Either way it is a
                // test nothing here knows how to name.
                _ => {
                    unreadable.push(path);
                    continue;
                }
            };
            sites.push(Ignored {
                path,
                krate: krate.clone(),
                site,
            });
        }
    }
    assert!(
        unreadable.is_empty(),
        "{unreadable:?} carry the ignore marker outside the two shapes this contract reads \
         (a top-level file under `tests/`, or a file under `src/`). Nothing here knows which \
         step runs them, so they are a hole in the census; teach this contract that shape, or \
         move the test to one it reads"
    );
    sites
}

/// The ignore-marked sites the workflow's steps name.
struct Named {
    binaries: BTreeSet<(String, String)>,
    libraries: BTreeSet<String>,
}

impl Named {
    fn from(steps: &[Step]) -> Self {
        let mut named = Named {
            binaries: BTreeSet::new(),
            libraries: BTreeSet::new(),
        };
        for step in steps {
            match &step.target {
                Target::Binary(name) => {
                    named.binaries.insert((step.krate.clone(), name.clone()));
                }
                Target::Library | Target::Every => {
                    named.libraries.insert(step.krate.clone());
                }
            }
        }
        named
    }

    fn names(&self, site: &Ignored) -> bool {
        match &site.site {
            Site::Binary(stem) => self.binaries.contains(&(site.krate.clone(), stem.clone())),
            Site::Library => self.libraries.contains(&site.krate),
        }
    }
}

/// The marker counts as an attribute and not as a word. Both halves matter: a
/// prose mention counted as a site reports a file that has no ignored test, and
/// an attribute missed leaves its test out of the census — the direction that
/// looks like a pass.
#[test]
fn the_marker_counts_only_in_attribute_position() {
    let marker = concat!("#[ig", "nore");
    assert!(carries_marker(&format!(
        "    {marker} = \"needs a server\"\n"
    )));
    assert!(carries_marker(&format!("#[cfg(test)] {marker}\n")));
    assert!(!carries_marker(&format!(
        "/// mentions {marker} in prose\n"
    )));
    assert!(!carries_marker(&format!(
        "    let doc = \"the {marker} attribute\";\n"
    )));
    assert!(!carries_marker(&format!("/*\n{marker}\n*/\n")));
}

/// A step that names a binary which is gone, or which no longer has an ignored
/// test in it, is a step that passes having run nothing.
#[test]
fn every_ignored_step_runs_something_that_is_still_ignored() {
    let root = repo_root();
    let steps = ignored_steps();
    assert!(
        !steps.is_empty(),
        "read no `--ignored` command out of {WORKFLOW} or {LIVE_CHECKS}. Either both sources \
         stopped asking for the ignored corpus -- in which case the tests they used to run are \
         all unread now -- or this contract lost the shape it reads, and judging an empty set of \
         steps would pass while covering nothing"
    );

    for step in &steps {
        let dir = crate_dir(&root, &step.krate);
        let spelled = match &step.target {
            Target::Binary(name) => format!("--test {name}"),
            Target::Library => "--lib".to_string(),
            Target::Every => "no target selector".to_string(),
        };

        if let Target::Binary(name) = &step.target {
            let file = dir.join("tests").join(format!("{name}.rs"));
            assert!(
                file.is_file(),
                "{} runs `cargo test -p {} {spelled} -- --ignored`, and {} does not \
                 exist. (cargo itself fails on this, so the step is not quiet -- but the \
                 message here names the pairing rather than a missing target.)",
                step.at,
                step.krate,
                file.display()
            );
            assert!(
                contains_marker(&file),
                "{} runs `cargo test -p {} {spelled} -- --ignored`, and {} holds no \
                 test with the ignore marker. The step still exits 0: `--test <name> -- \
                 --ignored` with nothing to select is a pass that ran no test at all, which is \
                 the same as the step not being there, except that it looks like coverage.",
                step.at,
                step.krate,
                file.display()
            );
            continue;
        }

        let scope = match &step.target {
            Target::Library => dir.join("src"),
            _ => dir.clone(),
        };
        let mut files = Vec::new();
        collect_rs(&scope, &mut files);
        let held: Vec<PathBuf> = files
            .into_iter()
            .map(|(path, _)| path)
            .filter(|path| contains_marker(path))
            .collect();
        assert!(
            !held.is_empty(),
            "{} runs `cargo test -p {} {spelled} -- --ignored`, and {} holds no test \
             with the ignore marker. The step passes having run nothing.",
            step.at,
            step.krate,
            scope.display()
        );
    }
}

/// A test the workflow never names is a test nobody runs.
#[test]
fn every_ignored_test_is_named_by_a_step_or_excused() {
    let sites = ignored_sites();
    assert!(
        !sites.is_empty(),
        "the scan found no ignore-marked test anywhere under crates/, which cannot be true of \
         this tree. A census that reads nothing reports no gaps"
    );

    let named = Named::from(&ignored_steps());
    let unnamed: Vec<&str> = sites
        .iter()
        .filter(|site| !named.names(site))
        .map(|site| site.path.as_str())
        .filter(|path| !UNNAMED.iter().any(|(excused, _)| excused == path))
        .collect();
    assert!(
        unnamed.is_empty(),
        "{unnamed:?} hold an ignored test and no command in {WORKFLOW} or {LIVE_CHECKS} names \
         them -- not the local stage, which runs no `--ignored` step, and not CI. Marked-ignored \
         reads in every output as a deliberate choice, which is why this is invisible from both \
         ends. Add the step that runs each one (see the live-DB steps for the shape), or add it \
         to UNNAMED with the reason it is left out: the second is a decision a reviewer can \
         check, the first is the hole."
    );
}

/// An excuse that outlived its reason reads as a decision and is a stale answer.
#[test]
fn an_excuse_survives_only_while_its_site_is_unnamed_and_still_ignored() {
    let sites = ignored_sites();
    let named = Named::from(&ignored_steps());
    for (path, reason) in UNNAMED {
        assert!(
            !reason.trim().is_empty(),
            "{path} is excused in this file with no reason. \"Left out\" with no reason is \
             indistinguishable from \"forgotten\"."
        );
        let site = sites
            .iter()
            .find(|site| site.path == *path)
            .unwrap_or_else(|| {
                panic!(
                    "{path} is excused here but holds no ignored test any more. The excuse now \
                 licenses nothing, and the next reader takes it for a live decision: drop the \
                 entry."
                )
            });
        assert!(
            !named.names(site),
            "{path} is excused here as one no command names, and one in {WORKFLOW} or \
             {LIVE_CHECKS} names it now. \
             The excuse is no longer true, and an excuse that is no longer true is where the \
             next unnamed test will hide: drop the entry."
        );
    }
}
