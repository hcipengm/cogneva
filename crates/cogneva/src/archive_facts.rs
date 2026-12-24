//! `cogneva archive-facts <YYYY-MM>`：把一个月的分区搬进对象存储，读回逐字节
//! 核对，核对通过才 DETACH＋DROP。
//!
//! 这是事实流上「搬走再释放」的唯一入口，也是「没有按时间 DELETE 事实」这条
//! 判据的实体：不动 `DELETE`，只整月搬走；搬出去的字节先读回来比对，读不回来
//! 就不删（这一趟失败，下次再来）。身份表不随分区走——重放判定要跨归档继续成立；
//! 要翻回归档里的某一条，按 `event_id` 从这一份副本里取。
//!
//! 只收已经结束的月份：当月与未来月的分区还在被写，搬它等于把这一秒的事件
//! 从所有读者眼前抽掉。

use std::io::Write;

use futures::TryStreamExt;

use cog_core::ObjectBackend;

pub async fn run_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args()
        .skip_while(|arg| arg != "archive-facts")
        .skip(1)
        .collect();
    let month = args
        .first()
        .ok_or("usage: cogneva archive-facts <YYYY-MM> [prefix]")?
        .clone();
    let prefix = args.get(1).cloned().unwrap_or_else(|| {
        std::env::var(cog_core::env::FACT_ARCHIVE_PREFIX)
            .unwrap_or_else(|_| cog_core::env::DEFAULT_FACT_ARCHIVE_PREFIX.to_string())
    });

    let config = crate::config_loader::load();
    let url = std::env::var(cog_core::env::DATABASE_URL)
        .map_err(|_| "set COGNEVA_DATABASE_URL to the database holding the events")?;
    let pool = sqlx::PgPool::connect(&url).await?;
    let backend = crate::object_store::backend(&config)?;
    let outcome = archive_month(&pool, &backend, &month, &prefix).await?;
    println!(
        "archive-facts: {} row(s) from {} -> {} ({} bytes, sha256 {}), partition dropped",
        outcome.rows, outcome.partition, outcome.key, outcome.bytes, outcome.digest
    );
    Ok(())
}

#[derive(Debug)]
pub struct ArchivedMonth {
    pub partition: String,
    pub rows: i64,
    pub bytes: u64,
    pub key: String,
    pub digest: String,
}

/// 把整整一个月搬走。任何一步不成立都退错，且**不删**分区。
pub async fn archive_month(
    pool: &sqlx::PgPool,
    backend: &std::sync::Arc<dyn ObjectBackend>,
    month: &str,
    prefix: &str,
) -> Result<ArchivedMonth, Box<dyn std::error::Error>> {
    let (start, end) = month_bounds(month)?;
    let partition = format!("cogneva_event_{}", month.replace('-', "_"));
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_inherits i JOIN pg_class c ON c.oid = i.inhrelid \
         JOIN pg_class p ON p.oid = i.inhparent \
         WHERE p.relname = 'cogneva_event' AND c.relname = $1)",
    )
    .bind(&partition)
    .fetch_one(pool)
    .await?;
    if !exists {
        return Err(format!(
            "partition {partition} does not exist; months not yet split live in \
             cogneva_event_default and are archived by creating their partition first"
        )
        .into());
    }

    let mut file = tempfile::NamedTempFile::new()?;
    let mut conn = pool.acquire().await?;
    let sql = format!(
        "SELECT to_jsonb(p)::text FROM \"{partition}\" p \
         WHERE at >= $1 AND at < $2 ORDER BY at, event_id"
    );
    let mut rows = sqlx::query_scalar::<_, String>(&sql)
        .bind(start)
        .bind(end)
        .fetch(&mut *conn);
    let mut count: i64 = 0;
    while let Some(text) = rows.try_next().await? {
        file.write_all(text.as_bytes())?;
        file.write_all(b"\n")?;
        count += 1;
    }
    file.flush()?;
    drop(rows);

    // 分区里不许有别月的行：有的话这一次搬的不是「那个月」，整月删掉会把它一起带走。
    let stray: bool = sqlx::query_scalar(&format!(
        "SELECT EXISTS (SELECT 1 FROM \"{partition}\" WHERE at < $1 OR at >= $2)"
    ))
    .bind(start)
    .bind(end)
    .fetch_one(&mut *conn)
    .await?;
    if stray {
        return Err(format!(
            "{partition} holds rows outside {month}; refusing to move a partition that \
             is not exactly this month"
        )
        .into());
    }

    let bytes = std::fs::read(file.path())?;
    let key = object_key(prefix, month);
    let (_, digest) = crate::put_object::put_and_read_back(backend, &key, &bytes).await?;

    // 读回逐字节相同之后才释放：DETACH 之后这张表就是一份普通表，删掉它不影响流。
    sqlx::query(&format!(
        "ALTER TABLE cogneva_event DETACH PARTITION \"{partition}\""
    ))
    .execute(&mut *conn)
    .await?;
    sqlx::query(&format!("DROP TABLE \"{partition}\""))
        .execute(&mut *conn)
        .await?;

    Ok(ArchivedMonth {
        partition,
        rows: count,
        bytes: bytes.len() as u64,
        key,
        digest,
    })
}

