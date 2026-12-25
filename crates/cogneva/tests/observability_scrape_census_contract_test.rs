//! principle: feedback_a_debt_count_comes_down_by_writing_the_reader_not_by_deleting_the_registration
//! principle: feedback_a_registration_row_is_evidence_only_if_its_producer_still_spells_the_name
//! principle: feedback_a_retired_name_is_a_third_face_the_census_must_read_from_the_list
//! principle: feedback_a_newly_published_series_lands_on_a_face_or_moves_the_gap_count
//! Every series this build can render is on a face that records it.
//!
//! A series reaches the scrape two ways. One is the metric store: a producer
//! hands a name from `cog_core::metric_names::ALL` to a backend, rows persist,
//! and the closed set is a complete answer to "what can this build still
//! write" -- which is what the reader-face census walks, and why a name
//! published that way cannot be missing from it.
//!
//! The other is an `Observable`'s rollup: the collecting process renders a
//! `RawMetric` into its own exposition, and the series vanishes with the
//! process, so there are no rows to leave behind and no registry to be in.
//! Those names are served on the scrape exactly like the stored ones, and
//! nothing about publishing one makes anyone notice it. A name a producer
//! renders and no face records is a reading on the wire that no rule names,
//! nothing decides on, and no table traces back to its producer -- and every
//! one of those absences is silent, because the series itself is right there.
//!
//! So this walks that population. The denominator is every series name the
//! source tree publishes, read from the two shapes a producer uses:
//! `pub const <ident>: &str = "cogneva_..."` and `RawMetric::new("cogneva_...")`.
//! Each one must land on a face, or be given a verdict below.
//!
//! The faces: the closed set, which is what the store can hold; the readings
//! the decision surface queries, which is where a number is compared to
//! something; the chart's alert rules, which is what can wake someone; and the
//! alert-rule contract test's own produced table, which names the file that
//! publishes each series and is what a rule is licensed against. The table is
//! read out of that file rather than copied here, because a copy would be a
//! second answer to "which series does this workspace produce" -- the drift the
//! table exists to prevent. Renaming it fails this test loudly instead of
//! emptying a face in silence.
//!
//! Panels used to be a face of their own and are not one any more: since
//! `eeed08952` (2026-11-15) the gateway computes a panel for every renderable
//! series, so "a panel draws it" is true about all of them and distinguishes
//! nothing. The panel-shaped settlements recorded further down are history of
//! that arrangement. The names they settled were re-counted rather than
//! dropped: `8571eee7a` measured the population whose only surface is that
//! drawing at 97 published and 68 store-backed series (7 and 41 while the
//! hand-written dashboard counted as a reader), and `385639c06` replaced that
//! number with a decision per unread series, filed beside the file that
//! publishes it.
//!
//! The faces are not interchangeable. A rule or a reading queries a series; a
//! table records who publishes it. A series carried by a table and by nothing
//! else is registered, not read, and the difference is its own count below --
//! otherwise the union would read as coverage.
//!
//! The ceiling, so a reader does not have to guess it. A name built at run time
//! (`format!`, `concat!`) has no literal to parse and is outside the
//! denominator; today the tree has none. Everything else is covered, and the
//! literal scan below is what makes that a claim rather than a hope: every
//! well-formed `"cogneva_..."` literal under `crates/` must be on the
//! denominator, in the closed set, a recording-suffix derivative of a closed
//! set name, one of two declared non-series, named by a produced-table row
//! whose producer lies outside `crates/` and really spells it -- the textfile
//! collector in the chart is such a producer, and its names are born nowhere in
//! Rust -- or read by a face. The face leg is for the producers that run
//! outside this repository entirely: the host readings channel publishes its
//! series from a script, so there is no file here for a produced-table row to
//! name, and what this tree can still say about such a name is who reads it. A
//! producer that spells its name some other way and that nothing reads lands
//! there as an unexplained literal rather than as a series nothing checks.

use serde::Deserialize;

// reads: deploy/observability/monitoring/prometheus.yaml subject

use std::collections::{BTreeMap, BTreeSet};

use crate::common;

use common::declared_once::literal_values;
use common::routes::{read_repo, repo_root};
use common::rust_production::{all_crate_files, production_sources, production_text};
use common::service_topology;

use crate::promql;
use crate::unread;

use promql::metric_names_in;
use unread::{unresolved_readers, Unread};

const CHART_CONFIG: &str = "config/cogneva.json";

/// 生产代码里至少该读到多少条被 `query_*` 点名的序列。
///
/// 实测只有三条——这条腿现在就是这么细：多数 `query_*` 调用点落在文件的
/// `#[cfg(test)]` 模块里，生产代码读回 store 的地方本就不多。下限压在实测之下但
/// 不为零，它挡的是「遍历走错目录」与「括号配对坏了、一个区间都没取到」这两种走法：
/// 两种都会把这条腿读成空，而空腿会让所有靠自读喂下一轮的面整体记成没人看。
const MIN_SHIPPED_QUERY_NAMES: usize = 2;

/// The two produced-series tables, and the line that opens each. They are read
/// as text out of the test that owns them: the face is "the table in that
/// file", and taking a copy here would let the two disagree about which series
/// this workspace produces.
const ALERT_RULE_CONTRACT: &str = "crates/cogneva/tests/observability_alert_rule_contract_test.rs";
const ALERT_TABLE_OPENS: &str = "const PRODUCED: &[(&str, &str)] = &[";

/// Names that look like series and are not, so the scan below does not read
/// them as a producer. Each is a different kind of exception: a table name, a
/// label key, a prefix on its own, and fixtures the tree publishes on purpose
/// without any build being able to write them.
///
/// An entry here is an exclusion from the population, so the directions that
/// can be checked are: the name has to be a literal the tree really carries,
/// it has to say why, and it must not be in the closed set -- a name the store
/// writes is a series whatever the sentence beside it says.
///
/// What that leaves is the honest limit of this table, and it is worth naming
/// rather than leaving for someone to find: a scrape-only series put here is
/// exempted from a census that would otherwise have demanded a verdict, and
/// nothing can tell such an entry apart from a real table name.
const NOT_A_SERIES: &[(&str, &str)] = &[
    (
        "cogneva_clippy_last_green_timestamp_seconds",
        "a timestamp the clippy gate publishes from its own run; the name in this tree is a fixture of that verdict, not a production write point",
    ),
    (
        "cogneva_clippy_verdict_observed_timestamp_seconds",
        "the same family: the moment a clippy verdict was observed, published by the run that judged it",
    ),
    (
        "cogneva_event",
        "the table the event stream lives in, declared in cog-storage/src/table_shapes.rs; the live scrape carries no series of that name",
    ),
    (
        "cogneva_probe_total",
        "a fixture series: the projection-rebuild case publishes it to prove a counter rebuilds, and no production write point uses the name",
    ),
    (
        "cogneva_probe_seconds",
        "the same fixture, the histogram half: it exists so the rebuild case can prove bucket families rebuild, not to be scraped",
    ),
    (
        "cogneva_event_identity",
        "the identity index table for the fact stream, not a series: the literal is a SQL table name in the writer and the migration",
    ),
    (
        "cogneva_intent_triage",
        "the per-arrival triage claim table for the fact stream, not a series: the literal is a SQL table name in the event writer and the migration",
    ),
    (
        "cogneva_event_",
        "the prefix the archive and the migration build a month partition name from, not a series: no scrape ever carries it",
    ),
    (
        "cogneva_owner_leases",
        "the Postgres table the owner-lease rows live in, declared as LEASE_TABLE in cog-storage/src/owner_lease.rs; the live scrape carries no series of that name",
    ),
    (
        "cogneva_no_such_series",
        "a fixture: `MetricName::for_tests_only` exists so a test can publish a name no build can produce, which is the reading the closed set's own liveness check needs",
    ),
    (
        "cogneva_",
        "the prefix on its own, spelled by a test helper that asks whether a string looks like one of this build's series names; it is the start of a name and never a name, and nothing scrapes it",
    ),
    (
        "cogneva_io_managed",
        "a label key, not a series: the alert mirror selects the Prometheus alerts to copy by carrying this label, and the key travels in `observability.infra_watch.mirror_alerts.label` (cog-observability/src/config.rs) -- the same string is a value of `ALERTS`'s label set, not a name the exposition publishes",
    ),
    (
        "cogneva_io_face",
        "a label key, not a series: the rule that raised a row declares which face acts on it, and the declaration rides the stored row's labels while staying out of the dedup key (cog-observability/src/infra_watch.rs) -- it names who is called, never a measurement, so the exposition publishes nothing under it",
    ),
    (
        "cogneva_token",
        "a browser storage key, not a series: the WebUI keeps the access token under it (web/src/auth/session.ts) and the gateway page reads the same spelling back, so the string never leaves a localStorage call and no exposition publishes anything under it",
    ),
    (
        "cogneva_lang",
        "a browser storage key, not a series: the takeover page remembers the operator's language under it (crates/cog-gateway/src/takeover.html), which is a client-side preference and not a measurement any process reports",
    ),
];

/// The prefix every series name this build publishes is spelled with.
///
/// Assembled from two pieces rather than written whole, and that is not
/// decoration: the scan at the bottom of this file reads every `.rs` under
/// `crates/`, and this file is one of them. A needle spelling the prefix as a
/// single literal searches for itself, finds itself, and reports its own
/// machinery as a series nothing produces -- the first run of this census did
/// exactly that, twice. Two pieces leave this file free of the shape it looks
/// for, which is the only way the scan can cover the tree it is written in.
const NAME_PREFIX: &str = concat!("cog", "neva_");

/// The recording suffixes the exposition derives from a stored name: a
/// classic histogram's `_bucket`/`_sum`/`_count`, and the companion the store
/// renders beside every series it serves. A literal with one of these is a
/// derived name, not a third spelling of a producer.
const DERIVED_SUFFIXES: &[&str] = &["_bucket", "_sum", "_count", "_observed_timestamp_seconds"];

