ALTER TABLE runtime_operations ADD COLUMN delivery_key TEXT CHECK(delivery_key IS NULL OR length(delivery_key)=36);
ALTER TABLE runtime_operations RENAME COLUMN delivery_key TO delivery_key_v28;
ALTER TABLE runtime_operations RENAME COLUMN delivery_key_v28 TO delivery_key;
