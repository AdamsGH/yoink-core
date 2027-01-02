use uuid::Uuid;
use yoink_domain::{DeliveryTarget, DownloadRequest};
use yoink_storage::Admission;

use crate::{DownloadError, DownloadService, map_store};

impl DownloadService {
    pub async fn can_manually_retry_delivery(
        &self,
        actor_id: u64,
        operation_id: Uuid,
        current: DeliveryTarget,
    ) -> Result<bool, DownloadError> {
        Ok(self
            .manual_retry_request(actor_id, operation_id, current)
            .await?
            .is_some())
    }

    /// Call only after an explicit user acknowledgement of the duplicate risk.
    pub async fn manually_retry_delivery(
        &self,
        actor_id: u64,
        operation_id: Uuid,
        current: DeliveryTarget,
    ) -> Result<Option<Admission>, DownloadError> {
        let Some(request) = self
            .manual_retry_request(actor_id, operation_id, current)
            .await?
        else {
            return Ok(None);
        };
        // All confirmations for one original operation admit the same retry.
        let key = format!("{}{operation_id}", yoink_storage::RETRY_PREFIX);
        self.submit_request(&request, &key).await.map(Some)
    }

    async fn manual_retry_request(
        &self,
        actor_id: u64,
        operation_id: Uuid,
        current: DeliveryTarget,
    ) -> Result<Option<DownloadRequest>, DownloadError> {
        self.authorize_chat(actor_id, current).await?;
        let Some(original) = self
            .store
            .manual_retry_source(actor_id, operation_id, current)
            .await
            .map_err(map_store)?
        else {
            return Ok(None);
        };
        // A fresh admission cannot carry over a consumed, explicit NSFW mark.
        if original.force_nsfw() {
            return Ok(None);
        }
        // Keep the destination, but do not claim the original input as a reply or
        // cleanup anchor. Refresh admission-owned settings and network selections.
        let request = DeliveryTarget::new(
            current.bot_id(),
            current.chat_id(),
            current.thread_id(),
            None,
        )
        .and_then(|target| {
            DownloadRequest::new(
                actor_id,
                original.source_url().as_str(),
                original.media_mode(),
                original.clip_range(),
                original.params().clone(),
            )?
            .with_target(target)
        })
        .map_err(|_| DownloadError::InvalidInput)?;
        self.authorize_request(&request).await?;
        Ok(Some(request))
    }
}