/// Names no face carries, with the verdict.
///
/// The first run of this census is where this table comes from: every entry was
/// judged once, by reading what its producer says the series is for, rather
/// than classified by shape. An entry's reason is a claim about the
/// repository and it goes stale the way any other claim does -- `Gap` here
/// means a face is owed and missing, so when one is written the entry leaves
/// the table.
///
/// The `Gap` count is pinned by `GAPS_AT_SCRAPE_CENSUS`, and the `Elsewhere`
/// readers are looked up in the faces rather than counted in the words of the
/// reason. Both are the same discipline the reader-face census applies to the
/// closed set, on a population it cannot see: a name the store never holds has
/// no rows to compare against a retired list, so the recording surface for it
/// is exactly this table.
const UNREGISTERED: &[(&str, Unread)] = &[
    // A name that had ten `Gap` entries here until two panels were written to
    // read the pin census: the four pin families with their counts and the
    // plugin population with its count. Each entry said what was owed was a
    // reader of the population rather than a rule -- no threshold is derivable
    // on them, since a pin published for a reader in another process lands in
    // the unsatisfied family beside one with no reader anywhere -- and the
    // panels now carry both halves: the counts summed into a stat and the
    // members drawn with the pin, reader and publisher names in the legend.
    // The entries are gone and `GAPS_AT_SCRAPE_CENSUS` came down by ten. What
    // the panels do not settle is a bound, and one was never owed here: the
    // fourth count alone is three different facts (every edge declared, no init
    // reads at all, or the census never ran) and the last of those is read from
    // the absence of the family rather than from the number.
    // A series a build publishes with nothing anywhere reading it, found by a
    // scan rather than by a reader: the count of observables registered for
    // scraping. Its producer spelled the name inline in the exposition body,
    // which is a shape the declaration scan cannot read, so the series was live
    // on the wire and named by no gate until the literal scan was widened to
    // see it.
    //
    // A name that had a `Gap` here until a panel was written to carry it. The
    // entry is gone and `GAPS_AT_SCRAPE_CENSUS` came down by one. What the
    // panel settles is having a reader, which is the whole of what this table
    // asks; it does not settle a bound, and a bound was never the right shape
    // here -- the number is a population, and what a person needs from it is
    // its own history (a step down means a service's metrics left the scrape
    // without saying so), not a threshold that would have to be invented per
    // process kind and would go stale the moment a plugin was added.
    // A name that had a `Gap` here until a panel was written to carry it:
    // `cogneva_stream_read_failures_total`, the count of reads a consumer's loop
    // had refused, split by the cause the bus itself named. The entry is gone
    // and `GAPS_AT_SCRAPE_CENSUS` came down by one because the face it was owed
    // now exists -- the stream-consumer panel draws it against the silence and
    // the loop population it is read with. What that does not settle is a bound
    // on the number, and that was never this table's to give: the value is a
    // pulse rather than a state (on the live series every consumer of a pod
    // steps 0 to 4 inside the first seconds of a new pod and then holds there
    // for the rest of that pod's life, so greater than zero is true until the
    // carrier is replaced and a rate reads that replacement as the noise
    // subsiding), and a rule that reads it has to take its bound from the split
    // rates rather than guess one. That debt sits on the alert side.

    // The task graph's five readings. The count is the one a person would
    // expect to be drawn and is not; the other four are what the count cannot
    // say -- how long the oldest piece has been waiting, how many pieces have
    // nobody behind them, whether the reader itself is still reading, and how
    // often it failed.
    //
    // A name that had a `Gap` here until a rule was written to read it:
    // `cogneva_task_oldest_untouched_seconds` and
    // `cogneva_task_graph_measure_last_seconds`. Both entries are gone and
    // `GAPS_AT_SCRAPE_CENSUS` came down by two, the same way the stream-read and
    // unowned-row families left this table. What the rule settles is having a
    // reader, and it settles the age's bound with it: the age is compared
    // against the graph's own read cadence rather than a number this table
    // invents, so the pair reads a reader that stopped apart from a graph that
    // is exactly as it last appeared. The rule does not draw the count by
    // status, which is why that entry stays.
    // A name that had a `Gap` here until a panel was written to draw it:
    // `cogneva_tasks_current`, the count by status. The entry is gone and
    // `GAPS_AT_SCRAPE_CENSUS` came down by one. What the panel settles is
    // having a reader; it does not settle a bound, and none was ever owed
    // here in the shape a rule would take -- a count with no reference is a
    // number, and what makes it a fault is the shape against its neighbours
    // (pending growing while unowned stays flat is work nobody claims; failed
    // climbing is the retry path filling). Those are comparisons a panel draws
    // and a threshold would flatten, so the debt that remains, if any, is the
    // one the alert side carries for the unowned count above.
    // A name that had a `Gap` here until a rule was written to read it:
    // `cogneva_task_graph_measure_failures_total`, the counter beside the
    // last-success stamp above. The entry is gone and `GAPS_AT_SCRAPE_CENSUS`
    // came down by one. What the rule settles is having a reader, and it settles
    // the half the staleness rule beside it cannot: a stamp that stopped moving
    // is either the store refusing reads or the loop being down, and this
    // counter answers which, because it only moves while something is still
    // trying. What it does not settle is a bound that would tell one refusal
    // apart from a store walking away -- the producer publishes this series only
    // when a read has failed, so on this tree it has never had a sample and any
    // number tighter than "more than none in fifteen minutes" would be
    // invented. That debt sits on the alert side, with the count above.
    // A name that had a `Gap` here until a panel was written to carry it:
    // `cogneva_task_unowned_rows`, the count of rows in a state that can still
    // move but with nobody assigned to them. The entry is gone and
    // `GAPS_AT_SCRAPE_CENSUS` came down by one, the same way the stream-read
    // family left this table. What the panel settles is having a reader; it
    // does not settle the count's bound -- a rule that watches it has to say
    // which status it is a budget for, and only the states where a claim is
    // possible belong on that line. That debt sits on the alert side, beside
    // the count and the failure counter above, neither of which is read yet.
    // `cogneva_tasks_readings` stood here as "restated from the status vector,
    // carries no fact of its own" until a rule began reading its
    // `readout="held_unstated_rows"` cell; an entry for a name a face now
    // carries is the false registration refused below, so it left. The per-kind
    // split of that same count arrives beside the total and no rule reads it: a
    // cell names which kind of work is stuck, which is what an operator goes
    // looking for after the rule fires, and no threshold follows from a single
    // kind. The fact is read from the total, so this one is an elsewhere.
    (
        "cogneva_task_held_unstated_rows",
        Unread::Elsewhere {
            readers: &["cogneva_tasks_readings"],
            reason: "the rule reads the same held-row count as one total per scrape; the per-kind cells name which kind is stuck for whoever answers the page, and a single kind being stuck is not a threshold",
        },
    ),
    // A name whose fact a face already carries, looked up rather than asserted
    // in prose.
    (
        "cogneva_aof_repair_examined_increments",
        Unread::Elsewhere {
            readers: &[
                "cogneva_aof_repair_dropped_bytes",
                "cogneva_aof_repair_untouched_torn_tail_bytes",
                "cogneva_aof_repair_suspected_interior_holes",
                "cogneva_aof_repair_unhandled_layout",
            ],
            reason: "the rules read the finding classes; this is the denominator they are read against, which is why the module publishes one gauge per finding class and never one per verdict",
        },
    ),
    (
        "cogneva_owner_leases",
        Unread::NotAReading("the Postgres table the owner-lease rows live in, not a series: the same constant is also listed in NOT_A_SERIES so the literal scan does not read it as a producer"),
    ),
    // The project-control coverage trio lost its reader on 2026-10-30, when the
    // alert that judged it came off. What that alert was wrong about is the
    // shape, not the reading: it compared covered rows against coverable ones
    // and fired on the difference, and on a cold start the difference is every
    // row that has not been planned yet -- a population, not a breach, so the
    // rule fired forever and nobody could answer it. The three series are still
    // published and now nothing draws them. That is a debt, and the reader it
    // is owed is on the producing side: the estimator skips work it cannot
    // judge, and once each skip is counted by kind, the pair below is read
    // beside that count instead of standing alone as a level. Filed as gaps
    // rather than as `NotAReading` because each one does carry a fact -- a
    // share of the graph and the moment it was measured -- and as gaps rather
    // than `Elsewhere` because no face reads that fact anywhere today.
    // The flight's age lost its reader on 2026-11-11, when the wall it was
    // compared against went out with the rest of the clock-based stops. The
    // pair was `cogneva_evolution_change_flight_seconds` against
    // `cogneva_evolution_change_flight_budget_seconds`, and both the rule and
    // the budget series are gone: each step of the flight is stopped by whether
    // it is moving, so a flight that waits out a long build slot and then runs
    // a long test is healthy, and a line on the total went red on exactly those
    // flights. The age is still published, to be read beside the step errors;
    // what it is owed is not a reader but a bound, and no bound exists once each
    // step carries its own measured window. Filed as a gap rather than as
    // `NotAReading` because the age does carry a fact, and rather than as
    // `Elsewhere` because no face states it.
    (
        "cogneva_evolution_change_flight_seconds",
        Unread::Gap("how long the change now in the flight has been in it, with no rule on it since the flight's wall was removed: each step of the flight is now stopped when it stops moving, so the total has no duration above which a still-stepping flight is stuck, and the reading is left to be read beside the step errors"),
    ),
    (
        "cogneva_project_control_coverable_rows",
        Unread::Gap("how many rows the earned-value arithmetic could cover, published with no reader since the baseline alert came off; the reader owed here is the estimator's own skip counter, not an alert on a cold-start population"),
    ),
    (
        "cogneva_project_control_covered_rows",
        Unread::Gap("the numerator over the series above, unread for the same reason: a share read alone cannot say whether the missing rows were never planned or were planned and dropped"),
    ),
    (
        "cogneva_project_control_coverage_measured_unix",
        Unread::Gap("when the pair above was last measured, and it has no reader either -- so nothing today separates a measured zero from a frozen one; the same estimator-side reader is what will read it"),
    ),
    // Two counters published beside the build-target scan. Each walk states the
    // cadence it keeps and the cap it derived, because a number that stopped
    // changing and a loop that stopped are the same number on the gauge beside
    // them. Nothing reads either count yet, and the reader owed is one rule for
    // both: an increase over a multiple of the interval the same family
    // publishes, so a walk that has not run in that window is told apart from
    // one whose cap and interval simply did not move. No bound beyond that
    // comparison is owed -- the counts are pulses, not levels.
    (
        "cogneva_build_target_scan_interval_evaluations_total",
        Unread::Gap("one per walk of the build-cache scan, published so a cadence that stopped changing is distinguishable from a loop that stopped; no rule reads it yet, and the reader owed is an increase over a multiple of the interval beside it"),
    ),
    (
        "cogneva_build_target_cap_evaluations_total",
        Unread::Gap("one per walk that derived its cap from its own measurement, beside the interval counter for the same reason; unread today, so a derivation that quietly stopped repeats the same cap into a reading nobody sees change"),
    ),
    // Published on 2026-10-28 by the change that started timing each startup
    // phase instead of only weighing it. Its sibling `cogneva_boot_rss_bytes`
    // has a face -- the rule that fires when a phase grows past its own 3-day
    // baseline -- and this entry used to say a threshold was derivable here and
    // the face owed was a rule of the same shape. It is not, and the rule that
    // was written against that shape came back off before it landed.
    //
    // Measured on 2026-10-29 over the whole retention, per process kind: the
    // app process reached `serving` in 24.1 s at its fastest and 236.2 s at its
    // slowest inside three days; the evolution process, which loads no dense
    // model and has four phases instead of seven, swings 2.1 s to 49.1 s over
    // the same window. The sibling's quantity does not swing like that at all:
    // resident set at a named moment is what the process allocated, and two
    // generations of one build hold it to within a few MiB.
    //
    // A bound wide enough to absorb a tenfold spread cannot name a phase that
    // doubled, and one tight enough to name it fires on every roll -- on the
    // day this was measured the window's fastest serving was 2.1 s while the
    // one then running read 74.8 s, so any five-second bound would have been
    // continuously true and pointed at nothing.
    //
    // Where the spread lives is not the whole startup, and reading it phase by
    // phase across eighteen rolls is what says so: `process-start` is 0.000 s
    // and `config-loaded` stays inside 0.006-0.803 s, while `embedding-dense`
    // runs 4.6-116.9 s, `embedding-sparse` 7.6-121.4 s and `reranker`
    // 21.7-188.1 s. The tenfold spread is inside the three phases that build
    // an ONNX session.
    //
    // Three explanations were checked and all three are wrong, which is worth
    // keeping. Host load: the same twenty hours hold a boot that reached
    // `serving` in 24.1 s at load 11.4 and one that took 74.8 s at load 10.3,
    // and the busiest host in the window (load 177.5) booted in 81.1 s. Disk:
    // the weights come from a read-only hostPath at /srv/cogneva/models, the
    // largest blob reads in under a second, so a 117-second phase is not
    // waiting on the disk, and the 0.33 correlation with
    // `rate(node_disk_io_time_seconds_total[5m])` is the disk busy with
    // something else. CPU: over each boot's own window the container averages
    // 0.1 to 0.43 cores and CFS throttling stays at 0.000-0.002, nowhere near
    // a quarter of its limit. Cores correlate *negatively* with duration
    // (-0.365), and that is the signature of starvation rather than its
    // absence: the same work given fewer cores runs longer at a lower
    // average. What separates the two is the CPU seconds each phase spent, and
    // since 2026-10-29 every `phase reached` log line carries `cpu_seconds`
    // beside `elapsed_seconds` for exactly that subtraction. A wall clock that
    // grew while the CPU seconds barely moved is waiting; an ONNX phase whose
    // CPU seconds grew with it is computing -- possibly on more threads, which
    // is why that second reading alone does not say whether it computed slowly.
    // The reading lives in the log line, not in a series, so it does not pay
    // this entry's debt: nothing reads it, a person does.
    //
    // The fourth explanation was this entry's own and it was wrong too.
    // Twenty hours hold eighteen rolls and eighteen distinct images -- one
    // boot each -- so the spread looks like eighteen builds measured once
    // apiece. But the phases a build can change are the stable ones:
    // `config-loaded` moves by less than a second across all eighteen. If the
    // revision drove the spread, every phase would move with it. The revision
    // cannot be separated from the noise from this data in any case, because
    // no revision ran twice.
    //
    // So the debt was not a label to add, and it was not the sibling's shape
    // either. The paragraph that used to close this entry said what was owed
    // was startup settling enough to read one phase against the same phase of
    // another boot, and called that "not a metric's job". Half of it holds and
    // half of it was the debt talking: a *bound* is still wrong here, for
    // exactly the reasons above, but "read this boot against another" is a
    // reader, and a panel was then the reader for it. Startup cannot be seen to
    // settle until something draws it settling, so waiting for that evidence
    // before writing the panel would have waited forever. The panel drew the
    // series per phase with one segment per boot, which is the comparison the
    // entry asked for; the bound stays unwritten, which is what the
    // measurement said. Nothing was exempted -- the entry went when a reader
    // existed, and that reader was the dashboard's own check.
    // Two names that had a `Gap` here until panels were written to carry them,
    // and the reason they came off this table is the reason the debts were real:
    //   `cogneva_volume_capacity_bytes` -- the growth loop's `declared` and
    //   `peak` per claim. The loop decides a raise from the pair and publishes
    //   only its outcome, so a reader following the clamped rule's summary had
    //   to look the two numbers up by hand. The dashboard now draws them per
    //   claim, beside each other.
    //   `cogneva_build_gate_dimension_ceiling` -- what each of the four
    //   dimensions would allow on its own. The decision series names the winner
    //   and says nothing about the spread, and an overridden ceiling is the case
    //   where it says only that; the panel draws the four against the ceiling in
    //   force.
    // The chat intent entry's three counters, published on 2026-11-24 with the
    // path that writes them. The pair that matters is `failures` against
    // `unwired`: a turn whose sentence did not land is still answered in the
    // conversation, so nothing downstream can tell it from a turn that was
    // never a request at all -- which is the exact shape of the bug this entry
    // exists to close, one level down. The reader owed is a rule on both, an
    // increase over the alert window, so a store refusing writes or a process
    // assembled without a sink reaches a person instead of sitting in
    // `/metrics` unread; `received` is the denominator those two shares are read
    // against. No panel is owed for them today -- at zero traffic a drawn line is
    // the only thing that moves, and that is not what these say.
    (
        "cogneva_intent_received_total",
        Unread::Gap("one per chat turn that was asked to land as an intent, the denominator the two counters below are read against; nothing draws it yet, and on its own it answers only whether the entry is in use"),
    ),
    (
        "cogneva_intent_receive_failures_total",
        Unread::Gap("turns whose intent write was refused by the store; unread today, which is the bad case here -- the conversation is answered either way, so a store refusing every write is invisible until something reads this beside its denominator, and the reader owed is a rule on the increase over the alert window"),
    ),
    (
        "cogneva_intent_unwired_total",
        Unread::Gap("turns that met a process with no intent sink installed, which is an assembly mistake rather than a store fault and is why it is a counter of its own; unread today, and the reader owed is the same rule on the increase, so an assembled-without-a-sink deploy is told apart from one that simply had no traffic"),
    ),
    (
        "cogneva_intent_unattributed_total",
        Unread::Gap("arrivals whose source is outside the registered intent-source table; the reader owed is a rule on the increase, so an unregistered entry channel is told apart from ordinary traffic"),
    ),
    (
        "cogneva_doc_writeback_rejected_total",
        Unread::Gap("design-document writeback proposals refused by identity, permission, blank content, path or sealed-bundle checks; the per-reason cells are a reading someone watches for a spike, and no rule draws it yet"),
    ),
    (
        "cogneva_design_doc_pending_writebacks",
        Unread::Gap("pending design-document writeback proposals on the scrape; the reader owed is an alert on a non-zero pending population beside the heartbeat age, so proposals stopped behind the host writeback runner reach someone"),
    ),
    (
        "cogneva_design_doc_oldest_writeback_wait_seconds",
        Unread::Gap("how long the oldest pending writeback proposal has waited; no rule reads it yet, and the reader owed is the same alert above so a projection stalled past its normal cadence is visible"),
    ),
    (
        "cogneva_design_doc_writeback_heartbeat_age_seconds",
        Unread::Gap("age of the host writeback runner heartbeat; emitted only when measured, and no rule reads it yet, so the reader owed is an alert on the age when pending proposals exist"),
    ),
    (
        "cogneva_design_doc_writeback_failures_total",
        Unread::Gap("failed host writeback passes recorded by the runner; no rule reads the increase yet, and the reader owed is an alert on the increase beside pending proposals"),
    ),
    (
        "cogneva_design_doc_writeback_last_failure_age_seconds",
        Unread::Gap("age of the last recorded writeback failure; unread today, and the reader owed is the same alert so a repeating environment failure is visible"),
    ),
    (
        "cogneva_easytier_key_age_seconds",
        Unread::Gap("the age itself, published beside the overdue flag the key-age rule pages on; no rule reads the raw age, because a threshold on it would be a second copy of the ceiling the flag already carries"),
    ),
    (
        "cogneva_easytier_key_rotation_timestamp_seconds",
        Unread::Gap("when the last rotation happened, the anchor the age is computed from; the page is the overdue flag, and the timestamp is for a person reading the record"),
    ),
];

