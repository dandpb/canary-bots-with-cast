SELECT json_extract(data,'$.bot') AS bot,
    json_extract(data,'$.candidate') AS candidate,
    json_extract(data,'$.status') AS status,
    json_extract(data,'$.reason') AS reason,
    json_extract(data,'$.started') AS started,
    json_extract(data,'$.metrics.xp_delta') AS xp_delta,
    json_extract(data,'$.metrics.defeats_delta') AS defeats_delta,
    json_extract(data,'$.metrics.retreat_arrived') AS arrived,
    json_extract(data,'$.metrics.retreat_protected') AS protected,
    json_extract(data,'$.terminal') AS terminal,
    CASE WHEN json_type(data,'$.reward') IN ('integer','real')
        AND json_extract(data,'$.status') IN ('completed','failed')
        AND coalesce(json_extract(data,'$.terminal'),1)=1
        THEN json_extract(data,'$.reward') END AS reward
FROM records WHERE kind='episode'
   AND json_valid(data)
   AND json_extract(data,'$.started') BETWEEN :start AND :now
   AND (:bot IS NULL OR json_extract(data,'$.bot')=:bot)
ORDER BY started DESC,key DESC
