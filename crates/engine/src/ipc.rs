//! Control channel between the CLI and the running engine (tray app or
//! `runnerdeck run`): one JSON request line, one JSON response line, over a
//! named pipe that only this Windows user can write to.

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};

use crate::mode::Mode;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Status,
    SetMode {
        mode: Mode,
    },
    /// Pause, optionally for a number of seconds.
    Pause {
        for_secs: Option<u64>,
    },
    /// `None` follows the schedule and default profile.
    SetProfile {
        name: Option<String>,
    },
    SetAutoGame {
        on: bool,
    },
    History,
    Cancel {
        slot: u32,
    },
    ReloadConfig,
    TestGithub,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub data: serde_json::Value,
}

impl Response {
    pub fn ok(data: impl Serialize) -> Self {
        Self {
            ok: true,
            error: None,
            data: serde_json::to_value(data).unwrap_or(serde_json::Value::Null),
        }
    }

    pub fn err(e: impl std::fmt::Display) -> Self {
        Self {
            ok: false,
            error: Some(e.to_string()),
            data: serde_json::Value::Null,
        }
    }

    pub fn into_result(self) -> Result<serde_json::Value> {
        if self.ok {
            Ok(self.data)
        } else {
            Err(anyhow!(
                self.error.unwrap_or_else(|| "unknown error".into())
            ))
        }
    }
}

/// `\\.\pipe\runnerdeck-<user>`
pub fn default_pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
    format!(
        r"\\.\pipe\runnerdeck-{}",
        crate::config::sanitize_label(&user)
    )
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::config::Config;
    use crate::docker::Runtime;
    use crate::engine::{Checkable, Engine};
    use crate::github::Forge;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};
    use tokio::sync::watch;

    const ERROR_PIPE_BUSY: i32 = 231;
    const MAX_LINE: usize = 64 * 1024;

    /// Handles one request against the engine.
    pub async fn handle<R: Runtime, F: Forge + Checkable>(
        engine: &Engine<R, F>,
        req: Request,
    ) -> Response {
        match req {
            Request::Status => Response::ok(engine.status()),
            Request::SetMode { mode } => {
                engine.set_mode(mode);
                Response::ok(engine.status())
            }
            Request::Pause { for_secs } => {
                let until =
                    for_secs.map(|s| chrono::Utc::now() + chrono::Duration::seconds(s as i64));
                engine.set_mode(Mode::Paused { until });
                Response::ok(engine.status())
            }
            Request::SetProfile { name } => match engine.set_profile(name) {
                Ok(()) => Response::ok(engine.status()),
                Err(e) => Response::err(e),
            },
            Request::SetAutoGame { on } => match engine.set_auto_game(on) {
                Ok(()) => Response::ok(engine.status()),
                Err(e) => Response::err(format!("{e:#}")),
            },
            Request::History => Response::ok(engine.history()),
            Request::Cancel { slot } => match engine.cancel_job(slot).await {
                Ok(()) => Response::ok(engine.status()),
                Err(e) => Response::err(format!("{e:#}")),
            },
            Request::ReloadConfig => {
                let path = crate::config::default_config_path();
                match Config::load(&path).and_then(|c| engine.save_config(c)) {
                    Ok(()) => Response::ok(engine.status()),
                    Err(e) => Response::err(format!("{e:#}")),
                }
            }
            Request::TestGithub => match engine.test_github().await {
                Ok(msg) => Response::ok(msg),
                Err(e) => Response::err(format!("{e:#}")),
            },
        }
    }

    async fn serve_one<R: Runtime, F: Forge + Checkable>(
        engine: Engine<R, F>,
        pipe: NamedPipeServer,
    ) -> Result<()> {
        let (rd, mut wr) = tokio::io::split(pipe);
        let mut rd = BufReader::new(tokio::io::AsyncReadExt::take(rd, MAX_LINE as u64));
        let mut line = String::new();
        rd.read_line(&mut line).await?;
        let resp = match serde_json::from_str::<Request>(line.trim()) {
            Ok(req) => handle(&engine, req).await,
            Err(e) => Response::err(format!("bad request: {e}")),
        };
        let mut out = serde_json::to_vec(&resp)?;
        out.push(b'\n');
        wr.write_all(&out).await?;
        wr.flush().await?;
        Ok(())
    }

    /// Creates the first pipe instance. Fails when another runnerdeck
    /// already serves this pipe, which is how a second copy is caught.
    pub fn bind(name: &str) -> Result<NamedPipeServer> {
        ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(name)
            .map_err(|e| match e.raw_os_error() {
                // ERROR_ACCESS_DENIED / ERROR_PIPE_BUSY: another server owns it.
                Some(5) | Some(231) => {
                    anyhow!("runnerdeck is already running (pipe {name} is in use)")
                }
                _ => anyhow!("cannot create pipe {name}: {e}"),
            })
    }

    /// Serves requests until `shutdown` turns true.
    pub async fn serve<R: Runtime, F: Forge + Checkable>(
        engine: Engine<R, F>,
        name: String,
        first: NamedPipeServer,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<()> {
        let mut server = first;
        loop {
            tokio::select! {
                r = server.connect() => r?,
                _ = shutdown.changed() => return Ok(()),
            }
            let client = server;
            server = ServerOptions::new()
                .reject_remote_clients(true)
                .create(&name)?;
            let e = engine.clone();
            tokio::spawn(async move {
                if let Err(err) = serve_one(e, client).await {
                    tracing::debug!("pipe client: {err:#}");
                }
            });
        }
    }

    /// Sends one request to a running engine.
    pub async fn request(name: &str, req: &Request) -> Result<Response> {
        let mut tries = 0;
        let client = loop {
            match ClientOptions::new().open(name) {
                Ok(c) => break c,
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && tries < 20 => {
                    tries += 1;
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Err(anyhow!(
                        "runnerdeck is not running (start the tray app or `runnerdeck run`)"
                    ));
                }
                Err(e) => return Err(e.into()),
            }
        };
        let (rd, mut wr) = tokio::io::split(client);
        let mut out = serde_json::to_vec(req)?;
        out.push(b'\n');
        wr.write_all(&out).await?;
        wr.flush().await?;
        let mut rd = BufReader::new(rd);
        let mut line = String::new();
        rd.read_line(&mut line).await?;
        Ok(serde_json::from_str(line.trim())?)
    }
}

#[cfg(windows)]
pub use imp::{bind, handle, request, serve};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_json_shape() {
        let r: Request = serde_json::from_str(r#"{"cmd":"pause","for_secs":3600}"#).unwrap();
        assert_eq!(
            r,
            Request::Pause {
                for_secs: Some(3600)
            }
        );
        let r: Request =
            serde_json::from_str(r#"{"cmd":"set_mode","mode":{"mode":"game"}}"#).unwrap();
        assert_eq!(r, Request::SetMode { mode: Mode::Game });
        assert_eq!(
            serde_json::to_string(&Request::Status).unwrap(),
            r#"{"cmd":"status"}"#
        );
    }

    #[test]
    fn response_result() {
        assert_eq!(Response::ok(5).into_result().unwrap(), serde_json::json!(5));
        assert_eq!(
            Response::err("boom").into_result().unwrap_err().to_string(),
            "boom"
        );
        assert!(default_pipe_name().starts_with(r"\\.\pipe\runnerdeck-"));
    }
}
