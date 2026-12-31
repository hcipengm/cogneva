//! What the repository declares the resource ceilings to be, against what the
//! cluster is enforcing right now.
//!
//! Resource governance kinds travel with the release set like any other
//! declaration: the ceiling a revision declares is the ceiling the loop
//! delivers, so a workload that grows can raise the bound that has to admit it
//! without waiting for someone to apply it by hand. That makes the two sides
//! coincide only after a delivery has landed, and between a revision landing
//! and its declaration reaching the cluster they hold different numbers with
//! nothing on the runtime side saying so: kube-state-metrics reports what the
//! cluster enforces, and what the repository declares is visible only to
//! whoever goes and reads the repository.
//!
//! A change that has landed and a change that has taken effect therefore look
//! the same from every existing reading -- until the difference surfaces as a
//! symptom, pods that cannot be created because the quota counting them is
//! still the old one, reported as an admission error rather than as a stale
//! ceiling.
//!
//! This module is that reading. On every deployer cycle -- whether or not a
//! bundle is assembled, because a cluster that is the only side moving is
//! exactly when nobody assembles one -- the governance documents of the tracked
//! revision are compared field by field against the objects the cluster is
//! enforcing, and the number of fields that differ is published per object.
//!
//! It reports a difference and does not judge it. A ceiling a manual apply put
//! in the cluster and a ceiling the repository raised that no delivery has
//! carried yet read identically here; telling them apart needs a
//! fact this side does not hold, so the reading states the difference and the
//! rule around it says the same. Zero is a reading of its own, and so is a
//! comparison that could not be made: "the two sides agree" and "nobody looked"
//! are different facts, and only one of them is reassuring.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use async_trait::async_trait;
use cog_core::contract::observability::{DimensionSpec, Observable, RawMetric, TraceFragment};
use cog_core::SFResult;

/// How many lines of one delivered observability manifest disagree (gauge).
///
/// The second object class on the same spine. Both classes are declared in the
/// repository at the revision being tracked and reach the cluster on their own
/// path -- the ceiling with the release set, the observability manifests with
/// the install script -- so between a change landing and its path delivering it
/// the cluster holds whatever the previous delivery left there, and a change
/// that has landed and a change that has taken effect look the same from every
/// reading that already exists.
///
/// The two are two series rather than two label values on one because neither
/// the objects nor the counts are the same kind. The ceilings come back from the
/// cluster as a flat map, so the governance side counts named fields and keys
/// them. This side has a `kubectl diff` of a whole
/// manifest file and no per-object attribution that could be trusted -- the only
/// thing that would give one is the temp paths `kubectl diff` prints its headers
/// with, which are an internal convention and would silently degrade to
/// per-file on the day they move. So the count here is the differing lines of
/// that file's own diff and the key is the file. Two units, two label names, and
/// a query has to say which it is reading.
pub const OBSERVABILITY_DRIFT_METRIC: &str = "cogneva_observability_drift_lines";

/// The object classes this reading carries.
///
/// A closed set. A class picks the gauge its counts are published under, the
/// label its keys ride in -- the two key spaces hold different things, so one
/// label name for both would invite a reader to compare a ceiling with a
/// filename -- and, together with [`CheckFailure`], the reason label of a
/// comparison that could not be made: the two classes read different documents
/// through different commands, so where they fail is a different place to go and
/// look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DriftClass {
    /// The observability stack's own manifests, keyed by file.
    Observability,
}

impl DriftClass {
    /// Every class, in the order the label values are listed.
    pub const ALL: [DriftClass; 1] = [DriftClass::Observability];
}

/// How many comparisons could not be made at all (counter), by reason.
///
/// Deliberately a series of its own rather than folded into the drift: when the
/// cluster cannot be read, "the two sides differ" and "nobody looked" are two
/// facts, and one cell for both leaves no way to tell "the two sides agree"
/// from "nobody looked".
///
/// The count carries its reason for the same kind of reason. Each comparison
/// has three ways to fail, and across the two classes they point at six
/// different things to go and look at, so a bare total hands a reader a number
/// with no direction. The
/// `warn!` beside each failure used to carry that difference, and the process
/// that wrote it is gone exactly when the count is still being read -- the
/// count outlives the log by design, so the reason has to travel in the count.
pub const GOVERNANCE_CHECK_FAILURES_METRIC: &str = "cogneva_governance_check_failures_total";

/// The ways a comparison can fail to happen.
///
/// A closed set: the label value is one of these words and nothing else, so a
/// query can be written against the reason without a reader having to guess at
/// the spelling. The axis is the class crossed with the side that could not be
/// read, and both halves are in the label because both are a different place to
/// go and look: a ceiling the repository stopped declaring and a manifest
/// directory that could not be listed fail the same way and are fixed in
/// different files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckFailure {
    /// The observability stack's declared manifests could not be read from the
    /// tracked revision.
    ObservabilityDeclarationUnreadable,
    /// The stack's live objects could not be read.
    ObservabilityLiveUnreadable,
    /// The stack's live objects came back as text this side will not parse.
    ObservabilityLiveUnparseable,
}

impl CheckFailure {
    /// Every reason, in the order the label values are listed.
    ///
    /// All of them are published whether or not they have happened: an absent
    /// series and a series at zero are different readings, and "this failure
    /// mode has not occurred" is the second one.
    pub const ALL: [CheckFailure; 3] = [
        CheckFailure::ObservabilityDeclarationUnreadable,
        CheckFailure::ObservabilityLiveUnreadable,
        CheckFailure::ObservabilityLiveUnparseable,
    ];

