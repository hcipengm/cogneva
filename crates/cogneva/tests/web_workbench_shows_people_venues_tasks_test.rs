//! 工作台第一眼要看得见「人、场、任务」三样，而且三样都点得进去。
//!
//! 这三样一直是有的：`/api/v1/agents` 报名单，`/api/v1/venues` 报每个场地的
//! 三条读数，`/api/v1/tasks/status` 报任务计数。但它们只挂在左侧那列图标后面，
//! 而那一列**只画图标不写字**：22 格形状各异的方框，名字留在悬停提示里。新读者
//! 认不出哪一格是「员工」、哪一格是「场地」——认不出来的入口与不存在的入口，在
//! 屏幕上同形。
//!
//! 所以这里钉三件事，每一件都对应「读者看不见它」的一种具体形状：
//!
//! 1. 活动栏把名字写进元素体，不是只写在 `text=`（悬停提示）上。名字只存在于
//!    悬停提示里时，读者必须先猜中才能读到它。
//! 2. 工作台顶上有一条同时读这三份读数的带子，三格各自通向对应的那一面。缺一条
//!    读数，那一格就只剩一个数得靠切面去猜；缺一个去向，读者看见了也走不过去。
//! 3. 空名单与「还没读到」分开画。名单是心跳，30 秒不来就会被摘掉，所以空名单
//!    是**一个真实的状态**；把它画成转圈，读者看到的是一个永远转的圈，会以为
//!    界面坏了——而这正是「平台在线的智能体一个都看不到」被报上来的那一次的
//!    形状之一。
//!
//! 判据都在源码上：这一棵树没有前端测试运行器（`web/package.json` 里只有构建
//! 工具），能替这三条做的门只能读源码。判据不读注释（`strip_comments`），改一句
//! 说明不该让它变红。

use std::path::{Path, PathBuf};

use crate::common;

fn root() -> PathBuf {
    common::root::repo_root()
}

/// 读一份前端源码，去掉注释。注释不是界面：一句「这里画名字」的说明不会让读者
/// 看见任何名字，按它判绿就是判据把自己的题目换掉了。
fn source(root: &Path, rel: &str) -> String {
    common::routes::strip_comments(&common::fsio::read(&root.join(rel)))
}

/// 左侧那列必须把每一格的名字写出来。
///
/// 判据是「名字写在元素体里」：`text={item.label}` 那种写法把名字交给悬停提示，
/// 而提示在读到之前是不可见的。所以要求至少有一处 `{item.label}` 不是 `text=`
/// 的右值。三格的名字（员工／场地／任务）另各钉一次：名字本身被改掉，活动栏就
/// 不再指着那三面。
#[test]
fn the_activity_bar_writes_the_name_out_instead_of_hiding_it_in_a_tooltip() {
    let text = source(&root(), "web/src/shell/ActivityBar.tsx");
    for label in ["员工", "场地", "任务"] {
        assert!(
            text.contains(label),
            "活动栏的名单里少了「{label}」这一格：三面里的这一面没有入口"
        );
    }
    let mut visible = 0usize;
    let mut from = 0usize;
    while let Some(at) = text[from..].find("{item.label}") {
        let absolute = from + at;
        from = absolute + "{item.label}".len();
        // `text={item.label}` 是悬停提示；它前面紧挨着 `text=` 就不算写出来的名字。
        if !text[..absolute].ends_with("text=") {
            visible += 1;
        }
    }
    assert!(
        visible > 0,
        "活动栏只在悬停提示（`text={{item.label}}`）里写了名字，元素体里一个都没有：\
         图标-only 的一列，读者认不出哪一格是员工、场地、任务"
    );
}

