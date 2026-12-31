//! 按任务的 token 预算：给一件具体的工作声明一个上限，超过就拒。
//!
//! 与 [`crate::hierarchy::HierarchyManager`] 的五级层级是两件事，不是它的第六级。
//! 那五级回答的是「这一格租户还能花多少」，它们互相是**包含**关系（用户属于工作区，
//! 工作区属于团队……），所以检查时逐级走一遍级联；任务是工作单位，属于某个租户而
//! 不与任何一级构成上下级，把任务塞进那张级联表里会让 `cascade_order` 变成一个
//! 混着两种关系的列表，而按它逐级走的那段检查会把两件事读成一件。
//!
//! 这个上限是**操作者声明的**，不是从别处推出来的。没有人声明过预算的任务就没有
//! 上限（[`TaskBudgetDecision::limits`] 为 `None`），而不是拿一个默认值去当上限：
//! 编一个界，会在一件本来没人管的任务上报出「超额」，而那句话没有下界可以引。
//!
//! 一条预算只管**当天**：计数器的 TTL 到下一个 UTC 午夜，因此日界就是重置点，
//! 拒绝时给出的等待也是到那个午夜（[`cog_core::day::seconds_to_next_day`]）。
//!
//! 键与层级那套同一个存储、同一套形状：
//!
//! | 键                            | 含义                     |
//! |-------------------------------|--------------------------|
//! | `quota:task:limits:<id>`      | JSON `QuotaLimits`       |
//! | `quota:task:used:<id>`        | 今天已花的 token（账本投影） |
//! | `quota:task:index`            | 声明过预算的任务名册     |
//!
//! 限值键**不带 TTL**：预算是对这件工作整体说的，午夜不该把它抹掉。计数器带
//! TTL，这就是日置零。
//!
//! 名册只服务管理面（「现在有哪些任务有上限」）：判定一个字节都不读它，所以它
//! 与限值键对不上时，错的是那份清单，不是任何一次放行或拒绝。

use std::sync::Arc;
use tokio::sync::Mutex;

use crate::error::{QuotaError, QuotaResult};
use crate::store::{read_int, store_error};
use cog_core::day::seconds_to_next_day;
use cog_core::{KeyValueStore, QuotaLimits};

/// 一个 `spent` 读数计的是哪一窗。
///
/// 计数器对「窗还没开」与「上一窗烧穿了、当天过期把格子抹掉」给的是同一个 `0`，在
/// `spent=0` 那一格上两者逐字相同——那一格问不出是哪一个。答案不在格子里，而在格子
/// 的**寿命**与进程时钟碰在一起的时候：投影写格子时给的正是「到窗末还有多少秒」，所以
/// 寿命多久，格子记的那一窗就多久。判定把这个答案带在读数旁边，而不是让读的人拿一个
/// `0` 去猜。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpentWindow {
    /// 格子活着，寿命落在这一窗里：窗开着，`spent` 就是这一窗已经花掉的数（`0` 也算）。
    ///
    /// 上一窗烧穿之后重置成 `0` 的那一格落的也是这里：格子是这一窗的，只是这一窗还
    /// 一个 token 都没花——两者的区别在账本上，不在这段读数里，所以这一句不假装分得开。
    Open,
    /// 格子的寿命长过这一窗的末尾：它记的那一窗比这一窗结束得晚，起点还在将来。
    ///
    /// 这里的 `0` 是「窗还没开」，不是「花光了」——同一个 `0`，两句相反的话。
    NotYetOpen,
    /// 格子不在，或者它身上没有能摆进某一窗的寿命：读数里没有东西能把 `now_unix` 放进
    /// 一窗，于是照实回答分不开，而不是替调用方挑一个。
    Unresolved,
}

