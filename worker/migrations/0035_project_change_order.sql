-- at_ms says which minutes a switch covers and stays on the clock that recorded them.
-- order_ms says which switch came last, on this server's clock.
-- NULL means at_ms decides: rows from before this column, or from an older Worker.
ALTER TABLE project_change ADD COLUMN order_ms INTEGER;
CREATE INDEX project_change_order ON project_change(user_id, organization_id, coalesce(order_ms, at_ms), created_at, id);
