use super::{
    OperatorAction, OperatorServer,
    http::{Response, Result},
};
use crate::{monitor::cast_directory, recording::ReplayReader};
use serde_json::{Value, json};
use std::time::Instant;

fn not_found() -> Response {
    Response::error(404, "Página não encontrada.")
}

struct Query(Vec<(String, String)>);
impl Query {
    fn parse(input: &str, keep_blank: bool) -> Result<Self> {
        if input.split('&').count() > 12 {
            return Err(Response::invalid());
        }
        let pairs = form_urlencoded::parse(input.as_bytes())
            .into_owned()
            .filter(|(_, value)| keep_blank || !value.is_empty())
            .collect();
        Ok(Self(pairs))
    }
    fn value<'a>(&'a self, key: &str, default: &'a str) -> Result<&'a str> {
        let mut found = self.0.iter().filter(|(k, _)| k == key);
        let value = found.next().map_or(default, |(_, v)| v.as_str());
        if found.next().is_some() || value.chars().count() > 128 {
            return Err(Response::invalid());
        }
        Ok(value)
    }
    fn number(&self, key: &str, default: &str) -> Result<i64> {
        self.value(key, default)?
            .trim()
            .parse()
            .map_err(|_| Response::invalid())
    }
    fn bot(&self) -> Result<Option<i64>> {
        if !self.0.iter().any(|(k, _)| k == "bot") {
            return Ok(None);
        }
        let value = self.value("bot", "")?;
        if !value.bytes().all(|c| c.is_ascii_digit()) {
            return Err(Response::invalid());
        }
        value.parse().map(Some).map_err(|_| Response::invalid())
    }
}

impl OperatorServer {
    pub(super) fn get(&self, target: &str, deadline: Instant) -> Result<Response> {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        match path {
            "/favicon.ico" => Ok(Response::bytes(204, "image/x-icon", &[][..])),
            "/api/state" if self.control.is_some() => {
                let mut view = self.ask(OperatorAction::View, deadline)?;
                if !view.is_object() {
                    return Err(Response::internal());
                }
                view["token"] = json!(self.token);
                view["chat_busy"] = json!(*self.busy.lock().map_err(|_| Response::internal())?);
                Ok(Response::json(view))
            }
            "/api/monitor"
            | "/api/monitor/casts"
            | "/api/monitor/track"
            | "/api/monitor/learning"
            | "/api/monitor/learning/lesson"
            | "/api/monitor/live" => {
                self.monitor_request(path, Query::parse(query, true)?, deadline)
            }
            _ if path.starts_with("/api/replay") => {
                self.replay_request(path, Query::parse(query, false)?)
            }
            _ => self.asset(path),
        }
    }

    pub(super) fn command(&self, data: Value, deadline: Instant) -> Result<Response> {
        let bot = data["bot"].as_u64().ok_or_else(Response::invalid)?;
        let op = data["operation"].as_str().ok_or_else(Response::invalid)?;
        if op != "chat" {
            return self
                .ask(OperatorAction::Command(bot, op.to_owned(), data), deadline)
                .map(Response::json);
        }
        let invalid = || Response::error(409, "Mensagem inválida.");
        let text = data["text"].as_str().ok_or_else(invalid)?;
        let act = match data.get("act") {
            None => false,
            Some(value) => value.as_bool().ok_or_else(invalid)?,
        };
        if !self
            .busy
            .lock()
            .map_err(|_| Response::internal())?
            .insert(bot)
        {
            return Err(Response::error(409, "O bot já está respondendo; aguarde."));
        }
        let result = self.ask(OperatorAction::Chat(bot, text.to_owned(), act), deadline);
        self.busy
            .lock()
            .map_err(|_| Response::internal())?
            .remove(&bot);
        result.map(Response::json)
    }

    fn monitor_request(&self, path: &str, q: Query, deadline: Instant) -> Result<Response> {
        let monitor = self
            .monitor
            .as_ref()
            .ok_or_else(|| Response::error(404, "Monitor indisponível."))?;
        let report = |result: std::result::Result<Value, String>| {
            result.map_err(|message| {
                if message.starts_with("invalid ") {
                    Response::invalid()
                } else {
                    Response::internal()
                }
            })
        };
        let data = match path {
            "/api/monitor/live" => report(monitor.live_status())?,
            "/api/monitor/casts" => {
                let endpoint = self
                    .cast_endpoint
                    .as_deref()
                    .ok_or_else(|| Response::error(404, "Catálogo de cast não configurado."))?;
                cast_directory(endpoint)
                    .map_err(|_| Response::error(503, "Catálogo de cast indisponível."))?
            }
            "/api/monitor/learning/lesson" => {
                let bot = q.bot()?.ok_or_else(Response::invalid)?;
                let row =
                    report(monitor.lesson(bot, q.value("context", "")?, q.value("action", "")?))?;
                if row.is_null() {
                    return Err(Response::error(404, "Aprendizado indisponível."));
                }
                row
            }
            "/api/monitor/learning" => {
                report(monitor.learning(q.number("window", "3600")?, q.bot()?))?
            }
            "/api/monitor/track" => {
                let key = q.value("bot", "")?;
                let samples = match key
                    .strip_prefix("brain:")
                    .and_then(|key| key.parse::<u32>().ok())
                {
                    Some(bot) if self.control.is_some() => {
                        self.ask(OperatorAction::Samples(bot.into()), deadline)?
                    }
                    _ => Value::Null,
                };
                report(monitor.trajectory(key, samples.as_array().map_or(&[], Vec::as_slice)))?
            }
            _ => {
                let mut overview = report(monitor.overview(q.number("window", "3600")?))?;
                overview["configuration"] = self.configuration.clone();
                overview["links"] = json!({"supervision":self.supervision_url});
                overview["sources"] =
                    json!({"casts":self.cast_endpoint.is_some(),"replays":self.replay.is_some()});
                overview
            }
        };
        Ok(Response::json(json!({"data":data})))
    }

