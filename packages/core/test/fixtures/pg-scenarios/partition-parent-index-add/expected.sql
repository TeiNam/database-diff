-- [~] TABLE ev
CREATE INDEX ev_1_ts_idx ON s.ev_1 USING btree (ts);

-- [~] TABLE ev
CREATE INDEX ix_ev_ts ON s.ev USING btree (ts);
