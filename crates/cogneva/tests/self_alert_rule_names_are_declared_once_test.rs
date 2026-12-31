//! 「读数没读到」那两条自报的规则名，只写在一个地方。
//!
//! 这两条规则说的不是系统里的一件事，而是观察本身缺了一格：一条规则求值不出来，
//! 或者这份进程跑的配置不是部署声明的那个。名字声明在 `cog-core` 的告警契约里，
//! 写行的 `cog-observability` 读它而不是另拼一遍；改一处不会红的后果是写行的那一侧
//! 换了个字，而告警契约、报表和运维判词还在找旧名字。
//!
//! 这里判规则名只写在声明它们的那个文件里。读法、登记相减与过期判据是
//! `common::declared_once` 那一份。

use crate::common;

use common::declared_once::{Declared, Report, Wall};
use common::routes::repo_root;

/// 名字声明处，相对仓库根。
const HOME: &str = "crates/cog-core/src/contract/alerts.rs";

const SUBJECT: &str = "自报规则名";

/// 红的时候这句话是为什么：名字对不上不会报错，只会让一个来源悄悄变成另一个。
const WHY: &str = "两个拼写都合法，写行的那一侧换了字之后，读行的那一侧只是不认识这条规则，\
                   于是「读数没读到」被当成系统里的故障派下去；没有一处会报错。";

/// 这堵墙：三个名字，只许写在声明它们的那个文件里。
///
/// 名单从 `cog-core` 里读，不在本文件抄一遍：漏一个就少判一个，而少判与合规在
/// 判词上同形。
fn wall() -> Wall<'static> {
    let declared = vec![
        Declared::new(
            cog_core::contract::alerts::EVAL_FAILURE_RULE,
            cog_core::contract::alerts::EVAL_FAILURE_RULE,
        )
        .owned_by(HOME),
        Declared::new(
            cog_core::contract::alerts::CONFIG_DECLARATION_RULE,
            cog_core::contract::alerts::CONFIG_DECLARATION_RULE,
        )
        .owned_by(HOME),
        Declared::new(
            cog_core::contract::alerts::CONFIG_RULES_NOT_LOADED_RULE,
            cog_core::contract::alerts::CONFIG_RULES_NOT_LOADED_RULE,
        )
        .owned_by(HOME),
    ];
    Wall::new(SUBJECT, WHY)
        .declared(declared)
        .floor(3)
        .ceiling(3)
}

#[test]
fn every_self_alert_rule_name_is_spelled_where_it_is_declared() {
    let sites = wall().sites(&repo_root());
    Report::new(SUBJECT, WHY, &sites, &[]).assert_clean();
}