    fn replay_request(&self, path: &str, q: Query) -> Result<Response> {
        let file = self
            .replay
            .as_ref()
            .ok_or_else(|| Response::error(404, "Gravação não habilitada."))?;
        let reader = ReplayReader::open(file).map_err(|_| Response::internal())?;
        let run = q.value("run", "")?;
        let data = match path {
            "/api/replays" => reader.runs(q.number("limit", "100")?, None),
            "/api/replay" => reader.run(run),
            "/api/replay/events" => reader.events(
                run,
                q.number("after", "0")?,
                q.number("limit", "500")?,
                None,
            ),
            "/api/replay/seek" => reader.seek(run, q.number("at", "0")?),
            "/api/replay/track" => reader.track(run, 2000),
            "/api/replay/timeline" => reader.timeline(run, q.number("at", "0")?, 100),
            "/api/replay/summary" => reader.summary(run),
            _ => return Err(not_found()),
        }
        .map_err(|_| Response::error(400, "Gravação ou intervalo inválido."))?;
        Ok(Response::json(json!({"data":data})))
    }

    pub(super) fn replay_link(&self) -> String {
        let label = "Replays e comparação de modelos";
        let port = self.replay_port.as_deref().and_then(|s| {
            s.parse::<u16>()
                .ok()
                .filter(|n| *n >= 1024 && *n != self.port && n.to_string() == s)
        });
        let href = if self.replay.is_some() {
            "/replay".to_owned()
        } else if let Some(port) = port {
            format!("http://127.0.0.1:{port}/replay")
        } else {
            return format!("<span class=\"muted\">{label} · Leitor indisponível</span>");
        };
        format!("<a href=\"{href}\">{label} →</a>")
    }

    fn asset(&self, path: &str) -> Result<Response> {
        if self.monitor.is_none() && path.starts_with("/monitor") {
            return Err(not_found());
        }
        let path = if path == "/" && self.control.is_none() {
            if self.monitor.is_some() {
                "/monitor"
            } else {
                "/replay"
            }
        } else {
            path
        };
        // Only named static files are embedded; URL text never reaches a filesystem API.
        macro_rules! file {
            ($mime:literal,$file:literal) => {
                Response::bytes(
                    200,
                    $mime,
                    &include_bytes!(concat!("../../../src/canary_brain/dashboard/", $file))[..],
                )
            };
        }
        Ok(match path {
            "/" => Response::bytes(
                200,
                "text/html",
                include_str!("../../../src/canary_brain/dashboard/index.html")
                    .replace("<!-- replay-link -->", &self.replay_link())
                    .into_bytes(),
            ),
            "/app.js" => file!("text/javascript", "app.js"),
            "/style.css" => file!("text/css", "style.css"),
            "/replay" => file!("text/html", "replay.html"),
            "/replay.css" => file!("text/css", "replay.css"),
            "/replay.js" => file!("text/javascript", "replay.js"),
            "/monitor" => file!("text/html", "monitor.html"),
            "/monitor.css" => file!("text/css", "monitor.css"),
            "/monitor.js" => file!("text/javascript", "monitor.js"),
            "/monitor-track.js" => file!("text/javascript", "monitor-track.js"),
            "/monitor-lesson-image.js" => file!("text/javascript", "monitor-lesson-image.js"),
            "/monitor-grizzle.png" => file!("image/png", "monitor-grizzle.png"),
            "/monitor-scene-farmine.webp" => file!("image/webp", "monitor-scene-farmine.webp"),
            "/monitor-scene-farmine-still.webp" => {
                file!("image/webp", "monitor-scene-farmine-still.webp")
            }
            "/monitor-scene-hunt.webp" => file!("image/webp", "monitor-scene-hunt.webp"),
            "/monitor-scene-hunt-still.webp" => {
                file!("image/webp", "monitor-scene-hunt-still.webp")
            }
            "/monitor-scene-supplies.webp" => file!("image/webp", "monitor-scene-supplies.webp"),
            "/monitor-scene-supplies-still.webp" => {
                file!("image/webp", "monitor-scene-supplies-still.webp")
            }
            _ => return Err(not_found()),
        })
    }
}
