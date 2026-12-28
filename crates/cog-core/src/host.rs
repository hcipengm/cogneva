//! 这台机器自己的内存总数，从 `/proc/meminfo` 读。
//!
//! 同一个数有三个消费者，而它们要的是同一件事：**这台节点有多少内存**。安装链
//! 按它算节点的 QoS 预留与驱逐水位（kubespray 清单里的 SSH 探针、K3s agent 首次
//! 启动前的同一个探针），评测闸门按它折算内存地板与绿灯线，构建闸门按它把上限拟合
//! 到这台机器上。三处各写一遍解析，拼法一改就换成一个**另一个数**：把 `MemTotal`
//! 换成 `MemAvailable`、把 `/1024` 换成 `/1024/1024`、或让探针多印一行，另一条路径
//! 就按另一个容量去算。它不会失败、不会少一个读数——只是那些份额不是按这台节点算的。
//!
//! 所以字段名与它的解析都在这里，只此一处；安装器那个 SSH 探针串也由
//! [`MEMINFO_TOTAL_FIELD`] 拼出来，跨 SSH 边界的那份「另一个程序」读的因此也
//! 是同一个字段名。
//!
//! `gate`: `crates/cogneva/tests/a_node_capacity_probe_is_written_once_test.rs` 普查
//! 生产行里出现 `MemTotal:` 的文件，必须恰好是本文件。

use std::path::Path;

/// `/proc/meminfo` 里那一行的字段名，带冒号。
///
/// 带冒号是因为 `/proc/meminfo` 打印的就是 `MemTotal:`，而不带冒号的前缀
/// （`MemTotal`）还会匹配到 `MemTotalFoo` 这类本机并不存在、但别的内核版本可能
/// 多印出来的行。
pub const MEMINFO_TOTAL_FIELD: &str = "MemTotal:";

/// Total memory in KiB, read out of the text of `/proc/meminfo`.
///
/// The one place this host's own memory total is parsed from the kernel.
///
/// `None` when the line is missing or its number does not parse. A caller that
/// cannot read the total has to say so: zero is a number the arithmetic above
/// accepts, and it would mean "this machine has no memory" rather than "the
/// reading did not happen".
pub fn mem_total_kb(meminfo: &str) -> Option<u64> {
    meminfo
        .lines()
        .find_map(|line| line.strip_prefix(MEMINFO_TOTAL_FIELD))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

/// The host's busy share over the span between two reads of the kernel's
/// aggregate cpu accounting, as a fraction of the cores it has.
///
/// The one place this host's own cpu time is parsed, the way
/// [`mem_total_kb`] is for its memory, and for the same reason: what "busy"
/// counts is a definition, not an arithmetic detail, so a second caller cannot
/// spell it differently. `busy` is the total minus `idle` and minus IO wait, on
/// purpose: a host blocked on its disk reads as busy under load average, and
/// that wait is already the io dimension's to report, so charging it here would
/// report one stall twice.
///
/// It is a delta between two cumulative reads rather than a division of one
/// snapshot, so the span is the caller's to state and never a property of when
/// this function was called. A share taken over a sub-second window is the
/// sampler's cadence, not the machine's capacity: on a quiet host it spreads
/// over a factor of four, and on a busy one it reads a full core whenever the
/// window happened to catch a build's fan-out. The alert this share feeds is
/// written against a one-minute mean, so the caller passes a minute's worth of
/// counters.
///
/// `None` when the `cpu` line is missing or unparseable, or when the counters
/// did not advance between the two reads. Zero is a number the bound above
/// accepts, and it would mean "no core is busy" rather than "the reading did
/// not happen"; a divide by zero would be worse than either.
pub fn cpu_busy_share(before: &str, after: &str) -> Option<f64> {
    let (busy_before, total_before) = cpu_seconds(before)?;
    let (busy_after, total_after) = cpu_seconds(after)?;
    let busy = busy_after.checked_sub(busy_before)?;
    let total = total_after.checked_sub(total_before)?;
    if total == 0 {
        return None;
    }
    Some(busy as f64 / total as f64)
}

/// What a node keeps for everything that is not a pod, and when it starts
/// taking memory back from pods.
///
/// K3s ships `--eviction-hard=imagefs.available<5%,nodefs.available<5%`: it
/// replaces the whole flag, so the upstream memory threshold never reaches the
/// kubelet and a node with a full page cache and no free memory evicts nothing
/// -- the kernel reclaims first and pages until it thrashes. The node also
/// starts with `allocatable == capacity` (no reservation at all), so the
/// scheduler is free to fill every byte the host's own processes need. Both
/// facts are the same defect: nothing on the node distinguishes the memory a
/// pod may take from the memory the machine needs to keep running.
///
/// The numbers are derived from the node's own readings rather than chosen:
/// the memory reservation is the documented Kubernetes table for system
/// daemons applied to this node's total, the CPU reservation is that table's
/// per-core rule, and the eviction threshold is 5% of the node -- the same
/// share K3s itself uses for the file-system signals -- with the upstream
/// 100Mi floor so a small node is not left with a threshold that means nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeQos {
    /// Reserved for the non-pod processes, in millicores.
    pub reserved_cpu_milli: u64,
    /// Reserved for the non-pod processes, in MiB.
    pub reserved_memory_mb: u64,
    /// `memory.available` at or below which the kubelet evicts, in MiB.
    pub eviction_memory_mb: u64,
}

