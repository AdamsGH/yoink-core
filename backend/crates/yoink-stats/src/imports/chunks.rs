//! Sequential, idempotent chunks. A partial upload owns the same intake
//! permit as a multipart request; the final chunk hands it to the job.
use super::{ImportInput, ImportJobs, ImportStatus};
use crate::Error;
use serde::Serialize;
use std::sync::Arc;
use tokio::{sync::OwnedSemaphorePermit, time::Instant};
use tokio_util::sync::{CancellationToken, DropGuard};

pub const CHUNK_BYTES: usize = 4 * 1024 * 1024;

#[derive(Serialize)]
pub struct ChunkReceipt {
    pub received: usize,
    pub job: Option<ImportStatus>,
}

pub(super) struct UploadKey {
    id: String,
    chat: i64,
    total: usize,
}

pub(super) struct Upload {
    chat: i64,
    total: usize,
    bytes: Vec<u8>,
    permit: OwnedSemaphorePermit,
    expires: Instant,
    _cancel: DropGuard,
}

impl ImportJobs {
    pub async fn discard_upload(&self, actor: i64, id: String) -> Result<(), Error> {
        self.authorize(actor).await?;
        self.0
            .state
            .lock()
            .map_err(|_| Error::Unavailable)?
            .uploads
            .remove(&(actor, id));
        Ok(())
    }

    pub async fn append_chunk(
        &self,
        actor: i64,
        id: String,
        chat: i64,
        total: usize,
        offset: usize,
        data: &[u8],
    ) -> Result<ChunkReceipt, Error> {
        self.authorize(actor).await?;
        if total > self.config().max_bytes || data.len() > CHUNK_BYTES {
            return Err(Error::ExportTooLarge);
        }
        if chat >= 0
            || id.len() != 32
            || !id.bytes().all(|b| b.is_ascii_hexdigit())
            || data.is_empty()
            || data.len() != CHUNK_BYTES.min(total.saturating_sub(offset))
            || !offset.is_multiple_of(CHUNK_BYTES)
        {
            return Err(Error::Invalid);
        }
        let mut state = self.0.state.lock().map_err(|_| Error::Unavailable)?;
        if state.closed {
            return Err(Error::Unavailable);
        }
        // A lost final response must not start a second import.
        for job in state.jobs.values() {
            if job.actor == actor
                && let Some(key) = &job.upload
                && key.id == id
            {
                if key.chat != chat || key.total != total || offset + data.len() != total {
                    return Err(Error::Invalid);
                }
                return Ok(ChunkReceipt {
                    received: total,
                    job: Some(job.status.clone()),
                });
            }
        }
        let key = (actor, id);
        let ttl = self.config().timeout;
        if offset == 0 && !state.uploads.contains_key(&key) {
            let permit = self
                .0
                .intake
                .clone()
                .try_acquire_owned()
                .map_err(|_| Error::Unavailable)?;
            let cancel = CancellationToken::new();
            let expires = Instant::now() + ttl;
            state.uploads.insert(
                key.clone(),
                Upload {
                    chat,
                    total,
                    bytes: Vec::with_capacity(total),
                    permit,
                    expires,
                    _cancel: cancel.clone().drop_guard(),
                },
            );
            let jobs = self.clone();
            let session = key.clone();
            self.0.tasks.spawn(async move {
                let mut deadline = expires;
                loop {
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => return,
                        _ = tokio::time::sleep_until(deadline) => {}
                    }
                    let Ok(mut state) = jobs.0.state.lock() else {
                        return;
                    };
                    if cancel.is_cancelled() {
                        return;
                    }
                    let Some(upload) = state.uploads.get(&session) else {
                        return;
                    };
                    deadline = upload.expires;
                    if Instant::now() >= deadline {
                        state.uploads.remove(&session);
                        return;
                    }
                }
            });
        }
        let upload = state.uploads.get_mut(&key).ok_or(Error::Invalid)?;
        if upload.chat != chat || upload.total != total {
            return Err(Error::Invalid);
        }
        if offset == upload.bytes.len() {
            upload.bytes.extend_from_slice(data);
        } else if upload.bytes.get(offset..offset + data.len()) != Some(data) {
            return Err(Error::Invalid);
        }
        upload.expires = Instant::now() + ttl;
        let received = upload.bytes.len();
        if received < total {
            return Ok(ChunkReceipt {
                received,
                job: None,
            });
        }
        let upload = state.uploads.remove(&key).ok_or(Error::Invalid)?;
        let input = Arc::new(ImportInput {
            owner: self.0.clone(),
            batched: true,
            _permit: upload.permit,
        });
        let job = self.enqueue(
            &mut state,
            actor,
            chat,
            upload.bytes,
            input,
            Some(UploadKey {
                id: key.1,
                chat,
                total,
            }),
        )?;
        Ok(ChunkReceipt {
            received,
            job: Some(job),
        })
    }
}