/// 计数器的寿命把 `now_unix` 放在哪一窗。
///
/// 两个入参都是运行中这套部署自己的读数：`remaining_life` 是存储报回来的剩余寿命
/// （`None` 表示格子不在），`now_unix` 是本进程的时钟。一窗开没开，只有这两件碰在
/// 一起才答得出来——单看任何一个都答不出，这正是两个 `0` 同形的原因。
///
/// 边界用 [`seconds_to_next_day`]：它和投影写寿命时用的是同一个函数，所以「这一窗还剩
/// 多少」在两处是同一个数，不会各自算出各自的一句。
pub fn spent_window(remaining_life: Option<i64>, now_unix: i64) -> SpentWindow {
    let Some(life) = remaining_life else {
        return SpentWindow::Unresolved;
    };
    if life <= 0 {
        // `-1`（没有寿命）与 `-2`（格子不在）都不是一窗的格子。
        return SpentWindow::Unresolved;
    }
    if life as u64 > seconds_to_next_day(now_unix) {
        return SpentWindow::NotYetOpen;
    }
    SpentWindow::Open
}

/// 一件任务的预算判定。判定与它所依据的读数同一次给出，调用方不必再回读一遍。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskBudgetDecision {
    /// 被判的任务。
    pub task_id: String,
    /// 声明的预算。`None` 表示没人给这件任务声明过——这不是「上限为零」，
    /// 是「没有上限」，两者在放行与否上恰好相反。
    pub limits: Option<QuotaLimits>,
    /// 今天这件任务已经花掉的 token。
    pub spent_today: u64,
    /// 上面那个数是哪一窗的。
    ///
    /// 带在旁边而不是替掉它：`spent=0` 那一面一个字节都没写，读那一面的人照旧读到
    /// `0`，而分得开两个 `0` 的那句话在这里。
    pub spent_window: SpentWindow,
    /// 还剩多少（按硬上限减已花）。没有预算时没有这个数。
    pub remaining: Option<u64>,
    /// 这一次放不放行。
    pub allowed: bool,
    /// 放行了，但这一发会跨过软上限（只用来发告警/响应头）。
    pub warning: bool,
    /// 被拒时离下一次重置还有多少秒。放行时为 `None`。
    ///
    /// 与层级那套同一个理由：拒绝必须自带等待，否则对面只能自己猜什么时候再来，
    /// 而猜早了的那一次会被再拒一次。
    pub wait_secs: Option<u64>,
}

/// 按任务的预算管理面。
///
/// 存储走 [`cog_core::KeyValueStore`] 契约，与 [`crate::hierarchy::HierarchyManager`]
/// 是同一套（进程里通常指向同一个 Redis 连接）。这里不加读写锁之外的任何缓存：
/// 计数器是拒与不拒的唯一依据，两条路径各自缓存一份就会各自判一次。
#[derive(Clone)]
pub struct TaskBudgetManager {
    store: Arc<Mutex<Arc<dyn KeyValueStore>>>,
}

impl std::fmt::Debug for TaskBudgetManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 读者要从这个类型上读到的是「它有没有拿到存储」，不是存储的内部。
        f.debug_struct("TaskBudgetManager")
            .field("store", &"key-value store")
            .finish()
    }
}

impl TaskBudgetManager {
    /// 声明过预算的任务名册。管理面要回答「现在有哪些任务有上限」，而键值面没有
    /// 扫描——名册是一个集合，写的时候顺手登记。
    const INDEX: &'static str = "quota:task:index";

