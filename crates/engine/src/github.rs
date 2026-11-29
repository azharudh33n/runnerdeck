//! GitHub App authentication and the self-hosted runner REST API.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Utc};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::config::GithubConfig;

/// A runner as GitHub lists it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Runner {
    pub id: u64,
    pub name: String,
    pub status: String,
    #[serde(default)]
    pub busy: bool,
}

/// A single-use runner registration.
#[derive(Debug, Clone)]
pub struct JitConfig {
    pub runner_id: u64,
    pub encoded: String,
}

/// What the engine needs from GitHub. A trait so tests can fake it.
pub trait Forge: Send + Sync + 'static {
    fn generate_jit(
        &self,
        name: &str,
        labels: &[String],
    ) -> impl Future<Output = Result<JitConfig>> + Send;
    fn list_runners(&self) -> impl Future<Output = Result<Vec<Runner>>> + Send;
    fn delete_runner(&self, id: u64) -> impl Future<Output = Result<()>> + Send;
}

#[derive(Clone, Debug)]
enum Scope {
    Org(String),
    Repo(String),
}

impl Scope {
    fn base(&self) -> String {
        match self {
            Scope::Org(o) => format!("/orgs/{o}"),
            Scope::Repo(r) => format!("/repos/{r}"),
        }
    }
}

struct Token {
    value: String,
    expires: DateTime<Utc>,
}

pub struct GitHub {
    http: reqwest::Client,
    api: String,
    app_id: u64,
    key: EncodingKey,
    scope: Scope,
    runner_group: String,
    token: Mutex<Option<Token>>,
    group_id: Mutex<Option<u64>>,
}

#[derive(Serialize)]
struct Claims {
    iat: i64,
    exp: i64,
    iss: String,
}

impl GitHub {
    pub fn new(cfg: &GithubConfig, private_key_pem: &[u8]) -> Result<Self> {
        let scope = match (&cfg.organization, &cfg.repository) {
            (Some(o), None) => Scope::Org(o.clone()),
            (None, Some(r)) => Scope::Repo(r.clone()),
            _ => bail!("set exactly one of github.organization and github.repository"),
        };
        let key = EncodingKey::from_rsa_pem(private_key_pem)
            .context("the GitHub App key is not an RSA private key in PEM format")?;
        let http = reqwest::Client::builder()
            .user_agent(concat!("runnerdeck/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self {
            http,
            api: cfg.api_url.trim_end_matches('/').to_string(),
            app_id: cfg.app_id,
            key,
            scope,
            runner_group: cfg.runner_group.clone(),
            token: Mutex::new(None),
            group_id: Mutex::new(None),
        })
    }

    fn app_jwt(&self) -> Result<String> {
        let now = Utc::now().timestamp();
        let claims = Claims {
            iat: now - 60,
            exp: now + 540,
            iss: self.app_id.to_string(),
        };
        Ok(jsonwebtoken::encode(
            &Header::new(Algorithm::RS256),
            &claims,
            &self.key,
        )?)
    }

    fn req(&self, method: reqwest::Method, path: &str, bearer: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{}", self.api, path))
            .bearer_auth(bearer)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
    }

