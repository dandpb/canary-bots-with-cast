SELECT json_extract(data,'$.bot') AS bot,
    json_extract(data,'$.context') AS context,
    json_extract(data,'$.candidate') AS action,
    json_extract(data,'$.status') AS status,
    json_extract(data,'$.reward') AS reward,
    json_extract(data,'$.started') AS started,
    CASE WHEN json_type(data,'$.metrics.xp_delta') IN ('integer','real')
        THEN json_extract(data,'$.metrics.xp_delta') END AS xp_delta,
    CASE WHEN json_type(data,'$.metrics.defeats_delta') IN ('integer','real')
        THEN json_extract(data,'$.metrics.defeats_delta') END AS defeats_delta
    , count(*) OVER () AS recorded_evidence
FROM records
WHERE kind='episode'
  AND json_valid(data)
  AND (:bot IS NULL OR json_extract(data,'$.bot')=:bot)
  AND (:context IS NULL OR json_extract(data,'$.context')=:context)
  AND (:action IS NULL OR json_extract(data,'$.candidate')=:action)
  AND json_type(data,'$.bot')='integer'
  AND json_type(data,'$.started') IN ('integer','real')
  AND json_type(data,'$.reward') IN ('integer','real')
  AND json_extract(data,'$.started') BETWEEN :start AND :now
  AND json_extract(data,'$.reward') BETWEEN 0 AND 1
  AND json_extract(data,'$.status') IN ('completed','failed')
  AND coalesce(json_extract(data,'$.terminal'),1)=1
ORDER BY started DESC,key DESC LIMIT :limit
