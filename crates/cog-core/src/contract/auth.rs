use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// User account status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserStatus {
    Active,
    Inactive,
    Disabled,
    Locked,
}

impl UserStatus {
    /// Every status, for readers that have to enumerate the set.
    ///
    /// The column's closed set and every query over it read from here: a
    /// predicate that spells `active` itself agrees with the enum only until a
    /// variant is renamed, and then it matches no rows -- which reads as "no
    /// user is active" rather than as an error.
    pub const ALL: [UserStatus; 4] = [
        UserStatus::Active,
        UserStatus::Inactive,
        UserStatus::Disabled,
        UserStatus::Locked,
    ];

    /// Canonical storage representation (matches the `users.status` column).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Inactive => "inactive",
            Self::Disabled => "disabled",
            Self::Locked => "locked",
        }
    }

    /// Inverse of [`Self::as_str`]. Unknown values fall back to [`Self::Active`].
    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "inactive" => Self::Inactive,
            "disabled" => Self::Disabled,
            "locked" => Self::Locked,
            _ => Self::Active,
        }
    }
}

/// User type / tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserType {
    Admin,
    Standard,
    Guest,
}

impl UserType {
    /// Every tier, for readers that have to enumerate the set.
    ///
    /// The column's closed set and every query over it read from here. The
    /// owner is found by asking for `admin`, and a query that spells that
    /// itself would keep matching a word the enum no longer produces -- an
    /// empty answer to "who owns this instance", not an error.
    pub const ALL: [UserType; 3] = [UserType::Admin, UserType::Standard, UserType::Guest];

    /// Canonical storage representation (matches the `users.user_type` column).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Standard => "standard",
            Self::Guest => "guest",
        }
    }

    /// Inverse of [`Self::as_str`]. Unknown values fall back to [`Self::Standard`].
    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "admin" => Self::Admin,
            "guest" => Self::Guest,
            _ => Self::Standard,
        }
    }
}

/// Core user entity.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: Uuid,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub username: String,
    pub display_name: Option<String>,
    pub avatar_url: Option<String>,
    pub status: UserStatus,
    pub user_type: UserType,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// RBAC roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    SuperAdmin,
    OrgAdmin,
    Owner,
    Member,
    Visitor,
}

/// Fine-grained permissions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    AgentRead,
    AgentWrite,
    WorkspaceManageMembers,
    WorkspaceConfig,
    QuotaRead,
    QuotaAdmin,
    UserAdmin,
}

impl Role {
    pub fn is_admin(&self) -> bool {
        matches!(self, Role::SuperAdmin | Role::OrgAdmin)
    }

    pub fn is_operator(&self) -> bool {
        matches!(
            self,
            Role::SuperAdmin | Role::OrgAdmin | Role::Owner | Role::Member
        )
    }
}

/// Simplified role requirement for middleware checks.
#[derive(Debug, Clone, Copy)]
pub enum RoleRequirement {
    Admin,
    Operator,
    Viewer,
}

impl RoleRequirement {
    pub fn satisfied_by(&self, role: Role) -> bool {
        match self {
            RoleRequirement::Admin => role.is_admin(),
            RoleRequirement::Operator => role.is_operator(),
            RoleRequirement::Viewer => true,
        }
    }

    pub fn satisfied_by_any(&self, roles: &[Role]) -> bool {
        roles.iter().any(|r| self.satisfied_by(*r))
    }
}

/// What a token may be used for. Access and refresh tokens are signed the same
/// way and carry the same claims, so without this discriminator a valid access
/// token would also be redeemable at the refresh endpoint.
///
/// The serde default is `Access` on purpose: a token issued before this claim
/// existed decodes as an access token and is therefore refused at the refresh
/// endpoint. Defaulting to `Refresh` would keep legacy access tokens spendable
/// there, which is the vulnerability itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenUse {
    #[default]
    Access,
    Refresh,
}

/// JWT claims.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    pub sub: String,
    pub iss: String,
    pub aud: String,
    pub exp: i64,
    pub iat: i64,
    pub jti: String,
    /// Kind of token this is; absent in tokens issued before the claim existed,
    /// which then read as [`TokenUse::Access`].
    #[serde(default)]
    pub token_use: TokenUse,
    pub preferred_username: String,
    pub user_type: UserType,
    pub workspace_ids: Vec<String>,
    pub permissions: Vec<Permission>,
    pub roles: Vec<Role>,
    /// Document paths this principal may write back, using the same selector
    /// syntax as observable surfaces. Empty inherits the role's write rule
    /// over the registered document roots; non-empty narrows it to these grants.
    #[serde(default)]
    pub doc_write_paths: Vec<String>,
}

impl Claims {
    /// Extract the user UUID from `sub`.
    pub fn user_id(&self) -> crate::SFResult<Uuid> {
        Uuid::parse_str(&self.sub)
            .map_err(|e| crate::SFError::Validation(format!("invalid user id: {e}")))
    }
}

/// Session information.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub user_id: Uuid,
    pub workspace_id: Option<String>,
    pub login_method: String,
    pub login_ip: String,
    pub login_at: DateTime<Utc>,
    pub last_active: DateTime<Utc>,
    pub device_info: Option<String>,
}

/// Authentication method type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthType {
    Phone,
    Wechat,
    EnterpriseWechat,
    Ldap,
    Email,
}