/// How many `Gap` entries this census left.
///
/// The first run is where this number comes from, and it is meant to be read as
/// it is: names the tree publishes into a scrape with no face carrying them.
/// The ratchet is the same one the reader-face census keeps -- a new series
/// nothing reads must be classified deliberately, and calling it a gap raises
/// this number on purpose. It comes down when a face is written, and that is a
/// change to this constant plus the removal of the entry: one name that was
/// here, the consumer read-failure counter, left when the stream-consumer panel
/// was written to carry it.
///
/// Nine, and the ninth is not a first-run reading: `cogneva_observables_registered`
/// was published by a shape neither the declaration scan nor the face census
/// could read, so it never became a row here. Widening the literal scan is what
/// made it visible, and the honest close was to file the debt that series had
/// been carrying -- the alternative, exempting it, would have taken a series
/// that answers on the live scrape out of the census' reach and left the count
/// saying eight while nine were owed.
///
/// Thirteen, and the four that took it there are the task graph's readings:
/// the count by status, the oldest untouched age, the last successful read,
/// and the read failures. The three arrived with the snapshot that survives a
/// failed read, whose point is precisely the distinction none of them is drawn
/// for; the count arrived earlier and was never drawn either. So they are
/// gaps, not exemptions -- on this census' own reading, a series a person
/// would expect to see is one nobody sees. One of the four has a derivable
/// threshold in principle (the age grows while the count holds steady); none
/// has a face. See the entries for what each is owed.
///
/// Fourteen, and the last one is the face drift loop's per-face verdict: the
/// loop publishes each face's state so that a face which drifted can be seen
/// without a person going to look, and nothing draws it -- no rule fires on a
/// drifted face and no panel lists the faces it is drifting from. The count
/// went up rather than the series being excused because the reader is exactly
/// what the loop was built to feed.
///
/// Thirteen, when that debt was paid: `governance_face_not_on_target` fires on
/// every state the enum does not call quiet, and `governance_face_reading_stopped`
/// on the family going quiet, so a drift now reaches a person without one going
/// to the exposition. The panel half of that entry is still owed, but a rule is
/// a face -- the census asks whether anything reads a name, not whether every
/// reader that was imagined got written. The entry left in the same pass as the
/// rules and the number came down with it, which is the half of the ratchet
/// that has to work or the count only ever grows.
///
/// Fourteen, and the one that took it back up was the task graph's unowned-row
/// count: the age beside it is the same family, and the age alone cannot say
/// how many rows have nobody behind them.
///
/// Back to thirteen when that one was paid: a panel draws the count per status,
/// so the name now has a reader. The debt it was raised for is not the same as
/// the one left behind -- the four other task-graph readings still have no
/// reader, and the count's own bound still has no rule -- but the census asks
/// whether anything reads a name, and now something does.
///
/// Thirteen. It stood at fifteen for two names that were published with no face
/// and, in one case, no name in any table: `cogneva_build_gate_dimension_ceiling`
/// was declared `const` rather than `pub const`, so the declaration scan never
/// saw it and only the literal scan's red brought it into view. Qualifying it
/// made it visible to the scan that asks what reads it; the two panels that came
/// after are what took both entries off this table -- one drawing the growth
/// loop's `declared` against its `peak` per claim, one drawing the four
/// dimension ceilings against the ceiling in force.
///
/// Fourteen, and the one that took it up is `cogneva_boot_phase_elapsed_seconds`:
/// timing each startup phase landed the evening this count was last held, the
/// sibling series on the same label already had a rule, and the new one was
/// rendered with nothing reading it. It was raised rather than exempted because
/// the shape of the debt was known and looked writable -- see the entry for
/// what the numbers said when someone went to write it, which is that the
/// sibling's shape does not transfer to a wall-clock quantity and the entry's
/// own claim that a threshold was derivable was wrong.
///
/// Down to four when the pin census got its panels: the four pin families and
/// the plugin population, each published as a count plus one series per member,
/// sat here as ten `Gap` entries whose reason was the same sentence in ten
/// spellings -- the face owed is a reader of the population, not a rule, and
/// there was none. Two panels pay all ten at once, because the reader those
/// entries asked for is one reader of the whole census: the counts summed into
/// a stat, the members drawn with their names in the legend. Ten came off in one
/// pass, which is the largest single step this ratchet has taken; it is also the
/// one most worth checking afterwards, since a handful of names can leave a
/// table in a single edit and nothing but the panels drawing them keeps them
/// read.
///
/// Down to three when the task graph's failure counter got a rule:
/// `cogneva_task_graph_measure_failures_total` was the one entry in that family
/// whose missing reader cost a fact rather than a convenience, because the
/// staleness rule next to it can see a stamp stop moving but cannot say whether
/// the store refused or the loop died. The rule reads an increase over the
/// staleness window, which matches the cadence of the rule it answers rather
/// than picking a number. What came off the table is the debt of having no
/// reader; the bound it still lacks is the alert side's, the same way it is for
/// the count and the unowned rows above.
///
/// Down to two when the task count got a panel: `cogneva_tasks_current` was the
/// last of the task graph's five readings with no face, and the panel draws the
/// whole status vector from one publisher's snapshot rather than summing
/// publishers that each restate the same shared store.
///
/// Down to one when the registration count got a panel: `cogneva_observables_
/// registered` was the last reading on this table whose face was obviously
/// writable and simply not written, and the panel is the reader its producer's
/// own comment describes -- the count that shows a family going missing before
/// a person notices.
///
/// Down to zero when the startup phase timing got one. That entry was the only
/// one on this table whose reason was "a reader would not help yet", and
/// writing the panel is what showed the reason was wrong: the comparison it
/// said startup had to settle into *is* what the panel draws, and nothing can
/// be seen to settle before something draws it. What stays true is the other
/// half -- no bound, because the spread is tenfold and one sample per boot
/// gives a threshold nothing to be read against. So this count reaching zero
/// does not mean the startup face is finished; it means every series this
/// build publishes now has at least one named reader, and the remaining work
/// on startup is a reading of CPU seconds that no series carries yet.
///
/// Back to three on 2026-10-30, and the direction is worth recording because
/// zero was being read as a finished face: the alert over the project-control
/// coverage pair came off, and three published readings went with it. Zero had
/// meant "no series this build publishes is unread"; it now means nothing of
/// the sort, and a count that only ever fell would have hidden the regression
/// behind its own commentary. The debt is real -- nothing draws those three --
/// and the reader they are owed is on the producing side rather than in a
/// rule.
/// Back to six on 2026-11-14: the build-target scan's two evaluation counters
/// arrived with the loop that publishes them. They are the pair that makes a
/// stalled derivation visible -- the cap and the interval hold the same value
/// whether the walk is still running or not, and these two move only when it
/// is -- so the debt is a reader rather than a threshold, and it is filed here
/// instead of exempted because the count is exactly the reading a person would
/// expect to find drawn.
///
/// Back to nine on 2026-11-24: the chat intent entry publishes three counters
/// and nothing reads them. The debt is filed rather than waived for the reason
/// the entry itself exists -- a chat turn that did not land as an intent looks
/// exactly like a turn that was never a request, and the counter that says so
/// is worthless while nobody reads it. The reader owed for the two that matter
/// is a rule on the increase over the alert window; the third is their
/// denominator.
const GAPS_AT_SCRAPE_CENSUS: usize = 18;