/// Memory a node keeps for non-pod processes, from the documented table:
/// 255Mi below 1GiB, then 25% / 20% / 10% / 6% / 2% of the total as the node
/// grows. Rounded up to 100MiB: the reading behind it is a `/proc/meminfo`
/// total, and rounding up never reserves less than the table asks for.
fn reserved_memory_mb(mem_total_mb: u64) -> u64 {
    match mem_total_mb {
        0..=1023 => 255,
        _ => {
            let percent = match mem_total_mb {
                1024..=4095 => 25,
                4096..=16383 => 20,
                16384..=65535 => 10,
                65536..=262143 => 6,
                _ => 2,
            };
            // percent/100 of the total, rounded up to the next 100MiB.
            (mem_total_mb * percent).div_ceil(10_000) * 100
        }
    }
}

/// CPU a node keeps for non-pod processes: 6% of the first core, 1% of the
/// second, 0.5% of the next two, 0.25% of the rest. Millicores are integers,
/// so 0.25% is rounded up to 3m per core and the total to the next 10m.
fn reserved_cpu_milli(cpu_cores: u32) -> u64 {
    let cores = cpu_cores as u64;
    let milli = 60 * cores.min(1)
        + 10 * cores.min(2).saturating_sub(1)
        + 5 * (cores.min(4).saturating_sub(2))
        + 3 * cores.saturating_sub(4);
    milli.div_ceil(10) * 10
}

/// The reservations and eviction threshold this node should run with.
pub fn node_qos(mem_total_mb: u64, cpu_cores: u32) -> NodeQos {
    let share = mem_total_mb.div_ceil(20);
    NodeQos {
        reserved_cpu_milli: reserved_cpu_milli(cpu_cores),
        reserved_memory_mb: reserved_memory_mb(mem_total_mb),
        // Never below the upstream 100Mi default, rounded up like the
        // reservation so both numbers read as deliberate.
        eviction_memory_mb: share.max(100).div_ceil(100) * 100,
    }
}

/// The K3s drop-in directory read by the kubelet at start.
pub const K3S_KUBELET_DROPIN_DIR: &str = "/var/lib/rancher/k3s/agent/etc/kubelet.conf.d";

/// The K3s drop-in that carries the node's QoS settings.
///
/// A drop-in rather than a `kubelet-arg` in `/etc/rancher/k3s/config.yaml`:
/// that file is an operator's and already exists on every node installed
/// before these settings were added, so refusing to overwrite it left every
/// existing node with `allocatable == capacity`. Kubelet merges
/// `kubelet.conf.d/*.conf` in lexical order; `05-` lands after K3s's own
/// `00-k3s-defaults.conf` (which sets only filesystem eviction signals) and
/// before the operator's `10-cli-config.conf`, so an explicit operator setting
/// can still win.
pub const K3S_QOS_DROPIN_FILE: &str = "05-cogneva-qos.conf";

/// The marker every file this binary owns carries. A drop-in with this exact
/// path but without the marker belongs to someone else and is preserved.
pub const K3S_QOS_DROPIN_MARKER: &str = "# Managed by cogneva bootstrap (node QoS).";