/// 工作台是四格，四格来自**一次**读数，而不是这一层自己拼几份。
///
/// 四格（投入 产出 能力 项目）在 `/api/v1/workbench` 上同一个时刻读出，版式意图
/// （`priority` 与三档 `span`）也随数据下来。这一层只做「格 → 网格位置」的确定性
/// 映射；它一旦自己 fetch 几份读数再拼，四格就有了四个时刻，拼出来的那份东西不
/// 属于任何一瞬间，也没人说得清它读的是哪一刻。
///
/// 员工与场地不在工作台上：员工的家是员工页，场地是任务的切法，两者都不是这四问
/// 之一。这条判据同时钉住「别把 `listAgents` / `getVenues` 加回来」。
#[test]
fn the_workbench_is_four_cells_read_in_one_snapshot() {
    let root = root();
    let view = source(&root, "web/src/views/WorkbenchView.tsx");
    assert!(
        view.contains("requestProjection('workbench')"),
        "工作台没有经网关固定 op 取同源派生投影 workbench：四格回到各自去取数，四份响应各有各的时刻"
    );
    for stale in ["listAgents", "getVenues", "getTaskSummary"] {
        assert!(
            !view.contains(stale),
            "工作台还在自己读 `{stale}`：四格是同一个时刻的一次读数，不是几次请求拼起来的"
        );
    }
    // 版式意图在数据里：顺序读 `priority`，跨度按当前断点取数据给的那一档。
    assert!(
        view.contains("priority"),
        "工作台按数组下标排版：后端说哪一格该在前，界面不认"
    );
    assert!(
        view.contains("span[tier]") && view.contains("gridColumn"),
        "工作台没有按断点把三档 `span` 接到网格上：版式由这一层反推，后端声明的那一档放不大"
    );
    let hook = source(&root, "web/src/hooks/useBreakpoint.ts");
    for tier in ["'narrow'", "'mid'", "'wide'"] {
        assert!(
            hook.contains(&format!("return {tier};")),
            "断点没有 `{tier}` 这一档：三档跨度里有一档在任何窗口里都取不到"
        );
    }
    // 没量到的读数印破折号，不印 0——0 是一个读数，会把「不知道」说成「量出来是零」。
    assert!(
        view.contains("'—'"),
        "没量到的读数没有印成破折号：读者会把「这一条还没接上」读成「量出来是零」"
    );
    let registry = source(&root, "web/src/views/registry.tsx");
    assert!(
        registry.contains("<WorkbenchView"),
        "注册表里没有工作台这一页：写好的四格没人渲染"
    );
}

/// 对话在员工页上，不在工作台上。
///
/// 一段对话与一个人的上下文是一对一的：它属于「谁」那一面。工作台回答的是「平台
/// 此刻怎样」，会话占满那里的时候，四格就只剩顶上一条边。
#[test]
fn the_conversation_lives_on_the_people_page() {
    let root = root();
    let people = source(&root, "web/src/views/PeopleView.tsx");
    assert!(
        people.contains("<ConversationPane"),
        "员工页没有画对话面：这一面只剩只读的历史，说不出话"
    );
    assert!(
        !people.contains("setActivity('workspace')"),
        "员工页还在把读者送去工作台接着聊：会话的家已经搬到员工页上了"
    );
    let view = source(&root, "web/src/views/WorkbenchView.tsx");
    assert!(
        !view.contains("ConversationPane"),
        "工作台上还画着会话：四格与一条状态灯被挤到边上"
    );
}

/// 空名单不许画成转圈。
///
/// 判据是先后次序：转圈只能出现在 `agentsLoaded ?` 之后——也就是说，只有在
/// 「还没读回来过」那一支里。名单读回来是空的，读者该看到的是「此刻没有在岗的
/// 员工」，不是一圈永远转不完的进度。
#[test]
fn an_empty_roster_says_so_instead_of_spinning_forever() {
    let text = source(&root(), "web/src/views/PeopleView.tsx");
    let gate = text.find("agentsLoaded ?").expect(
        "员工名单还分不清「读回来是空的」与「还没读回来」：空名单会画成转圈，\
         读者看到的是永远转的进度条",
    );
    let spinner = text
        .find("<Loading")
        .expect("员工名单连「还没读回来」的那一支都没有了");
    assert!(
        spinner > gate,
        "转圈画在「读回来是空的」那一支里（位置 {spinner}，判据在 {gate}）：\
         平台此刻真的没有在岗的人时，屏幕上只有一个永远转的圈"
    );
    assert!(
        text.contains("此刻没有在岗的员工"),
        "空名单那一支没有说出「此刻没有在岗的员工」：读者分不清「没人」与「界面坏了」"
    );
}

/// 回答里的壳要拆开再显示。
///
/// 这一族员工的回答是一个对象（`{"role":"employee","thought":"…"}`，没有结构的
/// 回答是 `{"result":"…"}`），把 `line.reply` 原样贴出来，读者看到的是一串花
/// 括号——那句话就在里面，却读不成一个回答。「它不回话」与「它的话在一个壳里」，
/// 在屏幕上长得一样。
#[test]
fn a_reply_wrapped_in_json_is_read_out_instead_of_pasted() {
    let text = source(&root(), "web/src/views/PeopleView.tsx");
    assert!(
        text.contains("{spoken(line.reply)}"),
        "会话把 `line.reply` 原样贴出来：回答包在 {{\"role\":…,\"thought\":…}} 里时，\
         读者看到的是花括号，而不是那句话"
    );
    // 没有结构的回答由内核收成 `{"result": …}`（`build_result` 不再问模型改写），
    // 拆壳的那张字段表要认得它，否则最常见的那条路反而漏在壳里。
    for field in ["'thought'", "'result'"] {
        assert!(
            text.contains(field),
            "`spoken` 认不出 {field} 这个字段：这一种回答会在屏幕上留成花括号，\
             而它正是最常见的那一种"
        );
    }
}

