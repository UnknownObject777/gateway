use std::sync::Arc;

use gw_core::{ProjectClassification, WorkflowScene};
use redis::aio::MultiplexedConnection;
use uuid::Uuid;

use crate::error::EnterpriseError;
use crate::quota::{BoxQuotaFuture, QuotaBackend, QuotaLedger, QuotaRule, QuotaUsageEntry};

const REDIS_RECORD_LUA: &str = r"
local now_ms = tonumber(ARGV[1])
local prune_before = tonumber(ARGV[2])
local ttl_ms = tonumber(ARGV[3])
local member = ARGV[4]
for i = 1, #KEYS do
    redis.call('ZADD', KEYS[i], now_ms, member)
    if prune_before > 0 then
        redis.call('ZREMRANGEBYSCORE', KEYS[i], '-inf', prune_before)
    end
    if ttl_ms > 0 then
        redis.call('PEXPIRE', KEYS[i], ttl_ms)
    end
end
return 1
";

const REDIS_QUERY_LUA: &str = r"
local members = redis.call('ZRANGEBYSCORE', KEYS[1], '(' .. ARGV[1], '+inf')
local total_tokens = 0
local total_cost = 0.0
for _, m in ipairs(members) do
    local first_sep = string.find(m, ':', 1, true)
    if first_sep then
        local second_sep = string.find(m, ':', first_sep + 1, true)
        if second_sep then
            local tok = tonumber(string.sub(m, first_sep + 1, second_sep - 1)) or 0
            local cost = tonumber(string.sub(m, second_sep + 1)) or 0.0
            total_tokens = total_tokens + tok
            total_cost = total_cost + cost
        end
    end
end
return { tostring(total_tokens), string.format('%.12f', total_cost) }
";

struct RedisQuotaBackend {
    conn: MultiplexedConnection,
    key_prefix: String,
}

impl RedisQuotaBackend {
    fn bucket_key(
        &self,
        role: &str,
        classification: ProjectClassification,
        scene: Option<WorkflowScene>,
    ) -> String {
        match scene {
            Some(sc) => format!(
                "{}:{}:{}:scene:{}",
                self.key_prefix,
                role,
                classification.as_header_value(),
                sc.as_header_value()
            ),
            None => format!(
                "{}:{}:{}:all",
                self.key_prefix,
                role,
                classification.as_header_value()
            ),
        }
    }
}

impl QuotaBackend for RedisQuotaBackend {
    fn query_rolling_usage<'a>(
        &'a self,
        role: &'a str,
        classification: ProjectClassification,
        scene: Option<WorkflowScene>,
        cutoff_ms: i64,
    ) -> BoxQuotaFuture<'a, (u64, f64)> {
        Box::pin(async move {
            let key = self.bucket_key(role, classification, scene);
            let mut conn = self.conn.clone();
            let raw: (String, String) = redis::cmd("EVAL")
                .arg(REDIS_QUERY_LUA)
                .arg(1_usize)
                .arg(key)
                .arg(cutoff_ms)
                .query_async(&mut conn)
                .await
                .map_err(|err| EnterpriseError::Storage(format!("redis quota query: {err}")))?;
            let tokens = raw.0.parse::<u64>().unwrap_or(0);
            let cost = raw.1.parse::<f64>().unwrap_or(0.0).max(0.0);
            Ok((tokens, cost))
        })
    }

    fn record_usage(&self, entry: QuotaUsageEntry) -> BoxQuotaFuture<'_, ()> {
        Box::pin(async move {
            let event_id = Uuid::new_v4().simple();
            let member = format!(
                "{event_id}:{}:{:.12}",
                entry.actual_tokens,
                entry.actual_cost_usd.max(0.0)
            );
            let prune_before = if entry.retention_window_ms > 0 {
                entry.now_ms.saturating_sub(entry.retention_window_ms)
            } else {
                0
            };
            let mut keys = vec![
                self.bucket_key(&entry.role, entry.classification, None),
                self.bucket_key(&entry.role, entry.classification, Some(entry.scene)),
            ];
            if entry.role != "*" {
                keys.push(self.bucket_key("*", entry.classification, None));
                keys.push(self.bucket_key("*", entry.classification, Some(entry.scene)));
            }
            let mut conn = self.conn.clone();
            let mut cmd = redis::cmd("EVAL");
            cmd.arg(REDIS_RECORD_LUA).arg(keys.len());
            for k in &keys {
                cmd.arg(k);
            }
            cmd.arg(entry.now_ms)
                .arg(prune_before)
                .arg(entry.retention_window_ms.max(1_000))
                .arg(member);
            let _: i64 = cmd
                .query_async(&mut conn)
                .await
                .map_err(|err| EnterpriseError::Storage(format!("redis quota record: {err}")))?;
            Ok(())
        })
    }
}

/// Factory for distributed `Redis` (`tokio-comp`) [`QuotaLedger`] instances.
pub struct RedisQuotaLedger;

impl RedisQuotaLedger {
    pub async fn connect(
        redis_url: &str,
        key_prefix: &str,
        rules: Vec<QuotaRule>,
    ) -> Result<QuotaLedger, EnterpriseError> {
        let prefix = key_prefix.trim();
        if prefix.is_empty() {
            return Err(EnterpriseError::InvalidConfig(
                "redis quota key_prefix must not be empty".to_string(),
            ));
        }
        let client = redis::Client::open(redis_url).map_err(|err| {
            EnterpriseError::InvalidConfig(format!("invalid redis quota url: {err}"))
        })?;
        let conn = client
            .get_multiplexed_async_connection()
            .await
            .map_err(|err| {
                EnterpriseError::Storage(format!("redis quota connect failed: {err}"))
            })?;
        QuotaLedger::new(
            Arc::new(RedisQuotaBackend {
                conn,
                key_prefix: prefix.to_string(),
            }),
            rules,
        )
    }
}
