WITH requests_in_window AS (
  SELECT CAST((q.created - :start) / :width AS INTEGER) AS bucket,
    CASE
        WHEN q.endpoint = 'decisions' OR q.endpoint LIKE '%:decisions%' THEN 'decisions'
        WHEN q.endpoint = 'responses' OR q.endpoint LIKE '%:responses%' THEN 'responses'
        ELSE 'other'
    END AS endpoint,
    CASE WHEN json_extract(r.data,'$.route') IN (
        'gpt-6-luna · SDK', 'gemini-decision-2 · SDK',
        'gpt-6-luna · LiteLLM', 'gemini-decision-2 · LiteLLM'
    ) THEN json_extract(r.data,'$.route') ELSE 'Outros ou sem identificação' END AS route,
    q.spent, q.reserved, r.data AS diagnostic,
    json_extract(r.data, '$.error') AS error
  FROM requests q LEFT JOIN records r ON r.kind='request' AND r.key=q.id
  WHERE q.month BETWEEN :first AND :last AND q.created >= :start AND q.created <= :now
)
SELECT bucket, endpoint, route, count(*) AS attempts, count(spent) AS settled,
    count(*)-count(spent) AS unsettled, count(error) AS recorded_errors,
    sum(CASE WHEN lower(error) LIKE '%timeout%' THEN 1 ELSE 0 END) AS timeouts,
    coalesce(sum(spent),0) AS spent_nanousd,
    sum(CASE WHEN spent IS NULL THEN reserved ELSE 0 END) AS reserved_nanousd,
    sum(CASE WHEN json_type(diagnostic,'$.usage.input_tokens')='integer'
        THEN json_extract(diagnostic,'$.usage.input_tokens') ELSE 0 END) AS input_tokens,
    sum(CASE WHEN json_type(diagnostic,'$.usage.output_tokens')='integer'
        THEN json_extract(diagnostic,'$.usage.output_tokens') ELSE 0 END) AS output_tokens,
    sum(CASE WHEN json_type(diagnostic,'$.elapsed_ms')='integer'
        THEN json_extract(diagnostic,'$.elapsed_ms') ELSE 0 END) AS elapsed_total,
    count(CASE WHEN json_type(diagnostic,'$.elapsed_ms')='integer' THEN 1 END) AS elapsed_samples
FROM requests_in_window GROUP BY bucket,endpoint,route
