UPDATE runtime_operations SET delivery_key=?2
WHERE id=?1 AND status='queued' AND attempt=0 AND delivery_key IS NULL;
