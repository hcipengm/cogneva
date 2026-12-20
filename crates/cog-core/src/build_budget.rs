//! Single source of truth for source-build Cargo parallelism and peak-memory
//! calibration shared by the meta-bootstrap and the site-image supply Job.
//!
//! The executable copy of the algorithm is the shell wrapper rendered by
//! [`render_run_wrapper`]. Both callers run exactly that rendered snippet:
//! the site Job runs it inside its container (cgroup memory sampling), and
//! bootstrap runs it on the host (process-tree `RssAnon` sampling). Rust only
//! renders the wrapper and carries test vectors; it does not maintain a second
//! jobs-calculation implementation.
//!
//! State files live under a per-node directory shared by both callers:
//! - host path: `/var/lib/cogneva-buildah/cargo-budget`
//! - site Job container path: `/var/lib/containers/cargo-budget`
//!   (the Job mounts host `/var/lib/cogneva-buildah` at `/var/lib/containers`).
//!
//! Files:
//! - `per-job-bytes`: measured anonymous memory peak per Cargo job (bytes);
//! - `attempt-jobs`: jobs used by an in-flight/last-killed build (left behind
//!   only when the build was killed/OOM; consumed on the next start);
//! - `jobs-cap`: learned upper bound after a killed attempt;
//! - `unfit`: node-level marker written only when this run observed a cgroup
//!   OOM kill at one job, recording the node boot id and memory budget that
//!   produced that measurement. A marker whose boot id or budget no longer
//!   matches the node is stale evidence and is discarded before the build;
//!   a signal kill without an OOM counter change is not measured as OOM and
//!   never marks the node unfit.
//!
//! Exit code 86 (`UNFIT_EXIT_CODE`) means the node is unfit for source-build;
//! callers treat it as "this path is unavailable", not as an ordinary build
//! failure to retry blindly.

/// Host-side state directory shared by bootstrap and site build Jobs.
// cap: fixed — protocol state path shared by host bootstrap and site Job hostPath mount
pub const HOST_STATE_DIR: &str = "/var/lib/cogneva-buildah/cargo-budget";
/// Site Job container-side view of the same directory.
// cap: fixed — protocol state path; host `/var/lib/cogneva-buildah` is mounted at `/var/lib/containers`
pub const CONTAINER_STATE_DIR: &str = "/var/lib/containers/cargo-budget";

pub const PER_JOB_FILE: &str = "per-job-bytes";
pub const ATTEMPT_FILE: &str = "attempt-jobs";
pub const CAP_FILE: &str = "jobs-cap";
pub const UNFIT_FILE: &str = "unfit";

/// Exit code used when the wrapper refuses to build because this node is
/// marked unfit (a single-job build was killed/OOM).
// cap: fixed — protocol exit code between the rendered wrapper and both callers
pub const UNFIT_EXIT_CODE: u8 = 86;

/// Which memory source the wrapper's sampler reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SamplingMode {
    /// Whole container cgroup (`memory.stat`), used by the site Job.
    Cgroup,
    /// Build process tree `RssAnon` from `/proc`, used by host bootstrap.
    ProcessTree,
}

/// Render the one executable build-budget wrapper. `command` is executed with
/// `sh -c` in the background so the wrapper can sample peak memory and detect
/// OOM/signal termination; `CARGO_BUILD_JOBS` is exported for the command.
/// The command string may reference `$CARGO_BUILD_JOBS`.
pub fn render_run_wrapper(state_dir: &str, sampling: SamplingMode, command: &str) -> String {
    let state = shell_quote(state_dir);
    let cmd = shell_quote(command);
    let mode = match sampling {
        SamplingMode::Cgroup => "cgroup",
        SamplingMode::ProcessTree => "process",
    };
    let template = r#"set -eu
state_dir=__STATE_DIR__
sample_mode=__SAMPLE_MODE__
unfit_code=__UNFIT_CODE__
per_job_file="$state_dir/__PER_JOB_FILE__"
attempt_file="$state_dir/__ATTEMPT_FILE__"
cap_file="$state_dir/__CAP_FILE__"
unfit_file="$state_dir/__UNFIT_FILE__"
mkdir -p "$state_dir"

read_uint() {
    if [ ! -r "$1" ]; then echo 0; return; fi
    v="$(cat "$1" 2>/dev/null || true)"
    case "$v" in ''|*[!0-9]*) echo 0 ;; *) echo "$v" ;; esac
}
write_uint() {
    tmp="$1.tmp.$$"
    if printf '%s\n' "$2" > "$tmp" 2>/dev/null && mv "$tmp" "$1" 2>/dev/null; then :; else rm -f "$tmp" 2>/dev/null || true; fi
}