    async fn send_json<T: for<'de> Deserialize<'de>>(rb: reqwest::RequestBuilder) -> Result<T> {
        let resp = rb.send().await?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            bail!("GitHub returned {status}: {}", truncate(&body, 300));
        }
        Ok(resp.json().await?)
    }

    /// Installation token, cached until 5 minutes before it expires.
    /// Tokens are opaque strings: their length and format can change.
    async fn token(&self) -> Result<String> {
        let mut guard = self.token.lock().await;
        if let Some(t) = guard.as_ref()
            && t.expires - chrono::Duration::minutes(5) > Utc::now()
        {
            return Ok(t.value.clone());
        }
        let jwt = self.app_jwt()?;
        #[derive(Deserialize)]
        struct Inst {
            id: u64,
        }
        #[derive(Deserialize)]
        struct Tok {
            token: String,
            expires_at: Option<DateTime<Utc>>,
        }
        let inst: Inst = Self::send_json(self.req(
            reqwest::Method::GET,
            &format!("{}/installation", self.scope.base()),
            &jwt,
        ))
        .await
        .context("find the GitHub App installation (is the App installed there?)")?;
        let tok: Tok = Self::send_json(self.req(
            reqwest::Method::POST,
            &format!("/app/installations/{}/access_tokens", inst.id),
            &jwt,
        ))
        .await
        .context("create an installation token")?;
        let value = tok.token.clone();
        *guard = Some(Token {
            value: tok.token,
            expires: tok
                .expires_at
                .unwrap_or_else(|| Utc::now() + chrono::Duration::minutes(50)),
        });
        Ok(value)
    }

    async fn group_id(&self) -> Result<u64> {
        if let Scope::Repo(_) = self.scope {
            return Ok(1);
        }
        let mut guard = self.group_id.lock().await;
        if let Some(id) = *guard {
            return Ok(id);
        }
        #[derive(Deserialize)]
        struct Group {
            id: u64,
            name: String,
        }
        #[derive(Deserialize)]
        struct Groups {
            runner_groups: Vec<Group>,
        }
        let tok = self.token().await?;
        let groups: Groups = Self::send_json(self.req(
            reqwest::Method::GET,
            &format!("{}/actions/runner-groups?per_page=100", self.scope.base()),
            &tok,
        ))
        .await?;
        let id = groups
            .runner_groups
            .into_iter()
            .find(|g| g.name.eq_ignore_ascii_case(&self.runner_group))
            .map(|g| g.id)
            .ok_or_else(|| anyhow!("runner group '{}' not found", self.runner_group))?;
        *guard = Some(id);
        Ok(id)
    }

    /// Checks the key, installation and runner group. Used by "Test connection".
    pub async fn check(&self) -> Result<String> {
        self.token().await?;
        let group = self.group_id().await?;
        let runners = self.list_runners().await?;
        Ok(format!(
            "Connected. Runner group id {group}, {} runners registered.",
            runners.len()
        ))
    }
}

impl Forge for GitHub {
    async fn generate_jit(&self, name: &str, labels: &[String]) -> Result<JitConfig> {
        #[derive(Deserialize)]
        struct R {
            id: u64,
        }
        #[derive(Deserialize)]
        struct Resp {
            runner: R,
            encoded_jit_config: String,
        }
        let group = self.group_id().await?;
        let tok = self.token().await?;
        let body = serde_json::json!({
            "name": name,
            "runner_group_id": group,
            "labels": labels,
            "work_folder": "_work",
        });
        let resp: Resp = Self::send_json(
            self.req(
                reqwest::Method::POST,
                &format!("{}/actions/runners/generate-jitconfig", self.scope.base()),
                &tok,
            )
            .json(&body),
        )
        .await
        .context("generate a runner config")?;
        Ok(JitConfig {
            runner_id: resp.runner.id,
            encoded: resp.encoded_jit_config,
        })
    }

    async fn list_runners(&self) -> Result<Vec<Runner>> {
        #[derive(Deserialize)]
        struct Resp {
            total_count: usize,
            runners: Vec<Runner>,
        }
        let tok = self.token().await?;
        let mut all = Vec::new();
        for page in 1..=20 {
            let resp: Resp = Self::send_json(self.req(
                reqwest::Method::GET,
                &format!(
                    "{}/actions/runners?per_page=100&page={page}",
                    self.scope.base()
                ),
                &tok,
            ))
            .await?;
            let n = resp.runners.len();
            all.extend(resp.runners);
            if n < 100 || all.len() >= resp.total_count {
                break;
            }
        }
        Ok(all)
    }

    async fn delete_runner(&self, id: u64) -> Result<()> {
        let tok = self.token().await?;
        let resp = self
            .req(
                reqwest::Method::DELETE,
                &format!("{}/actions/runners/{id}", self.scope.base()),
                &tok,
            )
            .send()
            .await?;
        if resp.status().is_success() || resp.status() == reqwest::StatusCode::NOT_FOUND {
            Ok(())
        } else {
            bail!("delete runner {id}: GitHub returned {}", resp.status())
        }
    }
}

