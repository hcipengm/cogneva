use chrono::{Duration, Utc};
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use uuid::Uuid;

use crate::error::{AuthError, AuthResult};
use cog_core::{Claims, Permission, Role, TokenUse, User, UserType};

/// JWT configuration.
#[derive(Debug, Clone)]
pub struct JwtConfig {
    /// HMAC secret for HS256 signing. Never reuse a public or default value:
    /// anyone who knows it can forge admin tokens offline. Production
    /// deployments inject it from the install-time generated cluster Secret
    /// (see `COGNEVA_JWT_SECRET` handling in `plugin::resolve_jwt_config`);
    /// the `Default` value is a fresh random secret per process, safe for
    /// tests and local development only (tokens die on restart).
    pub secret: String,
    pub issuer: String,
    pub audience: String,
    pub access_token_ttl_minutes: i64,
    pub refresh_token_ttl_days: i64,
    /// RSA private key in PEM format (for RS256 signing).
    pub private_key_pem: Option<String>,
    /// RSA public key in PEM format (for RS256 verification).
    pub public_key_pem: Option<String>,
}

// 十五分钟：一个访问令牌的泄露窗口——短到被盗的令牌很快自己失效，长到一次
// 会话里不用反复刷新；刷新令牌另有它自己的寿命。
// cap: fixed — 十五分钟：被盗令牌很快失效，一次会话不用反复刷新
// keep: 删掉后开发令牌没有寿命，被盗令牌一直有效；由「十五分钟」兜住
const DEV_ACCESS_TOKEN_TTL_MINUTES: i64 = 15;

impl Default for JwtConfig {
    fn default() -> Self {
        Self {
            // A known literal here would let anyone forge tokens for any
            // deployment that ever fell back to defaults. Generate a fresh
            // random secret per process instead: unforgeable, at the cost of
            // invalidating tokens on restart — acceptable for the tests and
            // throwaway dev runs this default serves.
            secret: format!("dev-only-{}-{}", Uuid::new_v4(), Uuid::new_v4()),
            issuer: "cogneva".into(),
            audience: "cogneva-api".into(),
            access_token_ttl_minutes: DEV_ACCESS_TOKEN_TTL_MINUTES,
            refresh_token_ttl_days: cog_core::day::DAYS_PER_WEEK,
            private_key_pem: None,
            public_key_pem: None,
        }
    }
}

/// Manages JWT creation and verification.
pub struct JwtManager {
    config: JwtConfig,
    encoding_key: EncodingKey,
    decoding_key: DecodingKey,
    algorithm: Algorithm,
}

impl JwtManager {
    pub fn new(config: JwtConfig) -> Self {
        let (encoding_key, decoding_key, algorithm) = if let (Some(ref private), Some(ref public)) =
            (&config.private_key_pem, &config.public_key_pem)
        {
            // Never panic on configuration: a malformed PEM must not take the
            // process down. Fall back to an HS256 manager keyed by a fresh
            // random secret — unforgeable, and it fails closed (existing
            // tokens stop verifying) rather than crashing or trusting input.
            match (
                EncodingKey::from_rsa_pem(private.as_bytes()),
                DecodingKey::from_rsa_pem(public.as_bytes()),
            ) {
                (Ok(enc), Ok(dec)) => (enc, dec, Algorithm::RS256),
                (enc, dec) => {
                    let reason = match (enc, dec) {
                        (Err(e), _) | (_, Err(e)) => e.to_string(),
                        _ => unreachable!(),
                    };
                    tracing::error!(
                        "invalid RSA key PEM ({reason}); refusing RS256 and falling back to a \
                         per-process random HS256 secret — previously issued tokens will not \
                         verify"
                    );
                    Self::ephemeral_hs256_keys()
                }
            }
        } else {
            let enc = EncodingKey::from_secret(config.secret.as_bytes());
            let dec = DecodingKey::from_secret(config.secret.as_bytes());
            (enc, dec, Algorithm::HS256)
        };

        Self {
            config,
            encoding_key,
            decoding_key,
            algorithm,
        }
    }

