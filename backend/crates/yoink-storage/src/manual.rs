use uuid::Uuid;
use yoink_db::query;
use yoink_domain::{DeliveryTarget, DownloadRequest};

use crate::{Store, StoreError, codec};

pub const RETRY_PREFIX: &str = "telegram:manual-retry:";

pub(crate) async fn reuse_delivery(
    tx: &yoink_db::Transaction<'_>,
    id: Uuid,
    original: Uuid,
    request: &DownloadRequest,
    cache_key: &str,
) -> Result<(), StoreError> {
    let target = request.target().ok_or(StoreError::InvalidInput)?;
    let row = query(include_str!("../sql/manual_retry_source.sql"))
        .bind(request.actor_id() as i64)
        .bind(original)
        .bind(target.bot_id())
        .bind(target.chat_id())
        .bind(target.thread_id())
        .fetch_optional(&**tx)
        .await
        .map_err(|_| StoreError::Database)?
        .ok_or(StoreError::Conflict)?;
    let prior = codec::decode(row.try_get("request").map_err(|_| StoreError::Database)?)?;
    let key: Option<Uuid> = row
        .try_get("delivery_key")
        .map_err(|_| StoreError::Database)?;
    let previous: Option<String> = row.try_get("cache_key").map_err(|_| StoreError::Database)?;
    // A changed credential, output identity or download limit needs fresh execution.
    if let Some(key) = key.filter(|key| !key.is_nil())
        && previous.as_deref() == Some(cache_key)
        && prior.downloader_settings() == request.downloader_settings()
        && !prior.force_nsfw()
    {
        query(include_str!("../sql/manual_retry_delivery.sql"))
            .bind(id)
            .bind(key)
            .execute(&**tx)
            .await
            .map_err(|_| StoreError::Database)?;
    }
    Ok(())
}

impl Store {
    /// A terminal unknown send can be retried from scratch only if no send was confirmed.
    pub async fn manual_retry_source(
        &self,
        actor_id: u64,
        operation_id: Uuid,
        target: DeliveryTarget,
    ) -> Result<Option<DownloadRequest>, StoreError> {
        let actor = i64::try_from(actor_id).map_err(|_| StoreError::InvalidInput)?;
        if actor == 0 {
            return Err(StoreError::InvalidInput);
        }
        let row = query(include_str!("../sql/manual_retry_source.sql"))
            .bind(actor)
            .bind(operation_id)
            .bind(target.bot_id())
            .bind(target.chat_id())
            .bind(target.thread_id())
            .fetch_optional(self.database())
            .await
            .map_err(|_| StoreError::Database)?;
        let Some(row) = row else { return Ok(None) };
        let request = codec::decode(row.try_get("request").map_err(|_| StoreError::Database)?)?;
        if request.actor_id() != actor_id {
            return Err(StoreError::InvalidStoredData);
        }
        Ok(Some(request))
    }
}
