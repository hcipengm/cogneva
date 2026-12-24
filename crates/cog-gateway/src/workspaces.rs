//! Workspace records: the shape the projection reads from the workspace store.

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorkspaceMember {
    pub user_id: String,
    pub role: String, // "owner", "admin", "member"
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub owner_id: String,
    pub members: Vec<WorkspaceMember>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}
