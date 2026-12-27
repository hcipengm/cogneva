//! 交活的那个门：三个入口交出去的形状只在这里拼一次。
//!
//! `/api/v1/tasks` 是唯一收活的地方——对话侧、智能体侧的 `start_task`、A2A 都
//! 该打到它。形状若各拼一份，某一天有一边少一个键，门照样收下，读的人却按入口
//! 分出两套语义。交上去的就是事件流里的那份 [`crate::Task`]：没有 `TaskItem`，
//! 也没有工具自己的一套参数。

use crate::Task;

/// 一份交活的请求体：工作区、它是什么、以及那几行 `Task`。
///
/// `event_id` 不是第四个身份：一次提交的根任务就是它的目标，根任务的 `id`
/// 由提交方给；门按 `tasks.first()` 找它。
pub fn task_door_body(workspace_id: &str, tasks: Vec<Task>) -> serde_json::Value {
    serde_json::json!({
        "workspace_id": workspace_id,
        "intent_kind": "task",
        "tasks": tasks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TaskType;

    /// 门收的就是 `Task`：序列化出来有任务自己的格子，没有第二套行形状。
    #[test]
    fn the_door_takes_the_task_itself() {
        let task = Task::new(
            "t-1",
            TaskType::Custom("platform_agent_task".into()),
            serde_json::json!({"q": 1}),
        )
        .with_cells("到终态", "此刻", "缺的是：接线");
        let body = task_door_body("default", vec![task]);
        assert_eq!(body["workspace_id"], "default");
        assert_eq!(body["intent_kind"], "task");
        let row = &body["tasks"][0];
        assert_eq!(row["id"], "t-1");
        assert_eq!(row["terminal"], "到终态");
        assert_eq!(row["gap"], "缺的是：接线");
    }
}
