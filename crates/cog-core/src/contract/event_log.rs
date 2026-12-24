//! 唯一的写口：把一条已经拼好的信封追加到那条流上。
//!
//! 意图、待办、员工、消息、任务转移、调用——每一族都有自己的载荷构造器，但**落库
//! 只有这一条路**。此前每族各带一份 SQL、一份事件 id 工厂、一份 `ON CONFLICT`：
//! 四份一样的代码，改一处漏三处，而且「哪一族能写」取决于插件里 publish 了几次。
//!
//! 形状因此是：构造器在 [`crate`] 里拼 [`EnvelopeFields`]，写口只做三件事——发一个
//! 全局唯一的 id、过一遍信封检查、按同一个幂等键写进去。因果与批号也在信封里，
//! 不再走第二条入口：`append_caused` 那条旁路删除之后，一条事件的每一列都只看一个
//! 地方。

use async_trait::async_trait;

use crate::{EnvelopeFields, SFResult};

/// 一次事实查询：从哪一条之后、要哪几种 kind、限在哪些工作区、至多几条。
///
/// 游标是 `event_id`，不是时间：多写者的钟会漂，`at` 只回答「何时被记下」。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FactQuery {
    /// 上一条已读到的事件；`None` 从流的最早在线行开始。游标本身读不到时报错，
    /// 不返回空流——读不到一条游标与「后面什么都没有」是两件事。
    pub since: Option<String>,
    /// 空＝不按 kind 过滤。
    pub kinds: Vec<String>,
    /// `None` 读全部工作区；`Some` 只读列出的工作区（空列表读不到任何行）。
    pub workspaces: Option<Vec<String>>,
    /// 一页的条数上限；`None` 取写口自己的默认页。
    pub limit: Option<usize>,
}

/// 一次追加的结局：回执里的 `event_id`，以及这一条是不是这次真写下去的。
///
/// 同一 `(writer, idempotency_key)` 重投时 `created` 为假、`event_id` 指向已有那条；
/// 扇出按它判「要不要再推一次」，否则重投会在订阅者那边多出一帧。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppendOutcome {
    pub event_id: String,
    pub created: bool,
}

/// 事实流的实时尾巴：跨进程写入的事实从正本上被推出来，而不是只推本进程 append 的。
///
/// 每个 [`FactStream::tail`] 开一条独立的游离连接（LISTEN），`next` 等一条通知
/// 再把对应的完整信封从流里读回来；通知只带 `event_id`，它不携带载荷的第二份副本。
#[async_trait]
pub trait FactTail: Send {
    async fn next(&mut self) -> SFResult<EnvelopeFields>;
}

/// 一条只追加流的读写口（供订阅与投影用）：写是按同一幂等键的去重追加，读是按游标
/// 的一页。写口与 [`EventLog`] 是同一条 SQL 与同一次信封检查，不另起第二份。
#[async_trait]
pub trait FactStream: Send + Sync {
    fn writer(&self) -> &str;
    fn next_event_id(&self) -> String;
    async fn append_fact(&self, fields: EnvelopeFields) -> SFResult<AppendOutcome>;
    async fn read_facts(&self, query: FactQuery) -> SFResult<Vec<EnvelopeFields>>;
    /// 流此刻的头顶（最新一条的 `event_id`）；空流是 `None`。快照拿它当水位，
    /// 之后的订阅从这条之后续读，中间不丢不重。
    async fn head(&self) -> SFResult<Option<String>>;
    /// 开一条监听这条流新事实的尾巴（跨进程）。
    async fn tail(&self) -> SFResult<Box<dyn FactTail>>;
    /// 归属任务存在性：写侧校验「这条任务事实指向的任务确实在流里」。
    ///
    /// 默认返回真只为没有任务账本的测试替身；落库实现必须按同一条流/读视图回答。
    async fn task_exists(&self, _task_id: &str) -> SFResult<bool> {
        Ok(true)
    }
}

/// 一条只追加流的写口。
#[async_trait]
pub trait EventLog: Send + Sync {
    /// 这个进程写下的每一条事实的写者名（部署名），与幂等键一起构成唯一约束。
    fn writer(&self) -> &str;

    /// 下一个事件 id。由写口发，构造器只接收——两处各生成一次，就会有两套 ULID
    /// 形状，而主键只认其中一套。
    fn next_event_id(&self) -> String;

    /// 追加一条。同一 `(writer, idempotency_key)` 重投不写第二行，也不报错。
    ///
    /// 因果、批号、尝试次数、载荷版本与写入时刻都在 `fields` 里；写口不再收第二组参数。
    async fn append(&self, fields: EnvelopeFields) -> SFResult<()>;
}
