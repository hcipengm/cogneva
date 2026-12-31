//! Deterministic layered placement and node-local admission.
//!
//! The model has five layers (cluster, node, pod, container, process). Capacity
//! belongs only to the cluster and node layers; lower layers publish measured
//! demand and loss. Every reading carries a source, an observation window, a
//! freshness bound and an explicit measured/absent status. Absent is never read
//! as zero.
//!
//! Given a logical snapshot, the solver computes one deterministic integer
//! assignment: hard constraints first, then measured service loss, then the
//! weighted balance of the measured contributable capacity
//! (`allocatable - pinned measured peak`), and finally stable identity order.
//! Reflow uses the same solver in both directions; migration applies only when
//! measured improvement clears a noise band derived from observed fluctuation.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Layer {
    Cluster,
    Node,
    Pod,
    Container,
    Process,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReadingKind {
    Capacity,
    Demand,
    Loss,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReadingStatus {
    Measured,
    Absent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub layer: Layer,
    pub entity: String,
    pub dimension: String,
    pub kind: ReadingKind,
    pub value: Option<u64>,
    pub status: ReadingStatus,
    pub source: String,
    pub window_secs: u64,
    pub freshness_secs: u64,
    pub observed_at: u64,
}

impl Reading {
    #[allow(clippy::too_many_arguments)]
    pub fn measured(
        layer: Layer,
        entity: impl Into<String>,
        dimension: impl Into<String>,
        kind: ReadingKind,
        value: u64,
        source: impl Into<String>,
        window_secs: u64,
        freshness_secs: u64,
        observed_at: u64,
    ) -> Result<Self, PlacementError> {
        validate_capacity_layer(layer, kind)?;
        if window_secs == 0 || freshness_secs == 0 {
            return Err(PlacementError::InvalidReading(
                "window and freshness must be derived from measured events".into(),
            ));
        }
        Ok(Self {
            layer,
            entity: entity.into(),
            dimension: dimension.into(),
            kind,
            value: Some(value),
            status: ReadingStatus::Measured,
            source: source.into(),
            window_secs,
            freshness_secs,
            observed_at,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn absent(
        layer: Layer,
        entity: impl Into<String>,
        dimension: impl Into<String>,
        kind: ReadingKind,
        source: impl Into<String>,
        window_secs: u64,
        freshness_secs: u64,
        observed_at: u64,
    ) -> Result<Self, PlacementError> {
        validate_capacity_layer(layer, kind)?;
        Ok(Self {
            layer,
            entity: entity.into(),
            dimension: dimension.into(),
            kind,
            value: None,
            status: ReadingStatus::Absent,
            source: source.into(),
            window_secs,
            freshness_secs,
            observed_at,
        })
    }

    pub fn measured_at(&self, now: u64) -> Option<u64> {
        if self.status != ReadingStatus::Measured {
            return None;
        }
        let fresh = now <= self.observed_at.saturating_add(self.freshness_secs);
        if fresh {
            self.value
        } else {
            None
        }
    }
}

fn validate_capacity_layer(layer: Layer, kind: ReadingKind) -> Result<(), PlacementError> {
    if kind == ReadingKind::Capacity && !matches!(layer, Layer::Cluster | Layer::Node) {
        return Err(PlacementError::InvalidReading(
            "capacity exists only at the cluster and node layers".into(),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservationWindow {
    pub window_secs: u64,
    pub freshness_secs: u64,
    pub margin: u64,
}

/// Window, freshness and margin come from the measured event cadence: the
/// window is the longest observed gap, freshness extends it by the observed
/// spread, and the margin is that spread itself.
pub fn derive_observation_window(event_times: &[u64]) -> Option<ObservationWindow> {
    let mut times = event_times.to_vec();
    times.sort_unstable();
    times.dedup();
    if times.len() < 2 {
        return None;
    }
    let gaps: Vec<u64> = times
        .windows(2)
        .map(|pair| pair[1].saturating_sub(pair[0]))
        .filter(|gap| *gap > 0)
        .collect();
    let longest = *gaps.iter().max()?;
    let shortest = *gaps.iter().min()?;
    let margin = longest.saturating_sub(shortest);
    Some(ObservationWindow {
        window_secs: longest,
        freshness_secs: longest.saturating_add(margin),
        margin,
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadingSet {
    pub readings: Vec<Reading>,
}

impl ReadingSet {
    pub fn latest(
        &self,
        layer: Layer,
        entity: &str,
        kind: ReadingKind,
        dimension: &str,
        now: u64,
    ) -> Option<u64> {
        self.readings
            .iter()
            .filter(|r| {
                r.layer == layer && r.entity == entity && r.kind == kind && r.dimension == dimension
            })
            .filter_map(|r| r.measured_at(now).map(|value| (r.observed_at, value)))
            .max_by_key(|(at, _)| *at)
            .map(|(_, value)| value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlacementError {
    InvalidReading(String),
    Unmeasured { unit: String },
    Infeasible { unit: String },
    InvalidInput(String),
}

impl fmt::Display for PlacementError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidReading(reason) => write!(f, "invalid reading: {reason}"),
            Self::Unmeasured { unit } => {
                write!(f, "unit {unit} has no measured demand/feasibility")
            }
            Self::Infeasible { unit } => write!(f, "unit {unit} has no feasible host"),
            Self::InvalidInput(reason) => write!(f, "invalid placement input: {reason}"),
        }
    }
}

impl std::error::Error for PlacementError {}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostFacts {
    pub id: String,
    pub capacity: BTreeMap<String, Option<u64>>,
    pub pinned_peak: BTreeMap<String, Option<u64>>,
    pub exclusive: BTreeSet<String>,
    pub devices: BTreeSet<String>,
    pub local_volumes: BTreeSet<String>,
    pub labels: BTreeMap<String, String>,
    pub taints: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerRequirement {
    pub peer_host: String,
    pub max_round_trip_units: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitFacts {
    pub id: String,
    pub replicas: u64,
    /// Measured total work waiting to be carried by this unit (for example
    /// queued plus running work), and the measured work one replica can carry.
    /// When both are present the solver derives the replica count; when absent
    /// the count is the structural/fixed value in `replicas`, never zero as a
    /// substitute for an unmeasured reading.
    pub total_demand: Option<u64>,
    pub capacity_per_replica: Option<u64>,
    pub demand: BTreeMap<String, u64>,
    pub required_devices: BTreeSet<String>,
    pub required_volumes: BTreeSet<String>,
    pub required_labels: BTreeMap<String, String>,
    pub required_peer: Option<PeerRequirement>,
    /// Measured service-loss seconds per replica on a host. A host with no
    /// measured value is excluded when this table is non-empty.
    pub loss_by_host: BTreeMap<String, u64>,
    /// Replicas whose host is fixed by a local-volume constraint and whose
    /// measured demand is already subtracted from that host's `pinned_peak`.
    /// The solver emits their slots but does not charge their demand again.
    pub pinned_replicas: BTreeMap<u32, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostObservation {
    pub id: String,
    pub capacity: BTreeMap<String, Option<u64>>,
    pub pinned_peak: BTreeMap<String, Option<u64>>,
    pub exclusive: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitObservation {
    pub id: String,
    pub replicas: u64,
    pub total_demand: Option<u64>,
    pub capacity_per_replica: Option<u64>,
    pub demand: BTreeMap<String, u64>,
    pub feasible_hosts: BTreeSet<String>,
    pub loss_by_host: BTreeMap<String, u64>,
    pub pinned_replicas: BTreeMap<u32, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlacementProblem {
    pub hosts: Vec<HostObservation>,
    pub units: Vec<UnitObservation>,
}

/// Build the feasible problem from discovered facts. No host or unit name is
/// privileged; devices, local volumes, labels, taints and measured paths are
/// the only reasons a host is excluded.
pub fn discover_placement(
    hosts: &[HostFacts],
    units: &[UnitFacts],
    paths: &BTreeMap<(String, String), Option<u64>>,
) -> PlacementProblem {
    let mut ordered_hosts = hosts.to_vec();
    ordered_hosts.sort_by(|a, b| a.id.cmp(&b.id));
    let mut ordered_units = units.to_vec();
    ordered_units.sort_by(|a, b| a.id.cmp(&b.id));
    let mut observations = Vec::new();
    for host in &ordered_hosts {
        observations.push(HostObservation {
            id: host.id.clone(),
            capacity: host.capacity.clone(),
            pinned_peak: host.pinned_peak.clone(),
            exclusive: host.exclusive.clone(),
        });
    }
    let mut unit_observations = Vec::new();
    for unit in &ordered_units {
        let mut feasible = BTreeSet::new();
        for host in &ordered_hosts {
            if let Some(reason) = infeasible_reason(host, unit, paths) {
                tracing::trace!(host = %host.id, unit = %unit.id, %reason, "host excluded by discovered constraint");
                continue;
            }
            feasible.insert(host.id.clone());
        }
        unit_observations.push(UnitObservation {
            id: unit.id.clone(),
            replicas: unit.replicas,
            total_demand: unit.total_demand,
            capacity_per_replica: unit.capacity_per_replica,
            demand: unit.demand.clone(),
            feasible_hosts: feasible,
            loss_by_host: unit.loss_by_host.clone(),
            pinned_replicas: unit.pinned_replicas.clone(),
        });
    }
    PlacementProblem {
        hosts: observations,
        units: unit_observations,
    }
}

fn infeasible_reason(
    host: &HostFacts,
    unit: &UnitFacts,
    paths: &BTreeMap<(String, String), Option<u64>>,
) -> Option<String> {
    if let Some(missing) = unit
        .required_devices
        .iter()
        .find(|device| !host.devices.contains(*device))
    {
        return Some(format!("missing device {missing}"));
    }
    if let Some(missing) = unit
        .required_volumes
        .iter()
        .find(|volume| !host.local_volumes.contains(*volume))
    {
        return Some(format!("missing local volume {missing}"));
    }
    if let Some((key, wanted)) = unit
        .required_labels
        .iter()
        .find(|(key, wanted)| host.labels.get(*key) != Some(*wanted))
    {
        return Some(format!("label {key} is not {wanted}"));
    }
    if let Some(peer) = unit.required_peer.as_ref() {
        let one = paths
            .get(&(host.id.clone(), peer.peer_host.clone()))
            .copied()
            .flatten();
        let two = paths
            .get(&(peer.peer_host.clone(), host.id.clone()))
            .copied()
            .flatten();
        let measured = one.or(two);
        match measured {
            Some(rtt) if rtt <= peer.max_round_trip_units => {}
            Some(rtt) => {
                return Some(format!(
                    "measured path {rtt} exceeds {}",
                    peer.max_round_trip_units
                ))
            }
            None => return Some("required path is unmeasured".into()),
        }
    }
    for (dimension, demand) in &unit.demand {
        if *demand == 0 {
            continue;
        }
        if !matches!(host.capacity.get(dimension), Some(Some(_))) {
            return Some(format!("capacity {dimension} is unmeasured"));
        }
        if !matches!(host.pinned_peak.get(dimension), Some(Some(_))) {
            return Some(format!("pinned peak {dimension} is unmeasured"));
        }
    }
    if !unit.loss_by_host.is_empty() && !unit.loss_by_host.contains_key(&host.id) {
        return Some("measured loss response absent on this host".into());
    }
    None
}

/// `A(n, r) = allocatable(n, r) - pinned measured peak(n, r)`.
pub fn contributable(host: &HostObservation, dimension: &str) -> Option<u64> {
    let capacity = host.capacity.get(dimension).copied().flatten()?;
    let pinned = host.pinned_peak.get(dimension).copied().flatten()?;
    Some(capacity.saturating_sub(pinned))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ratio {
    num: u128,
    den: u128,
}

impl Ratio {
    fn new(num: u64, den: u64) -> Option<Self> {
        if den == 0 {
            return None;
        }
        Some(Self {
            num: num as u128,
            den: den as u128,
        })
    }
    fn cmp_value(&self, other: &Self) -> std::cmp::Ordering {
        (self.num * other.den).cmp(&(other.num * self.den))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacementSlot {
    pub unit_id: String,
    pub replica: u32,
    pub host_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllocationReading {
    pub unit_id: String,
    pub host_id: String,
    pub replicas: u64,
}

/// The replica count the solver derived for one unit. It is carried explicitly
/// even when zero: a scale-to-zero result has no slots and cannot be inferred
/// from the slot list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitAllocation {
    pub unit_id: String,
    pub replicas: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacementSolution {
    pub unit_replicas: Vec<UnitAllocation>,
    pub slots: Vec<PlacementSlot>,
    pub counts: Vec<AllocationReading>,
    pub loss_seconds: u64,
    pub balance: Vec<(String, String, u64, u64)>,
    pub canonical: String,
}

impl PlacementSolution {
    pub fn count(&self, unit: &str, host: &str) -> u64 {
        self.counts
            .iter()
            .find(|c| c.unit_id == unit && c.host_id == host)
            .map(|c| c.replicas)
            .unwrap_or(0)
    }
}

/// Resolve the replica count for one unit from its measured inputs. A measured
/// total of zero is a real zero and scales the unit down; a positive total
/// without a positive per-replica capacity is unmeasured and is refused rather
/// than guessed.
fn derive_unit_replicas(unit: &UnitObservation) -> Result<u64, PlacementError> {
    let Some(total) = unit.total_demand else {
        return Ok(unit.replicas);
    };
    if total == 0 {
        return Ok(0);
    }
    let capacity = unit
        .capacity_per_replica
        .filter(|value| *value > 0)
        .ok_or_else(|| PlacementError::Unmeasured {
            unit: unit.id.clone(),
        })?;
    Ok(total.div_ceil(capacity))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Objective {
    loss: u64,
    ratios: Vec<Ratio>,
    slots: Vec<PlacementSlot>,
}

impl Objective {
    fn better_than(&self, other: &Objective) -> bool {
        match self.loss.cmp(&other.loss) {
            std::cmp::Ordering::Less => return true,
            std::cmp::Ordering::Greater => return false,
            std::cmp::Ordering::Equal => {}
        }
        for (a, b) in self.ratios.iter().zip(other.ratios.iter()) {
            match a.cmp_value(b) {
                std::cmp::Ordering::Less => return true,
                std::cmp::Ordering::Greater => return false,
                std::cmp::Ordering::Equal => {}
            }
        }
        match self.ratios.len().cmp(&other.ratios.len()) {
            std::cmp::Ordering::Less => return true,
            std::cmp::Ordering::Greater => return false,
            std::cmp::Ordering::Equal => {}
        }
        // Stable lexicographic order: slots are compared by host id in the
        // order that the search generates them.
        for (a, b) in self.slots.iter().zip(other.slots.iter()) {
            match (
                a.unit_id.cmp(&b.unit_id),
                a.replica.cmp(&b.replica),
                a.host_id.cmp(&b.host_id),
            ) {
                (std::cmp::Ordering::Less, _, _) => return true,
                (std::cmp::Ordering::Greater, _, _) => return false,
                (std::cmp::Ordering::Equal, std::cmp::Ordering::Less, _) => return true,
                (std::cmp::Ordering::Equal, std::cmp::Ordering::Greater, _) => return false,
                (
                    std::cmp::Ordering::Equal,
                    std::cmp::Ordering::Equal,
                    std::cmp::Ordering::Less,
                ) => return true,
                (
                    std::cmp::Ordering::Equal,
                    std::cmp::Ordering::Equal,
                    std::cmp::Ordering::Greater,
                ) => return false,
                _ => {}
            }
        }
        self.slots.len() < other.slots.len()
    }
}

struct SearchState<'a> {
    problem: &'a PlacementProblem,
    host_index: BTreeMap<String, usize>,
    dominant: Vec<String>,
    best: Option<Objective>,
}

pub fn solve(problem: &PlacementProblem) -> Result<PlacementSolution, PlacementError> {
    let mut hosts = problem.hosts.clone();
    hosts.sort_by(|a, b| a.id.cmp(&b.id));
    let mut units = problem.units.clone();
    units.sort_by(|a, b| a.id.cmp(&b.id));
    for unit in &mut units {
        unit.replicas = derive_unit_replicas(unit)?;
    }
    let dominated_problem = PlacementProblem { hosts, units };
    let host_index: BTreeMap<String, usize> = dominated_problem
        .hosts
        .iter()
        .enumerate()
        .map(|(index, host)| (host.id.clone(), index))
        .collect();
    let mut dominant = Vec::new();
    for unit in &dominated_problem.units {
        let dim = if unit.replicas == 0 {
            String::new()
        } else {
            dominant_dimension(unit, &dominated_problem.hosts)?
        };
        dominant.push(dim);
    }
    let mut state = SearchState {
        problem: &dominated_problem,
        host_index,
        dominant,
        best: None,
    };
    let loads: Vec<BTreeMap<String, u64>> = vec![BTreeMap::new(); dominated_problem.hosts.len()];
    let mut slots = Vec::new();
    state.search(0, loads, 0, &mut slots)?;
    let best = state
        .best
        .as_ref()
        .cloned()
        .ok_or_else(|| PlacementError::Infeasible {
            unit: dominated_problem
                .units
                .first()
                .map(|u| u.id.clone())
                .unwrap_or_default(),
        })?;
    let mut counts = Vec::new();
    let mut per_unit: BTreeMap<(&str, &str), u64> = BTreeMap::new();
    for slot in &best.slots {
        *per_unit
            .entry((slot.unit_id.as_str(), slot.host_id.as_str()))
            .or_insert(0) += 1;
    }
    for ((unit, host), replicas) in per_unit {
        counts.push(AllocationReading {
            unit_id: unit.to_string(),
            host_id: host.to_string(),
            replicas,
        });
    }
    let balance = balance_vector(&state, &loads_from_slots(&dominated_problem, &best.slots));
    let unit_replicas = dominated_problem
        .units
        .iter()
        .map(|unit| UnitAllocation {
            unit_id: unit.id.clone(),
            replicas: unit.replicas,
        })
        .collect();
    let solution = PlacementSolution {
        unit_replicas,
        slots: best.slots.clone(),
        counts,
        loss_seconds: best.loss,
        balance,
        canonical: String::new(),
    };
    let canonical = serde_json::to_string(&solution).map_err(|e| {
        PlacementError::InvalidInput(format!("cannot serialize placement solution: {e}"))
    })?;
    Ok(PlacementSolution {
        canonical,
        ..solution
    })
}

fn dominant_dimension(
    unit: &UnitObservation,
    hosts: &[HostObservation],
) -> Result<String, PlacementError> {
    let mut best: Option<(String, Ratio)> = None;
    for (dimension, demand) in &unit.demand {
        if *demand == 0 {
            continue;
        }
        let mut total = 0u64;
        let mut measured = true;
        for host in hosts.iter().filter(|h| unit.feasible_hosts.contains(&h.id)) {
            match contributable(host, dimension) {
                Some(value) => total = total.saturating_add(value),
                None => {
                    measured = false;
                    break;
                }
            }
        }
        if !measured || total == 0 {
            continue;
        }
        let ratio = Ratio::new(*demand, total).ok_or_else(|| {
            PlacementError::InvalidInput(format!("zero total capacity on {dimension}"))
        })?;
        let replace = match &best {
            None => true,
            Some((current_dim, current_ratio)) => match ratio.cmp_value(current_ratio) {
                std::cmp::Ordering::Greater => true,
                std::cmp::Ordering::Equal => dimension < current_dim,
                std::cmp::Ordering::Less => false,
            },
        };
        if replace {
            best = Some((dimension.clone(), ratio));
        }
    }
    best.map(|(dim, _)| dim)
        .ok_or_else(|| PlacementError::Unmeasured {
            unit: unit.id.clone(),
        })
}

impl<'a> SearchState<'a> {
    fn search(
        &mut self,
        unit_idx: usize,
        loads: Vec<BTreeMap<String, u64>>,
        loss_so_far: u64,
        slots: &mut Vec<PlacementSlot>,
    ) -> Result<(), PlacementError> {
        if let Some(best) = &self.best {
            if loss_so_far > best.loss {
                return Ok(());
            }
            if loss_so_far == best.loss {
                let current = self.ratios_for(&loads);
                if self.ratios_worse_than(&current, &best.ratios) {
                    return Ok(());
                }
            }
        }
        if unit_idx == self.problem.units.len() {
            let objective = Objective {
                loss: loss_so_far,
                ratios: self.ratios_for(&loads),
                slots: slots.clone(),
            };
            if self
                .best
                .as_ref()
                .is_none_or(|best| objective.better_than(best))
            {
                self.best = Some(objective);
            }
            return Ok(());
        }
        let unit = self.problem.units[unit_idx].clone();
        if unit.replicas == 0 && unit.pinned_replicas.is_empty() {
            return self.search(unit_idx + 1, loads, loss_so_far, slots);
        }
        let mut feasible: Vec<(usize, HostObservation)> = unit
            .feasible_hosts
            .iter()
            .filter_map(|id| {
                self.host_index
                    .get(id)
                    .map(|index| (*index, self.problem.hosts[*index].clone()))
            })
            .collect();
        feasible.sort_by(|a, b| a.1.id.cmp(&b.1.id));
        if feasible.is_empty() {
            return Err(PlacementError::Infeasible {
                unit: unit.id.clone(),
            });
        }
        let feasible_ids: BTreeSet<&str> = feasible.iter().map(|(_, h)| h.id.as_str()).collect();
        for pinned in unit.pinned_replicas.values() {
            if !feasible_ids.contains(pinned.as_str()) {
                return Err(PlacementError::Infeasible {
                    unit: unit.id.clone(),
                });
            }
        }
        let pinned_count = unit.pinned_replicas.len() as u64;
        if unit.replicas < pinned_count {
            return Err(PlacementError::InvalidInput(format!(
                "unit {} has more pinned replicas than replicas",
                unit.id
            )));
        }
        let base: Vec<u64> = feasible
            .iter()
            .map(|(_, host)| {
                unit.pinned_replicas
                    .values()
                    .filter(|pinned| *pinned == &host.id)
                    .count() as u64
            })
            .collect();
        let free = unit.replicas - pinned_count;
        let mut counts = base.clone();
        self.enumerate(
            unit_idx,
            &unit,
            &feasible,
            &base,
            0,
            free,
            &mut counts,
            &loads,
            loss_so_far,
            slots,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn enumerate(
        &mut self,
        unit_idx: usize,
        unit: &UnitObservation,
        feasible: &[(usize, HostObservation)],
        base: &[u64],
        position: usize,
        remaining: u64,
        counts: &mut [u64],
        loads: &[BTreeMap<String, u64>],
        loss_so_far: u64,
        slots: &mut Vec<PlacementSlot>,
    ) -> Result<(), PlacementError> {
        if position + 1 == feasible.len() {
            counts[position] = base[position] + remaining;
            self.try_counts(unit_idx, unit, feasible, counts, loads, loss_so_far, slots)
        } else {
            // More replicas on an earlier host produce the lexicographically
            // smaller slot vector; enumerate in that order so equal-objective
            // ties keep the first solution.
            for count in (0..=remaining).rev() {
                counts[position] = base[position] + count;
                self.enumerate(
                    unit_idx,
                    unit,
                    feasible,
                    base,
                    position + 1,
                    remaining - count,
                    counts,
                    loads,
                    loss_so_far,
                    slots,
                )?;
            }
            Ok(())
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn try_counts(
        &mut self,
        unit_idx: usize,
        unit: &UnitObservation,
        feasible: &[(usize, HostObservation)],
        counts: &[u64],
        loads: &[BTreeMap<String, u64>],
        loss_so_far: u64,
        slots: &mut Vec<PlacementSlot>,
    ) -> Result<(), PlacementError> {
        let mut added_loss = 0u64;
        let mut next_loads = loads.to_vec();
        for (count, (host_idx, host)) in counts.iter().zip(feasible.iter()) {
            if *count == 0 {
                continue;
            }
            if !unit.loss_by_host.is_empty() {
                added_loss = added_loss.saturating_add(
                    unit.loss_by_host
                        .get(&host.id)
                        .copied()
                        .ok_or_else(|| PlacementError::Unmeasured {
                            unit: unit.id.clone(),
                        })?
                        .saturating_mul(*count),
                );
            }
            let pinned_here = unit
                .pinned_replicas
                .values()
                .filter(|pinned| *pinned == &host.id)
                .count() as u64;
            let movable_count = count.saturating_sub(pinned_here);
            if movable_count == 0 {
                continue;
            }
            for (dimension, demand) in &unit.demand {
                let needed = demand.saturating_mul(movable_count);
                let next = next_loads[*host_idx].get(dimension).copied().unwrap_or(0) + needed;
                if host.exclusive.contains(dimension) {
                    let available = contributable(host, dimension).ok_or_else(|| {
                        PlacementError::Unmeasured {
                            unit: unit.id.clone(),
                        }
                    })?;
                    if next > available {
                        return Ok(());
                    }
                }
                next_loads[*host_idx].insert(dimension.clone(), next);
            }
        }
        let new_len = slots.len();
        let mut free_indices: Vec<u32> = (0..unit.replicas as u32)
            .filter(|index| !unit.pinned_replicas.contains_key(index))
            .collect();
        let mut additions: Vec<(u32, String)> = unit
            .pinned_replicas
            .iter()
            .map(|(replica, host)| (*replica, host.clone()))
            .collect();
        for (count, (_, host)) in counts.iter().zip(feasible.iter()) {
            let pinned_here = unit
                .pinned_replicas
                .values()
                .filter(|pinned| *pinned == &host.id)
                .count() as u64;
            let movable_count = count.saturating_sub(pinned_here);
            for _ in 0..movable_count {
                let Some(replica) = free_indices.first().copied() else {
                    break;
                };
                free_indices.remove(0);
                additions.push((replica, host.id.clone()));
            }
        }
        additions.sort_by_key(|(replica, _)| *replica);
        for (replica, host) in additions {
            slots.push(PlacementSlot {
                unit_id: unit.id.clone(),
                replica,
                host_id: host,
            });
        }
        let result = self.search(unit_idx + 1, next_loads, loss_so_far + added_loss, slots);
        slots.truncate(new_len);
        result
    }

    fn ratios_for(&self, loads: &[BTreeMap<String, u64>]) -> Vec<Ratio> {
        let mut ratios = Vec::new();
        for (host_idx, host) in self.problem.hosts.iter().enumerate() {
            let mut dimensions: BTreeSet<&str> = BTreeSet::new();
            for dim in &self.dominant {
                if !dim.is_empty() {
                    dimensions.insert(dim.as_str());
                }
            }
            for dim in dimensions {
                let Some(available) = contributable(host, dim) else {
                    continue;
                };
                if available == 0 {
                    continue;
                }
                let load = loads[host_idx].get(dim).copied().unwrap_or(0);
                if let Some(ratio) = Ratio::new(load, available) {
                    ratios.push(ratio);
                }
            }
        }
        ratios.sort_by(|a, b| b.cmp_value(a));
        ratios
    }

    fn ratios_worse_than(&self, current: &[Ratio], best: &[Ratio]) -> bool {
        for (a, b) in current.iter().zip(best.iter()) {
            match a.cmp_value(b) {
                std::cmp::Ordering::Greater => return true,
                std::cmp::Ordering::Less => return false,
                std::cmp::Ordering::Equal => {}
            }
        }
        current.len() > best.len()
    }
}

fn loads_from_slots(
    problem: &PlacementProblem,
    slots: &[PlacementSlot],
) -> Vec<BTreeMap<String, u64>> {
    let mut loads = vec![BTreeMap::new(); problem.hosts.len()];
    for slot in slots {
        let Some(unit) = problem.units.iter().find(|u| u.id == slot.unit_id) else {
            continue;
        };
        let Some(host_idx) = problem.hosts.iter().position(|h| h.id == slot.host_id) else {
            continue;
        };
        if unit.pinned_replicas.contains_key(&slot.replica) {
            continue;
        }
        for (dim, demand) in &unit.demand {
            *loads[host_idx].entry(dim.clone()).or_insert(0) += demand;
        }
    }
    loads
}

fn balance_vector(
    state: &SearchState<'_>,
    loads: &[BTreeMap<String, u64>],
) -> Vec<(String, String, u64, u64)> {
    let mut out = Vec::new();
    for (host_idx, host) in state.problem.hosts.iter().enumerate() {
        let dims: BTreeSet<String> = state
            .dominant
            .iter()
            .filter(|dim| !dim.is_empty())
            .cloned()
            .collect();
        for dim in &dims {
            let Some(available) = contributable(host, dim) else {
                continue;
            };
            let load = loads[host_idx].get(dim).copied().unwrap_or(0);
            out.push((host.id.clone(), dim.clone(), load, available));
        }
    }
    out.sort();
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hysteresis {
    pub noise_band: u64,
    pub confirm_samples: u64,
}

impl Hysteresis {
    /// Noise band is the measured spread of a stable series; the confirmation
    /// count is the observed number of event intervals.
    pub fn derive(fluctuations: &[u64], event_times: &[u64]) -> Option<Self> {
        derive_observation_window(event_times)?;
        let high = *fluctuations.iter().max()?;
        let low = *fluctuations.iter().min()?;
        let intervals = event_times.len().saturating_sub(1) as u64;
        Some(Self {
            noise_band: high.saturating_sub(low),
            confirm_samples: intervals.max(1),
        })
    }
}

pub fn plan_reflow(
    previous: &PlacementSolution,
    candidate: &PlacementSolution,
    observed_improvements: &[u64],
    hysteresis: &Hysteresis,
) -> bool {
    if previous.canonical == candidate.canonical {
        return false;
    }
    let clear = observed_improvements
        .iter()
        .filter(|improvement| **improvement > hysteresis.noise_band)
        .count() as u64;
    clear >= hysteresis.confirm_samples
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PodBinding {
    pub unit_id: String,
    pub replica: u32,
    pub host_id: String,
}

pub fn materialize_bindings(solution: &PlacementSolution) -> Vec<PodBinding> {
    let mut bindings: Vec<PodBinding> = solution
        .slots
        .iter()
        .map(|slot| PodBinding {
            unit_id: slot.unit_id.clone(),
            replica: slot.replica,
            host_id: slot.host_id.clone(),
        })
        .collect();
    bindings.sort_by(|a, b| {
        a.unit_id
            .cmp(&b.unit_id)
            .then(a.replica.cmp(&b.replica))
            .then(a.host_id.cmp(&b.host_id))
    });
    bindings
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdmissionLease {
    pub lease_id: String,
    pub demand: BTreeMap<String, u64>,
    pub expires_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmissionOutcome {
    Granted { expires_at: u64 },
    Queued { reason: String },
    Unmeasured { dimension: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeAdmission {
    pub host_id: String,
    pub capacity: BTreeMap<String, Option<u64>>,
    pub pinned_peak: BTreeMap<String, Option<u64>>,
    pub occupied: BTreeMap<String, u64>,
    pub leases: BTreeMap<String, AdmissionLease>,
}

impl NodeAdmission {
    pub fn new(
        host_id: impl Into<String>,
        capacity: BTreeMap<String, Option<u64>>,
        pinned_peak: BTreeMap<String, Option<u64>>,
    ) -> Self {
        Self {
            host_id: host_id.into(),
            capacity,
            pinned_peak,
            occupied: BTreeMap::new(),
            leases: BTreeMap::new(),
        }
    }

    pub fn expire(&mut self, now: u64) {
        let expired: Vec<String> = self
            .leases
            .iter()
            .filter(|(_, lease)| lease.expires_at <= now)
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired {
            self.release(&id);
        }
    }

    /// Try to acquire a node-local lease for one pod/container/process unit.
    /// The only ceiling is the node's measured allocatable capacity; when a
    /// lease is refused the caller queues, never throttles or kills.
    pub fn acquire(
        &mut self,
        lease_id: impl Into<String>,
        demand: &BTreeMap<String, u64>,
        now: u64,
        ttl_secs: u64,
    ) -> AdmissionOutcome {
        self.expire(now);
        let lease_id = lease_id.into();
        if let Some(existing) = self.leases.get(&lease_id) {
            return AdmissionOutcome::Granted {
                expires_at: existing.expires_at,
            };
        }
        for (dimension, amount) in demand {
            if *amount == 0 {
                continue;
            }
            let Some(Some(capacity)) = self.capacity.get(dimension) else {
                return AdmissionOutcome::Unmeasured {
                    dimension: dimension.clone(),
                };
            };
            let Some(Some(pinned)) = self.pinned_peak.get(dimension) else {
                return AdmissionOutcome::Unmeasured {
                    dimension: dimension.clone(),
                };
            };
            let used = self.occupied.get(dimension).copied().unwrap_or(0);
            let limit = capacity.saturating_sub(*pinned);
            if used.saturating_add(*amount) > limit {
                return AdmissionOutcome::Queued {
                    reason: format!(
                        "host {} has {used} used of {limit} available on {dimension}",
                        self.host_id
                    ),
                };
            }
        }
        for (dimension, amount) in demand {
            if *amount > 0 {
                *self.occupied.entry(dimension.clone()).or_insert(0) += *amount;
            }
        }
        let expires_at = now.saturating_add(ttl_secs);
        self.leases.insert(
            lease_id.clone(),
            AdmissionLease {
                lease_id,
                demand: demand.clone(),
                expires_at,
            },
        );
        AdmissionOutcome::Granted { expires_at }
    }

    /// A process spawn enters through the same node-local model; there is no
    /// separate rlimit or cgroup ceiling.
    pub fn acquire_process(
        &mut self,
        process_id: impl Into<String>,
        demand: &BTreeMap<String, u64>,
        now: u64,
        ttl_secs: u64,
    ) -> AdmissionOutcome {
        self.acquire(
            format!("process:{}", process_id.into()),
            demand,
            now,
            ttl_secs,
        )
    }

    pub fn renew(&mut self, lease_id: &str, now: u64, ttl_secs: u64) -> bool {
        if let Some(lease) = self.leases.get_mut(lease_id) {
            lease.expires_at = now.saturating_add(ttl_secs);
            return true;
        }
        false
    }

    pub fn release(&mut self, lease_id: &str) -> bool {
        let Some(lease) = self.leases.remove(lease_id) else {
            return false;
        };
        for (dimension, amount) in lease.demand {
            let remaining = self
                .occupied
                .get(&dimension)
                .copied()
                .unwrap_or(0)
                .saturating_sub(amount);
            self.occupied.insert(dimension, remaining);
        }
        true
    }
}
