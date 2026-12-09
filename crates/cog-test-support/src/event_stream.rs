//! 事件流的库形状：几条迁移，读者要的生成列在最后一条里。
//!
//! 两份真库用例（「一次打包花多少钱」与「行与流两个数相等」）原先各抄了一段同样的
//! 应用步骤。抄件之间没有东西比较，只会分开长：一处多读一条迁移，两份就关于两个
//! 形状，而两份都绿。判据在
//! `crates/cogneva/tests/the_fixture_reading_steps_are_written_once_test.rs`。

/// 建出事件流：`117` 建表、`119` 把载荷变成 JSON、`124` 建出读者按名取的生成列。
/// 迁移文件相对本 crate 的落点：一份路径只写一次，抄第二遍时改第一遍不会让第二遍红。
const MIGRATIONS: &str = "../cog-storage/migrations/postgres";

pub async fn event_stream(pool: &sqlx::PgPool) {
    // 这一套可以跟在**已经跑完整条链**的库后面调用（例如读者先 `init_schema` 建好
    // 用量表，再来要事件流）。重放 117 会在 150 已经删掉的列上建索引，所以终态就
    // 什么都不做；尾部的 153／154 仍要补，因为它们可能不在那一条链里。
    let terminal: bool =
        sqlx::query_scalar("SELECT to_regclass('cogneva_event_identity') IS NOT NULL")
            .fetch_one(pool)
            .await
            .unwrap_or(false);
    if terminal {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(MIGRATIONS);
        for file in [
            "153_event_batch_id_column.up.sql",
            "154_change_scope_reads_its_old_spelling.up.sql",
        ] {
            let sql =
                std::fs::read_to_string(dir.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
            sqlx::raw_sql(&sql)
                .execute(pool)
                .await
                .unwrap_or_else(|e| panic!("apply {file}: {e}"));
        }
        return;
    }

    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(MIGRATIONS);
    for file in [
        "117_event_stream.up.sql",
        "119_event_payload_is_json.up.sql",
        // 读者按生成列取 token 与花费；缺这一条，流上那些列名根本不存在。
        "124_event_payload_query_columns.up.sql",
        // 信封现在也写 `session_id`（130 加的列）；写入口按列落，缺这一条 append 就报
        // "column session_id does not exist"。
        "129_event_envelope_position.up.sql",
        "130_event_session_id.up.sql",
        // 143 把按 key 读的属性升成生成列（`redacted_sha256`、`task_rev`、`llm_session`
        // 等）；读这些列的用例（擦除回读、变更账重建）都要它们。
        "143_event_attribute_columns.up.sql",
        // 150 收敛信封（agent_id/task_id/session/workspace），151 把身份搬进
        // `cogneva_event_identity` 并按月分区。写入口先占身份槽再写事实，缺这两条
        // 时 append 报 "relation cogneva_event_identity does not exist"。
        "150_envelope_terminal_shape.up.sql",
        "151_event_stream_partitioned.up.sql",
        // 153 把批号升成生成列：按批读花费的读者按列取，缺它那句查询直接报列不存在。
        "153_event_batch_id_column.up.sql",
        // 154 让身份第二格两代拼写都读，并修 `task_rev` 只认数字 rev——补写投递事实
        // 走的就是这一格；缺它，投递类的写入在夹具里也插不进去。
        "154_change_scope_reads_its_old_spelling.up.sql",
    ] {
        let sql = std::fs::read_to_string(dir.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        sqlx::raw_sql(&sql)
            .execute(pool)
            .await
            .unwrap_or_else(|e| panic!("apply {file}: {e}"));
    }
}