    pub fn new(store: Arc<dyn KeyValueStore>) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
        }
    }

    fn key(kind: &str, task_id: &str) -> String {
        format!("quota:task:{kind}:{task_id}")
    }

    /// 声明（或改写）一件任务的预算。
    ///
    /// 只写限值，不动计数器：改上限不是给这件工作发一笔新的额度，它今天已经花掉的
    /// 那部分照样算数。要让某件任务从头开始，得换一个 task_id——一件工作的花销没有
    /// 「先前的都不算」这回事。
    pub async fn set_budget(&self, task_id: &str, limits: QuotaLimits) -> QuotaResult<()> {
        let store = self.store.lock().await;
        let payload = serde_json::to_string(&limits)?;
        store
            .set(&Self::key("limits", task_id), &payload)
            .await
            .map_err(store_error)?;
        // 先写限值再登记索引：反过来的话，崩在中间会让索引里挂着一条没有上限的
        // 任务，而管理面会把它列成「有预算」。`tasks` 两头都读，所以即使崩在这一
        // 步，读出来也是「没有预算」，与真相同形。
        store.sadd(Self::INDEX, task_id).await.map_err(store_error)
    }

    /// 读一件任务声明的预算。
    ///
    /// 一条解析不了的记录是错误，不是 `None`：两者在调用方读起来不同——一个是
    /// 「没人声明过，放行」，另一个是「有个人声明了一个上限，而它现在没有任何东西
    /// 在生效」，把后者说成前者就是静默地撤掉了一条预算。
    pub async fn budget(&self, task_id: &str) -> QuotaResult<Option<QuotaLimits>> {
        let store = self.store.lock().await;
        let key = Self::key("limits", task_id);
        let Some(raw) = store.get(&key).await.map_err(store_error)? else {
            return Ok(None);
        };
        serde_json::from_str(&raw).map(Some).map_err(|e| {
            QuotaError::DatabaseError(format!(
                "the task budget stored under {key} does not parse: {e}"
            ))
        })
    }

    /// 撤掉一件任务的预算。本来就没有的时候不是错误。
    ///
    /// 删键而不是写一个「无上限」的值：写下去的那份会读作「有个人声明过这条预算」。
    pub async fn clear_budget(&self, task_id: &str) -> QuotaResult<()> {
        let store = self.store.lock().await;
        store
            .del(&Self::key("limits", task_id))
            .await
            .map_err(store_error)?;
        // 索引摘不掉不影响判定（`tasks` 会核对限值键），所以这一步失败不算撤销
        // 失败——把它报成失败会让调用方以为预算还在。
        cog_core::ignore_lost!(store.srem(Self::INDEX, task_id).await);
        Ok(())
    }

    /// 所有**真的**声明了预算的任务，按 id 排序。
    ///
    /// 索引是个集合，而集合成员没有生命周期：崩溃可能留下一个「在索引里、但限值
    /// 键没有」的名字。所以这里逐个核对限值键，顺手把核对不上的摘掉——管理面列出
    /// 一件其实没有预算的任务，比少列一件更容易让人做错决定（前者会让操作者以为
    /// 那件工作有上限）。
    pub async fn tasks(&self) -> QuotaResult<Vec<String>> {
        let store = self.store.lock().await;
        let ids = store.smembers(Self::INDEX).await.map_err(store_error)?;
        let mut live = Vec::with_capacity(ids.len());
        for id in ids {
            match store
                .get(&Self::key("limits", &id))
                .await
                .map_err(store_error)?
            {
                Some(_) => live.push(id),
                None => {
                    cog_core::ignore_lost!(store.srem(Self::INDEX, &id).await);
                }
            }
        }
        live.sort();
        Ok(live)
    }

    /// 今天这件任务已经花掉的 token。
    ///
    /// 读不到计数器按 0 处理，与层级那套一致：没有读数与「还没花过」在这里是同一次
    /// 检查的同一个结果，而把读失败当成「已花满」会把每一次调用都拒掉。
    pub async fn spent_today(&self, task_id: &str) -> u64 {
        let store = self.store.lock().await;
        read_int(&**store, &Self::key("used", task_id))
            .await
            .unwrap_or(0)
            .max(0) as u64
    }

    /// [`Self::spent_today`] 读到的那个数说的是哪一窗。
    ///
    /// 读的还是同一个格子，只是连它的寿命一起读：格子在不在、还剩多久到期，都是存储
    /// 自己的读数，这里不另存一本账。格子不在时答案就是 [`SpentWindow::Unresolved`]
    /// ——「还没写过」与「上一窗烧穿后过期抹掉」在键值面上是同一件事，替调用方挑一个
    /// 会让两个相反的处境读成同一句话。
    pub async fn spent_window(&self, task_id: &str, now_unix: i64) -> QuotaResult<SpentWindow> {
        let store = self.store.lock().await;
        let key = Self::key("used", task_id);
        if store.get(&key).await.map_err(store_error)?.is_none() {
            return Ok(spent_window(None, now_unix));
        }
        let life = store.ttl(&key).await.map_err(store_error)?;
        Ok(spent_window(Some(life), now_unix))
    }

    /// 判这一发放不放行，不落账。`now_unix` 是参数而不是读时钟：日界决定了拒绝时
    /// 给出多少等待，而「午夜前一秒」那一格只有把时钟交进来才测得了。
    pub async fn check(
        &self,
        task_id: &str,
        estimated_tokens: u64,
        now_unix: i64,
    ) -> QuotaResult<TaskBudgetDecision> {
        let limits = self.budget(task_id).await?;
        let spent_today = self.spent_today(task_id).await;
        // 这里是唯一同时握着时钟与那一格的地方，所以「这个 0 是哪一窗的」只在这里
        // 落定：别的任何一处再推一遍，都是同一件事的第二个出处。
        let spent_window = self.spent_window(task_id, now_unix).await?;
        Ok(verdict(
            task_id,
            limits,
            spent_today,
            spent_window,
            estimated_tokens,
            now_unix,
        ))
    }

    /// 把一件任务今天的花销写成绝对值，由账本的投影来写。
    ///
    /// 覆盖而不是相加：这个格子**是**账本的投影，重算两遍得同一个数，键丢了或进程
    /// 重启之后下一拍补回来，账上有了更正下一拍跟着改。请求路径上再累加一次，就是
    /// 与账本并行的第二本账，两本在任一侧丢写之后开始分叉，而分叉之后没有任何一处
    /// 能把它们对回来。
    ///
    /// 过期与写在同一步：分成 `set` + `expire` 两步时，中间崩溃留下的计数器没有
    /// TTL，于是这件任务的花销从此永不重置——一条日上限变成了终身上限。
    pub async fn project_spent(
        &self,
        task_id: &str,
        tokens: u64,
        now_unix: i64,
    ) -> QuotaResult<()> {
        let ttl = seconds_to_next_day(now_unix);
        let store = self.store.lock().await;
        store
            .set_ex(&Self::key("used", task_id), &tokens.to_string(), ttl)
            .await
            .map_err(store_error)?;
        Ok(())
    }
}