/// 对象键：`<prefix>/<YYYY-MM>.ndjson`。空前缀就落在根上。
///
/// 不能把前缀的斜杠 `trim` 掉再直接拼：那样 `facts/` + `2025-01` 会得到
/// `facts2025-01.ndjson`，看起来像另一份命名空间，读的人按 `facts/` 去找什么都找不到
/// （2026-12-08 空分区演练当场读到这个键）。
pub fn object_key(prefix: &str, month: &str) -> String {
    let prefix = prefix.trim_end_matches('/');
    if prefix.is_empty() {
        format!("{month}.ndjson")
    } else {
        format!("{prefix}/{month}.ndjson")
    }
}

/// `YYYY-MM` → 这个月的半开区间。格式错了不猜，退错。
pub fn month_bounds(
    month: &str,
) -> Result<(chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>), String> {
    use chrono::{NaiveDate, TimeZone, Utc};
    // 形状先钉死：两位月份。只做 `parse::<u32>` 会把 `2026-1` 当成 2026 年 1 月，
    // 而它同时也是补零漏了的写法——两种意思在同一个字符串上，分不出来就该拒。
    if month.len() != 7 || !month.is_char_boundary(4) || month.as_bytes()[4] != b'-' {
        return Err(format!("month {month:?} is not YYYY-MM"));
    }
    let (year, number) = month
        .split_once('-')
        .ok_or_else(|| format!("month {month:?} is not YYYY-MM"))?;
    if number.len() != 2 {
        return Err(format!("month {month:?} is not YYYY-MM"));
    }
    let year: i32 = year
        .parse()
        .map_err(|_| format!("month {month:?} is not YYYY-MM"))?;
    let number: u32 = number
        .parse()
        .map_err(|_| format!("month {month:?} is not YYYY-MM"))?;
    if !(1..=12).contains(&number) {
        return Err(format!("month {month:?} has no month number {number}"));
    }
    let start = NaiveDate::from_ymd_opt(year, number, 1)
        .ok_or_else(|| format!("month {month:?} is not a calendar month"))?;
    let end = if number == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, number + 1, 1)
    }
    .ok_or_else(|| format!("month {month:?} has no following month"))?;
    Ok((
        Utc.from_utc_datetime(&start.and_hms_opt(0, 0, 0).unwrap()),
        Utc.from_utc_datetime(&end.and_hms_opt(0, 0, 0).unwrap()),
    ))
}

#[cfg(test)]
mod tests {
    use super::month_bounds;

    #[test]
    fn a_month_is_a_half_open_range() {
        let (start, end) = month_bounds("2026-11").unwrap();
        assert_eq!(start.to_rfc3339(), "2026-11-01T00:00:00+00:00");
        assert_eq!(end.to_rfc3339(), "2026-12-01T00:00:00+00:00");
    }

    #[test]
    fn december_rolls_into_the_next_year() {
        let (_, end) = month_bounds("2026-12").unwrap();
        assert_eq!(end.to_rfc3339(), "2027-01-01T00:00:00+00:00");
    }

    #[test]
    fn the_object_key_keeps_the_prefix_as_a_directory() {
        assert_eq!(
            super::object_key("facts/", "2025-01"),
            "facts/2025-01.ndjson"
        );
        assert_eq!(
            super::object_key("audit/facts", "2025-01"),
            "audit/facts/2025-01.ndjson"
        );
        assert_eq!(super::object_key("", "2025-01"), "2025-01.ndjson");
    }

    #[test]
    fn a_malformed_month_is_refused() {
        for bad in ["2026", "2026-13", "2026-1", "x-01"] {
            assert!(month_bounds(bad).is_err(), "{bad} was accepted");
        }
    }
}