    /// HS256 key pair backed by a fresh random secret, used as the fail-closed
    /// fallback when configured RSA keys cannot be parsed.
    fn ephemeral_hs256_keys() -> (EncodingKey, DecodingKey, Algorithm) {
        let secret = format!("fallback-{}-{}", Uuid::new_v4(), Uuid::new_v4());
        (
            EncodingKey::from_secret(secret.as_bytes()),
            DecodingKey::from_secret(secret.as_bytes()),
            Algorithm::HS256,
        )
    }

    /// Returns the algorithm currently in use.
    pub fn algorithm(&self) -> Algorithm {
        self.algorithm
    }

    /// Map a [`UserType`] to a default set of [`Role`]s.
    fn roles_for_user_type(user_type: UserType) -> Vec<Role> {
        match user_type {
            UserType::Admin => vec![Role::SuperAdmin],
            UserType::Standard => vec![Role::Member],
            UserType::Guest => vec![Role::Visitor],
        }
    }

    /// Generate an access token and a refresh token for `user`.
    pub fn generate_token(
        &self,
        user: &User,
        workspace_ids: Vec<String>,
        permissions: Vec<Permission>,
    ) -> AuthResult<(String, String)> {
        let now = Utc::now();
        let access_exp = now + Duration::minutes(self.config.access_token_ttl_minutes);
        let refresh_exp = now + Duration::days(self.config.refresh_token_ttl_days);
        let roles = Self::roles_for_user_type(user.user_type);

        let access_claims = Claims {
            sub: user.id.to_string(),
            iss: self.config.issuer.clone(),
            aud: self.config.audience.clone(),
            exp: access_exp.timestamp(),
            iat: now.timestamp(),
            jti: Uuid::new_v4().to_string(),
            token_use: TokenUse::Access,
            preferred_username: user.username.clone(),
            user_type: user.user_type,
            workspace_ids: workspace_ids.clone(),
            permissions: permissions.clone(),
            roles: roles.clone(),
            doc_write_paths: Vec::new(),
        };

        let refresh_claims = Claims {
            sub: user.id.to_string(),
            iss: self.config.issuer.clone(),
            aud: self.config.audience.clone(),
            exp: refresh_exp.timestamp(),
            iat: now.timestamp(),
            jti: Uuid::new_v4().to_string(),
            token_use: TokenUse::Refresh,
            preferred_username: user.username.clone(),
            user_type: user.user_type,
            workspace_ids,
            permissions,
            roles,
            doc_write_paths: Vec::new(),
        };

        let header = Header::new(self.algorithm);
        let access_token = encode(&header, &access_claims, &self.encoding_key)
            .map_err(|e| AuthError::TokenGenerationFailed(e.to_string()))?;
        let refresh_token = encode(&header, &refresh_claims, &self.encoding_key)
            .map_err(|e| AuthError::TokenGenerationFailed(e.to_string()))?;

        Ok((access_token, refresh_token))
    }

    /// Verify an access or refresh token and return its claims.
    pub fn verify_token(&self, token: &str) -> AuthResult<Claims> {
        let mut validation = Validation::new(self.algorithm);
        validation.set_issuer(&[&self.config.issuer]);
        validation.set_audience(&[&self.config.audience]);

        let token_data = decode::<Claims>(token, &self.decoding_key, &validation).map_err(|e| {
            match e.kind() {
                jsonwebtoken::errors::ErrorKind::ExpiredSignature => AuthError::TokenExpired,
                _ => AuthError::InvalidToken(e.to_string()),
            }
        })?;

        Ok(token_data.claims)
    }