fn truncate(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_partial_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    // Test-only 2048-bit RSA key, generated for these tests. Not used anywhere else.
    pub(crate) const TEST_KEY: &str = include_str!("../tests/data/test-key.pem");

    fn cfg(api: &str, org: Option<&str>, repo: Option<&str>) -> GithubConfig {
        GithubConfig {
            app_id: 123,
            organization: org.map(Into::into),
            repository: repo.map(Into::into),
            api_url: api.into(),
            ..GithubConfig::default()
        }
    }

    async fn mock_auth(server: &MockServer, base: &str) {
        Mock::given(method("GET"))
            .and(path(format!("{base}/installation")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": 9})))
            .expect(1)
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/app/installations/9/access_tokens"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "token": "ghs_test_token_of_any_length",
                "expires_at": (Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
            })))
            .expect(1)
            .mount(server)
            .await;
    }

    #[test]
    fn rejects_bad_key_and_scope() {
        assert!(GitHub::new(&cfg("http://x", Some("o"), None), b"not a key").is_err());
        assert!(GitHub::new(&cfg("http://x", None, None), TEST_KEY.as_bytes()).is_err());
    }

    #[test]
    fn jwt_has_issuer_and_short_expiry() {
        let gh = GitHub::new(&cfg("http://x", Some("o"), None), TEST_KEY.as_bytes()).unwrap();
        let jwt = gh.app_jwt().unwrap();
        let claims = jsonwebtoken::dangerous::insecure_decode::<serde_json::Value>(&jwt)
            .unwrap()
            .claims;
        assert_eq!(claims["iss"], "123");
        let exp = claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap();
        assert!(exp <= 600, "GitHub allows at most 10 minutes");
    }

    #[tokio::test]
    async fn org_flow_jit_list_delete() {
        let server = MockServer::start().await;
        mock_auth(&server, "/orgs/acme").await;
        Mock::given(method("GET"))
            .and(path("/orgs/acme/actions/runner-groups"))
            .and(header(
                "authorization",
                "Bearer ghs_test_token_of_any_length",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "runner_groups": [{"id": 1, "name": "Default"}, {"id": 5, "name": "Homelab"}]
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/orgs/acme/actions/runners/generate-jitconfig"))
            .and(body_partial_json(serde_json::json!({
                "name": "pc-1-abc", "runner_group_id": 5, "labels": ["self-hosted", "pc"]
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "runner": {"id": 77, "name": "pc-1-abc"}, "encoded_jit_config": "ENCODED"
            })))
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/orgs/acme/actions/runners"))
            .and(query_param("page", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "total_count": 1,
                "runners": [{"id": 77, "name": "pc-1-abc", "status": "online", "busy": true}]
            })))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/orgs/acme/actions/runners/77"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/orgs/acme/actions/runners/78"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let mut c = cfg(&server.uri(), Some("acme"), None);
        c.runner_group = "homelab".into();
        let gh = GitHub::new(&c, TEST_KEY.as_bytes()).unwrap();
        let labels = vec!["self-hosted".to_string(), "pc".to_string()];
        let jit = gh.generate_jit("pc-1-abc", &labels).await.unwrap();
        assert_eq!(jit.runner_id, 77);
        assert_eq!(jit.encoded, "ENCODED");
        // second call reuses the cached token and group (expect(1) above)
        gh.generate_jit("pc-1-abc", &labels).await.unwrap();
        let runners = gh.list_runners().await.unwrap();
        assert_eq!(runners.len(), 1);
        assert!(runners[0].busy);
        gh.delete_runner(77).await.unwrap();
        gh.delete_runner(78).await.unwrap();
    }

    #[tokio::test]
    async fn repo_scope_uses_group_1() {
        let server = MockServer::start().await;
        mock_auth(&server, "/repos/me/app").await;
        Mock::given(method("POST"))
            .and(path("/repos/me/app/actions/runners/generate-jitconfig"))
            .and(body_partial_json(serde_json::json!({"runner_group_id": 1})))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "runner": {"id": 3}, "encoded_jit_config": "E"
            })))
            .mount(&server)
            .await;
        let gh = GitHub::new(
            &cfg(&server.uri(), None, Some("me/app")),
            TEST_KEY.as_bytes(),
        )
        .unwrap();
        assert_eq!(gh.generate_jit("n", &[]).await.unwrap().runner_id, 3);
    }

    #[tokio::test]
    async fn errors_carry_status_and_missing_group() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/orgs/acme/installation"))
            .respond_with(ResponseTemplate::new(404).set_body_string("Not Found"))
            .mount(&server)
            .await;
        let gh = GitHub::new(&cfg(&server.uri(), Some("acme"), None), TEST_KEY.as_bytes()).unwrap();
        let err = format!("{:#}", gh.check().await.unwrap_err());
        assert!(err.contains("installed"), "{err}");
        assert!(err.contains("404"), "{err}");

        let server = MockServer::start().await;
        mock_auth(&server, "/orgs/acme").await;
        Mock::given(method("GET"))
            .and(path("/orgs/acme/actions/runner-groups"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({"runner_groups": [{"id": 1, "name": "Default"}]}),
            ))
            .mount(&server)
            .await;
        let mut c = cfg(&server.uri(), Some("acme"), None);
        c.runner_group = "missing".into();
        let gh = GitHub::new(&c, TEST_KEY.as_bytes()).unwrap();
        let err = gh.generate_jit("n", &[]).await.unwrap_err().to_string();
        assert!(err.contains("missing"), "{err}");
    }
}
