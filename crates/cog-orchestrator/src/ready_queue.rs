//! Which ready queue a task belongs on.
//!
//! Almost every task hands its result back over the results stream, so any
//! worker in any deployment can run it: the ready queue is a competing-consumer
//! queue and the DAG state that arbitration needs lives in the shared store.
//!
//! Self-evolution change generation is the exception. It does not put the
//! generated change on the wire — it hands it to the in-process `ChangeSink`
//! fan-out, which writes the `.diff` into *this* process's
//! `self_evolution.change_dir`, and the cycle that scans that directory
//! (`pending_changes`) runs in the same process. A generation task executed by
//! any other worker therefore yields an artifact no reader exists for: the
//! writer writes one directory, the scanner reads another, and the change is
//! lost without anything failing.
//!
//! So placement is decided by who can read the artifact, not by task type
//! alone. [`ready_stream`] carries the tasks whose output travels over the bus;
//! [`process_local_ready_stream`] carries the ones whose output only their own
//! producer can read, and is read only by the deployment that owns the
//! executor role (`self_evolution.executor_enabled`). A queue with no reader is
//! the intended failure mode there: the task waits for the executor to come
//! back instead of being executed where nothing can consume what it produced.

use cog_core::Task;

/// The ready queue every worker deployment reads.
pub fn ready_stream(workspace_id: &str) -> String {
    format!("orchestrator:ready:{workspace_id}")
}

/// The ready queue for tasks whose artifact is only readable by the process
/// that produced it.
pub fn process_local_ready_stream(workspace_id: &str) -> String {
    format!("orchestrator:ready:{workspace_id}:local")
}

/// The ready queue for work that must run before the ordinary queue drains.
///
/// A stream is a first-in-first-out log and a task's place in it is fixed the
/// moment its message is appended: no priority in the graph can overtake a
/// message that is already ahead of it, and the ordinary queue can be
/// arbitrarily deep. Priority therefore has to be expressed as a queue and not
/// as a number: this stream is drained by a consumer whose budget is its own,
/// so a stop-the-line task runs while the ordinary queue is still full instead
/// of waiting for it to empty.
///
/// Read only by the deployment that owns the executor role, for the same reason
/// as [`process_local_ready_stream`]: the artifact of a change-generation task
/// is written into that process's change directory.
pub fn stop_the_line_ready_stream(workspace_id: &str) -> String {
    format!("orchestrator:ready:{workspace_id}:stop-the-line")
}

/// Whether this row travels in the lane that runs ahead of the ordinary queue.
///
/// One definition because the publisher's routing, the consumer's refusal and
/// the ownership gate above all have to agree on it: a row that one of them
/// reads as ordinary and another as stop-the-line is either held out of the
/// lane it was filed for or handed to a queue that cannot pay for it.
pub fn is_stop_the_line(task: &Task) -> bool {
    task.input
        .get(cog_core::INPUT_READY_LANE)
        .and_then(|lane| lane.as_str())
        == Some(cog_core::READY_LANE_STOP_THE_LINE)
}