/// How many scrape-only series are carried by a produced table and by nothing
/// that reads them.
///
/// The dated entries below are the record of that count while it was a pinned
/// number; `385639c06` retired the number, so read them as the history of why
/// each name left it, not as a standing claim about today's tree.
///
/// A registration is not a reader. The produced table names the file that
/// publishes a series, and a rule is licensed against it -- but a name can sit
/// in a table forever with nothing reading it. That is a decision someone made
/// (keep a name and its producer pinned together until something reads it), and
/// the test below is what keeps it visible as a decision rather than letting it
/// read as a covered series. Its terminal state is the empty list, not a
/// number: `385639c06` replaced the pinned count with "say which decision this
/// unread series belongs to", so a name that nothing reads has to be filed
/// under a decision in its own file rather than summed into a total.
///
/// The faces are not interchangeable and that is what the per-series verdict
/// says: the closed set is a face for the store, a rule or a reading is a face
/// for a reader, and a table is a face for the producer. Collapsing them into
/// one "is it on anything" would have made these indistinguishable from a
/// series a rule watches.
///
/// Eight, and the eighth is the reason the reader set is built from query
/// expressions: `cogneva_build_target_rewrite_window_seconds` occurred in the
/// dashboard manifest exactly once, in the prose of another panel's
/// description -- "the window travels beside the count as ..." -- so a reading
/// that asked "does this name occur in the file" counted it as drawn, and a
/// reading that parses the queries did not. That is the difference between the
/// two, measured on the first run of this test.
///
/// Seventeen once, and the nine that took it there were the discovery loop's
/// per-exit counts. They arrived together because the family arrives together,
/// and they arrived registered rather than filed as gaps: a series newly on the
/// wire is owed a reader of the population, and naming its producer is what
/// keeps the nine from drifting apart while that reader is written. The reader
/// arrived -- the dashboard's "Discovery Probe Exits" panel drew the nine
/// against each other, which is the reading the re-measure recipe next to the
/// probe deadline asks for -- so they leave this count together, the way they
/// joined it. Their rows stayed in the produced table, because a panel reading
/// a series was then what that table licensed. Eight again, and the eighth is
/// still the prose-versus-query distinction above.
///
/// Nine on 2026-10-19: `cogneva_build_gate_reservation_lapsed_total`, the
/// claims on the next build that expired unused. It was published because the
/// only trace of the mainline's 14:55 claim was a log line, and it was
/// registered rather than drawn because no threshold follows from a single
/// lapse -- the face owed was a reader of the population (how many lost turns
/// does a window hold, and for which work).
///
/// That reader arrived: the dashboard's "Build Gate: Reservations That
/// Expired Unused" panel drew the lapses over six hours, per asker and in
/// total, which is the population reading. The row stayed in the produced table,
/// because a panel reading a series was then what that table licensed. Eight
/// again, and the eighth is still the prose-versus-query distinction above.
///
/// Seven on 2026-10-20: `cogneva_signal_watcher_running` acquired its first
/// reader. The outlet rule reads it to tell "nobody is listening to alerts"
/// from "someone in the cluster is", which is the question the family's
/// producer doc says it was published for. The rest of the family is still
/// counted here; only the running flag left. The row also stays in the produced
/// table.
///
/// Seven, unchanged, and the reason is worth keeping: on 2026-11-11
/// `cogneva_evolution_change_flight_seconds` lost its reader when the flight's
/// wall was removed with the clock-based stops, and it did not land here. Its
/// rule compared the age against `cogneva_evolution_change_flight_budget_seconds`,
/// and both went because each step of the flight is now stopped by motion, not
/// by a duration. The count above is of names still registered on the produced
/// table; this series came off the alert-rule table with its rule, so
/// it is owed a face rather than a reader, and `UNREGISTERED` carries that debt
/// with its own count.
#[test]
fn every_series_a_build_can_render_is_on_a_face_or_has_a_verdict() {
    let faces = faces();
    let on_a_face: BTreeSet<String> = faces
        .iter()
        .flat_map(|(_, names)| names.iter().cloned())
        .collect();
    let published = published_names();

    for (what, names) in &faces {
        assert!(
            !names.is_empty(),
            "{what} 一个名字都没读到——这张面的读法坏了（表被改名 / 文件搬走），它现在会「接受一切」或「都不接受」，两种都是假读数"
        );
    }
    assert!(
        !published.is_empty(),
        "分母是空的：两种产出形状一条都没解析出来，说明扫描坏了，这样每一步都会绿"
    );

    let excluded: BTreeSet<&str> = NOT_A_SERIES.iter().map(|(n, _)| *n).collect();
    let listed: BTreeSet<&str> = UNREGISTERED.iter().map(|(n, _)| *n).collect();

    // The gate. A name a build renders that no face carries and no verdict
    // covers is the reading this file exists to refuse: it is on the wire, and
    // everything else about it is absent.
    let unclassified: Vec<&str> = published
        .iter()
        .map(String::as_str)
        .filter(|n| !on_a_face.contains(*n) && !excluded.contains(n) && !listed.contains(n))
        .collect();
    // 手写面板退出之后，「在不在某张面上」这个问法对渲染侧不成立：目录板按构造
    // 把暴露面上有的名字全画出来，所以每一条都在「一张面」上，判据恒真。剩下真正
    // 要数的还是那件事——有没有一个**决定**消费它。这里把它换成只能降的计数。
    // 「有没有人决定」按**产出它的那个文件**判，不由人列表：
    // 一个文件里只要有一条序列被读数或规则读着，这个文件就在为某个决定供数，
    // 它发布的其余序列是那条决定的证据与中间量（`X` 被读，`X_evaluations_total`
    // 就是它的拍子）。一个文件里一条都没被读，才是这个族没有任何决定。
    //
    // 这样新增一条序列不需要来这里登记：它跟着它所在的文件归类；而一个新文件
    // 如果只有发布、没有任何读者，它会自己出现在下面那份名单里。
    let beside_a_decision = decisions_beside_producers(&on_a_face);
    let decision_missing: Vec<&str> = unclassified
        .iter()
        .copied()
        .filter(|name| !beside_a_decision.contains(*name))
        .collect();
    // 空的才是终态：一条都不许出现在「整个文件没有任何读者」这一栏里。
    // 没有可钉的数——新增一个这样的文件会让这条直接红，而修法是给那个族一条读数。
    assert!(
        decision_missing.is_empty(),
        "这些序列所在的文件里一条被读的都没有：它们的族没有任何决定，补一条读数（不要在这里加名字）：\n{}",
        decision_missing.join("\n")
    );

    let unknown: Vec<&str> = UNREGISTERED
        .iter()
        .map(|(n, _)| *n)
        .filter(|n| !published.contains(*n) && !excluded.contains(n))
        .collect();
    assert!(
        unknown.is_empty(),
        "UNREGISTERED 里这些名字已经不在产出面上了（改名、删除或改成别的形状后没收敛）: {unknown:?}"
    );

    let registered_but_listed: Vec<&str> = UNREGISTERED
        .iter()
        .map(|(n, _)| *n)
        .filter(|n| on_a_face.contains(*n))
        .collect();
    assert!(
        registered_but_listed.is_empty(),
        "UNREGISTERED 里这些名字其实已经在某张面上了，登记是假的——面已落地，条目该删: {registered_but_listed:?}"
    );

    // The reason is the entry's whole value: a verdict without one is the "not
    // needed" this table exists to refuse, and a debt without one cannot be
    // acted on.
    let unreasoned: Vec<&str> = UNREGISTERED
        .iter()
        .filter(|(_, v)| {
            let reason = match v {
                Unread::Elsewhere { reason, .. }
                | Unread::NotAReading(reason)
                | Unread::Gap(reason) => *reason,
            };
            reason.split_whitespace().count() < 5
        })
        .map(|(name, _)| *name)
        .collect();
    assert!(
        unreasoned.is_empty(),
        "UNREGISTERED 里这些条目没写清理由（豁免要说出那份事实被哪张面带走了，欠账要说出缺的是哪张面）: {unreasoned:?}"
    );

    // The exemption's reader is looked up, not read: a series name is either on
    // a face or it is not, so the claim cannot be made without being true.
    let unresolved: Vec<String> = UNREGISTERED
        .iter()
        .flat_map(|(name, verdict)| match verdict {
            Unread::Elsewhere { readers, .. } => unresolved_readers(&on_a_face, name, readers),
            Unread::NotAReading(_) | Unread::Gap(_) => Vec::new(),
        })
        .collect();
    assert!(
        unresolved.is_empty(),
        "UNREGISTERED 里这些豁免指向的序列不在任何一张面上，登记本身成了空头许可:\n{}",
        unresolved.join("\n")
    );

    let gaps = UNREGISTERED
        .iter()
        .filter(|(_, v)| matches!(v, Unread::Gap(_)))
        .count();
    assert_eq!(
        gaps, GAPS_AT_SCRAPE_CENSUS,
        "没有面的序列的欠账数与 GAPS_AT_SCRAPE_CENSUS 不再相等（表内 {gaps} 笔，常数 {GAPS_AT_SCRAPE_CENSUS}）。多一笔：新序列要当轮补面，或把成因写进 UNREGISTERED 并同步改这个数（改它就是承认多欠一笔）。少一笔：那是补上了面，同样要改回来——这个数就是「还有几笔没面」的账"
    );
}