/// 判定本身，与存储无关。
///
/// 单独成一个函数是因为这套判定要能在没有 Redis 的地方被逐格验：放行、只告警、
/// 硬拒、没有预算、以及午夜前一秒的等待。`spent_window` 是读数那一侧交进来的：判定
/// 自己不回读存储，所以「这个数计的是哪一窗」必须由握着时钟与格子的那个人给出，而不是
/// 在这里从 `spent_today` 猜——那一格上两个 `0` 是同一个数。
pub fn verdict(
    task_id: &str,
    limits: Option<QuotaLimits>,
    spent_today: u64,
    spent_window: SpentWindow,
    estimated_tokens: u64,
    now_unix: i64,
) -> TaskBudgetDecision {
    let Some(limits) = limits else {
        return TaskBudgetDecision {
            task_id: task_id.to_string(),
            limits: None,
            spent_today,
            spent_window,
            remaining: None,
            allowed: true,
            warning: false,
            wait_secs: None,
        };
    };
    let projected = spent_today.saturating_add(estimated_tokens);
    let allowed = projected <= limits.hard_limit;
    let remaining = limits.hard_limit.saturating_sub(spent_today);
    TaskBudgetDecision {
        task_id: task_id.to_string(),
        limits: Some(limits),
        spent_today,
        spent_window,
        remaining: Some(remaining),
        allowed,
        // 只有放行的才有「告警」这一说：被拒的那一发已经写了它的理由，
        // 再标一个 soft 会让同一件事在读数上成为两件。
        warning: allowed && projected >= limits.soft_limit,
        wait_secs: (!allowed).then(|| seconds_to_next_day(now_unix)),
    }
}

/// 把这一面自己的错误类型翻成 core 的，分两类落到它自己的两个变体上：存储错误是
/// 缓存的问题（重连会好），记录读不出来是数据的问题（重连不会好）。两者落到同一个
/// 变体上，读日志的人就只能靠措辞分。
fn sf_error(e: QuotaError) -> cog_core::SFError {
    match e {
        QuotaError::RedisError(m) => cog_core::SFError::Redis(m),
        other => cog_core::SFError::Database(other.to_string()),
    }
}

