UPDATE runtime_operations SET status=CASE WHEN status='queued' THEN 'cancelled' ELSE status END,cancel_requested=1,updated_at=CAST(unixepoch('subsec') * 1000000 AS INTEGER) WHERE actor_id=?1 AND id=?2 AND status IN ('queued','running','delivering')
RETURNING status,delivery_key;
