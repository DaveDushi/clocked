-- Only the daily prune filters by reset_at, and it can scan the pruned table.
-- Without the index, starting a new window writes one row fewer.
DROP INDEX IF EXISTS idx_rate_limit_reset;
