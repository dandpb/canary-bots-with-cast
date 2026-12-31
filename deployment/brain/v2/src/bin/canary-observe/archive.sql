-- Only projections used by the report. Never archive full request records.
INSERT INTO calls
SELECT a.id,a.created,a.endpoint,a.reserved,a.spent,
       json_extract(r.data,'$.elapsed_ms'),json_extract(r.data,'$.route'),
       CASE WHEN r.data IS NOT NULL THEN coalesce(json_extract(r.data,'$.error'),'') <> '' END,
       instr(lower(coalesce(json_extract(r.data,'$.error'),'')),'timeout')>0,
       json_extract(r.data,'$.usage.input_tokens'),json_extract(r.data,'$.usage.output_tokens')
FROM ledger.requests a LEFT JOIN ledger.records r ON r.kind='request' AND r.key=a.id
WHERE a.created >= (SELECT start FROM window) AND a.created < (SELECT stop FROM window)
ON CONFLICT(id) DO UPDATE SET
    spent=coalesce(excluded.spent,calls.spent),
    ms=coalesce(excluded.ms,calls.ms), model=coalesce(excluded.model,calls.model),
    err=coalesce(excluded.err,calls.err), timed=max(excluded.timed,calls.timed),
    tin=coalesce(excluded.tin,calls.tin), tout=coalesce(excluded.tout,calls.tout)
WHERE calls.spent IS NULL OR calls.ms IS NULL OR excluded.spent IS NOT calls.spent;

-- Freeze the set of unfinished episodes on the first successful snapshot.
INSERT INTO handover
SELECT key FROM src.records
WHERE kind='episode' AND json_extract(data,'$.bot')=65001
AND json_extract(data,'$.started') < (SELECT start FROM window)
AND NOT coalesce(json_extract(data,'$.terminal'),0)
AND NOT EXISTS (SELECT 1 FROM samples WHERE json_type(data,'$.snapshot')='object');

INSERT INTO episodes
SELECT key,json_extract(data,'$.started'),json_extract(data,'$.candidate'),
       json_extract(data,'$.context'),coalesce(json_extract(data,'$.terminal'),0),
       json_extract(data,'$.status'),json_extract(data,'$.reason'),json_extract(data,'$.reward'),
       coalesce(json_extract(data,'$.metrics'),'{}'),coalesce(json_array_length(data,'$.selection.offered'),0),
       coalesce(json_extract(data,'$.selection.exploring'),0),unixepoch()
FROM src.records WHERE kind='episode' AND json_extract(data,'$.bot')=65001
AND (key IN (SELECT id FROM handover) OR
 (json_extract(data,'$.started') >= (SELECT start FROM window)
 AND json_extract(data,'$.started') < (SELECT stop FROM window)))
ON CONFLICT(id) DO UPDATE SET done=excluded.done,status=excluded.status,reason=excluded.reason,
 reward=excluded.reward,metrics=excluded.metrics,seen=excluded.seen
WHERE episodes.done=0;