    /// The label value, which is also the word to search the source for.
    pub fn as_str(self) -> &'static str {
        match self {
            CheckFailure::ObservabilityDeclarationUnreadable => {
                "observability_declaration_unreadable"
            }
            CheckFailure::ObservabilityLiveUnreadable => "observability_live_unreadable",
            CheckFailure::ObservabilityLiveUnparseable => "observability_live_unparseable",
        }
    }

    /// Where this reason's cell lives. Derived from [`Self::ALL`] rather than
    /// from the declaration order, so the two cannot drift apart.
    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|r| *r == self)
            .expect("every reason is in ALL")
    }
}

#[derive(Default)]
pub struct GovernanceDrift {
    observability: Mutex<BTreeMap<String, usize>>,
    /// One cell per [`CheckFailure`], in that order.
    check_failures: [AtomicU64; CheckFailure::ALL.len()],
}

impl GovernanceDrift {
    pub fn new() -> Self {
        Self::default()
    }

    /// The table one class's objects are counted in.
    fn table(&self, class: DriftClass) -> &Mutex<BTreeMap<String, usize>> {
        match class {
            DriftClass::Observability => &self.observability,
        }
    }

    /// Record the whole comparison of one class: one entry per declared object,
    /// zero counts included, and nothing else.
    ///
    /// Replacing the table rather than inserting into it is what keeps the
    /// reading clearable in both directions. A revision can stop declaring an
    /// object or rename it, and an entry left behind by the previous comparison
    /// would keep publishing the last count it saw -- a series sitting at a
    /// non-zero value with nothing left in the repository that could ever clear
    /// it, which is the same "fires once and can never be cleared" the
    /// comparison is arranged to avoid on the cluster side.
    ///
    /// A comparison that could not be made does not come through here at all: it
    /// records a failure instead and leaves the last table standing, because
    /// nobody looked is not a reading that the two sides agree.
    pub fn record_comparison(&self, class: DriftClass, drifted: &BTreeMap<String, usize>) {
        *self.table(class).lock().unwrap_or_else(|e| e.into_inner()) = drifted.clone();
    }

    /// Record one comparison that could not be made, and why.
    ///
    /// The reason is not optional: a caller that has a failure in hand knows
    /// which of the six it is, and a default would put the reason back to being
    /// unrecorded for whichever caller took it.
    pub fn record_check_failure(&self, reason: CheckFailure) {
        self.check_failures[reason.index()].fetch_add(1, Ordering::Relaxed);
    }

    pub fn drift_fields(&self, class: DriftClass, object: &str) -> Option<usize> {
        self.table(class)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(object)
            .copied()
    }

    pub fn objects(&self, class: DriftClass) -> Vec<String> {
        self.table(class)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect()
    }

    /// Every comparison that could not be made, whichever the reason.
    ///
    /// Computed from the per-reason cells rather than kept beside them: a
    /// separately maintained total is a second place for the same fact to
    /// live, and the two would be free to disagree.
    pub fn check_failures(&self) -> u64 {
        CheckFailure::ALL
            .iter()
            .map(|r| self.check_failures_for(*r))
            .sum()
    }

    pub fn check_failures_for(&self, reason: CheckFailure) -> u64 {
        self.check_failures[reason.index()].load(Ordering::Relaxed)
    }
}

#[async_trait]
impl Observable for GovernanceDrift {
    /// The failure count is published from the first scrape on: a process that
    /// can never complete a comparison has nothing else to publish, and that
    /// "nothing" looks the same on the scrape face as "there is no governance
    /// object to measure" -- only a process holding no handle at all is in a
    /// position to say the latter. Objects already compared publish their zero
    /// for the same reason.
    async fn collect_metrics(&self, _dimension: &str) -> SFResult<Vec<RawMetric>> {
        let mut out: Vec<RawMetric> = CheckFailure::ALL
            .iter()
            .map(|reason| {
                RawMetric::new(
                    GOVERNANCE_CHECK_FAILURES_METRIC,
                    self.check_failures_for(*reason) as f64,
                )
                // Spelled as a literal for the same reason the object label
                // below is: the shipped-summary gate reads label names out of
                // the source text of this call.
                .with_label(crate::LABEL_REASON, reason.as_str())
            })
            .collect();
        // One loop per class rather than one over [`DriftClass::ALL`]: the two
        // key spaces hold different things (a ceiling's name against a manifest
        // file), so the label they ride in is named after what it holds rather
        // than shared. Spelled as literals, not through a constant, because the
        // name is what a rule's summary selectors are written against.
        for (manifest, lines) in self
            .table(DriftClass::Observability)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
        {
            out.push(
                RawMetric::new(OBSERVABILITY_DRIFT_METRIC, *lines as f64)
                    .with_label(crate::LABEL_MANIFEST, manifest.clone()),
            );
        }
        Ok(out)
    }

    async fn collect_trace(&self, _task_id: &str) -> SFResult<Vec<TraceFragment>> {
        Ok(Vec::new())
    }

    /// The reading does not vary by dimension: one cell per object, whichever
    /// dimension the question came from.
    fn available_dimensions(&self) -> Vec<DimensionSpec> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reason_has_a_distinct_label_value() {
        // The label is a closed set a query is written against, so two reasons
        // spelling the same word would be one cell wearing two names.
        let mut seen: Vec<&str> = CheckFailure::ALL.iter().map(|r| r.as_str()).collect();
        seen.sort_unstable();
        let before = seen.len();
        seen.dedup();
        assert_eq!(seen.len(), before, "{:?}", CheckFailure::ALL);
    }
}
