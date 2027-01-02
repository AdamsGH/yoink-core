UPDATE runtime_operations SET
 status=CASE WHEN cancel_requested=1 THEN 'cancelled' ELSE 'queued' END,
 attempt=attempt-1, delivery_key=NULL, worker_id=NULL, lease_token=NULL, lease_expires_at=NULL,
 updated_at=CAST(unixepoch('subsec') * 1000000 AS INTEGER)
WHERE id=?1 AND attempt=?2 AND lease_token=?3 AND worker_id=?4
 AND status='running' AND delivery_key=?5
 AND lease_expires_at>CAST(unixepoch('subsec') * 1000000 AS INTEGER);