/// 契约面：装配根用这一层把本实现交给 LLM 代理路径，两侧都不必认识对方的 crate。
#[async_trait::async_trait]
impl cog_core::TaskBudgetGate for TaskBudgetManager {
    async fn set_budget(&self, task_id: &str, limits: QuotaLimits) -> cog_core::SFResult<()> {
        TaskBudgetManager::set_budget(self, task_id, limits)
            .await
            .map_err(sf_error)
    }

    async fn clear_budget(&self, task_id: &str) -> cog_core::SFResult<()> {
        TaskBudgetManager::clear_budget(self, task_id)
            .await
            .map_err(sf_error)
    }

    async fn budget(&self, task_id: &str) -> cog_core::SFResult<Option<QuotaLimits>> {
        TaskBudgetManager::budget(self, task_id)
            .await
            .map_err(sf_error)
    }

    async fn budgeted_tasks(&self) -> cog_core::SFResult<Vec<String>> {
        TaskBudgetManager::tasks(self).await.map_err(sf_error)
    }

    async fn check(
        &self,
        task_id: &str,
        now_unix: i64,
    ) -> cog_core::SFResult<cog_core::TaskBudgetVerdict> {
        // 契约这一格不带估算：代理路径在被拒之前并不知道这一发要花多少，而按「已经
        // 花掉多少」判就够了——被拒的是那一发，不是它进来之前的那几发。
        let d = TaskBudgetManager::check(self, task_id, 0, now_unix)
            .await
            .map_err(sf_error)?;
        Ok(cog_core::TaskBudgetVerdict {
            budgeted: d.limits.is_some(),
            spent_today: d.spent_today,
            soft_limit: d.limits.map(|l| l.soft_limit).unwrap_or(0),
            hard_limit: d.limits.map(|l| l.hard_limit).unwrap_or(0),
            allowed: d.allowed,
            warning: d.warning,
            wait_secs: d.wait_secs,
        })
    }

