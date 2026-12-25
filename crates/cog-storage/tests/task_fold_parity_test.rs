//! 服务端与客户端折叠对账：同一组任务事实，服务端读模型与 `eventFold.ts`
//! 折出的行必须逐字段相等。
//!
//! 默认忽略：需要 `COGNEVA_TEST_DATABASE_URL` 指向可丢库，且宿主有 node 22
//! （`--experimental-strip-types`）。变异：改客户端任一折叠字段的命名，本测试红。

use cog_core::{StateBackend, TaskStatus};
use cog_storage::PostgresStateBackend;
use std::io::Write;
use std::process::{Command, Stdio};

const WORKSPACE: &str = "ws-fold-parity";

fn comparable(row: &serde_json::Value) -> serde_json::Value {
    let ts = |key: &str| {
        row.get(key)
            .and_then(|v| v.as_str())
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.timestamp_millis())
    };
    serde_json::json!({
        "id": row.get("id"),
        "status": row.get("status"),
        "retry_not_before": ts("retry_not_before"),
        "started_at": ts("started_at"),
        "agent_id": row.get("agent_id"),
        "error": row.get("error"),
        "error_cause": row.get("error_cause"),
        "result": row.get("result"),
        "lease_owner": row.get("lease_owner"),
        "lease_expires_at": ts("lease_expires_at"),
        "updated_at": ts("updated_at"),
    })
}

#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL and node --experimental-strip-types"]
async fn task_facts_fold_identically_on_server_and_client() {
    let url = cog_test_support::database_url();
    let schema = cog_test_support::own_schema(&url, "task_fold_parity").await;
    let pool = cog_test_support::schema_pool(&url, &schema).await;
    let backend = PostgresStateBackend::new(pool.clone());
    backend.init_schema().await.expect("create task schema");
    cog_test_support::event_stream(&pool).await;
    cog_test_support::clear_task_ledger_for(&pool, WORKSPACE)
        .await
        .expect("clear workspace");

    let mut task = cog_core::Task::new(
        "t-parity-1",
        cog_core::TaskType::DagNode,
        serde_json::json!({"name": "parity"}),
    );
    task.status = TaskStatus::Pending;
    backend
        .dag_set_task(WORKSPACE, "t-parity-1", &task)
        .await
        .expect("write pending task");

    task.status = TaskStatus::Running;
    task.lease_owner = Some("agent-parity".into());
    task.lease_expires_at = Some(chrono::Utc::now() + chrono::Duration::minutes(5));
    task.agent_id = Some("agent-parity".into());
    backend
        .dag_set_task(WORKSPACE, "t-parity-1", &task)
        .await
        .expect("write running task");

    task.status = TaskStatus::Failed;
    task.error = Some("it broke".into());
    task.error_cause = Some(cog_core::UpstreamFailure::ServerError);
    task.result = Some(serde_json::json!({"partial": true}));
    backend
        .dag_set_task(WORKSPACE, "t-parity-1", &task)
        .await
        .expect("write failed task");

    let server = backend
        .dag_get_all_tasks(WORKSPACE)
        .await
        .expect("read server projection");
    let server_rows: Vec<serde_json::Value> = server
        .into_iter()
        .map(|t| serde_json::to_value(t).unwrap())
        .collect();

    let facts: Vec<String> = sqlx::query_scalar(
        "SELECT to_jsonb(e)::text FROM cogneva_event e WHERE workspace = $1 ORDER BY seq",
    )
    .bind(WORKSPACE)
    .fetch_all(&pool)
    .await
    .expect("read facts");
    let facts_json = format!("[{}]", facts.join(","));

    const EVENT_FOLD_TS: &str = include_str!("../../../web/src/store/eventFold.ts");
    let fold_path = std::env::temp_dir().join(format!("fold-parity-{}.ts", std::process::id()));
    std::fs::write(&fold_path, EVENT_FOLD_TS).unwrap();
    let script = std::env::temp_dir().join(format!("fold-parity-{}.mjs", std::process::id()));
    std::fs::write(
        &script,
        "import { readFileSync } from 'node:fs';\n\
         const { foldFacts, EMPTY_TASK_FOLD } = await import(process.argv[2]);\n\
         const facts = JSON.parse(readFileSync(0, 'utf8'));\n\
         process.stdout.write(JSON.stringify(foldFacts(EMPTY_TASK_FOLD, facts).rows));\n",
    )
    .unwrap();
    let mut child = Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&script)
        .arg(&fold_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn node with --experimental-strip-types");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(facts_json.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let _ = std::fs::remove_file(&script);
    let _ = std::fs::remove_file(&fold_path);
    assert!(
        out.status.success(),
        "node fold failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let client_rows: serde_json::Value = serde_json::from_slice(&out.stdout).expect("client rows");
    let client_obj = client_rows.as_object().expect("client rows object");
    assert_eq!(client_obj.len(), server_rows.len(), "row count differs");

    for server_row in &server_rows {
        let id = server_row["id"].as_str().unwrap();
        let client_row = client_obj
            .get(id)
            .unwrap_or_else(|| panic!("client fold missing task {id}"));
        assert_eq!(
            comparable(client_row),
            comparable(server_row),
            "task {id} differs between client fold and server projection\nclient={client_row}\nserver={server_row}"
        );
    }

    cog_test_support::clear_task_ledger_for(&pool, WORKSPACE)
        .await
        .expect("cleanup");
    cog_test_support::drop_schema(&url, &schema).await;
}
