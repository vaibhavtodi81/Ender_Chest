use chrono::{DateTime, Utc};
use redis::{Script, aio::ConnectionManager};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionMetadata {
    pub id: String,
    pub device: String,
    pub user_agent: String,
    pub ip: String,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UserSessionInfo {
    pub id: String,
    pub device: String,
    pub user_agent: String,
    pub ip: String,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub current: bool,
}

#[derive(Clone)]
pub struct RedisStore {
    manager: ConnectionManager,
    namespace: String,
}

#[derive(Debug, Error)]
pub enum RedisStoreError {
    #[error("Redis operation failed: {0}")]
    Redis(#[from] redis::RedisError),
    #[error("Redis value could not be serialized: {0}")]
    Json(#[from] serde_json::Error),
}

impl RedisStore {
    pub fn new(manager: ConnectionManager) -> Self {
        Self {
            manager,
            namespace: String::new(),
        }
    }

    pub fn with_prefix(manager: ConnectionManager, namespace: impl Into<String>) -> Self {
        Self {
            manager,
            namespace: namespace.into().trim_matches(':').to_owned(),
        }
    }

    fn key(&self, key: &str) -> String {
        if self.namespace.is_empty() {
            key.to_owned()
        } else {
            format!("{}:{key}", self.namespace)
        }
    }

    pub async fn ping(&self) -> Result<(), RedisStoreError> {
        let mut connection = self.manager.clone();
        redis::cmd("PING")
            .query_async::<String>(&mut connection)
            .await?;
        Ok(())
    }

    pub async fn put_user_session(
        &self,
        token_hash: &str,
        user_id: Uuid,
        ttl_secs: u64,
    ) -> Result<(), RedisStoreError> {
        let mut connection = self.manager.clone();
        let session_key = self.key(&format!("sess:{token_hash}"));
        let user_key = self.key(&format!("user_sess:{user_id}"));
        redis::pipe()
            .atomic()
            .cmd("SET")
            .arg(session_key)
            .arg(user_id.to_string())
            .arg("EX")
            .arg(ttl_secs.max(1))
            .ignore()
            .cmd("SADD")
            .arg(user_key.clone())
            .arg(token_hash)
            .ignore()
            .cmd("EXPIRE")
            .arg(user_key)
            .arg(7 * 24 * 60 * 60)
            .ignore()
            .query_async::<()>(&mut connection)
            .await?;
        Ok(())
    }

    pub async fn put_user_session_with_meta(
        &self,
        token_hash: &str,
        user_id: Uuid,
        ttl_secs: u64,
        meta: &SessionMetadata,
    ) -> Result<(), RedisStoreError> {
        self.put_user_session(token_hash, user_id, ttl_secs).await?;
        let mut connection = self.manager.clone();
        let meta_key = self.key(&format!("sess_meta:{token_hash}"));
        let value = serde_json::to_string(meta)?;
        redis::cmd("SET")
            .arg(meta_key)
            .arg(value)
            .arg("EX")
            .arg(ttl_secs.max(1))
            .query_async::<()>(&mut connection)
            .await?;
        Ok(())
    }

    pub async fn touch_user_session(&self, token_hash: &str) -> Result<(), RedisStoreError> {
        let mut connection = self.manager.clone();
        let meta_key = self.key(&format!("sess_meta:{token_hash}"));
        let raw: Option<String> = redis::cmd("GET")
            .arg(&meta_key)
            .query_async(&mut connection)
            .await?;
        let Some(raw) = raw else {
            return Ok(());
        };
        if let Ok(mut meta) = serde_json::from_str::<SessionMetadata>(&raw) {
            let now = Utc::now();
            if (now - meta.last_seen_at).num_seconds() >= 30 {
                meta.last_seen_at = now;
                let updated = serde_json::to_string(&meta)?;
                redis::cmd("SET")
                    .arg(&meta_key)
                    .arg(updated)
                    .arg("KEEPTTL")
                    .query_async::<()>(&mut connection)
                    .await?;
            }
        }
        Ok(())
    }

    pub async fn list_user_sessions(
        &self,
        user_id: Uuid,
        current_token_hash: Option<&str>,
    ) -> Result<Vec<UserSessionInfo>, RedisStoreError> {
        let mut connection = self.manager.clone();
        let user_key = self.key(&format!("user_sess:{user_id}"));
        let hashes: Vec<String> = redis::cmd("SMEMBERS")
            .arg(&user_key)
            .query_async(&mut connection)
            .await?;
        let mut sessions = Vec::new();
        let mut stale = Vec::new();
        for token_hash in hashes {
            let exists: Option<String> = redis::cmd("GET")
                .arg(self.key(&format!("sess:{token_hash}")))
                .query_async(&mut connection)
                .await?;
            if exists.is_none() {
                stale.push(token_hash);
                continue;
            }
            let meta_raw: Option<String> = redis::cmd("GET")
                .arg(self.key(&format!("sess_meta:{token_hash}")))
                .query_async(&mut connection)
                .await?;
            let current = current_token_hash == Some(token_hash.as_str());
            if let Some(meta) =
                meta_raw.and_then(|raw| serde_json::from_str::<SessionMetadata>(&raw).ok())
            {
                sessions.push(UserSessionInfo {
                    id: meta.id,
                    device: meta.device,
                    user_agent: meta.user_agent,
                    ip: meta.ip,
                    created_at: meta.created_at,
                    last_seen_at: meta.last_seen_at,
                    current,
                });
            } else {
                let fallback_id = token_hash.chars().take(16).collect::<String>();
                let now = Utc::now();
                sessions.push(UserSessionInfo {
                    id: fallback_id,
                    device: "Active session".into(),
                    user_agent: String::new(),
                    ip: String::new(),
                    created_at: now,
                    last_seen_at: now,
                    current,
                });
            }
        }
        if !stale.is_empty() {
            let mut pipe = redis::pipe();
            for h in stale {
                pipe.cmd("SREM")
                    .arg(&user_key)
                    .arg(&h)
                    .ignore()
                    .cmd("DEL")
                    .arg(self.key(&format!("sess_meta:{h}")))
                    .ignore();
            }
            let _ = pipe.query_async::<()>(&mut connection).await;
        }
        sessions.sort_by(|a, b| {
            b.current
                .cmp(&a.current)
                .then_with(|| b.last_seen_at.cmp(&a.last_seen_at))
        });
        Ok(sessions)
    }

    pub async fn revoke_user_session_by_id(
        &self,
        user_id: Uuid,
        session_id: &str,
        current_token_hash: Option<&str>,
    ) -> Result<Option<bool>, RedisStoreError> {
        let mut connection = self.manager.clone();
        let user_key = self.key(&format!("user_sess:{user_id}"));
        let hashes: Vec<String> = redis::cmd("SMEMBERS")
            .arg(&user_key)
            .query_async(&mut connection)
            .await?;
        for token_hash in hashes {
            let meta_raw: Option<String> = redis::cmd("GET")
                .arg(self.key(&format!("sess_meta:{token_hash}")))
                .query_async(&mut connection)
                .await?;
            let id = meta_raw
                .and_then(|raw| serde_json::from_str::<SessionMetadata>(&raw).ok())
                .map(|meta| meta.id)
                .unwrap_or_else(|| token_hash.chars().take(16).collect());
            if id == session_id {
                let is_current = current_token_hash == Some(token_hash.as_str());
                self.delete_user_session(&token_hash, user_id).await?;
                return Ok(Some(is_current));
            }
        }
        Ok(None)
    }

    pub async fn revoke_other_user_sessions(
        &self,
        user_id: Uuid,
        current_token_hash: &str,
    ) -> Result<usize, RedisStoreError> {
        let mut connection = self.manager.clone();
        let user_key = self.key(&format!("user_sess:{user_id}"));
        let hashes: Vec<String> = redis::cmd("SMEMBERS")
            .arg(&user_key)
            .query_async(&mut connection)
            .await?;
        let mut revoked = 0;
        for token_hash in hashes {
            if token_hash != current_token_hash {
                self.delete_user_session(&token_hash, user_id).await?;
                revoked += 1;
            }
        }
        Ok(revoked)
    }

    pub async fn get_user_session(
        &self,
        token_hash: &str,
    ) -> Result<Option<Uuid>, RedisStoreError> {
        let mut connection = self.manager.clone();
        let value: Option<String> = redis::cmd("GET")
            .arg(self.key(&format!("sess:{token_hash}")))
            .query_async(&mut connection)
            .await?;
        Ok(value.and_then(|id| Uuid::parse_str(&id).ok()))
    }

    pub async fn delete_user_session(
        &self,
        token_hash: &str,
        user_id: Uuid,
    ) -> Result<(), RedisStoreError> {
        let mut connection = self.manager.clone();
        redis::pipe()
            .atomic()
            .cmd("DEL")
            .arg(self.key(&format!("sess:{token_hash}")))
            .ignore()
            .cmd("DEL")
            .arg(self.key(&format!("sess_meta:{token_hash}")))
            .ignore()
            .cmd("SREM")
            .arg(self.key(&format!("user_sess:{user_id}")))
            .arg(token_hash)
            .ignore()
            .query_async::<()>(&mut connection)
            .await?;
        Ok(())
    }

    pub async fn revoke_all_user_sessions(&self, user_id: Uuid) -> Result<(), RedisStoreError> {
        let mut connection = self.manager.clone();
        let user_key = self.key(&format!("user_sess:{user_id}"));
        let session_prefix = self.key("sess:");
        let meta_prefix = self.key("sess_meta:");
        Script::new(
            "local sessions = redis.call('SMEMBERS', KEYS[1]); \
             for i = 1, #sessions do \
               redis.call('DEL', ARGV[1] .. sessions[i]); \
               redis.call('DEL', ARGV[2] .. sessions[i]); \
             end; \
             redis.call('DEL', KEYS[1]); return #sessions",
        )
        .key(user_key)
        .arg(session_prefix)
        .arg(meta_prefix)
        .invoke_async::<i64>(&mut connection)
        .await?;
        Ok(())
    }

    pub async fn put_ephemeral_json<T: Serialize>(
        &self,
        key: &str,
        value: &T,
        ttl_secs: u64,
    ) -> Result<(), RedisStoreError> {
        let mut connection = self.manager.clone();
        let value = serde_json::to_string(value)?;
        redis::cmd("SET")
            .arg(self.key(key))
            .arg(value)
            .arg("EX")
            .arg(ttl_secs.max(1))
            .query_async::<()>(&mut connection)
            .await?;
        Ok(())
    }

    pub async fn take_ephemeral_json<T: DeserializeOwned>(
        &self,
        key: &str,
    ) -> Result<Option<T>, RedisStoreError> {
        let mut connection = self.manager.clone();
        let value: Option<String> = redis::cmd("GETDEL")
            .arg(self.key(key))
            .query_async(&mut connection)
            .await?;
        value
            .map(|json| serde_json::from_str(&json).map_err(RedisStoreError::from))
            .transpose()
    }

    pub async fn check_rate_limit(
        &self,
        bucket: &str,
        subject: &str,
        limit: u32,
        window_secs: u64,
    ) -> Result<(), crate::error::AppError> {
        let digest = hex::encode(Sha256::digest(subject.as_bytes()));
        let key = self.key(&format!("rl:{bucket}:{digest}"));
        let mut connection = self.manager.clone();
        let count: i64 = Script::new(
            "local count = redis.call('INCR', KEYS[1]); \
             if count == 1 then redis.call('EXPIRE', KEYS[1], ARGV[1]); end; return count",
        )
        .key(key)
        .arg(window_secs.max(1))
        .invoke_async(&mut connection)
        .await
        .map_err(|_| crate::error::AppError::unavailable("Rate-limit store is unavailable"))?;
        if count > i64::from(limit) {
            return Err(crate::error::AppError::new(
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                "RATE_LIMITED",
                "Too many attempts. Try again later.",
            ));
        }
        Ok(())
    }

    pub async fn cache_get<T: DeserializeOwned>(
        &self,
        key: &str,
    ) -> Result<Option<T>, RedisStoreError> {
        let mut connection = self.manager.clone();
        let value: Option<String> = redis::cmd("GET")
            .arg(self.key(&format!("cache:{key}")))
            .query_async(&mut connection)
            .await?;
        value
            .map(|json| serde_json::from_str(&json).map_err(RedisStoreError::from))
            .transpose()
    }

    pub async fn cache_set<T: Serialize>(
        &self,
        key: &str,
        value: &T,
        ttl_secs: Option<u64>,
    ) -> Result<(), RedisStoreError> {
        let mut connection = self.manager.clone();
        let value = serde_json::to_string(value)?;
        let mut command = redis::cmd("SET");
        command.arg(self.key(&format!("cache:{key}"))).arg(value);
        if let Some(ttl) = ttl_secs {
            command.arg("EX").arg(ttl.max(1));
        }
        command.query_async::<()>(&mut connection).await?;
        Ok(())
    }

    pub async fn cache_del(&self, key: &str) -> Result<(), RedisStoreError> {
        let mut connection = self.manager.clone();
        redis::cmd("DEL")
            .arg(self.key(&format!("cache:{key}")))
            .query_async::<()>(&mut connection)
            .await?;
        Ok(())
    }

    pub async fn clear_namespace(&self) -> Result<(), RedisStoreError> {
        if self.namespace.is_empty() {
            return Ok(());
        }
        let mut connection = self.manager.clone();
        let pattern = self.key("*");
        let mut cursor = 0_u64;
        loop {
            let (next, keys): (u64, Vec<String>) = redis::cmd("SCAN")
                .arg(cursor)
                .arg("MATCH")
                .arg(&pattern)
                .arg("COUNT")
                .arg(100)
                .query_async(&mut connection)
                .await?;
            if !keys.is_empty() {
                redis::cmd("DEL")
                    .arg(keys)
                    .query_async::<()>(&mut connection)
                    .await?;
            }
            if next == 0 {
                break;
            }
            cursor = next;
        }
        Ok(())
    }
}
