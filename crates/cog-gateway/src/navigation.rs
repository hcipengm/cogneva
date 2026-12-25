//! 前端两类读者共用的导航声明：服务端按令牌里的角色与 workspace 归属告诉前端
//! 「这个人此刻能用哪些面」，前端只渲染清单，不在代码里写死四十个活动项。
//!
//! 运营控制台看全量面（治理、变更、观测、集群、键、审计等）；客户工作台只看自己
//! 工作区里的产品面（工作台、项目、任务、对话、收件箱、文件、产出、花销、能力、知识）。

use axum::{
    extract::Extension,
    response::{IntoResponse, Response},
    Json,
};
use cog_core::Claims;
use serde::Serialize;

/// 一面：身份与标题都沿用前端活动栏的同一套词，免得「点了告警开出来的是另一面」。
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct Surface {
    pub id: &'static str,
    pub title: &'static str,
}

/// 全部运营/业务面（按前端的活动栏顺序）。
pub const ALL_SURFACES: &[Surface] = &[
    Surface {
        id: "search",
        title: "搜索",
    },
    Surface {
        id: "workspace",
        title: "工作台",
    },
    Surface {
        id: "projects",
        title: "项目",
    },
    Surface {
        id: "tasks",
        title: "任务",
    },
    Surface {
        id: "people",
        title: "员工",
    },
    Surface {
        id: "inbox",
        title: "收件箱",
    },
    Surface {
        id: "files",
        title: "文件",
    },
    Surface {
        id: "output",
        title: "产出",
    },
    Surface {
        id: "token",
        title: "Token",
    },
    Surface {
        id: "capabilities",
        title: "能力",
    },
    Surface {
        id: "wiki",
        title: "知识",
    },
    Surface {
        id: "venues",
        title: "场地",
    },
    Surface {
        id: "flow",
        title: "流程",
    },
    Surface {
        id: "progress",
        title: "进度",
    },
    Surface {
        id: "comms",
        title: "通信",
    },
    Surface {
        id: "scm",
        title: "源代码管理",
    },
    Surface {
        id: "agents",
        title: "员工",
    },
    Surface {
        id: "action-plan",
        title: "动作计划",
    },
    Surface {
        id: "datasets",
        title: "数据集",
    },
    Surface {
        id: "eval",
        title: "评测",
    },
    Surface {
        id: "snapshots",
        title: "快照",
    },
    Surface {
        id: "timeline",
        title: "时间轴",
    },
    Surface {
        id: "delivery",
        title: "构建与部署",
    },
    Surface {
        id: "changes",
        title: "变更",
    },
    Surface {
        id: "governance",
        title: "治理",
    },
    Surface {
        id: "alerts",
        title: "告警",
    },
    Surface {
        id: "observability",
        title: "观测",
    },
    Surface {
        id: "resources",
        title: "资源",
    },
    Surface {
        id: "storage",
        title: "存储",
    },
    Surface {
        id: "keys",
        title: "密钥",
    },
    Surface {
        id: "hooks",
        title: "钩子",
    },
    Surface {
        id: "plugins",
        title: "插件",
    },
    Surface {
        id: "workspaces",
        title: "工作区",
    },
    Surface {
        id: "audit",
        title: "审计",
    },
    Surface {
        id: "settings",
        title: "设置",
    },
];

/// 客户工作台能用的面：自己的工作区上下文里能做完一件事的那几条路。
/// 运营面（治理、变更、观测、集群、键、审计、插件、设置）不在这里。
pub const CUSTOMER_SURFACES: &[&str] = &[
    "workspace",
    "projects",
    "tasks",
    "people",
    "inbox",
    "files",
    "output",
    "token",
    "capabilities",
    "wiki",
];

pub fn is_admin(claims: &Claims) -> bool {
    matches!(claims.user_type, cog_core::UserType::Admin)
}

/// 这个调用方落在哪一套壳上：管理员是运营控制台，其余是客户工作台。
pub fn shell_of(claims: &Claims) -> &'static str {
    if is_admin(claims) {
        "console"
    } else {
        "customer"
    }
}

/// 按角色裁剪后的面清单；顺序沿用 [`ALL_SURFACES`]，前端不必再排序。
pub fn surfaces_for(claims: &Claims) -> Vec<Surface> {
    if is_admin(claims) {
        return ALL_SURFACES.to_vec();
    }
    ALL_SURFACES
        .iter()
        .filter(|surface| CUSTOMER_SURFACES.contains(&surface.id))
        .copied()
        .collect()
}

/// `GET /api/v1/navigation`：当前调用方的壳、可用面与工作区归属。
pub async fn navigation_handler(Extension(claims): Extension<Claims>) -> Response {
    let body = serde_json::json!({
        "shell": shell_of(&claims),
        "surfaces": surfaces_for(&claims),
        "workspaces": claims.workspace_ids,
        "user": {
            "id": claims.sub,
            "username": claims.preferred_username,
            "user_type": claims.user_type,
        },
    });
    (axum::http::StatusCode::OK, Json(body)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::UserType;

    fn claims(user_type: UserType, workspaces: &[&str]) -> Claims {
        Claims {
            sub: "u-1".into(),
            iss: "cogneva".into(),
            aud: "cogneva".into(),
            exp: 0,
            iat: 0,
            jti: "j-1".into(),
            token_use: Default::default(),
            preferred_username: "tester".into(),
            user_type,
            workspace_ids: workspaces.iter().map(|w| w.to_string()).collect(),
            permissions: vec![],
            roles: vec![],
            doc_write_paths: vec![],
        }
    }

    #[test]
    fn surface_ids_are_unique_and_titled() {
        let mut seen = std::collections::HashSet::new();
        for surface in ALL_SURFACES {
            assert!(
                seen.insert(surface.id),
                "duplicate surface id: {}",
                surface.id
            );
            assert!(!surface.title.is_empty(), "{} has no title", surface.id);
        }
        for id in CUSTOMER_SURFACES {
            assert!(
                ALL_SURFACES.iter().any(|s| s.id == *id),
                "customer surface {id} is not in the full table"
            );
        }
    }

    #[test]
    fn an_admin_gets_the_console_and_every_surface() {
        let claims = claims(UserType::Admin, &["ws-a"]);
        assert_eq!(shell_of(&claims), "console");
        assert_eq!(surfaces_for(&claims).len(), ALL_SURFACES.len());
    }

    #[test]
    fn a_standard_or_guest_user_gets_only_the_customer_surfaces() {
        for user_type in [UserType::Standard, UserType::Guest] {
            let claims = claims(user_type, &["ws-a"]);
            assert_eq!(shell_of(&claims), "customer");
            let ids: Vec<&str> = surfaces_for(&claims).iter().map(|s| s.id).collect();
            assert!(ids.contains(&"workspace"));
            assert!(ids.contains(&"projects"));
            for operator_only in [
                "governance",
                "changes",
                "keys",
                "audit",
                "observability",
                "settings",
            ] {
                assert!(
                    !ids.contains(&operator_only),
                    "{operator_only} must not be in the customer shell"
                );
            }
            assert_eq!(ids.len(), CUSTOMER_SURFACES.len());
        }
    }
}