impl AuthType {
    /// Canonical storage representation (matches `user_auth_methods.auth_type`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Phone => "phone",
            Self::Wechat => "wechat",
            Self::EnterpriseWechat => "enterprise_wechat",
            Self::Ldap => "ldap",
            Self::Email => "email",
        }
    }

    /// Inverse of [`Self::as_str`]. Unknown values fall back to [`Self::Phone`].
    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "wechat" => Self::Wechat,
            "enterprise_wechat" => Self::EnterpriseWechat,
            "ldap" => Self::Ldap,
            "email" => Self::Email,
            _ => Self::Phone,
        }
    }
}

// ---------------------------------------------------------------------------
// Auth traits — defined in core so assembly layer can inject implementations.
// ---------------------------------------------------------------------------

/// Token pair returned by [`AuthProvider::generate_token`].
#[derive(Debug, Clone)]
pub struct TokenPair {
    pub access_token: String,
    pub refresh_token: String,
}

/// Core authentication contract.
#[async_trait::async_trait]
pub trait AuthProvider: Send + Sync {
    /// Generate an access token and a refresh token for `user`.
    async fn generate_token(
        &self,
        user: &User,
        workspace_ids: Vec<String>,
        permissions: Vec<Permission>,
    ) -> crate::SFResult<TokenPair>;

    /// Verify an access or refresh token and return its claims.
    async fn verify_token(&self, token: &str) -> crate::SFResult<Claims>;

    /// Refresh an access token using a valid refresh token.
    async fn refresh_access_token(&self, refresh_token: &str) -> crate::SFResult<String>;
}

/// Session management contract.
#[async_trait::async_trait]
pub trait SessionManager: Send + Sync {
    /// Create a new session and return its session ID.
    async fn create(&self, session: SessionInfo) -> crate::SFResult<uuid::Uuid>;

    /// Retrieve a session by user ID and session ID.
    async fn get(
        &self,
        user_id: uuid::Uuid,
        session_id: uuid::Uuid,
    ) -> crate::SFResult<Option<SessionInfo>>;

    /// Destroy a session.
    async fn destroy(&self, user_id: uuid::Uuid, session_id: uuid::Uuid) -> crate::SFResult<()>;

    /// Refresh the TTL of an existing session and update `last_active`.
    async fn refresh(&self, user_id: uuid::Uuid, session_id: uuid::Uuid) -> crate::SFResult<()>;

    /// Destroy all sessions for a user.
    async fn destroy_all(&self, user_id: uuid::Uuid) -> crate::SFResult<()>;
}

/// User profile update payload.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct UserUpdate {
    pub display_name: Option<String>,
    pub avatar_url: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
}

/// User storage contract.
#[async_trait::async_trait]
pub trait UserStore: Send + Sync {
    /// Create a new user.
    async fn create(
        &self,
        username: String,
        password_hash: String,
        email: Option<String>,
        phone: Option<String>,
        display_name: Option<String>,
    ) -> crate::SFResult<User>;

    /// Find a user by username.
    async fn find_by_username(&self, username: &str) -> crate::SFResult<Option<User>>;

    /// Find a user by username, returning the user and password hash if found.
    async fn find_by_username_with_password(
        &self,
        username: &str,
    ) -> crate::SFResult<Option<(User, String)>>;

    /// Find a user by email.
    async fn find_by_email(&self, email: &str) -> crate::SFResult<Option<User>>;

    /// Find a user by ID.
    async fn find_by_id(&self, id: uuid::Uuid) -> crate::SFResult<Option<User>>;

    /// Update a user's profile.
    async fn update(&self, id: uuid::Uuid, updates: UserUpdate) -> crate::SFResult<Option<User>>;

    /// The instance owner: the user an instance gives [`UserType::Admin`] to,
    /// which is the first one to arrive.
    ///
    /// This exists for the producers that have no user of their own to name —
    /// an operator notice about the deployment is for whoever owns it, and
    /// there is no other answer that is not an invented id. `None` means an
    /// instance with no users yet, which is a deployment that has not been set
    /// up rather than an error.
    async fn find_owner(&self) -> crate::SFResult<Option<User>>;
}

/// A code-platform identity (GitHub/Gitee account) linked to a local user.
/// Tokens themselves live only in the secure-gateway Secret; the store keeps
/// references, never plaintext.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlatformIdentity {
    pub user_id: Uuid,
    pub provider: String,
    pub provider_user_id: String,
    pub login: String,
    pub access_token_ref: Option<String>,
    pub refresh_token_ref: Option<String>,
}

/// Storage contract for platform identities: connecting a GitHub/Gitee
/// account is how a local user account comes into existence.
#[async_trait::async_trait]
pub trait PlatformIdentityStore: Send + Sync {
    /// Find the local user linked to a platform identity.
    async fn find_user_by_identity(
        &self,
        provider: &str,
        provider_user_id: &str,
    ) -> crate::SFResult<Option<User>>;

    /// Link a platform identity to a local user, creating the user when the
    /// identity is unknown. Returns the user and whether it was newly created.
    /// The first user of an instance becomes [`UserType::Admin`] (the instance
    /// owner); later users are [`UserType::Standard`].
    #[allow(clippy::too_many_arguments)]
    async fn find_or_create_by_identity(
        &self,
        provider: &str,
        provider_user_id: &str,
        login: &str,
        display_name: Option<String>,
        avatar_url: Option<String>,
        access_token_ref: Option<String>,
        refresh_token_ref: Option<String>,
    ) -> crate::SFResult<(User, bool)>;

    /// Unlink one platform identity (disconnect flow). Local users and their
    /// data are not touched.
    async fn unlink_identity(&self, provider: &str, provider_user_id: &str) -> crate::SFResult<()>;
}
