//! Storage accounting and cleanup for disposable observability data.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::Result;

use super::{now_ms, Store};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const PRUNE_BATCH_SIZE: i64 = 16;

fn validate_retention(days: u16) -> Result<u16> {
    match days {
        0 | 7 | 30 | 90 => Ok(days),
        _ => Err(crate::Error::Config(
            "detail_retention_days must be 0, 7, 30 or 90".into(),
        )),
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct StatisticsStorage {
    pub bytes: i64,
    pub call_count: i64,
    pub trace_count: i64,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum StatisticsStorageScope {
    #[default]
    Details,
    All,
}

impl Store {
    pub async fn detail_retention_days(&self) -> Result<u16> {
        let json: Option<String> = sqlx::query_scalar(
            "SELECT value_json FROM service_settings WHERE setting_key = 'llm_detail_retention_days'",
        )
        .fetch_optional(&self.pool)
        .await?;
        match json {
            Some(value) => validate_retention(serde_json::from_str(&value)?),
            None => Ok(0),
        }
    }

    pub async fn set_observability_settings(
        &self,
        detailed_logging: bool,
        detail_retention_days: u16,
    ) -> Result<()> {
        validate_retention(detail_retention_days)?;
        let _write = self.writes.lock().await;
        sqlx::query(
            "INSERT INTO service_settings(setting_key, value_json, updated_at_ms) VALUES
             ('llm_detailed_logging', ?1, ?3), ('llm_detail_retention_days', ?2, ?3)
             ON CONFLICT(setting_key) DO UPDATE SET
                value_json = excluded.value_json, updated_at_ms = excluded.updated_at_ms",
        )
        .bind(detailed_logging.to_string())
        .bind(detail_retention_days.to_string())
        .bind(now_ms())
        .execute(&self.pool)
        .await?;
        self.retention_changed.notify_one();
        Ok(())
    }

    pub(crate) async fn maintain_detail_storage(&self) {
        let mut delay = Duration::from_secs(5);
        loop {
            tokio::select! {
                () = tokio::time::sleep(delay) => {}
                () = self.retention_changed.notified() => {}
            }
            if let Err(error) = self.prune_call_details(now_ms()).await {
                tracing::warn!(%error, "failed to prune expired LLM call details");
            }
            delay = Duration::from_secs(6 * 60 * 60);
        }
    }

    async fn prune_call_details(&self, now: i64) -> Result<()> {
        let days = self.detail_retention_days().await?;
        if days == 0 {
            return Ok(());
        }
        let cutoff = now.saturating_sub(i64::from(days) * DAY_MS);
        let mut after = 0;
        loop {
            // Scan summaries without holding the writer lock. Only a bounded
            // group of complete calls is removed by each transaction.
            let rows = sqlx::query_scalar::<_, i64>(
                "SELECT c.rowid FROM llm_calls c
                 WHERE c.rowid > ? AND c.finished_at_ms > 0 AND c.finished_at_ms < ?
                   AND c.status IN ('completed', 'cancelled', 'error')
                   AND (EXISTS (SELECT 1 FROM llm_call_requests r WHERE r.call_id = c.call_id)
                     OR EXISTS (SELECT 1 FROM llm_call_response_chunks s WHERE s.call_id = c.call_id))
                 ORDER BY c.rowid LIMIT ?",
            )
            .bind(after)
            .bind(cutoff)
            .bind(PRUNE_BATCH_SIZE)
            .fetch_all(&self.pool)
            .await?;
            let Some(last) = rows.last() else {
                return Ok(());
            };
            after = *last;
            let _write = self.writes.lock().await;
            if self.detail_retention_days().await? != days {
                return Ok(());
            }
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
            // A manual clear can free rowids for new calls while the scan is
            // in flight. Check their state again under the write transaction.
            let ids: String = sqlx::query_scalar(
                "SELECT json_group_array(call_id) FROM llm_calls
                 WHERE rowid IN (SELECT value FROM json_each(?))
                   AND finished_at_ms > 0 AND finished_at_ms < ?
                   AND status IN ('completed', 'cancelled', 'error')",
            )
            .bind(serde_json::to_string(&rows)?)
            .bind(cutoff)
            .fetch_one(&mut *tx)
            .await?;
            sqlx::query(
                "DELETE FROM llm_call_requests WHERE call_id IN (SELECT value FROM json_each(?))",
            )
            .bind(&ids)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "DELETE FROM llm_call_response_chunks WHERE call_id IN (SELECT value FROM json_each(?))",
            )
            .bind(&ids)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            if rows.len() < PRUNE_BATCH_SIZE as usize {
                return Ok(());
            }
        }
    }

    pub async fn statistics_storage(&self) -> Result<StatisticsStorage> {
        let (bytes, call_count, trace_count) = sqlx::query_as::<_, (i64, i64, i64)>(
            r#"
            SELECT
                COALESCE((
                    SELECT SUM(
                        LENGTH(call_id) + LENGTH(run_id) + LENGTH(conversation_id) +
                        LENGTH(provider_type) + LENGTH(provider_url) + LENGTH(request_type) +
                        LENGTH(request_url) + LENGTH(model_id) + LENGTH(display_name) +
                        LENGTH(status) + COALESCE(LENGTH(finish_reason), 0) +
                        COALESCE(LENGTH(usage_json), 0) + COALESCE(LENGTH(error_kind), 0) +
                        COALESCE(LENGTH(error_message), 0) + 256
                    ) FROM llm_calls
                ), 0) +
                COALESCE((SELECT SUM(LENGTH(headers_json) + LENGTH(body_json) + 24) FROM llm_call_requests), 0) +
                COALESCE((SELECT SUM(LENGTH(data) + 24) FROM llm_call_response_chunks), 0) +
                COALESCE((
                    SELECT SUM(
                        LENGTH(request_id) + COALESCE(LENGTH(conversation_id), 0) +
                        LENGTH(route) + COALESCE(LENGTH(model_id), 0) + LENGTH(status) +
                        COALESCE(LENGTH(error_message), 0) + 96
                    ) FROM cursor_run_traces
                ), 0) +
                COALESCE((SELECT SUM(LENGTH(artifact_type) + LENGTH(source) + LENGTH(metadata_json) + 48) FROM cursor_run_trace_artifacts), 0) +
                COALESCE((SELECT SUM(LENGTH(data)) FROM blobs WHERE blob_id IN (SELECT blob_id FROM cursor_run_trace_artifacts)), 0),
                (SELECT COUNT(*) FROM llm_calls),
                (SELECT COUNT(*) FROM cursor_run_traces)
            "#,
        )
        .fetch_one(&self.pool)
        .await?;

        Ok(StatisticsStorage {
            bytes,
            call_count,
            trace_count,
        })
    }

    pub async fn clear_statistics_storage(&self) -> Result<StatisticsStorage> {
        let _write = self.writes.lock().await;
        let mut transaction = self.pool.begin().await?;
        Self::clear_detail_storage_tx(&mut transaction).await?;
        transaction.commit().await?;
        self.statistics_storage().await
    }

    pub async fn clear_all_statistics_storage(&self) -> Result<StatisticsStorage> {
        let _write = self.writes.lock().await;
        let mut transaction = self.pool.begin().await?;
        Self::clear_trace_artifacts_tx(&mut transaction).await?;
        sqlx::query("DELETE FROM llm_calls")
            .execute(&mut *transaction)
            .await?;
        sqlx::query("DELETE FROM cursor_run_traces")
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        self.statistics_storage().await
    }

    async fn clear_detail_storage_tx(
        transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    ) -> Result<()> {
        sqlx::query("DELETE FROM llm_call_requests")
            .execute(&mut **transaction)
            .await?;
        sqlx::query("DELETE FROM llm_call_response_chunks")
            .execute(&mut **transaction)
            .await?;
        Self::clear_trace_artifacts_tx(transaction).await
    }

    async fn clear_trace_artifacts_tx(
        transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    ) -> Result<()> {
        sqlx::query(
            "CREATE TEMP TABLE IF NOT EXISTS clear_statistics_blob_ids(
                blob_id BLOB PRIMARY KEY
             )",
        )
        .execute(&mut **transaction)
        .await?;
        sqlx::query("DELETE FROM clear_statistics_blob_ids")
            .execute(&mut **transaction)
            .await?;
        sqlx::query(
            "INSERT OR IGNORE INTO clear_statistics_blob_ids(blob_id)
             SELECT blob_id FROM cursor_run_trace_artifacts",
        )
        .execute(&mut **transaction)
        .await?;
        sqlx::query("DELETE FROM cursor_run_trace_artifacts")
            .execute(&mut **transaction)
            .await?;
        sqlx::query(
            "DELETE FROM blobs
             WHERE blob_id IN (SELECT blob_id FROM clear_statistics_blob_ids)
               AND NOT EXISTS (
                   SELECT 1 FROM cursor_run_trace_artifacts a WHERE a.blob_id = blobs.blob_id
               )
               AND NOT EXISTS (
                   SELECT 1 FROM blob_edges e
                   WHERE e.parent_blob_id = blobs.blob_id OR e.child_blob_id = blobs.blob_id
               )",
        )
        .execute(&mut **transaction)
        .await?;
        sqlx::query("DROP TABLE clear_statistics_blob_ids")
            .execute(&mut **transaction)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ConversationId;

    async fn test_store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect(&format!(
            "sqlite://{}",
            dir.path().join("test.db").display()
        ))
        .await
        .unwrap();
        (dir, store)
    }

    async fn add_call(store: &Store, id: &str, status: &str, finished: Option<i64>) {
        sqlx::query(
            "INSERT INTO llm_calls(
                call_id, run_id, conversation_id, provider_call_index, provider_type, provider_url,
                request_type, request_url, model_id, display_name, status, created_at_ms,
                finished_at_ms, message_count, tool_count, detailed, total_tokens
             ) VALUES (?, 'run', 'chat', 0, 'plugin', '', 'plugin', '', 'test', 'Test', ?, 1, ?, 1, 0, 1, 42)",
        )
        .bind(id)
        .bind(status)
        .bind(finished)
        .execute(store.pool())
        .await
        .unwrap();
        let json = serde_json::json!({});
        store
            .record_llm_request(id, &json, &json, true)
            .await
            .unwrap();
        store
            .record_llm_chunk(id, 0, 1, b"response", true)
            .await
            .unwrap();
    }

    async fn assert_details(store: &Store, id: &str, present: bool) {
        assert_eq!(store.llm_call_request(id).await.unwrap().is_some(), present);
        assert_eq!(
            !store.llm_call_chunks(id).await.unwrap().is_empty(),
            present
        );
        let summary = store.llm_call(id).await.unwrap().unwrap();
        assert_eq!(summary.total_tokens, Some(42));
        assert_eq!(summary.response_bytes, 8);
    }

    #[tokio::test]
    async fn retention_is_opt_in_and_only_prunes_expired_completed_calls() {
        let (_dir, store) = test_store().await;
        let now = 100 * DAY_MS;
        let cutoff = now - 7 * DAY_MS;
        add_call(&store, "old", "completed", Some(cutoff - 1)).await;
        add_call(&store, "edge", "error", Some(cutoff)).await;
        add_call(&store, "recent", "cancelled", Some(now - 1)).await;
        add_call(&store, "active", "running", Some(1)).await;
        add_call(&store, "unfinished", "completed", None).await;
        assert_eq!(store.detail_retention_days().await.unwrap(), 0);
        store.prune_call_details(now).await.unwrap();
        assert_details(&store, "old", true).await;

        store.set_observability_settings(true, 7).await.unwrap();
        assert!(store.set_observability_settings(false, 1).await.is_err());
        assert!(store.detailed_logging().await.unwrap());
        assert_eq!(store.detail_retention_days().await.unwrap(), 7);
        let chat = ConversationId::new("chat");
        let checkpoint = store.ensure_conversation(&chat).await.unwrap();
        store
            .start_cursor_trace_if_detailed("trace", Some("chat"), "local_byok", None)
            .await
            .unwrap();
        store
            .add_cursor_trace_response_chunk("trace", "byok_server", b"trace-data")
            .await
            .unwrap();
        store.finish_cursor_trace("trace", None).await.unwrap();
        store.prune_call_details(now).await.unwrap();
        assert_details(&store, "old", false).await;
        for id in ["edge", "recent", "active", "unfinished"] {
            assert_details(&store, id, true).await;
        }
        assert_eq!(store.ensure_conversation(&chat).await.unwrap(), checkpoint);
        let artifacts = store.cursor_trace_artifacts("trace").await.unwrap();
        assert_eq!(artifacts[0].data, b"trace-data");

        store.set_observability_settings(false, 0).await.unwrap();
        store.prune_call_details(now + 10 * DAY_MS).await.unwrap();
        assert_details(&store, "edge", true).await;
    }

    #[tokio::test]
    async fn pruning_multiple_batches_keeps_summary_rows_and_obeys_the_new_retention() {
        let (_dir, store) = test_store().await;
        let now = 100 * DAY_MS;
        for index in 0..=PRUNE_BATCH_SIZE {
            add_call(&store, &index.to_string(), "error", Some(now - 60 * DAY_MS)).await;
        }
        store.set_observability_settings(false, 90).await.unwrap();
        store.prune_call_details(now).await.unwrap();
        assert_details(&store, "0", true).await;
        store.set_observability_settings(false, 30).await.unwrap();
        store.prune_call_details(now).await.unwrap();
        assert_details(&store, "0", false).await;
        assert_details(&store, &PRUNE_BATCH_SIZE.to_string(), false).await;
        assert_eq!(
            store.statistics_storage().await.unwrap().call_count,
            PRUNE_BATCH_SIZE + 1
        );
    }

    #[tokio::test]
    async fn failed_response_cleanup_also_rolls_back_request_cleanup() {
        let (_dir, store) = test_store().await;
        add_call(&store, "old", "completed", Some(1)).await;
        store.set_observability_settings(true, 7).await.unwrap();
        sqlx::query(
            "CREATE TRIGGER fail_response_cleanup BEFORE DELETE ON llm_call_response_chunks
             BEGIN SELECT RAISE(ABORT, 'simulated write failure'); END",
        )
        .execute(store.pool())
        .await
        .unwrap();
        assert!(store.prune_call_details(10 * DAY_MS).await.is_err());
        assert_details(&store, "old", true).await;
    }
}