boot_id="$(cat /proc/sys/kernel/random/boot_id 2>/dev/null || true)"

# Locate this process's cgroup directory (v2 unified or v1 memory/cpu).
cgroup_v2="$(awk -F: '$1=="0" && $2=="" {print $3}' /proc/self/cgroup 2>/dev/null | head -1)"
cgroup_mem="$(awk -F: '$2=="memory" {print $3}' /proc/self/cgroup 2>/dev/null | head -1)"
cgroup_cpu="$(awk -F: '$2=="cpu" {print $3}' /proc/self/cgroup 2>/dev/null | head -1)"
cgroup_dir=""
if [ -n "$cgroup_v2" ] && [ -d "/sys/fs/cgroup${cgroup_v2}" ]; then
    cgroup_dir="/sys/fs/cgroup${cgroup_v2}"
elif [ -n "$cgroup_mem" ] && [ -d "/sys/fs/cgroup/memory${cgroup_mem}" ]; then
    cgroup_dir="/sys/fs/cgroup/memory${cgroup_mem}"
fi

# Memory budget: smaller of this cgroup's memory.max/limit and host MemAvailable.
mem_budget_bytes=""
for limit_file in "${cgroup_dir:+$cgroup_dir/memory.max}" /sys/fs/cgroup/memory.max "${cgroup_dir:+$cgroup_dir/memory.limit_in_bytes}" /sys/fs/cgroup/memory/memory.limit_in_bytes; do
    [ -n "$limit_file" ] && [ -r "$limit_file" ] || continue
    v="$(cat "$limit_file" 2>/dev/null || true)"
    case "$v" in ''|max|*[!0-9]*) ;; *) if [ "$v" -gt 0 ]; then mem_budget_bytes="$v"; break; fi ;; esac
done
avail_kb="$(awk '/^MemAvailable:/{print $2; exit}' /proc/meminfo 2>/dev/null || true)"
case "$avail_kb" in
    ''|*[!0-9]*) ;;
    *) avail_bytes=$((avail_kb * 1024)); if [ -z "$mem_budget_bytes" ] || [ "$avail_bytes" -lt "$mem_budget_bytes" ]; then mem_budget_bytes="$avail_bytes"; fi ;;
esac

# An unfit marker is evidence from one measured OOM kill, not a permanent
# label: it is current only on the same node boot and while the memory budget
# is no larger than the budget that failed. A legacy or mismatched marker is
# discarded so the next build measures this node again.
if [ -f "$unfit_file" ]; then
    u_evidence=""; u_boot=""; u_budget=""
    while IFS='=' read -r u_key u_value; do
        case "$u_key" in
            evidence) u_evidence="$u_value" ;;
            boot_id) u_boot="$u_value" ;;
            mem_budget_bytes) u_budget="$u_value" ;;
        esac
    done < "$unfit_file"
    unfit_current=0
    if [ "$u_evidence" = "oom_kill" ] && [ -n "$u_boot" ] && [ "$u_boot" = "$boot_id" ]; then
        case "$u_budget" in
            ''|*[!0-9]*) ;;
            *)
                if [ "$u_budget" -gt 0 ]; then
                    if [ -z "$mem_budget_bytes" ] || [ "$mem_budget_bytes" -le "$u_budget" ]; then
                        unfit_current=1
                    fi
                fi
                ;;
        esac
    fi
    if [ "$unfit_current" = "1" ]; then
        cat "$unfit_file" >&2 2>/dev/null || true
        echo "cogneva-build-budget: node marked unfit for source build" >&2
        exit "$unfit_code"
    fi
    echo "cogneva-build-budget: discarding unfit marker whose evidence no longer matches this node" >&2
    rm -f "$unfit_file" 2>/dev/null || true
