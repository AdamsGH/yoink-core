SELECT request,delivery_key,cache_key
FROM runtime_operations o
WHERE o.actor_id = ?1
  AND o.id = ?2
  AND o.status = 'delivery_unknown'
  AND json_extract(o.request, '$.target.bot_id') = ?3
  AND json_extract(o.request, '$.target.chat_id') = ?4
  AND json_extract(o.request, '$.target.thread_id') IS ?5
  AND o.delivered_artifact_count = 0
  AND o.delivered_message_id IS NULL
  AND NOT EXISTS (
    SELECT 1 FROM runtime_delivery_units d
    WHERE d.operation_id = o.id AND d.status = 'sent'
  );
