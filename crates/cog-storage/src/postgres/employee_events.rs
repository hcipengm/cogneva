//! 员工身份事实的读面：加入、更名、退场都在同一条流上。
//!
//! 名册（`redis/registry.rs`）回答「此刻这一行是什么样」；这里回答两个更长的
//! 问题：这个人曾经叫什么，以及现在这一组名字能不能在流里找到出处。读的是
//! `kinds_of("employee")` 一次给出的整族词——旧细词 `employee_number_allocated`、
//! `employee_retired` 与聚合词 `employee` 的每一步——不在这里另拼一份 `kind IN (…)`，
//! 否则新写的一步会从历史里静默消失，而那种缺失在读数上读作「没有发生过」。
//!
//! 失败口径：读不懂的 step 是错误，不是空行。一个读侧悄悄丢掉它不认识的一步，
//! 与「这个人从未来过」在输出上同形；门因此拿不到可判的读数，只能退 2。

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use sqlx::PgPool;

/// 一条员工事实的原始行（信封列＋已解析的载荷）。
#[derive(Debug, Clone, PartialEq)]
pub struct IdentityFactRow {
    pub event_id: String,
    pub at: DateTime<Utc>,
    pub kind: String,
    pub step: String,
    pub agent_id: String,
    pub attributes: serde_json::Value,
}

/// 员工身份流上的一次发生。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmployeeIdentityEvent {
    /// 加入：第一次以这个名字出现（或重新加入）。
    Joined {
        at: DateTime<Utc>,
        agent_id: String,
        name: Option<String>,
        number: Option<u32>,
    },
    /// 更名：同一个人从旧名换成新名。
    Renamed {
        at: DateTime<Utc>,
        agent_id: String,
        previous_name: String,
        next_name: String,
    },
    /// 退场：工号不回收，名字留在历史里。
    Retired { at: DateTime<Utc>, agent_id: String },
}

/// 折出来的当前行：流里最后一条关于这个人的状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentEmployee {
    pub name: Option<String>,
    pub number: Option<u32>,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    pub retired_at: Option<DateTime<Utc>>,
}

impl CurrentEmployee {
    pub fn is_active(&self) -> bool {
        self.retired_at.is_none()
    }
}

/// 门判不过的形状。每一条都点名是谁、为什么——不把一个集合的失败压成一句
/// 「历史不一致」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentityProblem {
    RetirementWithoutJoin {
        agent_id: String,
    },
    RenameWithoutJoin {
        agent_id: String,
    },
    RenameFromANameThisPersonNeverHad {
        agent_id: String,
        previous_name: String,
    },
}

/// 当前 ∪ 历史。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EmployeeIdentityHistory {
    /// 全部事实，按 `at`、`event_id` 排过。
    pub events: Vec<EmployeeIdentityEvent>,
    /// 每个人此刻的那一行。
    pub current: BTreeMap<String, CurrentEmployee>,
    /// 流里出现过的每一个名字：人的 id 与每一次注册／更名留下的名字。
    pub names: BTreeSet<String>,
    /// 每个人曾经用过的名字。
    pub agent_names: BTreeMap<String, BTreeSet<String>>,
    /// 门判不过的形状。
    pub problems: Vec<IdentityProblem>,
}

impl EmployeeIdentityHistory {
    pub fn is_consistent(&self) -> bool {
        self.problems.is_empty()
    }
}

