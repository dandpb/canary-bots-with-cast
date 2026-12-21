//! Lens accepts OTLP/HTTP protobuf. Neither request headers nor transport errors
//! belong in application logs. Disable redirects and never inherit proxy settings.
use super::*;
use opentelemetry_proto::tonic::{
    collector::trace::v1::ExportTraceServiceRequest,
    common::v1::InstrumentationScope,
    resource::v1::Resource,
    trace::v1::{ResourceSpans, ScopeSpans},
};
use prost::Message;
use reqwest::{
    Url,
    header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue},
};

fn headers(raw: &str) -> Option<HeaderMap> {
    let mut headers = HeaderMap::new();
    for pair in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (name, value) = pair.split_once('=')?;
        let name = HeaderName::from_bytes(name.trim().as_bytes()).ok()?;
        // Decode percent escapes as in OTEL's env format. '+' is literal.
        let encoded = format!(
            "value={}",
            value.trim().replace('+', "%2B").replace('&', "%26")
        );
        let (_, value) = form_urlencoded::parse(encoded.as_bytes()).next()?;
        let mut header = HeaderValue::from_str(&value).ok()?;
        header.set_sensitive(true);
        headers.insert(name, header);
    }
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/x-protobuf"),
    );
    Some(headers)
}

pub(super) fn configure(get: impl Fn(&str) -> Option<String>) -> Option<Tracer> {
    let bots = get("CANARY_TRACE_BOTS")?
        .split(',')
        .map(|s| s.trim().parse::<u64>().ok().filter(|&n| n > 0))
        .collect::<Option<HashSet<_>>>()?;
    let endpoint = get("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT").unwrap_or_else(|| {
        let base = get("OTEL_EXPORTER_OTLP_ENDPOINT")
            .unwrap_or_else(|| "http://localhost:4318".to_owned());
        format!("{}/v1/traces", base.trim_end_matches('/'))
    });
    let url = Url::parse(&endpoint).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let header = headers(
        &get("OTEL_EXPORTER_OTLP_TRACES_HEADERS")
            .or_else(|| get("OTEL_EXPORTER_OTLP_HEADERS"))
            .unwrap_or_default(),
    )?;
    // Construct the blocking client in the exporter, outside the worker runtime.
    let client = std::sync::OnceLock::new();
    Some(Tracer::start(bots, move |batch| {
        let Ok(http) = client.get_or_init(|| {
            reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(2))
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
        }) else {
            return;
        };
        let _ = http
            .post(url.clone())
            .headers(header.clone())
            .body(batch)
            .send();
    }))
}

fn encode(spans: Vec<Span>) -> Vec<u8> {
    ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: Some(Resource {
                attributes: vec![string("service.name", "canary-brain")],
                ..Default::default()
            }),
            scope_spans: vec![ScopeSpans {
                scope: Some(InstrumentationScope {
                    name: "canary_brain".into(),
                    ..Default::default()
                }),
                spans,
                ..Default::default()
            }],
            ..Default::default()
        }],
    }
    .encode_to_vec()
}

pub(super) fn run(input: mpsc::Receiver<Span>, export: impl Fn(Vec<u8>)) {
    while let Ok(first) = input.recv() {
        let mut batch = vec![first];
        let end = Instant::now() + Duration::from_secs(1);
        while batch.len() < 32 {
            let Ok(next) = input.recv_timeout(end.saturating_duration_since(Instant::now())) else {
                break;
            };
            batch.push(next);
        }
        export(encode(batch));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_headers_decode_authorization_but_hide_secrets_in_debug() {
        let values = headers("Authorization=Bearer%20simulated, X-Id=a+b=c").unwrap();
        assert_eq!(values["authorization"], "Bearer simulated");
        assert_eq!(values["x-id"], "a+b=c");
        assert!(!format!("{values:?}").contains("simulated"));
        assert!(headers("x-id=bad%0aheader").is_none());
    }
    #[test]
    fn invalid_filter_or_endpoint_disables_export() {
        for bots in ["", "7,", "0", "7,not-a-bot"] {
            assert!(
                configure(|key| {
                    assert_eq!(key, "CANARY_TRACE_BOTS");
                    Some(bots.into())
                })
                .is_none()
            );
        }
        assert!(
            configure(|key| Some(
                if key == "CANARY_TRACE_BOTS" {
                    "7"
                } else {
                    "file:///tmp/collector"
                }
                .into()
            ))
            .is_none()
        );
    }
}