    /// Refresh an access token using a valid refresh token.
    /// Returns a new access token string.
    ///
    /// The token's kind is checked, not just its signature and expiry: an
    /// access token presented here is refused, because the two kinds are
    /// otherwise interchangeable.
    pub fn refresh_access_token(&self, refresh_token: &str) -> AuthResult<String> {
        let claims = self.verify_token(refresh_token)?;

        // A valid access token is still the wrong kind of token here. Refusing
        // it fails closed for tokens issued before `token_use` existed too:
        // they decode as `TokenUse::Access` and never reach the exchange below.
        if claims.token_use != TokenUse::Refresh {
            return Err(AuthError::InvalidToken(
                "expected a refresh token, got an access token".into(),
            ));
        }

        let now = Utc::now();
        let exp = now + Duration::minutes(self.config.access_token_ttl_minutes);

        let new_claims = Claims {
            sub: claims.sub,
            iss: self.config.issuer.clone(),
            aud: self.config.audience.clone(),
            exp: exp.timestamp(),
            iat: now.timestamp(),
            jti: Uuid::new_v4().to_string(),
            token_use: TokenUse::Access,
            preferred_username: claims.preferred_username,
            user_type: claims.user_type,
            workspace_ids: claims.workspace_ids,
            permissions: claims.permissions,
            roles: claims.roles,
            doc_write_paths: claims.doc_write_paths,
        };

        let header = Header::new(self.algorithm);
        encode(&header, &new_claims, &self.encoding_key)
            .map_err(|e| AuthError::TokenGenerationFailed(e.to_string()))
    }
}

#[async_trait::async_trait]
impl cog_core::AuthProvider for JwtManager {
    async fn generate_token(
        &self,
        user: &cog_core::User,
        workspace_ids: Vec<String>,
        permissions: Vec<cog_core::Permission>,
    ) -> cog_core::SFResult<cog_core::TokenPair> {
        let (access, refresh) = self
            .generate_token(user, workspace_ids, permissions)
            .map_err(|e| cog_core::SFError::Auth(e.to_string()))?;
        Ok(cog_core::TokenPair {
            access_token: access,
            refresh_token: refresh,
        })
    }

    async fn verify_token(&self, token: &str) -> cog_core::SFResult<cog_core::Claims> {
        self.verify_token(token)
            .map_err(|e| cog_core::SFError::Auth(e.to_string()))
    }

    async fn refresh_access_token(&self, refresh_token: &str) -> cog_core::SFResult<String> {
        self.refresh_access_token(refresh_token)
            .map_err(|e| cog_core::SFError::Auth(e.to_string()))
    }
}