/// A registration is not a reader, and the difference is counted.
///
/// The census above accepts a produced table as a face, and that is right: the
/// table is where a series' producer is pinned, and a rule is licensed
/// against it. But it does not read the series, so a name can be recorded there
/// and read by nothing -- deliberately, as the signal watcher's own comment
/// says, whose whole family exists so that "the watcher has gone quiet" has a
/// reading at all. Deliberate or not, it is the shape that reads as covered
/// while nothing covers it, so it gets its own verdict rather than disappearing
/// into the union of the faces. Since `385639c06` that verdict is a decision
/// filed beside the file that publishes the series, and the test fails when a
/// file of unread series carries none.
///
/// The name says `panel` because a panel was the reader when the test was
/// written; the read set it compares against has been the alert rules and the
/// readings the decision surface queries since `8571eee7a` stopped counting a
/// drawing as a reading. The name is kept
/// because the tree cites it -- four memories and their index -- and a rename
/// would leave those citations pointing at nothing.
#[test]
fn a_registration_no_rule_and_no_panel_reads_is_a_counted_row() {
    let registry: BTreeSet<String> = cog_core::metric_names::ALL
        .iter()
        .map(|n| n.as_str().to_string())
        .collect();
    let read: BTreeSet<String> = rule_expressions()
        .iter()
        .flat_map(|expr| metric_names_in(expr))
        .collect();
    let read = {
        let mut read = read;
        read.extend(
            cog_gateway::readings::READINGS
                .iter()
                .flat_map(|spec| metric_names_in(spec.query)),
        );
        read
    };
    let registered = table_names(ALERT_RULE_CONTRACT, ALERT_TABLE_OPENS);
    let excluded: BTreeSet<&str> = NOT_A_SERIES.iter().map(|(n, _)| *n).collect();

    assert!(
        !read.is_empty(),
        "规则与面板一条都没读到，这一行数的是「有登记没读者」，读数会全靠坏掉的那一面"
    );
    assert!(!registered.is_empty(), "两张产出表一条都没读到，同上");

    // A name in the closed set is store-backed and the reader-face census
    // already judges it there; this is about the ones only a build can render.
    let published = published_names();
    let registered_unread: Vec<&str> = published
        .iter()
        .map(String::as_str)
        .filter(|n| {
            registered.contains(*n)
                && !read.contains(*n)
                && !registry.contains(*n)
                && !excluded.contains(n)
        })
        .collect();

    assert!(
        registered_unread.is_empty(),
        "这些登记的序列没有任何读者，也不在闭集里（没有可钉的数：空才是终态）：{registered_unread:?}"
    );
}

/// The series the store can hold that nothing in the tree reads.
///
/// The census above stops at the edge of the closed set on purpose: a name in
/// `metric_names::ALL` is one the store may hold, and its reader is judged by
/// the alert-rule contract, which asks every closed-set name whether a rule
/// reads it. That leaves a shape neither contract counts. A name enters the
/// closed set when a producer calls `record_gauge` with it; the alert-rule face
/// reads PromQL, so a series read back **inside** a process -- the
/// pass that writes a number and the next pass that reads it to decide what to
/// do -- is read by neither contract. Today that is the ordinary shape of a
/// store-backed reading: the change ledger writes its census and its dispatch
/// readouts, and the dispatch pass queries them on the next tick. Before that
/// gate existed, `cogneva_change_block_census` had a producer, two test-only
/// query calls, and nothing else -- and every gate was green, because the rule
/// census had filed it as a declared debt and the scrape census had excluded it
/// as a closed-set name.
///
/// So this counts the third face: closed-set names that no alert rule
/// expression, no reading on the decision surface and no shipped `query_*` call
/// names. It was a pinned count while it was one, and several of the names under
/// it were deliberate -- a series written so that a question has an answer at
/// all, months before the reader that asks it -- so the number, not a zero, was
/// what kept "nobody reads this yet" a decision on the record instead of a
/// shape the gates cannot see.
///
/// The read leg is `production_sources`, not `all_crate_files`: the latter walks
/// `tests/` too, and the first count taken with it was wrong in the direction
/// that hides a debt -- `change_ledger.rs`'s own `#[cfg(test)]` module queries
/// the census twice, and a call from a fixture reads the fixture. Files under
/// `src/` keep their in-file test modules, so `production_text` cuts those out.
///
/// Forty at the first count, then forty-one when the advance's starvation moved
/// from a count to an instant: the deferral counter was published so a rule
/// could bound it, and that rule now reads seconds instead -- a round is ten
/// minutes long, so the count is nearly independent of the duration it stood
/// for. The counter is still written, because the control law compares that same
/// number inside the process (the third consecutive refusal is what makes the
/// advance claim a slot), and the alert-rule census files it as `Elsewhere`
/// against the series that replaced it. It went to sixty-eight when a drawing
/// stopped counting as a reader.
///
/// `385639c06` retired the number: the same population is now judged by the file
/// that publishes it, so a file in which nothing is read is a family nobody
/// decides on, and the assertion is emptiness rather than a constant. The
/// failure message lists the series of such a file; adding one series no longer
/// moves a count, and adding a producer file with no reader turns this red.
#[test]
fn a_series_the_store_can_hold_with_no_reader_is_a_counted_row() {
    let registry: BTreeSet<String> = cog_core::metric_names::ALL
        .iter()
        .map(|n| n.as_str().to_string())
        .collect();
    let mut read: BTreeSet<String> = rule_expressions()
        .iter()
        .flat_map(|expr| metric_names_in(expr))
        .collect();
    let shipped = production_query_reads();
    read.extend(shipped.iter().cloned());
    // 判词面的读数也是读者，而且是最主要的那一类：一条读数就是一次决定。
    // 不把它算进来，判据只认告警规则，于是「已经有人盯着这个数」会被报成没人看。
    read.extend(
        cog_gateway::readings::READINGS
            .iter()
            .flat_map(|spec| metric_names_in(spec.query)),
    );

    assert!(
        !read.is_empty(),
        "规则与面板一条都没读到，这一行数的是「没有读者」，读数会全靠坏掉的那两面"
    );
    assert!(
        shipped.len() >= MIN_SHIPPED_QUERY_NAMES,
        "生产代码里只读到 {} 条被 `query_*` 点名的序列（下限 {MIN_SHIPPED_QUERY_NAMES}）: {shipped:?}\n\
         这一面读不到就等于把所有进程内自读的序列都记成没有读者，而这行数的正是它们",
        shipped.len()
    );

    // 一个直方图以基名登记，读者读的是记录时派生出来的后缀：`_bucket` / `_sum` /
    // `_count`，外加 store 给每条序列渲染的那个时间戳伴生名。读后缀就是读了这一族，
    // 不折这一刀会把每个直方图都记成没人看。
    let read_by = |name: &str| {
        read.contains(name)
            || DERIVED_SUFFIXES
                .iter()
                .any(|suffix| read.contains(&format!("{name}{suffix}")))
    };
    // 与渲染侧同一条规则：一条序列算被覆盖，当且仅当它自己被读，或者发布它的
    // 那个文件里也有东西被读。两者用同一把尺，否则「同一棵树里两条population
    // 判法不同」——而这正是这类判据最容易分叉的地方。
    let beside_a_decision = decisions_beside_producers(&read);
    let unread: Vec<&str> = registry
        .iter()
        .map(String::as_str)
        .filter(|n| !read_by(n) && !beside_a_decision.contains(*n))
        .collect();

    assert!(
        unread.is_empty(),
        "闭集里这些序列既没有规则读、也没有读数读、生产代码也没有人查它——补读者，或在登记表里写清它为什么不需要：{unread:?}"
    );
}