fi

# CPU width: nproc, narrowed by cgroup CPU quota (v2 cpu.max or v1 quota/period).
cpu_jobs="$(nproc 2>/dev/null || echo 1)"
case "$cpu_jobs" in ''|*[!0-9]*) cpu_jobs=1 ;; esac
for cpu_file in "${cgroup_dir:+$cgroup_dir/cpu.max}" /sys/fs/cgroup/cpu.max; do
    [ -n "$cpu_file" ] && [ -r "$cpu_file" ] || continue
    set -- $(cat "$cpu_file" 2>/dev/null || true)
    if [ "${1:-max}" != "max" ] && [ "${2:-0}" -gt 0 ] 2>/dev/null; then
        cpu_jobs=$(( ($1 + $2 - 1) / $2 ))
    fi
    break
done
if [ -n "$cgroup_cpu" ]; then
    quota_f="/sys/fs/cgroup/cpu${cgroup_cpu}/cpu.cfs_quota_us"
    period_f="/sys/fs/cgroup/cpu${cgroup_cpu}/cpu.cfs_period_us"
    if [ -r "$quota_f" ] && [ -r "$period_f" ]; then
        q="$(cat "$quota_f" 2>/dev/null || true)"; p="$(cat "$period_f" 2>/dev/null || true)"
        case "$q$p" in ''|*[!0-9]*) ;; *) if [ "${q:-0}" -gt 0 ] && [ "${p:-0}" -gt 0 ]; then cpu_jobs=$(( (q + p - 1) / p )); fi ;; esac
    fi
fi
[ "$cpu_jobs" -lt 1 ] && cpu_jobs=1

per_job="$(read_uint "$per_job_file")"
cap="$(read_uint "$cap_file")"

# Consume a leftover attempt from a killed build: lower a learned cap above one
# job. A leftover attempt=1 is not proof of OOM on this run (the previous
# wrapper may have been terminated externally), so it never marks the node
# unfit; only an OOM kill observed in this wrapper's own run does.
if [ -r "$attempt_file" ]; then
    attempt="$(read_uint "$attempt_file")"
    rm -f "$attempt_file" 2>/dev/null || true
    if [ "$attempt" -gt 1 ]; then
        new_cap=$((attempt - 1))
        if [ "$cap" -le 0 ] || [ "$new_cap" -lt "$cap" ]; then
            cap="$new_cap"
            write_uint "$cap_file" "$cap"
        fi
    elif [ "$attempt" -eq 1 ]; then
        echo "cogneva-build-budget: ignoring leftover attempt=1; no OOM was observed by this run" >&2
    fi
fi

cargo_jobs=1
if [ "$per_job" -gt 0 ] && [ -n "$mem_budget_bytes" ] && [ "$mem_budget_bytes" -gt 0 ]; then
    cargo_jobs=$((mem_budget_bytes / per_job))
fi
[ "$cargo_jobs" -lt 1 ] && cargo_jobs=1
[ "$cargo_jobs" -gt "$cpu_jobs" ] && cargo_jobs="$cpu_jobs"
[ "$cargo_jobs" -lt 1 ] && cargo_jobs=1
if [ "$cap" -gt 0 ] && [ "$cargo_jobs" -gt "$cap" ]; then cargo_jobs="$cap"; fi
[ "$cargo_jobs" -lt 1 ] && cargo_jobs=1