/// Order the direct runner's candidates by the same priority the ready lanes
/// express: stop-the-line work first, then priority, then age and id so the
/// order is deterministic.
///
/// The runner reads tasks from the graph rather than from the NATS ready
/// streams, so this is where the lane marker has to take effect. Without it a
/// CI repair marked stop-the-line waits behind unrelated ordinary work.
pub fn sort_dispatch_order(tasks: &mut [Task]) {
    tasks.sort_by(|a, b| {
        is_stop_the_line(b)
            .cmp(&is_stop_the_line(a))
            .then_with(|| b.priority.cmp(&a.priority))
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// Whether a task is work the dispatcher may start as a run.
///
/// A row must [`states_what_done_means`], must not be waiting for a design-doc
/// projection, and must not carry a criterion-review refusal. Held rows stay
/// pending and stay on the board, so a kind that files one is visible as work
/// that never starts rather than as work that starts and can never be closed.
///
/// Being held is not a repair, though: a row filed without a criterion stays
/// that way until someone gives it one, and the dispatcher was for a while the
/// only reader that noticed. So the held rows are named where they are counted,
/// and the door that files rows refuses an injected row that states none. A
/// submission path that accepted such a row -- and dropped the criterion its
/// caller had stated -- is how two live rows sat here for a day.
pub fn is_dispatchable_work(task: &Task) -> bool {
    states_what_done_means(task) && crate::task_retirement::retirement_reason(task).is_none()
}

/// Whether the dispatcher is leaving this row alone for want of a criterion.
///
/// The complement of [`is_dispatchable_work`] over the rows that have a body to
/// run, kept as its own name because the two are read by different callers for
/// different reasons: the dispatcher asks the first before it starts a row, and
/// the graph reading asks the second to say how much work is stuck behind it.
pub fn held_for_want_of_a_criterion(task: &Task) -> bool {
    !states_what_done_means(task)
}

/// Whether the row says what would close it.
///
/// Two callers ask this: the dispatcher, before it starts a row, and the graph
/// reading that reports how many rows are held for want of it. The settle passes
/// ask the same question of a row they re-read -- as `acceptance.is_empty()` --
/// but the question is not quite this one: they correct a row rather than
/// dispatch it, so the face-duty half does not apply to them. A work package
/// nobody can close is not work -- it is a row that will complete on the summary
/// the executor writes about itself.
pub fn states_what_done_means(task: &Task) -> bool {
    task.states_how_it_ends()
}

/// 为什么一条活的认领没有被批准。
///
/// 每一种都是给读的人的一句话，不是一个计数：被拒的认领在派工侧是常态（别人先
/// The queue a ready task is published to. One definition, because the
/// publisher and the consumer must answer the same question the same way.
pub fn ready_stream_for(task: &Task, workspace_id: &str) -> String {
    if is_stop_the_line(task) {
        stop_the_line_ready_stream(workspace_id)
    } else if task.is_self_evolution() {
        process_local_ready_stream(workspace_id)
    } else {
        ready_stream(workspace_id)
    }
}

/// Which queue this is, as the label an admission reading carries.
///
/// A closed set of three, derived rather than passed: a label value taken from a
/// caller is a label value that will one day hold a task id, and a series named
/// by a value that changes with the tick is a series per tick.
pub fn stream_kind(stream: &str, workspace_id: &str) -> &'static str {
    if stream == stop_the_line_ready_stream(workspace_id) {
        // 与写出这条通道的输入键同一个拼写：两处各写一遍时，改一处的那天
        // 另一个读者会去找一个再也不出现的东西，而「没找到」不报错。
        cog_core::READY_LANE_STOP_THE_LINE
    } else if stream == process_local_ready_stream(workspace_id) {
        "local"
    } else {
        "shared"
    }
}

/// The queues a deployment consumes. Every worker reads the shared one; only
/// the executor role reads the process-local one.
pub fn consumed_ready_streams(workspace_id: &str, owns_executor_role: bool) -> Vec<String> {
    let mut streams = vec![ready_stream(workspace_id)];
    if owns_executor_role {
        streams.push(process_local_ready_stream(workspace_id));
        streams.push(stop_the_line_ready_stream(workspace_id));
    }
    streams
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::{Task, TaskType};

    fn task(id: &str, ty: TaskType, input: serde_json::Value) -> Task {
        Task::new(id, ty, input)
    }
    #[test]
    fn the_two_queues_are_distinct_and_derived_from_the_workspace() {
        assert_eq!(ready_stream("ws"), "orchestrator:ready:ws");
        assert_eq!(
            process_local_ready_stream("ws"),
            "orchestrator:ready:ws:local"
        );
        assert_ne!(ready_stream("ws"), process_local_ready_stream("ws"));
        assert_eq!(
            stop_the_line_ready_stream("ws"),
            "orchestrator:ready:ws:stop-the-line"
        );
        assert_ne!(ready_stream("ws"), stop_the_line_ready_stream("ws"));
        assert_ne!(
            process_local_ready_stream("ws"),
            stop_the_line_ready_stream("ws")
        );
    }

    /// A task that says it may not wait goes to the lane nothing else uses.
    ///
    /// This is the whole mechanism behind "the red build is repaired first":
    /// the other queue is a first-in-first-out log, so the only way to run
    /// ahead of what is already in it is not to be in it. A task that keeps
    /// travelling on the ordinary queue waits behind every message already
    /// appended, however deep that queue has grown.
    #[test]
    fn a_task_that_may_not_wait_travels_in_its_own_lane() {
        let mut urgent = task(
            "t1",
            TaskType::Custom("ci_hold_fix".into()),
            serde_json::json!({"goal": "make CI green", "evolution_mode": "generate_change"}),
        );
        urgent.input[cog_core::INPUT_READY_LANE] =
            serde_json::json!(cog_core::READY_LANE_STOP_THE_LINE);
        assert_eq!(
            ready_stream_for(&urgent, "ws"),
            stop_the_line_ready_stream("ws"),
            "a stop-the-line task must not queue behind the ordinary generation backlog"
        );
        assert_eq!(
            stream_kind(&ready_stream_for(&urgent, "ws"), "ws"),
            "stop_the_line"
        );

        // The marker is read as a value, not as "any lane": a task naming some
        // other lane keeps the routing it had.
        let mut other = urgent.clone();
        other.input[cog_core::INPUT_READY_LANE] = serde_json::json!("ordinary-ish");
        assert_eq!(
            ready_stream_for(&other, "ws"),
            process_local_ready_stream("ws")
        );
    }

    #[test]
    fn direct_dispatch_serves_stop_the_line_before_older_ordinary_work() {
        let mut ordinary = task(
            "ordinary",
            TaskType::Custom("platform_issue_fix".into()),
            serde_json::json!({"goal": "ordinary work"}),
        );
        ordinary.created_at = chrono::Utc::now() - chrono::Duration::minutes(10);
        let mut urgent = task(
            "urgent",
            TaskType::Custom("ci_hold_fix".into()),
            serde_json::json!({
                "goal": "make CI green",
                cog_core::INPUT_READY_LANE: cog_core::READY_LANE_STOP_THE_LINE,
            }),
        );
        urgent.created_at = chrono::Utc::now();

        let mut candidates = vec![ordinary.clone(), urgent.clone()];
        sort_dispatch_order(&mut candidates);
        assert_eq!(
            candidates
                .iter()
                .map(|task| task.id.as_str())
                .collect::<Vec<_>>(),
            vec!["urgent", "ordinary"]
        );

        let mut second = urgent.clone();
        second.id = "urgent-newer".into();
        second.created_at = chrono::Utc::now() + chrono::Duration::seconds(1);
        let mut candidates = vec![second, urgent, ordinary];
        sort_dispatch_order(&mut candidates);
        assert_eq!(
            candidates
                .iter()
                .map(|task| task.id.as_str())
                .collect::<Vec<_>>(),
            vec!["urgent", "urgent-newer", "ordinary"]
        );
    }

    /// Only the deployment that owns the executor role reads the lane: the
    /// change a stop-the-line repair produces is written into that process's
    /// change directory, exactly like an ordinary generation task's.
    #[test]
    fn only_the_executor_role_reads_the_stop_the_line_lane() {
        let worker = consumed_ready_streams("ws", false);
        assert_eq!(worker, vec![ready_stream("ws")]);
        let executor = consumed_ready_streams("ws", true);
        assert!(executor.contains(&stop_the_line_ready_stream("ws")));
        assert!(executor.contains(&process_local_ready_stream("ws")));
    }

    #[test]
    fn a_change_generation_task_goes_to_the_process_local_queue() {
        let generation = task(
            "t1",
            TaskType::Custom("platform_issue_fix".into()),
            serde_json::json!({"goal": "fix it", "evolution_mode": "generate_change"}),
        );
        assert_eq!(
            ready_stream_for(&generation, "ws"),
            process_local_ready_stream("ws")
        );

        let typed = task(
            "t2",
            TaskType::Custom("self_evolution".into()),
            serde_json::json!({}),
        );
        assert_eq!(
            ready_stream_for(&typed, "ws"),
            process_local_ready_stream("ws")
        );
    }

    #[test]
    fn ordinary_tasks_stay_on_the_shared_queue() {
        let plain = task(
            "t3",
            TaskType::Custom("platform_issue_fix".into()),
            serde_json::json!({"goal": "fix it"}),
        );
        assert_eq!(ready_stream_for(&plain, "ws"), ready_stream("ws"));

        let ported = task(
            "t4",
            TaskType::Custom("platform_issue_fix".into()),
            serde_json::json!({"evolution_mode": "baseline_port"}),
        );
        assert_eq!(ready_stream_for(&ported, "ws"), ready_stream("ws"));
    }

    #[test]
    fn only_the_executor_role_reads_the_process_local_queue() {
        let worker = consumed_ready_streams("ws", false);
        assert_eq!(worker, vec![ready_stream("ws")]);
        assert!(
            !worker.contains(&process_local_ready_stream("ws")),
            "a deployment without the executor role must leave change-generation \
             tasks for the process that can read what they produce"
        );

        let executor = consumed_ready_streams("ws", true);
        assert_eq!(
            executor,
            vec![
                ready_stream("ws"),
                process_local_ready_stream("ws"),
                stop_the_line_ready_stream("ws"),
            ]
        );
    }

    /// 一条不写「怎样算做完」的行不派发。
    ///
    /// 派发它得到的是一次会以执行器自己的总结收尾的运行：按状态取行的视图
    /// 分不出它和一条真修好的。留住的那一半是安全的一半——行仍 pending、仍在
    /// 看板上，于是它读作「从没开始」，而不是「开始了、永远关不掉」。
    #[test]
    fn a_row_that_does_not_say_what_done_means_is_not_dispatched() {
        let mut row = Task::new(
            "work-1",
            cog_core::TaskType::Custom("work".into()),
            serde_json::json!({"goal": "g"}),
        );
        assert!(!is_dispatchable_work(&row), "没有判据的活不该被派发");
        assert!(!states_what_done_means(&row));

        row.add_how_it_ends("账上同一身份的账行落到 landed");
        assert!(states_what_done_means(&row));
        assert!(is_dispatchable_work(&row));
    }
}