/// 生产代码里被 `query_*` 调用点名过的闭集序列。
///
/// 一条序列有三种读者：告警规则、面板、以及进程内自读——某个面把上一轮写进
/// store 的读数读回来，用它决定这一轮做什么。第三种不经过 PromQL，所以前两张
/// 面都看不见它，而它恰恰是 store 派生序列最常见的读者。
///
/// 名字在调用实参里通常不是字面量：`metric_names::CHANGE_BLOCK_CENSUS.as_str()`、
/// `cog_core::metric_names::POLICY_STORE_READINGS.as_str()`。所以这里读两样：实参
/// 区间里的序列名字面量，和 `metric_names::<IDENT>` 里的那个标识符——后者经
/// `IDENTIFIED` 换回名字，那个表是编译期从常量生成的，不是这里手抄的第二份。
///
/// 读不到的两处并写在这里：名字经局部变量转手（`query_gauge_latest(name)`，`name`
/// 是形参）时，这一层只看见形参；名字经 `use ... as` 改名后以别名传入时，只看见
/// 别名。两者都只会让本条判据少认一个读者，也就是多半条欠账——方向与这张表一致
/// （宁可多记一笔没人看的，不肯把没人看读成有人看）。
fn production_query_reads() -> BTreeSet<String> {
    let registry: BTreeSet<&str> = cog_core::metric_names::ALL
        .iter()
        .map(|n| n.as_str())
        .collect();
    let ident_to_name: BTreeMap<&str, &str> = cog_core::metric_names::IDENTIFIED
        .iter()
        .map(|(ident, metric)| (*ident, metric.as_str()))
        .collect();
    let mut found = BTreeSet::new();
    for path in production_sources(&repo_root()) {
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{} unreadable: {e}", path.display()));
        let text = production_text(&text);
        for span in query_call_spans(&text) {
            // 实参里的字面量不按前缀认：闭集里不是每条序列都以那个前缀开头，
            // `http_request_duration_ms` 与 `memory_*` 一族就不是。认「闭集里有没有
            // 这个词」而不是「它长得像不像」，前缀是别处登记表的形状，不是这里的。
            found.extend(
                literal_values(&span)
                    .into_iter()
                    .filter(|literal| registry.contains(literal))
                    .map(str::to_string),
            );
            for ident in metric_path_idents(&span) {
                if let Some(name) = ident_to_name.get(ident.as_str()) {
                    found.insert((*name).to_string());
                }
            }
        }
    }
    found
}

/// 一次生产代码里 `query_*` 调用的实参区间。
///
/// 区间的边界靠配对括号找，括号里跳字符串字面量：实参本身就是一个字符串时，
/// 字面量里的括号不是语法的一部分。行注释与字符字面量不跳——这个位置不该出现
/// 它们，出现了也只会让区间提前结束或少认一个名字，不会让调用点凭空多出一个。
fn query_call_spans(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if !(c.is_ascii_alphabetic() || c == '_') {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && {
            let ch = bytes[i] as char;
            ch.is_ascii_alphanumeric() || ch == '_'
        } {
            i += 1;
        }
        if !text[start..i].starts_with("query_") {
            continue;
        }
        let mut open = i;
        while open < bytes.len() && (bytes[open] as char).is_whitespace() {
            open += 1;
        }
        if open >= bytes.len() || bytes[open] != b'(' {
            continue;
        }
        if let Some(close) = matching_close(text, open) {
            spans.push(text[open + 1..close].to_string());
            i = close + 1;
        }
    }
    spans
}