sample_cgroup_anon() {
    [ -n "$cgroup_dir" ] && [ -r "$cgroup_dir/memory.stat" ] || { echo 0; return; }
    awk 'BEGIN{a=0;t=0;r=0} $1=="anon"{a=$2} $1=="total_rss"{t=$2} $1=="rss"{r=$2} END{print (a>0?a:(t>0?t:r))+0}' "$cgroup_dir/memory.stat" 2>/dev/null || echo 0
}
cgroup_oom_kills() {
    [ -n "$cgroup_dir" ] && [ -r "$cgroup_dir/memory.events" ] || { echo 0; return; }
    awk 'BEGIN{v=0} $1=="oom_kill"{v=$2; exit} END{print v}' "$cgroup_dir/memory.events" 2>/dev/null || echo 0
}
tree_anon() {
    root="$1"
    total=0
    stack="$root"
    while [ -n "$stack" ]; do
        next=""
        for pid in $stack; do
            [ -r "/proc/$pid/status" ] || continue
            rss="$(awk '/^RssAnon:/{print $2*1024; exit}' "/proc/$pid/status" 2>/dev/null || true)"
            case "$rss" in ''|*[!0-9]*) rss=0 ;; esac
            total=$((total + rss))
            kids="$(cat "/proc/$pid/task/$pid/children" 2>/dev/null || true)"
            if [ -z "$kids" ]; then
                for pdir in /proc/[0-9]*; do
                    p="${pdir#/proc/}"
                    [ -r "$pdir/status" ] || continue
                    ppid="$(awk '/^PPid:/{print $2; exit}' "$pdir/status" 2>/dev/null || true)"
                    if [ "$ppid" = "$pid" ]; then kids="$kids $p"; fi
                done
            fi
            next="$next $kids"
        done
        stack="$next"
    done
    echo "$total"
}
sample_peak() {
    if [ "$sample_mode" = "cgroup" ]; then
        v="$(sample_cgroup_anon 2>/dev/null || echo 0)"
        case "$v" in ''|*[!0-9]*) v=0 ;; esac
        if [ "$v" -gt 0 ]; then echo "$v"; return; fi
    fi
    tree_anon "$build_pid" 2>/dev/null || echo 0
}

peak_file="$state_dir/.peak-$$"
peak_tmp="$state_dir/.peak-$$.tmp"
rm -f "$peak_file" "$peak_tmp" 2>/dev/null || true
export CARGO_BUILD_JOBS="$cargo_jobs"
write_uint "$attempt_file" "$cargo_jobs"

build_cmd=__BUILD_CMD__
oom_before="$(cgroup_oom_kills 2>/dev/null || echo 0)"
sh -c "$build_cmd" &
build_pid=$!
(
    max_anon=0
    while :; do
        v="$(sample_peak 2>/dev/null || echo 0)"
        case "$v" in ''|*[!0-9]*) v=0 ;; esac
        if [ "$v" -gt "$max_anon" ]; then
            max_anon="$v"
            printf '%s\n' "$max_anon" > "$peak_tmp" 2>/dev/null && mv "$peak_tmp" "$peak_file" 2>/dev/null || true
        fi
        sleep 0.2
    done
) &
sampler=$!
set +e
wait "$build_pid"
build_status=$?
set -e
kill "$sampler" 2>/dev/null || true
wait "$sampler" 2>/dev/null || true
oom_after="$(cgroup_oom_kills 2>/dev/null || echo 0)"
peak="$(read_uint "$peak_file")"
rm -f "$peak_file" "$peak_tmp" 2>/dev/null || true

oom_killed=0
if [ "$oom_after" -gt "$oom_before" ] 2>/dev/null; then oom_killed=1; fi
killed=0
if [ "$oom_killed" = "1" ]; then killed=1; fi
if [ "$build_status" -gt 128 ]; then killed=1; fi
if [ "$killed" = "1" ]; then
    if [ "$oom_killed" != "1" ]; then
        rm -f "$attempt_file" 2>/dev/null || true
        echo "cogneva-build-budget: build terminated by signal $build_status without an OOM counter change; not marking node unfit" >&2
        if [ "$build_status" -eq 0 ]; then exit 1; fi
        exit "$build_status"
    fi
    if [ "$cargo_jobs" -le 1 ]; then
        rm -f "$attempt_file" 2>/dev/null || true
        {
            printf '%s\n' "evidence=oom_kill"
            printf 'boot_id=%s\n' "$boot_id"
            printf 'mem_budget_bytes=%s\n' "${mem_budget_bytes:-0}"
            printf 'peak=%s\n' "$peak"
        } > "$unfit_file" 2>/dev/null || true
        echo "cogneva-build-budget: single-job build OOM-killed; marking node unfit" >&2
        exit "$unfit_code"
    fi
    echo "cogneva-build-budget: build OOM-killed at jobs=$cargo_jobs; next attempt lowers cap" >&2
    if [ "$build_status" -eq 0 ]; then exit 1; fi
    exit "$build_status"
