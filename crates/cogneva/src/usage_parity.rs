//! `cogneva usage-parity [hours]`：同一段窗口里，用量行与事件流各读出什么。
//!
//! 停写行之前要盯的那一格：两侧的条数、token、钱逐项相等，才能把行降成投影。
//! 任何一项不等就把差额印出来，不做「差不多」的判断。
//!
//! 窗口的右端是行那一侧的最后一条，不是 `NOW()`：停写行之后行不再增长，按现在取窗
//! 会把「流上多出来的新调用」永远算成差额——闸门从此恒红，也就不再是闸门。

/// 这一份源码本身，给「窗口由谁定」那条判据读。
// 只被本文件的测试读：判「窗口按 MAX(ts) 切、按身份联结」读的是这份源码文本。
#[cfg(test)]
const SOURCE: &str = include_str!("usage_parity.rs");

/// `delta` 的三项是不是都为零：停写行的闸门只看这一句，不做「差不多」。
fn parity_is_zero(delta: (i64, i64, i64)) -> bool {
    delta == (0, 0, 0)
}

pub async fn run_from_env() -> Result<(), Box<dyn std::error::Error>> {
    // `--require-zero`：把这一格当闸门用（停写行之前那一段要能说「零」而不只是印「零」）。
    // 不带它时行为不变：印出差额、退 0。
    let mut require_zero = false;
    let mut hours_arg: Option<String> = None;
    let mut after = false;
    for arg in std::env::args().skip(1) {
        if !after {
            after = arg == "usage-parity";
            continue;
        }
        if arg == "--require-zero" {
            require_zero = true;
            continue;
        }
        if hours_arg.is_none() {
            hours_arg = Some(arg);
        }
    }
    let hours: i64 = hours_arg
        .map(|raw| raw.parse())
        .transpose()
        .map_err(|_| "hours must be a whole number")?
        .unwrap_or(24);
    let url = std::env::var(cog_core::env::DATABASE_URL)
        .map_err(|_| "set COGNEVA_DATABASE_URL to the database holding both sides")?;
    let pool = sqlx::PgPool::connect(&url).await?;
    // 窗口的右端是**行那一侧最后一条**，不是 NOW()：停写行之后行不再增长，按 NOW()
    // 取窗会让「流上多出来的新调用」永远算成差额，这个闸门从此恒红、也就不再是闸门。
    // 取行自己的最后一刻，两侧比较的是「行还能看见的那段」，停写前后语义不变。
    let edge: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT MAX(ts) FROM gateway_llm_usage")
            .fetch_one(&pool)
            .await?;
    let Some(edge) = edge else {
        println!("hours\t{hours}");
        println!("rows\tcalls=0 tokens=0 cost=0（行表是空的：没有可比的那一段）");
        println!("stream\t（不读：没有窗口）");
        println!("delta\tcalls=0 tokens=0 cost=0");
        return Ok(());
    };
    let (rows_count, rows_tokens, rows_cost): (i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*)::BIGINT, \
                COALESCE(SUM(tokens_input + tokens_output), 0)::BIGINT, \
                COALESCE(SUM(cost_micros), 0)::BIGINT \
           FROM gateway_llm_usage \
          WHERE ts > $1::timestamptz - make_interval(hours => $2) AND ts <= $1",
    )
    .bind(edge)
    .bind(hours as i32)
    .fetch_one(&pool)
    .await?;
    // 事件流那侧的载荷在 `attributes` 里，不是表上的列：`llm_call` 的事实一直只有
    // 那一格（`LlmCall` 序列化后的键）。按列查会报 `column "input_tokens" does not
    // exist`——2026-11-27 在真库上实测到的形状，工具因此一次也没跑成。
    // 流那一侧按**同一批调用**取，不按时间再切一刀：两侧各自的时间戳来自不同的
    // 时钟读数（行是落行的 ts，事件是调用那一刻的 at，实测差几十毫秒），按时间窗
    // 取会在窗口右端把真存在的一笔读成「流上缺了」。键就是行 id 派生出的调用身份
    // （`row:<id>`），同一笔调用两条路写的是同一个键。
    let (stream_count, stream_tokens, stream_cost): (i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*)::BIGINT, \
                COALESCE(SUM(COALESCE(e.attr_input_tokens::bigint, 0) \
                           + COALESCE(e.attr_output_tokens::bigint, 0)), 0)::BIGINT, \
                COALESCE(SUM(COALESCE(e.attr_cost_micros::bigint, 0)), 0)::BIGINT \
           FROM cogneva_event e \
           JOIN gateway_llm_usage r ON e.idempotency_key = 'row:' || r.id::text \
          WHERE e.kind = 'llm_call' \
            AND r.ts > $1::timestamptz - make_interval(hours => $2) AND r.ts <= $1",
    )
    .bind(edge)
    .bind(hours as i32)
    .fetch_one(&pool)
    .await?;
    println!("hours\t{hours}");
    println!("rows\tcalls={rows_count} tokens={rows_tokens} cost={rows_cost}");
    println!("stream\tcalls={stream_count} tokens={stream_tokens} cost={stream_cost}");
    let delta = (
        stream_count - rows_count,
        stream_tokens - rows_tokens,
        stream_cost - rows_cost,
    );
    println!(
        "delta\tcalls={} tokens={} cost={}",
        delta.0, delta.1, delta.2
    );
    if require_zero && !parity_is_zero(delta) {
        std::process::exit(2);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{parity_is_zero, SOURCE};

    /// 窗口由行那一侧的最后一条定，不按 `NOW()`：判的是源码里那两处绑定。
    /// 按 `NOW()` 取窗的那一版在停写行之后恒红，这条判据长在那一刻之前。
    #[test]
    fn both_sides_are_windowed_by_the_last_row_not_by_now() {
        assert!(
            SOURCE.contains("SELECT MAX(ts) FROM gateway_llm_usage"),
            "窗口右端不再从行表自己的最后一刻取：停写行之后两侧永远差一段"
        );
        // 两个禁词在运行时拼：`include_str!` 连这段断言自己也读进来，字面量写在这里
        // 就永远命中——判据会红在它自己的文本上（2026-11-29 实测这一格就是这么红的）。
        for column in ["ts", "at"] {
            let now_window = format!("{column} >= NOW() - make_interval");
            assert!(
                !SOURCE.contains(&now_window),
                "还有一侧按 NOW() 取窗：行停写之后那一侧会恒差一段新调用"
            );
        }
        // 流那一侧按调用身份与行对齐，不按时间再切一刀：两侧时间戳差几十毫秒，
        // 按时间取会在窗口右端把真存在的一笔读成缺失（2026-11-29 实测 delta -1）。
        let join = format!("e.idempotency_key = {} || r.id::text", "'row:'");
        assert!(
            SOURCE.contains(&join),
            "流那一侧不是按同一批调用取数：时间窗右端会读出差额"
        );
    }

    /// 闸门只认全零：任何一项不同都算没对上，不取「接近」。
    #[test]
    fn only_an_all_zero_delta_passes_the_gate() {
        assert!(parity_is_zero((0, 0, 0)));
        assert!(!parity_is_zero((1, 0, 0)));
        assert!(!parity_is_zero((0, -1, 0)));
        assert!(!parity_is_zero((0, 0, 5)));
    }
}