/// `open` 位置上那个 `(` 的配对位置，字符串字面量整体跳过。
fn matching_close(text: &str, open: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() {
                    match bytes[i] {
                        b'\\' => i += 2,
                        b'"' => break,
                        _ => i += 1,
                    }
                }
            }
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// 实参区间里 `metric_names::<IDENT>` 的标识符。
fn metric_path_idents(span: &str) -> Vec<String> {
    let mut idents = Vec::new();
    let mut from = 0;
    while let Some(offset) = span[from..].find("metric_names::") {
        let start = from + offset + "metric_names::".len();
        let end = span[start..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .map_or(span.len(), |i| start + i);
        if end > start {
            idents.push(span[start..end].to_string());
        }
        from = end.max(start);
    }
    idents
}

/// Every series-name literal under `crates/` is accounted for.
///
/// The denominator above is read from two shapes, so a producer that spelled
/// its name a third way would be published and never checked -- a hole in the
/// gate that is invisible precisely because nothing in it is missing a verdict.
/// This closes it by walking the other way: the well-formed literals are
/// enumerated from the text with no shape assumed, and each has to be one of
/// the two shapes, a closed set name, a derived name, a name the retirement
/// list holds, a name a face reads, or a declared exception.
///
/// The face leg is what a series produced on the host needs. A bash producer
/// that runs outside this repository -- the host readings channel is the whole
/// family -- has no file here for a produced-table row to name, so the row that
/// pins a textfile producer cannot pin this one. The literal that survives is
/// in the contract table that files it as foreign, and the question the census
/// can still ask about such a name is the one it asks of every series: does
/// anything read it. That is the same read set `a_registration_no_rule_and_no_panel_reads_is_a_counted_row`
/// builds, and it is not a free pass -- a name no rule reads stays
/// unexplained, and a name filed as foreign is checked against the closed set
/// by the contract that files it.
#[test]
fn every_series_name_literal_in_the_tree_is_accounted_for() {
    let registry: BTreeSet<String> = cog_core::metric_names::ALL
        .iter()
        .map(|n| n.as_str().to_string())
        .collect();

    let mut literals = BTreeSet::new();
    for path in all_crate_files(&repo_root()) {
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{} unreadable: {e}", path.display()));
        literals.extend(series_name_literals(&text));
    }

    let published = published_names();
    let excluded: BTreeSet<&str> = NOT_A_SERIES.iter().map(|(n, _)| *n).collect();

    for (name, reason) in NOT_A_SERIES {
        assert!(
            literals.contains(*name),
            "NOT_A_SERIES 里的 {name} 在树里根本不是字面量了，豁免已过期（{reason}）"
        );
        assert!(
            reason.split_whitespace().count() >= 5,
            "NOT_A_SERIES 里的 {name} 没写清它为什么不是序列"
        );
        // One half of the exemption is checkable and this is it: a name the
        // closed set holds is a series the store writes, whatever a sentence
        // here says, so the store is the answer to "is this a series" for
        // every name it carries. What this cannot decide is a name the store
        // does not hold -- a scrape-only series put in this table would be a
        // series exempted from the census, and nothing can tell that apart
        // from a table name. That residue is written up as a memory with the
        // gate it does not have.
        assert!(
            !registry.contains(*name),
            "NOT_A_SERIES 里的 {name} 在闭集里——闭集里的名字是这个 build 会写进 store 的序列，不是标签也不是表名，把它豁免掉等于让这条序列整个在门的射程之外（{reason}）"
        );
    }

    assert!(
        !literals.is_empty(),
        "一个 cogneva_ 字面量都没扫到，扫描坏了"
    );

    let derived = |name: &str| {
        DERIVED_SUFFIXES.iter().any(|suffix| {
            name.strip_suffix(suffix)
                .is_some_and(|base| registry.contains(base))
        })
    };

    // A retired name is the third face a `cogneva_` literal can come from: the
    // retirement list the exporter and the deletion pass both read. It is read
    // from the constant rather than copied into a table here, because retiring
    // a name is how a served series' identity is changed, so that list grows --
    // and a copy would go stale in the direction that hurts, a retirement
    // landing as a red census whose fix looks like "add one line to the test".
    let retired: BTreeSet<&str> = cog_core::RETIRED_METRIC_NAMES.iter().copied().collect();
    for name in &retired {
        // The scan sees only prefixed literals, so only a prefixed retirement
        // can be asserted present: the unprefixed one is a legacy name and
        // appears here for the retirement pass, not for a producer.
        if name.contains(NAME_PREFIX) {
            assert!(
                literals.contains(*name),
                "退场的 {name} 在树里读不到字面量了——退场名单里的这条要么拼错了，要么连声明一起被删了，那样退场这件事本身就没有载体"
            );
        }
        // The half that stays dangerous: a rule reading a retired name
        // reads a series this build no longer serves, and the retirement is
        // what makes it stop -- so the reading fails silently rather than
        // loudly, which is exactly the shape nothing else here would catch.
        assert!(
            !published.contains(*name),
            "退场的 {name} 还被声明为产出（仍是 `pub const ...: &str` 或 `RawMetric::new`）——退场和产出同时写着，读它的人会拿到一条不再被服务的序列"
        );
    }

    let outside = names_produced_outside_crates();
    // The names a face reads. Same two sources as the registered-but-unread
    // count, read once from the same extractors rather than twice from two
    // spellings of "what does a face read".
    let read_by_a_face: BTreeSet<String> = rule_expressions()
        .iter()
        .flat_map(|expr| metric_names_in(expr))
        .collect();
    let unexplained: Vec<&str> = literals
        .iter()
        .map(String::as_str)
        .filter(|n| {
            !published.contains(*n)
                && !registry.contains(*n)
                && !derived(n)
                && !excluded.contains(n)
                && !retired.contains(n)
                && !outside.contains(*n)
                && !read_by_a_face.contains(*n)
        })
        .collect();
    assert!(
        unexplained.is_empty(),
        "树里有这些 cogneva_ 字面量，既不是两种产出形状解析出的名字、也不在闭集里、也不是闭集名字的派生名、也不是产出表点名了一个真写着它的非 Rust 产出方、也没有任何规则或面板读它——产出面可能换了第三种写法，那样它就整个在门的射程之外：\n{}",
        unexplained.join("\n")
    );
}

/// Every face a name can be recorded on, as it names itself and the names it
/// carries.
fn faces() -> Vec<(&'static str, BTreeSet<String>)> {
    let registry: BTreeSet<String> = cog_core::metric_names::ALL
        .iter()
        .map(|n| n.as_str().to_string())
        .collect();
    let rules: BTreeSet<String> = rule_expressions()
        .iter()
        .flat_map(|expr| metric_names_in(expr))
        .collect();
    let readings: BTreeSet<String> = cog_gateway::readings::READINGS
        .iter()
        .flat_map(|spec| metric_names_in(spec.query))
        .collect();
    vec![
        ("cog_core::metric_names::ALL（闭集）", registry),
        ("判词面的读数", readings),
        ("chart 里的告警规则 promql", rules),
        (
            "告警规则契约测试的 PRODUCED 表",
            table_names(ALERT_RULE_CONTRACT, ALERT_TABLE_OPENS),
        ),
    ]
}

/// Every expression this repo ships as an alert or recording rule: the chart's,
/// then the manifests'.
///
/// The chart is not the only place a rule comes from. `deploy/k3s/` carries
/// `PrometheusRule` objects the cluster applies directly, and a rule there
/// reads a series exactly like a chart rule does. When this census read only
/// the chart, the host-credential-surface family landed in a manifest and the
/// census reported its five names as literals nothing reads -- a series that
/// is read, reported as read by nobody, which is the one direction this test
/// cannot afford to be wrong in. The alert-rule contract already scans this
/// directory; both sides have to see the same rules or each is a gate the
/// other does not know about.
///
/// Both sources are read through the one shared walk, so a document that will
/// not parse stops the census rather than leaving this face quietly smaller.
fn rule_expressions() -> Vec<String> {
    let text = read_repo(CHART_CONFIG);
    let value: serde_json::Value =
        serde_json::from_str(&text).expect("chart config is not valid JSON");
    let mut expressions: Vec<String> = value["observability"]["infra_watch"]["rules"]
        .as_array()
        .expect("observability.infra_watch.rules is not an array")
        .iter()
        .map(|rule| rule["promql"].as_str().unwrap_or_default().to_string())
        .collect();
    expressions.extend(manifest_rule_expressions());
    // The static Prometheus deployment carries its rules inside a ConfigMap's
    // `rules.yaml` value, not as a PrometheusRule object. They read series
    // exactly like every other rule in this face, so the face reads them too;
    // leaving them out would report a series that a live rule pages on as one
    // that nothing reads.
    expressions.extend(static_prometheus_rule_expressions());
    assert!(
        !expressions.is_empty(),
        "一条规则表达式都没读到，规则面会是空的，而空面与「没人读」在这里同形"
    );
    expressions
}

/// Every `expr` in the static Prometheus deployment's embedded rule file.
///
/// The rules live in a ConfigMap value (`data["rules.yaml"]`) as YAML text, so
/// they are parsed one layer down rather than as manifest documents. A
/// document that will not parse is skipped only because the ConfigMap is not
/// the only document in the file; the rules file itself must parse, and the
/// assertion below the caller keeps an empty face from reading as "nobody
/// reads these".
fn static_prometheus_rule_expressions() -> Vec<String> {
    let text = read_repo("deploy/observability/monitoring/prometheus.yaml");
    let mut out = Vec::new();
    for document in serde_yaml::Deserializer::from_str(&text) {
        let value = match serde_yaml::Value::deserialize(document) {
            Ok(value) => value,
            Err(_) => continue,
        };
        let Some(rules) = value
            .get("data")
            .and_then(|data| data.get("rules.yaml"))
            .and_then(|rules| rules.as_str())
        else {
            continue;
        };
        for document in serde_yaml::Deserializer::from_str(rules) {
            let Ok(value) = serde_yaml::Value::deserialize(document) else {
                continue;
            };
            let groups = value
                .get("groups")
                .and_then(|groups| groups.as_sequence())
                .into_iter()
                .flatten();
            for group in groups {
                let rules = group
                    .get("rules")
                    .and_then(|rules| rules.as_sequence())
                    .into_iter()
                    .flatten();
                for rule in rules {
                    if let Some(expr) = rule.get("expr").and_then(|expr| expr.as_str()) {
                        out.push(expr.to_string());
                    }
                }
            }
        }
    }
    out
}

/// Every `expr` the `PrometheusRule` manifests under the observability tree carry.
///
/// Recording rules count: "a series nothing publishes is read here" is the same
/// defect whether the rule alerts on it or records it.
fn manifest_rule_expressions() -> Vec<String> {
    let mut expressions = service_topology::prometheus_rule_expressions(&repo_root());
    // `deploy/observability/monitoring/` 也带着 `PrometheusRule`：EasyTier 密钥那几条规则就在那里，
    // 而它不在这条观测清单的目录里。只读一处时，那些被规则读着的序列会被本门报成
    // 「没有任何规则或面板读它」——「读了」被读成「没人读」，是本门唯一赔不起的方向。
    let monitoring = repo_root().join("deploy/observability/monitoring");
    let mut files = Vec::new();
    crate::common::fsio::walk(&monitoring, &["yaml", "yml"], &mut files);
    files.sort();
    for path in files {
        let text =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        // 这一层里的规则有两种装法：独立的 `PrometheusRule`，以及监控栈那份 ConfigMap
        // 里的 `rules.yaml` 文本。两种都要读——只认第一种时，第二种装着的那几条规则
        // 读的序列会被本门报成「没有任何规则读它」。
        let looks_like_rules = text.contains("kind: PrometheusRule") || text.contains("rules.yaml");
        if !looks_like_rules {
            continue;
        }
        for doc in crate::common::yaml::docs(&text, &path.display().to_string()) {
            match doc["kind"].as_str() {
                Some("PrometheusRule") => collect_rule_expressions(&doc["spec"], &mut expressions),
                Some("ConfigMap") => {
                    if let Some(rules) = doc["data"]["rules.yaml"].as_str() {
                        let parsed: serde_yaml::Value =
                            serde_yaml::from_str(rules).unwrap_or_else(|e| {
                                panic!("{}: rules.yaml does not parse: {e}", path.display())
                            });
                        collect_rule_expressions(&parsed, &mut expressions);
                    }
                }
                _ => {}
            }
        }
    }
    expressions
}

/// 一组规则（`groups:` 那一层）里的每条 `expr`，追加进 `out`。
fn collect_rule_expressions(rules: &serde_yaml::Value, out: &mut Vec<String>) {
    for group in rules["groups"].as_sequence().into_iter().flatten() {
        for rule in group["rules"].as_sequence().into_iter().flatten() {
            if let Some(expr) = rule["expr"].as_str() {
                out.push(expr.to_string());
            }
        }
    }
}

/// The series names one produced table lists.
///
/// Read from the file as text, which is what makes the face a face: the table
/// is the record. A name is taken only where it stands alone as an entry --
/// a line that is exactly one quoted series name followed by a comma -- so a
/// comment beside an entry that quotes a name cannot add one. The table's opening line has to be there:
/// renamed or moved, this panics rather than reading an empty face.
fn table_names(rel: &str, opens: &str) -> BTreeSet<String> {
    table_entries(rel, opens)
        .into_iter()
        .filter(|(name, _)| name.starts_with(NAME_PREFIX))
        .map(|(name, _)| name)
        .collect()
}

/// The entries of one produced table, in the order the table writes them.
///
/// The alert-rule table writes `(series, producer)` pairs across two lines, so
/// the quoted entries pair up by position; anything else is a shape this
/// reader does not know how to pair and it panics rather than guessing.
fn table_entries(rel: &str, opens: &str) -> Vec<(String, String)> {
    let text = read_repo(rel);
    let start = text
        .find(opens)
        .unwrap_or_else(|| panic!("{rel} 里找不到产出表 `{opens}`，这张面读不到了"));
    let table = text[start..]
        .split_once("\n];")
        .map(|(block, _)| block)
        .unwrap_or_else(|| panic!("{rel} 里那张表没有以 `];` 收尾，读不完整"));
    let quoted: Vec<String> = table
        .lines()
        .filter_map(|line| line.trim().strip_prefix('"'))
        .filter_map(|rest| rest.strip_suffix("\","))
        .map(str::to_string)
        .collect();
    assert!(
        quoted.len() % 2 == 0,
        "{rel} 里那张表的条目数是奇数（{}），没法按「序列, 产出方」成对读",
        quoted.len()
    );
    quoted
        .chunks(2)
        .map(|pair| (pair[0].clone(), pair[1].clone()))
        .collect()
}

/// The names whose producer is not Rust.
///
/// A textfile collector is a third place a series is born: the chart's sidecar
/// formats a `name value` line into a file that the node exporter serves, so
/// nothing under `crates/` declares the name and neither producer shape can see
/// it. The only place such a name appears in Rust is the produced-series table
/// row that records it -- and that row is evidence of a producer only if the
/// file it names really spells the series, which is checked here rather than
/// taken on the table's word. A row naming a file outside `crates/` that no
/// longer carries its name is a registration whose producer was renamed or
/// deleted, and it has to red here because no Rust shape will ever miss it.
///
/// Only the alert-rule table is read: its rows are all pairs, while the
/// dashboard table carries a reader list between the name and its producer.
fn names_produced_outside_crates() -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for (name, source) in table_entries(ALERT_RULE_CONTRACT, ALERT_TABLE_OPENS) {
        if source.starts_with("crates/") {
            continue;
        }
        let text = read_repo(&source);
        assert!(
            spells_series(&text, &name),
            "{name} 的产出表写着它由 `{source}` 产出，可那个文件里读不到这条名字——注册还在，产出方却改了名或被删了"
        );
        found.insert(name);
    }
    found
}

/// Whether `text` writes `name` as a series literal, in any language.
///
/// The same reader the Rust scan uses, applied to a producer that is not Rust:
/// what makes a spelling a spelling is the quote-delimited name, not the syntax
/// around it.
fn spells_series(text: &str, name: &str) -> bool {
    series_name_literals(text).iter().any(|n| n == name)
}

/// Every series name the tree publishes, from the two shapes a producer uses.
/// The published names whose file also publishes something a face reads.
///
/// The unit is the file, not the name: a producer emits a family, and whether
/// that family has a decision is a property of the code that emits it. Reading
/// it off the tree is what keeps this from being a list somebody maintains.
fn decisions_beside_producers(on_a_face: &BTreeSet<String>) -> BTreeSet<String> {
    let mut beside = BTreeSet::new();
    for path in all_crate_files(&repo_root()) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let names = declared_names(&text);
        let producer_has_a_reader = names.iter().any(|n| on_a_face.contains(n));
        if producer_has_a_reader {
            beside.extend(names);
        }
    }
    beside
}