/// 这一面画的是帧流，不是快照。
///
/// 网上一直在说的那件事，屏幕上曾经一次也看不到：池里的执行者每次工具调用都发了
/// `tool_execution_start` / `tool_execution_end`，说话有 `message_start` /
/// `message_update` / `message_end`，网关按 `agent:<id>` 转到浏览器，而这一面只读
/// REST 会话行（一问一答）。一次跑了半分钟的活在屏幕上是空白，直到最后一句落库——
/// 「它在干活」与「它卡住了」在这块画布上同形。
///
/// 判据读源码：视图必须从帧流那一份 store 取数，把工具调用与它正在说的那句画出来，
/// 而且说过的话在收尾之后不许被丢回快照。
#[test]
fn the_conversation_pane_draws_the_frame_stream_not_only_the_transcript() {
    let text = source(&root(), "web/src/views/PeopleView.tsx");
    for needed in [
        "useStreamStore",
        "s.toolCalls",
        "s.messages",
        "ToolLine",
        "SaidLine",
    ] {
        assert!(
            text.contains(needed),
            "会话那一面没有从帧流取 `{needed}`：它调了什么、说到哪一句又只能等快照，\
             而一次运行里这两样在总线上本来都有"
        );
    }
    assert!(
        !text.contains("status !== 'done'"),
        "帧流里已经说完的那一句被丢掉了：它正是这一趟的回答，这一面画的就是总线上\
         说过什么，不该说完就换成快照里的那一份"
    );
}

/// 员工页点任何一行都开流式对话，而不是「带 `session_id` 的那几个才有对话框、
/// 其余只能异步留言」。
///
/// 三种身份（对话员工、池里的 worker、小队座位）是同一本名册上的员工；分叉的
/// 不是能力，是这台进程上有没有一段会话。会话 id 由员工 id 现推，所以任何一个
/// 员工都开得出一段属于他自己的对话。屏上还要说清是谁在答话：平台以该员工身份
/// 跑的回合，不是池里的进程——否则读者把「没有人跑」读成「这个员工不在」。
#[test]
fn every_employee_row_opens_a_streaming_conversation() {
    let text = source(&root(), "web/src/views/PeopleView.tsx");
    // 点开的那一行只要选中了就画 `ChatLane`：分叉的是「选没选中」，不是
    // 「有没有 session_id」。按 `session_id` 分叉的写法会让池里的员工点开只剩
    // 收件箱——那正是这条要挡的形状。
    let after = text
        .split("{chosen ? (")
        .nth(1)
        .expect("员工页不再按「选中了谁」开对话：这一面的入口改了形状")
        .trim_start();
    assert!(
        after.starts_with("<ChatLane"),
        "选中一个员工之后第一个画出来的不是对话：点开池里的员工只剩收件箱"
    );
    assert!(
        text.contains("employeeSessionId={chosen.session_id ?? sessionFor(chosen.agent_id)}"),
        "会话 id 不是由员工 id 现推的：换一个没有存入会话的员工就没有对话可开"
    );
    assert!(text.contains("<ChatLane"), "员工页没有流式对话框");
    assert!(
        text.contains("平台以这个员工身份"),
        "屏幕没说清是谁在答话：读者会把「平台以该员工身份跑的回合」读成「池里的进程」"
    );
}

/// 员工页先把单位定下来：多少位人、多少个座位、座位背后有没有人。
///
/// 名册上的行是地址，人是身份；只数行数会把「座位多」读成「人多」。名册读不到
/// 与「一个座位背后都没人」也不能画成同一个数。
#[test]
fn the_employee_page_says_people_and_seats_separately() {
    let text = source(&root(), "web/src/views/PeopleView.tsx");
    for needle in ["位人", "个座位", "座位背后"] {
        assert!(
            text.contains(needle),
            "员工页缺 {needle:?}：人、座位两个单位没有分开说"
        );
    }
    let hook = source(&root(), "web/src/hooks/useAgentConversation.ts");
    assert!(
        hook.contains("useAgentsStore") && hook.contains("requestProjection('agents')"),
        "名单读的不是同源派生投影 agents：人／座位的读数拿不到"
    );
    assert!(
        hook.contains("seats_without_a_person") && hook.contains("rosterPage.people"),
        "座位背后有没有人这一格没有读回来"
    );
}