/// Render the kubelet configuration drop-in carrying the node's reservations
/// and eviction thresholds.
///
/// Every eviction signal is written out together, including the two K3s
/// already sets and the two inode signals: Kubelet replaces its default map
/// with the one in the config, and a signal left out is silently zero -- an
/// `imagefs` with no threshold is a disk that fills up without the kubelet
/// noticing.
pub fn k3s_qos_dropin_yaml(qos: &NodeQos) -> String {
    format!(
        "{K3S_QOS_DROPIN_MARKER}\napiVersion: kubelet.config.k8s.io/v1beta1\nkind: KubeletConfiguration\nsystemReserved:\n  cpu: \"{}m\"\n  memory: \"{}Mi\"\nevictionHard:\n  memory.available: \"{}Mi\"\n  nodefs.available: \"5%\"\n  imagefs.available: \"5%\"\n  nodefs.inodesFree: \"5%\"\n  imagefs.inodesFree: \"5%\"\n",
        qos.reserved_cpu_milli, qos.reserved_memory_mb, qos.eviction_memory_mb
    )
}

/// What one convergence pass did to a managed host drop-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagedWrite {
    /// The file now holds the desired bytes; a kubelet restart is needed to
    /// load them when the running config predates this write.
    Written,
    /// The file already holds the desired bytes.
    Unchanged,
    /// A file at the same path lacks our marker and differs; it belongs to an
    /// operator and must be preserved.
    Foreign,
}

/// Write a drop-in this platform owns, atomically and durably.
///
/// A foreign file at the same path is never overwritten. Identical bytes are
/// not rewritten so callers can use this as the convergence check; a changed
/// managed file is replaced with an fsynced rename so a crash cannot leave a
/// truncated kubelet config behind.
pub fn write_managed_dropin(path: &Path, content: &str) -> crate::SFResult<ManagedWrite> {
    if let Ok(existing) = std::fs::read_to_string(path) {
        if existing == content {
            return Ok(ManagedWrite::Unchanged);
        }
        if !existing.contains(K3S_QOS_DROPIN_MARKER) {
            return Ok(ManagedWrite::Foreign);
        }
    }
    crate::atomic_write::write_bytes(
        path,
        content.as_bytes(),
        crate::atomic_write::Durability::SurvivesPowerLoss,
    )?;
    Ok(ManagedWrite::Written)
}

/// `(busy, total)` cpu seconds out of the text of the kernel's `cpu` line.
///
/// The first eight fields of the `cpu` line only. The line continues with
/// `guest` and `guest_nice`, which are time already counted inside `user` and
/// `nice`: adding them again would inflate the denominator and read a busy host
/// as a quieter one, on exactly the hosts where the number matters most.
fn cpu_seconds(stat: &str) -> Option<(u64, u64)> {
    let mut fields = stat
        .lines()
        .find(|line| line.split_whitespace().next() == Some("cpu"))?
        .split_whitespace();
    fields.next()?;
    let times: Vec<u64> = fields
        .map(|field| field.parse().ok())
        .collect::<Option<Vec<u64>>>()?;
    if times.len() < 4 {
        return None;
    }
    let idle = times[3];
    let iowait = times.get(4).copied().unwrap_or(0);
    let total: u64 = times.iter().take(8).sum();
    Some((total.saturating_sub(idle).saturating_sub(iowait), total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_total_is_read_out_of_its_own_line() {
        let meminfo = "MemTotal:       65496336 kB\nMemFree:         1234567 kB\n";
        assert_eq!(mem_total_kb(meminfo), Some(65_496_336));
    }

    #[test]
    fn a_missing_or_unreadable_total_is_no_reading_not_zero() {
        assert_eq!(mem_total_kb("MemTotal: 1048576\n"), Some(1_048_576));
        assert_eq!(mem_total_kb("MemTotal:\n"), None);
        assert_eq!(mem_total_kb("MemTotal: lots kB\n"), None);
        assert_eq!(mem_total_kb("MemTotalFoo: 999 kB\n"), None);
    }

    #[test]
    fn the_share_is_a_delta_of_two_reads_minus_idle_and_io_wait() {
        let before = "cpu  100 0 100 800 0 0 0 0\n";
        let after = "cpu  200 0 150 900 50 0 0 0\n";
        // 300 seconds passed, 150 of them busy: the 50 in io wait are the
        // io dimension's to report and are not charged here.
        assert_eq!(cpu_busy_share(before, after), Some(0.5));
    }

    #[test]
    fn a_missing_line_or_still_counters_is_no_reading_not_zero() {
        let before = "cpu  100 0 100 800 0 0 0 0\n";
        assert_eq!(cpu_busy_share(before, before), None);
        assert_eq!(cpu_busy_share(before, "cpu 100 0 100 800\n"), None);
        assert_eq!(cpu_busy_share(before, "intr 12345 0 0 0 0\n"), None);
        assert_eq!(cpu_busy_share(before, "cpu  lots 0 100 800\n"), None);
    }
}