fn published_names() -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for path in all_crate_files(&repo_root()) {
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{} unreadable: {e}", path.display()));
        found.extend(declared_names(&text));
    }
    found
}

/// The names in `text` declared as `pub const ...: &str = "cogneva_..."` or
/// passed to `RawMetric::new("cogneva_...")`.
///
/// The name has to be closed on both sides by a quote and contain nothing but
/// the characters a series name uses, so the exposition fixtures a test writes
/// as text -- `"cogneva_no_such_series{node=\"a\"} 1"` -- are not read as
/// declarations. (The example names a series already listed in `NOT_A_SERIES`:
/// the literal scan below reads quoted names whatever follows them, so an
/// example naming a real series would red on its own prose.)
fn declared_names(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let needle = format!("\"{NAME_PREFIX}");
    let mut from = 0;
    while let Some(offset) = text[from..].find(&needle) {
        let quote = from + offset;
        let name_start = quote + 1;
        let name_end = text[name_start..]
            .find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
            .map_or(text.len(), |i| name_start + i);
        let name = &text[name_start..name_end];
        if !name.is_empty() && text[name_end..].starts_with('"') && is_a_declaration(&text[..quote])
        {
            found.push(name.to_string());
        }
        from = name_end.max(quote + 1);
    }
    found
}

/// Whether the text immediately before a literal is one of the two shapes a
/// producer spells a series name with.
///
/// Read backwards from the literal: `RawMetric::new(` is the construction, and
/// `pub const <ident>: &str =` is the declaration. Nothing else counts, so a
/// name in a `let` or a test fixture is not read as a published series -- which
/// is why the literal scan above has to exist: a third shape is a hole here,
/// and there it is a red.
fn is_a_declaration(before: &str) -> bool {
    let before = before.trim_end();
    if before.ends_with("RawMetric::new(") {
        return true;
    }
    let Some(head) = before.strip_suffix(": &str =") else {
        return false;
    };
    let head = head.trim_end();
    let ident_starts = head
        .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .map_or(0, |i| i + 1);
    if ident_starts == head.len() {
        return false;
    }
    let before = head[..ident_starts].trim_end();
    before.ends_with("const")
        && before[..before.len() - "const".len()]
            .trim_end()
            .ends_with("pub")
}

/// Every well-formed series-name literal in `text`, with no shape assumed.
///
/// What the name may be followed by is not assumed either, and that is the
/// whole point of this scan: the declaration scan above reads a name closed on
/// both sides by a quote, so a producer that splices its name into a format
/// string -- `format!("cogneva_no_such_series {}\n", n)` -- spells a series
/// into the scrape with no shape any declaration reader can see. The
/// right-hand delimiter is therefore "whatever ends a name": a quote (the
/// declaration shape), a `{` (a selector, the shape an exposition fixture
/// writes), whitespace or the end of the text (a name starting a line being
/// built). The opening quote on the left is still required, so a name in prose
/// is not read as a literal unless it is quoted -- which is why the example
/// above is written with quotes and has to name a series that is already exempt.
///
/// The reach of this scan is therefore "every literal that begins with the
/// prefix", and that covers every shape a producer in this tree uses. The one
/// remaining way for a name to reach the scrape while never appearing as itself
/// -- spliced together at run time -- leaves the bare prefix in the text with
/// nothing after it, and the scan reads that as a name the population does not
/// hold. Stated as a reading rather than a proof: no file under `crates/`
/// carries `cogneva_{` today, and the unit test below pins the shape it would
/// arrive in.
fn series_name_literals(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let needle = format!("\"{NAME_PREFIX}");
    let mut from = 0;
    while let Some(offset) = text[from..].find(&needle) {
        let name_start = from + offset + 1;
        let name_end = text[name_start..]
            .find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
            .map_or(text.len(), |i| name_start + i);
        let delimited = match text[name_end..].chars().next() {
            None => true,
            Some(c) => c == '"' || c == '{' || c.is_whitespace(),
        };
        if delimited {
            found.push(text[name_start..name_end].to_string());
        }
        from = name_end.max(name_start);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both shapes a producer spells a name with are read, and this file cannot
    /// carry a specimen of either.
    ///
    /// The name is assembled at run time for the same reason the needle is:
    /// this file sits inside the tree the literal scan walks, so a fixture
    /// written as a literal would be found by that scan and reported as a
    /// series nothing produces.
    ///
    /// The construction shape needs this most. No producer in the tree writes
    /// `RawMetric::new` with a literal today, so without a specimen here that
    /// branch could be wrong and nothing would say so -- and the literal scan
    /// is only half a backstop for it, because a name the closed set also holds
    /// is explained by the set and never reaches the population. What the
    /// census would then miss is a series rendered by a producer whose name is
    /// also a store name: exactly the kind that appears on the scrape and in
    /// nobody's census.
    #[test]
    fn both_shapes_a_producer_spells_a_name_with_are_read() {
        let name = format!("{NAME_PREFIX}a_series_a_test_builds");

        let declared = format!("pub const SOMETHING_METRIC: &str = \"{name}\";");
        assert_eq!(
            declared_names(&declared),
            vec![name.clone()],
            "the declaration shape is read"
        );

        let constructed = format!("RawMetric::new(\"{name}\")");
        assert_eq!(
            declared_names(&constructed),
            vec![name.clone()],
            "and so is the construction shape"
        );

        // Not a third shape, and the census reads neither of these -- which is
        // what makes the literal scan necessary rather than a belt and braces.
        let rebound = format!("let name: &str = \"{name}\";");
        assert!(
            declared_names(&rebound).is_empty(),
            "a binding is not a producer, so it is not in the population"
        );

        let fixture = format!("\"{name}{{node=\\\"a\\\"}} 1\"");
        assert!(
            declared_names(&fixture).is_empty(),
            "an exposition fixture is a value being written as text, not a producer"
        );
    }

    /// A name spliced at run time leaves the bare prefix in the text, and the
    /// literal scan reads that as a name nothing produces.
    ///
    /// This is the boundary the scan is left with once the right-hand delimiter
    /// is read as "whatever ends a name": every other shape writes the whole
    /// name into the text somewhere, and a spliced one writes in as much of it
    /// as is written. That `cogneva_{` occurs in no file under `crates/` today
    /// is a reading rather than a property -- a name assembled in a way that
    /// leaves no trace would be nameless to the scan -- so the shape a splice
    /// does leave is pinned here instead of being asserted in prose. The
    /// specimen is assembled at run time for the same reason the other one is:
    /// this file sits inside the tree the scan walks.
    #[test]
    fn a_name_spliced_at_run_time_leaves_the_bare_prefix_in_the_text() {
        let spliced = format!("\"{NAME_PREFIX}{{}} 1\"");
        assert_eq!(
            series_name_literals(&spliced),
            vec![NAME_PREFIX.to_string()],
            "a spliced name is read as the bare prefix, which no population holds"
        );
    }

    /// A produced-table row licenses a literal only when the file it names
    /// really writes that name.
    ///
    /// The row is the census's only evidence that a name born outside `crates/`
    /// exists, so trusting it would turn the table into a place a typo -- or a
    /// producer deleted while its row stayed -- reads as coverage. Both halves
    /// are pinned here: the shell line that produces the series is read, and a
    /// file where the name was renamed is not.
    #[test]
    fn a_non_rust_producer_licenses_only_the_name_it_actually_writes() {
        let name = format!("{NAME_PREFIX}a_series_a_sidecar_writes");
        let produced = format!("printf '%s %s\\n' \"{name}\" \"$(value used_memory)\"");
        assert!(
            spells_series(&produced, &name),
            "a sidecar that writes the name into a textfile is a producer"
        );

        let renamed = produced.replace(&name, &format!("{name}_v2"));
        assert!(
            !spells_series(&renamed, &name),
            "a row naming a file that no longer spells the series is a registration without a producer"
        );
    }

    /// 一次 `query_*` 调用的实参，两处细节各占一条：字符串里的括号不是语法，而
    /// 名字既可能写成字面量，也可能写成 `metric_names::<IDENT>`。
    ///
    /// 这条判据第一次跑的时候，正是把「括号配对」写成了「取到行尾」，于是一个带
    /// 括号的实参后面所有调用点都没被读到——腿读空时那张表仍然「自洽」，只是整片
    /// 生产读者都被记成了没人看。所以这两处形状在这里各钉一个标本。
    #[test]
    fn a_call_span_ends_at_its_own_close_and_carries_both_spellings() {
        let literal = r#"metrics.query_gauge_latest("a_series").await"#;
        assert_eq!(query_call_spans(literal), vec!["\"a_series\"".to_string()]);

        let nested = "store.query_gauge_range(metric_names::SOME_READING.as_str(), (start, end))";
        let spans = query_call_spans(nested);
        assert_eq!(
            spans,
            vec!["metric_names::SOME_READING.as_str(), (start, end)".to_string()],
            "实参里自己带括号时，区间要停在这条调用自己的右括号上"
        );
        assert_eq!(
            metric_path_idents(&spans[0]),
            vec!["SOME_READING".to_string()]
        );

        let quoted_paren = "m.query_counter_totals(\"a(name)\")";
        assert_eq!(
            query_call_spans(quoted_paren),
            vec!["\"a(name)\"".to_string()],
            "字符串里的括号不配对，跟着它走会把区间延到文件末尾"
        );
        assert_eq!(literal_values("\"a(name)\""), vec!["a(name)"]);
    }

    /// 名字经形参转手时这一层看不见它，而看不见的方向是多记一笔欠账。
    ///
    /// 不是「本该看见却漏了」：调用点写的是 `name`，`name` 绑定在哪是另一个文件的
    /// 事实，把绑定当读者追下去就得做类型推导。方向写清楚比能力写大重要——这条腿
    /// 读不到只会让某个真读者被记成没人看，不会让没人看的读成有人看。
    #[test]
    fn a_name_passed_as_a_variable_is_not_read_as_a_reader() {
        let through_a_variable = "backend.query_gauge_latest(name).await";
        let spans = query_call_spans(through_a_variable);
        assert_eq!(spans, vec!["name".to_string()]);
        assert!(
            literal_values(&spans[0]).is_empty() && metric_path_idents(&spans[0]).is_empty(),
            "形参不是名字，这一层只认得写下来的字面量与常量路径"
        );
    }
}
