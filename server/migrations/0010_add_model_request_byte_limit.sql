ALTER TABLE model_configs ADD COLUMN max_request_bytes INTEGER CHECK (max_request_bytes > 0);
