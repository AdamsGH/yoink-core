-- The delivery worker reclaims the same attempt, with a fresh fencing token.
UPDATE runtime_operations SET
 status=CASE WHEN cancel_requested=1 THEN 'cancelled' ELSE 'queued' END,
 attempt=attempt-1, delivery_key=?5, worker_id=NULL, lease_token=NULL, lease_expires_at=NULL,
 progress_percent=NULL, progress_stage=NULL,
 available_at=CAST(unixepoch('subsec') * 1000000 AS INTEGER),
 updated_at=CAST(unixepoch('subsec') * 1000000 AS INTEGER)
WHERE id=?1 AND attempt=?2 AND lease_token=?3 AND worker_id=?4
 AND status='running' AND delivery_key IS NULL
 AND lease_expires_at>CAST(unixepoch('subsec') * 1000000 AS INTEGER)
RETURNING status;