/// 读不懂一条员工事实：不猜、不丢，整次读失败。
#[derive(Debug, thiserror::Error)]
pub enum IdentityHistoryError {
    #[error("read employee identity facts: {0}")]
    Database(#[from] sqlx::Error),
    #[error("employee event {event_id} has no `{field}` in its payload")]
    MissingField { event_id: String, field: String },
    #[error("employee event {event_id} has step `{step}`; this reader does not know it")]
    UnknownStep { event_id: String, step: String },
}

/// 从库上读整族员工事实并折成「当前 ∪ 历史」。
pub async fn read_identity_history(
    pool: &PgPool,
) -> Result<EmployeeIdentityHistory, IdentityHistoryError> {
    let kinds = cog_core::kinds_of(cog_core::contract::employee_events::EMPLOYEE_SUBJECT_KIND)
        .expect("`employee` is a declared kind family")
        .iter()
        .map(|kind| (*kind).to_string())
        .collect::<Vec<_>>();
    let rows: Vec<(String, DateTime<Utc>, String, String, String, String)> = sqlx::query_as(
        "SELECT event_id, at, kind, step, agent_id, attributes \
           FROM cogneva_event \
          WHERE kind = ANY($1) \
          ORDER BY at, event_id",
    )
    .bind(&kinds)
    .fetch_all(pool)
    .await?;

    let mut facts = Vec::with_capacity(rows.len());
    for (event_id, at, kind, step, agent_id, attributes) in rows {
        let attributes: serde_json::Value =
            serde_json::from_str(&attributes).map_err(|e| IdentityHistoryError::MissingField {
                event_id: event_id.clone(),
                field: format!("attributes (not JSON: {e})"),
            })?;
        facts.push(IdentityFactRow {
            event_id,
            at,
            kind,
            step,
            agent_id,
            attributes,
        });
    }
    fold_identity_history(facts)
}

/// 纯折叠：把一串员工事实折成当前行、名字历史与判不过的形状。
///
/// 事件按时刻先后进来；同一个人后来的事件覆盖先前的状态，但**任何**名字都不从
/// 历史里删除。更名不是「改名成功」的凭据，它只追加一条旧名→新名的事实；旧名
/// 之所以还在，是因为流不改写，而不是因为某一行还留着它。
pub fn fold_identity_history(
    facts: impl IntoIterator<Item = IdentityFactRow>,
) -> Result<EmployeeIdentityHistory, IdentityHistoryError> {
    let mut history = EmployeeIdentityHistory::default();

    for fact in facts {
        let name = |field: &str| -> Result<String, IdentityHistoryError> {
            fact.attributes
                .get(field)
                .and_then(|value| value.as_str())
                .filter(|value| !value.trim().is_empty())
                .map(str::to_string)
                .ok_or_else(|| IdentityHistoryError::MissingField {
                    event_id: fact.event_id.clone(),
                    field: field.to_string(),
                })
        };

        history.names.insert(fact.agent_id.clone());

        let event = if fact.kind == cog_core::contract::employee_events::EMPLOYEE_SUBJECT_KIND {
            match fact.step.as_str() {
                "registered" => {
                    let name = fact
                        .attributes
                        .get("hostname")
                        .and_then(|value| value.as_str())
                        .filter(|value| !value.trim().is_empty())
                        .map(str::to_string);
                    let number = fact
                        .attributes
                        .get("number")
                        .and_then(|value| value.as_u64())
                        .and_then(|number| u32::try_from(number).ok());
                    EmployeeIdentityEvent::Joined {
                        at: fact.at,
                        agent_id: fact.agent_id.clone(),
                        name,
                        number,
                    }
                }
                cog_core::contract::employee_events::RENAMED => EmployeeIdentityEvent::Renamed {
                    at: fact.at,
                    agent_id: fact.agent_id.clone(),
                    previous_name: name("previous_name")?,
                    next_name: name("next_name")?,
                },
                other => {
                    return Err(IdentityHistoryError::UnknownStep {
                        event_id: fact.event_id,
                        step: other.to_string(),
                    });
                }
            }
        } else if fact.kind == cog_core::contract::employee_events::RETIRED {
            EmployeeIdentityEvent::Retired {
                at: fact.at,
                agent_id: fact.agent_id.clone(),
            }
        } else if fact.kind == cog_core::contract::employee_events::NUMBER_ALLOCATED {
            let number = fact
                .attributes
                .get("number")
                .and_then(|value| value.as_u64())
                .and_then(|number| u32::try_from(number).ok());
            EmployeeIdentityEvent::Joined {
                at: fact.at,
                agent_id: fact.agent_id.clone(),
                name: None,
                number,
            }
        } else {
            return Err(IdentityHistoryError::UnknownStep {
                event_id: fact.event_id,
                step: fact.step,
            });
        };

        match &event {
            EmployeeIdentityEvent::Joined {
                at,
                agent_id,
                name,
                number,
            } => {
                let row =
                    history
                        .current
                        .entry(agent_id.clone())
                        .or_insert_with(|| CurrentEmployee {
                            name: None,
                            number: None,
                            first_seen: *at,
                            last_seen: *at,
                            retired_at: None,
                        });
                if name.is_some() {
                    row.name = name.clone();
                }
                if number.is_some() {
                    row.number = *number;
                }
                row.last_seen = *at;
                row.retired_at = None;
                let seen = history.agent_names.entry(agent_id.clone()).or_default();
                seen.insert(agent_id.clone());
                if let Some(name) = name {
                    history.names.insert(name.clone());
                    seen.insert(name.clone());
                }
            }
            EmployeeIdentityEvent::Renamed {
                at,
                agent_id,
                previous_name,
                next_name,
            } => {
                let seen = history.agent_names.entry(agent_id.clone()).or_default();
                if !seen.contains(previous_name) && previous_name != agent_id {
                    history
                        .problems
                        .push(IdentityProblem::RenameFromANameThisPersonNeverHad {
                            agent_id: agent_id.clone(),
                            previous_name: previous_name.clone(),
                        });
                }
                seen.insert(previous_name.clone());
                seen.insert(next_name.clone());
                history.names.insert(previous_name.clone());
                history.names.insert(next_name.clone());
                if let Some(row) = history.current.get_mut(agent_id) {
                    row.name = Some(next_name.clone());
                    row.last_seen = *at;
                } else {
                    history.problems.push(IdentityProblem::RenameWithoutJoin {
                        agent_id: agent_id.clone(),
                    });
                }
            }
            EmployeeIdentityEvent::Retired { at, agent_id } => {
                if let Some(row) = history.current.get_mut(agent_id) {
                    row.retired_at = Some(*at);
                    row.last_seen = *at;
                } else {
                    history
                        .problems
                        .push(IdentityProblem::RetirementWithoutJoin {
                            agent_id: agent_id.clone(),
                        });
                }
            }
        }

        history.events.push(event);
    }

    Ok(history)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn row(
        event_id: &str,
        at: i64,
        kind: &str,
        step: &str,
        agent_id: &str,
        attributes: serde_json::Value,
    ) -> IdentityFactRow {
        IdentityFactRow {
            event_id: event_id.into(),
            at: Utc.timestamp_opt(at, 0).unwrap(),
            kind: kind.into(),
            step: step.into(),
            agent_id: agent_id.into(),
            attributes,
        }
    }

    /// 注册 → 更名 → 退场：当前行用新名，历史里旧名与新名都在，退场后仍可追溯。
    #[test]
    fn a_rename_keeps_the_old_name_and_a_retirement_keeps_the_person() {
        let history = fold_identity_history(vec![
            row(
                "e-1",
                100,
                "employee",
                "registered",
                "employee:7",
                serde_json::json!({"role": "worker", "hostname": "pod-a", "number": 7}),
            ),
            row(
                "e-2",
                200,
                "employee",
                "renamed",
                "employee:7",
                serde_json::json!({"previous_name": "pod-a", "next_name": "pod-b"}),
            ),
            row(
                "e-3",
                300,
                "employee_retired",
                "retired",
                "employee:7",
                serde_json::json!({}),
            ),
        ])
        .expect("every fact decodes");

        assert!(history.is_consistent(), "{:?}", history.problems);
        assert_eq!(history.current["employee:7"].name.as_deref(), Some("pod-b"));
        assert_eq!(history.current["employee:7"].number, Some(7));
        assert!(!history.current["employee:7"].is_active());
        assert!(history.names.contains("pod-a"), "旧名必须还在");
        assert!(history.names.contains("pod-b"));
        assert!(history.agent_names["employee:7"].contains("pod-a"));
        assert_eq!(history.events.len(), 3);
    }

    /// 旧的发号词只要 kind 对就认，不要求它有一个新写法的 step。
    #[test]
    fn the_legacy_number_word_is_a_join_with_its_number() {
        let history = fold_identity_history(vec![row(
            "e-1",
            100,
            "employee_number_allocated",
            "ok",
            "employee:7",
            serde_json::json!({"number": 7, "person": "employee:7"}),
        )])
        .expect("the legacy row decodes");
        assert_eq!(history.current["employee:7"].number, Some(7));
        assert!(history.current["employee:7"].is_active());
        assert!(history.is_consistent());
    }

    /// 没有加入过的退场是门要判的红：流里冒出一个从未来过的人。
    #[test]
    fn a_retirement_without_a_join_is_a_problem() {
        let history = fold_identity_history(vec![row(
            "e-1",
            100,
            "employee_retired",
            "retired",
            "employee:9",
            serde_json::json!({}),
        )])
        .expect("the fact decodes");
        assert_eq!(
            history.problems,
            vec![IdentityProblem::RetirementWithoutJoin {
                agent_id: "employee:9".into()
            }]
        );
    }

    /// 从别人的名字改成自己的名字，不是这个人的一次更名。
    #[test]
    fn a_rename_from_a_name_this_person_never_had_is_a_problem() {
        let history = fold_identity_history(vec![
            row(
                "e-1",
                100,
                "employee",
                "registered",
                "employee:7",
                serde_json::json!({"hostname": "pod-a", "number": 7}),
            ),
            row(
                "e-2",
                200,
                "employee",
                "renamed",
                "employee:7",
                serde_json::json!({"previous_name": "pod-z", "next_name": "pod-b"}),
            ),
        ])
        .expect("every fact decodes");
        assert_eq!(
            history.problems,
            vec![IdentityProblem::RenameFromANameThisPersonNeverHad {
                agent_id: "employee:7".into(),
                previous_name: "pod-z".into(),
            }]
        );
        assert!(history.names.contains("pod-z"), "问题行也不许从历史里丢");
    }

    /// 读不懂的 step 是错误，不是空行：读侧丢掉一步，读数会读成「没发生过」。
    #[test]
    fn an_unknown_employee_step_is_an_error_not_a_dropped_row() {
        let error = fold_identity_history(vec![row(
            "e-1",
            100,
            "employee",
            "promoted",
            "employee:7",
            serde_json::json!({}),
        )])
        .expect_err("an unknown step must not fold");
        assert!(matches!(
            error,
            IdentityHistoryError::UnknownStep { ref step, .. } if step == "promoted"
        ));
    }

    /// 门的 `kind IN (...)` 必须与 `kinds_of("employee")` 是同一族词；读侧
    /// 自己拼一份列表时，新写的一步会从门里静默消失。
    #[test]
    fn the_gate_reads_the_same_kind_family_this_reader_reads() {
        let gate = include_str!("../../../../deploy/scripts/check-identity-history.sh");
        for kind in cog_core::kinds_of("employee").expect("employee family") {
            assert!(
                gate.contains(&format!("'{kind}'")),
                "the gate no longer reads the employee kind `{kind}`"
            );
        }
    }
}