    async fn set_spent(&self, task_id: &str, tokens: u64, now_unix: i64) -> cog_core::SFResult<()> {
        TaskBudgetManager::project_spent(self, task_id, tokens, now_unix)
            .await
            .map_err(sf_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::day::{day_start_unix, SECONDS_PER_DAY};

    const NOON: i64 = 1_600_000_000 - (1_600_000_000 % SECONDS_PER_DAY) + 12 * 3600;

    /// 本进程时钟上的正午。测试不自己写 UTC 正午：日界在哪个时区是本机的属性，
    /// 写死一个 UTC 时刻，这台机器上的「半天」就是错的。
    fn local_noon() -> i64 {
        day_start_unix(NOON) + SECONDS_PER_DAY / 2
    }

    #[test]
    fn a_task_nobody_budgeted_is_allowed() {
        let d = verdict("t1", None, 10_000_000, SpentWindow::Open, 100_000, NOON);
        assert!(d.allowed);
        assert!(!d.warning);
        assert_eq!(d.remaining, None);
        assert_eq!(d.wait_secs, None);
    }

    #[test]
    fn a_budgeted_task_is_refused_once_the_call_would_cross_the_hard_limit() {
        let limits = QuotaLimits::new(80, 100);
        // 恰好到界放行：界是「用到这里为止」，不是「用到这里就停」。这一格同时已经
        // 越过软上限，所以它也是一个告警——放行与告警不矛盾，它们是两句话。
        let at = verdict("t1", Some(limits), 100, SpentWindow::Open, 0, local_noon());
        assert!(at.allowed);
        assert!(at.warning);
        let over = verdict("t1", Some(limits), 100, SpentWindow::Open, 1, local_noon());
        assert!(!over.allowed);
        assert_eq!(over.remaining, Some(0));
        // 正午到下一个午夜是半天，不是一整天：等待是「到那个午夜」，不是
        // 「再过 24 小时」——而那个午夜是本进程时钟的午夜。
        assert_eq!(at.wait_secs, None);
        assert_eq!(over.wait_secs, Some(SECONDS_PER_DAY as u64 / 2));
    }

    #[test]
    fn the_wait_is_the_rest_of_the_day_not_a_fixed_number() {
        let limits = QuotaLimits::new(10, 10);
        // 午夜前一秒：从正午往后走半天再减一秒。
        let last_second = local_noon() + SECONDS_PER_DAY / 2 - 1;
        let d = verdict("t1", Some(limits), 10, SpentWindow::Open, 1, last_second);
        assert!(!d.allowed);
        assert_eq!(d.wait_secs, Some(1));
    }

    #[test]
    fn a_call_that_crosses_only_the_soft_limit_is_allowed_with_a_warning() {
        let d = verdict(
            "t1",
            Some(QuotaLimits::new(50, 100)),
            60,
            SpentWindow::Open,
            0,
            NOON,
        );
        assert!(d.allowed);
        assert!(d.warning);
        assert_eq!(d.wait_secs, None);
    }

    #[test]
    fn a_refused_call_is_never_also_a_soft_warning() {
        let d = verdict(
            "t1",
            Some(QuotaLimits::new(50, 100)),
            100,
            SpentWindow::Open,
            1,
            NOON,
        );
        assert!(!d.allowed);
        assert!(!d.warning);
    }

    /// 窗还没开的那个 `spent=0` 与上一窗烧穿了、格子被当天过期抹掉的那个 `spent=0`，
    /// 在 key=value 面上是同一个裸数；判定不能只读那一格。
    ///
    /// 两半都钉住。先钉那一格本身：两次判定的 `spent` 逐字相同，所以一个只读格子的
    /// 实现必然把这两个相反的处境答成同一个值。再钉判定带在旁边的窗口读数：格子自己
    /// 的寿命与本进程的时钟放在一起，一个是「窗已经开着，只是读数为 0」，一个是「这句
    /// 0 说的是窗还没开」，两者不是同一个值。最后钉分不开的那一格——格子不在时既可能
    /// 是还没写过，也可能是上一窗烧穿后被过期抹掉，读数照实说分不开，不挑一个。
    ///
    /// tier: live —— 两个 `0` 分不分得开，是运行中这套部署的时钟与格子寿命的读数；
    /// 读源码只能读到它们会落在同一格上，读不到此刻是哪一个。
    ///
    /// principle: feedback_a_zero_in_the_future_and_a_zero_in_the_past_are_the_same_bare_number
    #[test]
    fn the_two_zeros_are_one_bare_number_and_two_windows() {
        let limits = QuotaLimits::new(80, 100);
        let now = local_noon();
        let rest_of_window = seconds_to_next_day(now) as i64;

        // 上一窗烧穿、格子在午夜被过期抹掉：这一窗开着，投影把 `0` 写回来，寿命正好是
        // 这一窗剩下的部分。
        let after_reset = spent_window(Some(rest_of_window), now);
        // 起点还在将来：格子带着比这一窗剩下的部分更长的寿命，它记的那一窗结束得更晚。
        let before_start = spent_window(Some(rest_of_window + SECONDS_PER_DAY), now);
        assert_eq!(after_reset, SpentWindow::Open);
        assert_eq!(before_start, SpentWindow::NotYetOpen);
        assert_ne!(after_reset, before_start);

        let exhausted = verdict("t1", Some(limits), 0, after_reset, 0, now);
        let unopened = verdict("t1", Some(limits), 0, before_start, 0, now);
        // 那一格：逐字相同。判定若只读它，这两次就该是同一个值——这就是本原则。
        assert_eq!(exhausted.spent_today, 0);
        assert_eq!(unopened.spent_today, 0);
        assert_eq!(
            format!("spent={}", exhausted.spent_today),
            format!("spent={}", unopened.spent_today)
        );
        // 而判定本身不是同一个值：把两个 `0` 分开的那句话在格子旁边，不在格子里。
        assert_ne!(exhausted, unopened);
        // 格子不在时读数分不开这两件事，照实回答分不开。
        assert_eq!(spent_window(None, now), SpentWindow::Unresolved);
        assert_eq!(spent_window(Some(-1), now), SpentWindow::Unresolved);
    }
}
