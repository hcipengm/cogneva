//! 属主约定的容量界由窗口这条**已发布读数**导出：换窗口，界跟着变；量不到，不设界。
//!
//! 这一条链有两半，缺任何一半，「窗口份额」都只是个说法：
//!
//! 1. **界跟着读数走**：`bucket_limit_chars` 是窗口 ÷ 16 × 每 token 四字，不是一个人
//!    拍的数（32k → 8000、64k → 16000、没人说过 → 无界）；
//! 2. **读得到**：窗口自己必须是观测面上的一条序列（`agent_context_window_tokens`，
//!    带来源标签）。没有这一半，换窗口时没有人看得出那条界为什么变了——读数面上
//!    只剩「桶装不下」这一个症状，而它既可能是窗口小了，也可能是有人的约定太多。
//!
//! 量不到窗口时那条序列**缺席**，不是零：0 会被读成「窗口是零」，而「没人说过」
//! 与「量到零」在读数面上必须是两件事，正与这里的界「无界」对得上。

use crate::common::routes::read_repo;
use cog_agent::observable::{AgentObservable, CONTEXT_WINDOW_TOKENS, LABEL_WINDOW_SOURCE};
use cog_core::Observable;
use cogneva::owner_memory::{bucket_limit_chars, WINDOW_READING};

const STORE: &str = "crates/cogneva/src/owner_memory.rs";
const PRODUCER: &str = "crates/cog-agent/src/observable.rs";

/// 界是窗口的份额：换一个窗口，同一个人的桶能装多少字就变。
#[test]
fn the_budget_is_a_share_of_the_window_and_moves_with_it() {
    assert_eq!(
        bucket_limit_chars(Some(32_000)),
        Some(8_000),
        "32k 窗口的 1/16，按每 token 四字算，是 8000 字"
    );
    assert_eq!(
        bucket_limit_chars(Some(64_000)),
        Some(16_000),
        "窗口翻倍，界跟着翻倍——这不是一个人拍出来的数"
    );
    assert_eq!(
        bucket_limit_chars(None),
        None,
        "量不到窗口：没有读数就没有界，而不是拿一个挑出来的数把人的话拒掉"
    );
}

/// 窗口这条读数真的被发布：量不到时缺席，量到时值与来源都在序列上。
#[tokio::test]
async fn the_window_is_published_as_its_own_reading() {
    let observable = AgentObservable::new();

    let before = observable.collect_metrics("").await.expect("collect");
    assert!(
        !before.iter().any(|m| m.name == CONTEXT_WINDOW_TOKENS),
        "还没有任何读数说过窗口，这条序列却已经出现——零会被读成「窗口是零」"
    );

    observable.note_context_published(64_000);
    let after = observable.collect_metrics("").await.expect("collect");
    let row = after
        .iter()
        .find(|m| m.name == CONTEXT_WINDOW_TOKENS)
        .unwrap_or_else(|| {
            panic!(
                "窗口说了 64000，观测面却没有 `{CONTEXT_WINDOW_TOKENS}` 这条序列：\
                 界导出的那个输入读不到"
            )
        });
    assert_eq!(row.value, 64_000.0, "发布的值就是决定预算的那个窗口");
    assert_eq!(
        row.labels.get(LABEL_WINDOW_SOURCE).map(String::as_str),
        Some("published_spec"),
        "来源要进标签：厂商规格与实测抬高、压低对「界为什么变了」的回答不同"
    );
}

/// 界读的与生产的是同一个名字，且来源标签写明了它不是一个人拍的数。
#[test]
fn the_bound_names_the_reading_it_derives_from() {
    assert_eq!(
        WINDOW_READING, CONTEXT_WINDOW_TOKENS,
        "界点名的读数与生产端发布的名字分叉了：改一端，另一半会静默读不到"
    );

    let store = read_repo(STORE);
    assert!(
        store.contains("cap: derived"),
        "{STORE} 的容量界没有标 `cap: derived`：它由窗口导出，不是一个人拍的数"
    );
    assert!(
        store.contains(WINDOW_READING),
        "{STORE} 没有点名它读的那条已发布读数（`{WINDOW_READING}`）"
    );
    assert!(
        !store.contains("override"),
        "{STORE} 里还有 `override`：一个人拍的数不是资源的来源"
    );

    let producer = read_repo(PRODUCER);
    assert!(
        producer.contains(CONTEXT_WINDOW_TOKENS),
        "{PRODUCER} 没有发布 `{CONTEXT_WINDOW_TOKENS}`：界读的读数没人生产"
    );
    assert!(
        producer.contains("context_window_decision_for"),
        "发布的窗口不是「这一轮在用的那个决定」：读者会与预算对不上"
    );
}