fi

# Normal finish (success or non-OOM compile failure): clear the attempt mark.
rm -f "$attempt_file" 2>/dev/null || true
if [ "$build_status" -eq 0 ]; then
    if [ "$peak" -gt 0 ]; then
        observed=$(( (peak + cargo_jobs - 1) / cargo_jobs ))
        if [ "$observed" -gt "$per_job" ]; then
            per_job="$observed"
            write_uint "$per_job_file" "$per_job"
        fi
    else
        echo "cogneva-build-budget: peak unavailable; per-job not updated" >&2
    fi
fi
exit "$build_status"
"#;
    template
        .replace("__STATE_DIR__", &state)
        .replace("__SAMPLE_MODE__", &format!("'{}'", mode))
        .replace("__UNFIT_CODE__", &UNFIT_EXIT_CODE.to_string())
        .replace("__PER_JOB_FILE__", PER_JOB_FILE)
        .replace("__ATTEMPT_FILE__", ATTEMPT_FILE)
        .replace("__CAP_FILE__", CAP_FILE)
        .replace("__UNFIT_FILE__", UNFIT_FILE)
        .replace("__BUILD_CMD__", &cmd)
}

/// Shell-single-quote one value for safe interpolation into the wrapper.
pub fn shell_quote(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

/// Pure preview of the wrapper's jobs choice (for validation and shared test
/// vectors). Runtime authority is the rendered shell wrapper.
pub fn jobs_for(mem_budget_bytes: Option<u64>, cpu_jobs: u64, per_job_bytes: u64, cap: u64) -> u32 {
    let cpu = cpu_jobs.max(1);
    let mut jobs = 1u64;
    if let Some(budget) = mem_budget_bytes.filter(|b| *b > 0) {
        if let Some(per_job) = std::num::NonZeroU64::new(per_job_bytes) {
            jobs = budget.checked_div(per_job.get()).unwrap_or(0);
        }
    }
    jobs = jobs.max(1).min(cpu);
    if cap > 0 {
        jobs = jobs.min(cap);
    }
    jobs.max(1) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_names_are_the_shared_protocol() {
        assert_eq!(HOST_STATE_DIR, "/var/lib/cogneva-buildah/cargo-budget");
        assert_eq!(CONTAINER_STATE_DIR, "/var/lib/containers/cargo-budget");
        assert_eq!(PER_JOB_FILE, "per-job-bytes");
        assert_eq!(ATTEMPT_FILE, "attempt-jobs");
        assert_eq!(CAP_FILE, "jobs-cap");
        assert_eq!(UNFIT_FILE, "unfit");
    }

    #[test]
    fn jobs_test_vectors_match_the_shared_rule() {
        assert_eq!(
            jobs_for(None, 8, 0, 0),
            1,
            "first build calibrates at 1 job"
        );
        assert_eq!(jobs_for(Some(4 << 30), 8, 1 << 30, 0), 4);
        assert_eq!(jobs_for(Some(4 << 30), 2, 1 << 30, 0), 2, "cpu caps jobs");
        assert_eq!(
            jobs_for(Some(4 << 30), 8, 1 << 30, 2),
            2,
            "learned cap wins"
        );
        assert_eq!(
            jobs_for(Some(1 << 30), 8, 2 << 30, 0),
            1,
            "below one job stays 1"
        );
    }

    #[test]
    fn wrapper_uses_the_shared_state_and_both_sampling_modes() {
        let cgroup = render_run_wrapper(
            CONTAINER_STATE_DIR,
            SamplingMode::Cgroup,
            "buildah bud --build-arg CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS .",
        );
        assert!(cgroup.contains(CONTAINER_STATE_DIR));
        assert!(cgroup.contains(PER_JOB_FILE));
        assert!(cgroup.contains(ATTEMPT_FILE));
        assert!(cgroup.contains(CAP_FILE));
        assert!(cgroup.contains(UNFIT_FILE));
        assert!(cgroup.contains("sample_mode='cgroup'"));
        assert!(cgroup.contains("memory.stat"));
        assert!(cgroup.contains("exit \"$unfit_code\""));
        let host = render_run_wrapper(HOST_STATE_DIR, SamplingMode::ProcessTree, "true");
        assert!(host.contains(HOST_STATE_DIR));
        assert!(host.contains("sample_mode='process'"));
        assert!(host.contains("RssAnon:"));
    }

    #[test]
    fn shell_quote_handles_single_quotes() {
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
    }

    #[cfg(unix)]
    #[test]
    fn rendered_wrapper_is_valid_sh_and_honours_unfit_marker() {
        let dir = std::env::temp_dir().join(format!(
            "cogneva-build-budget-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let state = dir.to_string_lossy().to_string();
        let script = render_run_wrapper(&state, SamplingMode::ProcessTree, "true");
        let script_path = dir.join("wrapper.sh");
        std::fs::write(&script_path, &script).unwrap();
        let syntax = std::process::Command::new("sh")
            .args(["-n", script_path.to_str().unwrap()])
            .status()
            .unwrap();
        assert!(syntax.success(), "rendered wrapper must be valid sh");
        // A normal successful command clears attempt and leaves no unfit mark.
        let ran = std::process::Command::new("sh")
            .args(["-c", &script])
            .status()
            .unwrap();
        assert!(ran.success());
        assert!(!dir.join(UNFIT_FILE).exists());
        assert!(!dir.join(ATTEMPT_FILE).exists());
        // A current node-level unfit marker (observed OOM on this boot with at
        // least this memory budget) refuses before running the command.
        let marker = dir.join("command-ran");
        let boot_id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .unwrap_or_default()
            .trim()
            .to_string();
        let valid = format!(
            "evidence=oom_kill\nboot_id={boot_id}\nmem_budget_bytes=999999999999999999\npeak=1\n"
        );
        std::fs::write(dir.join(UNFIT_FILE), &valid).unwrap();
        let refused = std::process::Command::new("sh")
            .args([
                "-c",
                &render_run_wrapper(
                    &state,
                    SamplingMode::ProcessTree,
                    &format!("touch {}", marker.display()),
                ),
            ])
            .status()
            .unwrap();
        assert_eq!(refused.code(), Some(UNFIT_EXIT_CODE as i32));
        assert!(!marker.exists());
        // A legacy marker without measured evidence is discarded instead of
        // refusing: it may have been written from a stale attempt file.
        std::fs::write(dir.join(UNFIT_FILE), "single-job killed\n").unwrap();
        let legacy = std::process::Command::new("sh")
            .args([
                "-c",
                &render_run_wrapper(
                    &state,
                    SamplingMode::ProcessTree,
                    &format!("touch {}", marker.display()),
                ),
            ])
            .status()
            .unwrap();
        assert!(legacy.success());
        assert!(marker.exists());
        assert!(!dir.join(UNFIT_FILE).exists());
        // A leftover attempt=1 from an externally terminated run does not mark
        // this node unfit and does not block the command.
        let _ = std::fs::remove_file(&marker);
        std::fs::write(dir.join(ATTEMPT_FILE), "1\n").unwrap();
        let leftover = std::process::Command::new("sh")
            .args([
                "-c",
                &render_run_wrapper(
                    &state,
                    SamplingMode::ProcessTree,
                    &format!("touch {}", marker.display()),
                ),
            ])
            .status()
            .unwrap();
        assert!(leftover.success());
        assert!(marker.exists());
        assert!(!dir.join(UNFIT_FILE).exists());
        // A signal termination without an OOM counter change is not measured
        // as OOM: it must not leave a node-unfit marker.
        let signalled = std::process::Command::new("sh")
            .args([
                "-c",
                &render_run_wrapper(&state, SamplingMode::ProcessTree, "kill -9 $$"),
            ])
            .status()
            .unwrap();
        assert!(!signalled.success());
        assert!(!dir.join(UNFIT_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