/// Generate a test RSA key pair (2048-bit) in PEM format.
#[cfg(test)]
pub fn generate_test_rsa_keypair() -> (String, String) {
    use rsa::pkcs1::{EncodeRsaPrivateKey, EncodeRsaPublicKey};
    use rsa::pkcs8::LineEnding;
    use rsa::RsaPrivateKey;

    let mut rng = rand::thread_rng();
    let private_key = RsaPrivateKey::new(&mut rng, 2048).expect("failed to generate RSA key");
    let public_key = private_key.to_public_key();

    let private_pem = private_key
        .to_pkcs1_pem(LineEnding::LF)
        .expect("failed to encode private key")
        .to_string();
    let public_pem = public_key
        .to_pkcs1_pem(LineEnding::LF)
        .expect("failed to encode public key");

    (private_pem, public_pem)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 访问令牌的寿命只有一处声明：默认值读常量，源码面 `impl Default` 的字段里不再有数字。
    #[test]
    fn the_dev_token_ttl_reads_its_name() {
        assert_eq!(
            JwtConfig::default().access_token_ttl_minutes,
            DEV_ACCESS_TOKEN_TTL_MINUTES
        );
        let body = include_str!("jwt.rs")
            .split("impl Default for JwtConfig")
            .nth(1)
            .expect("the impl is in this file")
            .split("\n}\n")
            .next()
            .unwrap();
        let bare: Vec<&str> = body
            .lines()
            .filter(|line| {
                line.split_once(':').is_some_and(|(field, value)| {
                    let value = value.trim().trim_end_matches(',');
                    !field.is_empty()
                        && field.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        && value.starts_with(|c: char| c.is_ascii_digit())
                        // 哨兵 0 与空串不是旋钮，是「没写」。
                        && value != "0"
                })
            })
            .map(str::trim)
            .collect();
        assert!(bare.is_empty(), "默认值要读具名常量：{bare:?}");
    }

    /// Strong, unique-per-run HS256 secret for the tests below. Never use a
    /// shared literal: a public test secret that reached a real config would
    /// be a forgery key.
    fn test_config() -> JwtConfig {
        JwtConfig::default()
    }

    fn test_user() -> User {
        User {
            id: Uuid::new_v4(),
            phone: Some("13800138000".into()),
            email: Some("test@example.com".into()),
            username: "testuser".into(),
            display_name: Some("Test User".into()),
            avatar_url: None,
            status: cog_core::UserStatus::Active,
            user_type: UserType::Standard,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn generate_and_verify_token() {
        let mgr = JwtManager::new(test_config());
        let user = test_user();
        let (access, refresh) = mgr
            .generate_token(&user, vec!["ws-001".into()], vec![Permission::AgentRead])
            .unwrap();

        assert!(!access.is_empty());
        assert!(!refresh.is_empty());

        let claims = mgr.verify_token(&access).unwrap();
        assert_eq!(claims.sub, user.id.to_string());
        assert_eq!(claims.preferred_username, "testuser");
        assert_eq!(claims.workspace_ids, vec!["ws-001"]);
    }

    #[test]
    fn refresh_access_token_ok() {
        let mgr = JwtManager::new(test_config());
        let user = test_user();
        let (access, refresh) = mgr.generate_token(&user, vec![], vec![]).unwrap();

        assert_eq!(
            mgr.verify_token(&refresh).unwrap().token_use,
            TokenUse::Refresh
        );

        let new_access = mgr.refresh_access_token(&refresh).unwrap();
        assert!(!new_access.is_empty());
        assert_ne!(new_access, access);

        let claims = mgr.verify_token(&new_access).unwrap();
        assert_eq!(claims.sub, user.id.to_string());
        assert_eq!(claims.token_use, TokenUse::Access);
    }

    #[test]
    fn refresh_with_access_token_is_refused() {
        // The reproduction from gitee issue #34295240: a signed, unexpired
        // access token handed to the refresh path must not buy a new one.
        let mgr = JwtManager::new(test_config());
        let user = test_user();
        let (access, _) = mgr.generate_token(&user, vec![], vec![]).unwrap();

        let err = mgr.refresh_access_token(&access).unwrap_err();
        assert!(
            matches!(err, AuthError::InvalidToken(_)),
            "access token must not be redeemable as a refresh token, got: {err}"
        );
    }

    #[test]
    fn legacy_token_without_token_use_is_an_access_token() {
        let config = JwtConfig {
            secret: "legacy-claims-test-secret".into(),
            ..test_config()
        };
        let mgr = JwtManager::new(config.clone());
        let user = test_user();
        let (access, _) = mgr.generate_token(&user, vec![], vec![]).unwrap();

        // Re-encode the same claims with the `token_use` claim stripped, which
        // is the shape of a token issued before the field existed.
        let claims = mgr.verify_token(&access).unwrap();
        let mut value = serde_json::to_value(&claims).unwrap();
        value.as_object_mut().unwrap().remove("token_use").unwrap();
        let legacy = encode(
            &Header::new(Algorithm::HS256),
            &value,
            &EncodingKey::from_secret(config.secret.as_bytes()),
        )
        .unwrap();

        assert_eq!(
            mgr.verify_token(&legacy).unwrap().token_use,
            TokenUse::Access
        );
        let err = mgr.refresh_access_token(&legacy).unwrap_err();
        assert!(matches!(err, AuthError::InvalidToken(_)));
    }

    #[test]
    fn expired_token_fails() {
        let config = JwtConfig {
            access_token_ttl_minutes: -5,
            ..test_config()
        };
        let mgr = JwtManager::new(config);
        let user = test_user();
        let (access, _) = mgr.generate_token(&user, vec![], vec![]).unwrap();

        let err = mgr.verify_token(&access).unwrap_err();
        assert!(matches!(err, AuthError::TokenExpired));
    }

    #[test]
    fn invalid_rsa_pem_falls_back_without_panicking() {
        let config = JwtConfig {
            private_key_pem: Some("not-a-pem".into()),
            public_key_pem: Some("also-not-a-pem".into()),
            ..test_config()
        };
        let mgr = JwtManager::new(config);
        // Fail-closed fallback: HS256 with a random per-process secret.
        assert_eq!(mgr.algorithm(), Algorithm::HS256);

        let user = test_user();
        let (access, _) = mgr.generate_token(&user, vec![], vec![]).unwrap();
        let claims = mgr.verify_token(&access).unwrap();
        assert_eq!(claims.sub, user.id.to_string());
    }

    #[test]
    fn rs256_generate_and_verify_token() {
        let (private_pem, public_pem) = generate_test_rsa_keypair();
        let config = JwtConfig {
            private_key_pem: Some(private_pem),
            public_key_pem: Some(public_pem),
            ..test_config()
        };
        let mgr = JwtManager::new(config);
        assert_eq!(mgr.algorithm(), Algorithm::RS256);

        let user = test_user();
        let (access, refresh) = mgr
            .generate_token(&user, vec!["ws-rs256".into()], vec![Permission::AgentRead])
            .unwrap();

        assert!(!access.is_empty());
        assert!(!refresh.is_empty());

        let claims = mgr.verify_token(&access).unwrap();
        assert_eq!(claims.sub, user.id.to_string());
        assert_eq!(claims.workspace_ids, vec!["ws-rs256"]);
    }

    #[test]
    fn rs256_refresh_access_token_ok() {
        let (private_pem, public_pem) = generate_test_rsa_keypair();
        let config = JwtConfig {
            private_key_pem: Some(private_pem),
            public_key_pem: Some(public_pem),
            ..test_config()
        };
        let mgr = JwtManager::new(config);
        let user = test_user();
        let (access, refresh) = mgr.generate_token(&user, vec![], vec![]).unwrap();

        assert_eq!(
            mgr.verify_token(&refresh).unwrap().token_use,
            TokenUse::Refresh
        );

        let new_access = mgr.refresh_access_token(&refresh).unwrap();
        assert!(!new_access.is_empty());
        assert_ne!(new_access, access);

        let claims = mgr.verify_token(&new_access).unwrap();
        assert_eq!(claims.sub, user.id.to_string());
        assert_eq!(claims.token_use, TokenUse::Access);
    }

    #[test]
    fn rs256_refresh_with_access_token_is_refused() {
        let (private_pem, public_pem) = generate_test_rsa_keypair();
        let config = JwtConfig {
            private_key_pem: Some(private_pem),
            public_key_pem: Some(public_pem),
            ..test_config()
        };
        let mgr = JwtManager::new(config);
        let user = test_user();
        let (access, refresh) = mgr.generate_token(&user, vec![], vec![]).unwrap();

        let err = mgr.refresh_access_token(&access).unwrap_err();
        assert!(matches!(err, AuthError::InvalidToken(_)));

        // The genuine refresh token is still accepted.
        assert!(!mgr.refresh_access_token(&refresh).unwrap().is_empty());
    }

    #[test]
    fn rs256_token_fails_with_wrong_public_key() {
        let (private_pem, _public_pem) = generate_test_rsa_keypair();
        let (_other_private, other_public) = generate_test_rsa_keypair();

        let config = JwtConfig {
            private_key_pem: Some(private_pem),
            public_key_pem: Some(other_public),
            ..test_config()
        };
        let mgr = JwtManager::new(config);
        let user = test_user();
        let (access, _) = mgr.generate_token(&user, vec![], vec![]).unwrap();

        let err = mgr.verify_token(&access).unwrap_err();
        assert!(matches!(err, AuthError::InvalidToken(_)));
    }
}
