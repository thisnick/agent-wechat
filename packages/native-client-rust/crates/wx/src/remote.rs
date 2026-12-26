//! The HTTP client that commands use to talk to a daemon.
use super::*;

pub(crate) struct AutoStart {
    pub(crate) server_config: crate::config::ServerConfig,
    pub(crate) token_file: PathBuf,
    pub(crate) attempted: std::sync::atomic::AtomicBool,
}

pub(crate) struct Remote {
    pub(crate) http: reqwest::Client,
    pub(crate) base: reqwest::Url,
    pub(crate) token: std::sync::RwLock<String>,
    pub(crate) account: Option<String>,
    pub(crate) target: Option<connection::ClientTarget>,
    pub(crate) is_status_command: bool,
    pub(crate) auto_start: Option<AutoStart>,
    /// Whether the daemon predates the `media-jobs` and `account-operations` paths.
    pub(crate) older_paths: renamed_routes::OlderPaths,
}
impl Remote {
    pub(crate) fn parse_base(endpoint: &str) -> Result<reqwest::Url> {
        let base = reqwest::Url::parse(&format!("{}/", endpoint.trim_end_matches('/')))?;
        if !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
            || !matches!(base.scheme(), "http" | "https")
        {
            bail!("invalid daemon endpoint");
        }
        if base.scheme() == "http" && !connection::is_loopback_url(&base) {
            bail!("remote daemon endpoints require HTTPS");
        }
        Ok(base)
    }
    pub(crate) fn build_http(ca_cert_file: Option<&Path>) -> Result<reqwest::Client> {
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(65));
        if let Some(path) = ca_cert_file {
            let certificate = reqwest::Certificate::from_pem(&std::fs::read(path)?)
                .context("invalid additional CA certificate")?;
            builder = builder.add_root_certificate(certificate);
        }
        Ok(builder.build()?)
    }
    pub(crate) fn from_parts(
        http: reqwest::Client,
        base: reqwest::Url,
        token: impl Into<String>,
        account: Option<String>,
    ) -> Self {
        Self {
            http,
            base,
            token: std::sync::RwLock::new(token.into()),
            account,
            target: None,
            is_status_command: false,
            auto_start: None,
            older_paths: Default::default(),
        }
    }
    pub(crate) fn new(config: crate::config::ClientConfig) -> Result<Self> {
        let base = Self::parse_base(&config.endpoint)?;
        let token = wechat_api::read_token(&config.token_file).map_err(|_| {
            failure(
                4,
                "invalid_api_token",
                "API bearer token file is missing or invalid",
            )
        })?;
        Ok(Self {
            http: Self::build_http(None)?,
            base,
            token: std::sync::RwLock::new(token),
            account: config.account,
            target: None,
            is_status_command: false,
            auto_start: None,
            older_paths: Default::default(),
        })
    }
    pub(crate) async fn connect(
        config: crate::config::ClientConfig,
        token: Option<String>,
        target: connection::ClientTarget,
        server_config: &crate::config::ServerConfig,
        is_status_command: bool,
        interactive: bool,
    ) -> Result<Self> {
        let base = Self::parse_base(&config.endpoint)?;
        let http = Self::build_http(target.ca_cert_file.as_deref())?;
        let mut started_daemon = false;
        let token = match token {
            Some(value) => {
                if value.is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
                    return Err(failure(
                        4,
                        "invalid_api_token",
                        "API bearer token is invalid",
                    ));
                }
                value
            }
            None => match wechat_api::read_token(&config.token_file) {
                Ok(value) => value,
                Err(_) => {
                    let (error, probe) = connection::diagnose(
                        &target,
                        connection::ConnectionFailure::MissingOrInvalidToken,
                        connection::ClassificationOptions { is_status_command },
                    )
                    .await;
                    if probe == Some(connection::HealthProbe::NotListening)
                        && interactive
                        && target.is_local_default
                    {
                        let confirmed = {
                            let stdin = std::io::stdin();
                            let mut reader = stdin.lock();
                            let mut stderr = std::io::stderr();
                            connection::prompt_start_daemon(&mut reader, &mut stderr)?
                        };
                        if confirmed {
                            eprintln!("Starting wx daemon...");
                            daemon::start_background(server_config).await?;
                            eprintln!("Started wx daemon on {}.", target.endpoint);
                            started_daemon = true;
                            wechat_api::read_token(&config.token_file).map_err(|_| {
                                failure(
                                    4,
                                    "invalid_api_token",
                                    "API bearer token file is missing or invalid",
                                )
                            })?
                        } else {
                            return Err(error);
                        }
                    } else {
                        return Err(error);
                    }
                }
            },
        };
        let auto_start = if interactive && target.is_local_default && !started_daemon {
            Some(AutoStart {
                server_config: server_config.clone(),
                token_file: config.token_file.clone(),
                attempted: std::sync::atomic::AtomicBool::new(false),
            })
        } else {
            None
        };
        Ok(Self {
            http,
            base,
            token: std::sync::RwLock::new(token),
            account: config.account,
            target: Some(target),
            is_status_command,
            auto_start,
            older_paths: Default::default(),
        })
    }
    pub(crate) fn bearer_token(&self) -> String {
        self.token
            .read()
            .expect("remote token lock poisoned")
            .clone()
    }
    pub(crate) fn account(&self) -> Result<&str> {
        self.account
            .as_deref()
            .context("select an account with --account or client.toml")
    }
    pub(crate) fn path(&self, suffix: &str) -> Result<String> {
        Ok(format!(
            "v1/accounts/{}/{}",
            encode(self.account()?),
            suffix
        ))
    }
    pub(crate) async fn response(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
        key: Option<&str>,
    ) -> Result<reqwest::Response> {
        self.response_with_timeout(method, path, body, key, Duration::from_secs(65))
            .await
    }
    pub(crate) async fn response_with_timeout(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
        key: Option<&str>,
        timeout: Duration,
    ) -> Result<reqwest::Response> {
        self.response_with_revision(method, path, body, key, timeout, None)
            .await
    }
    pub(crate) fn build_request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
        key: Option<&str>,
        timeout: Option<Duration>,
        revision: Option<&str>,
    ) -> Result<reqwest::RequestBuilder> {
        let mut request = self
            .http
            .request(method, self.base.join(path)?)
            .bearer_auth(self.bearer_token());
        if let Some(timeout) = timeout {
            request = request.timeout(timeout);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        if let Some(key) = key {
            request = request.header("idempotency-key", key);
        }
        if let Some(revision) = revision {
            request = request.header("if-match", format!("\"{revision}\""));
        }
        Ok(request)
    }
    /// Open a long-lived streaming response (such as SSE) with a handshake timeout
    /// on the initial HTTP response headers and no practical total body deadline
    /// (explicitly overriding the client-level 65 s total timeout while sharing
    /// connection diagnosis and auto-start handling with normal requests).
    pub(crate) async fn response_stream(
        &self,
        method: reqwest::Method,
        path: &str,
        connect_timeout: Duration,
    ) -> Result<reqwest::Response> {
        const STREAM_REQUEST_TIMEOUT: Duration = Duration::from_secs(365 * 24 * 3600);
        let response = self
            .send_with_connect_diagnosis(
                method,
                path,
                None,
                None,
                STREAM_REQUEST_TIMEOUT,
                None,
                Some(connect_timeout),
            )
            .await?;
        if !response.status().is_success() {
            return Err(self.classify_http_error(response).await?);
        }
        Ok(response)
    }
    #[allow(clippy::too_many_arguments)]
    async fn send_with_connect_diagnosis(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
        key: Option<&str>,
        request_timeout: Duration,
        revision: Option<&str>,
        connect_timeout: Option<Duration>,
    ) -> Result<reqwest::Response> {
        let mut retried_after_start = false;
        loop {
            let request = self.build_request(
                method.clone(),
                path,
                body,
                key,
                Some(request_timeout),
                revision,
            )?;
            let sent = match connect_timeout {
                Some(limit) => match tokio::time::timeout(limit, request.send()).await {
                    Ok(res) => res,
                    Err(_) => {
                        return Err(outcome::failure(
                            3,
                            "daemon_timeout",
                            "timed out connecting to daemon stream endpoint",
                        ));
                    }
                },
                None => request.send().await,
            };
            match sent {
                Ok(response) => {
                    if let Some(auto) = &self.auto_start {
                        auto.attempted
                            .store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                    return Ok(response);
                }
                Err(err) if err.is_connect() => {
                    let Some(target) = &self.target else {
                        return Err(err.into());
                    };
                    let (diagnosed, probe) = connection::diagnose(
                        target,
                        connection::ConnectionFailure::ConnectError(err.to_string()),
                        connection::ClassificationOptions {
                            is_status_command: self.is_status_command,
                        },
                    )
                    .await;
                    if !retried_after_start && probe == Some(connection::HealthProbe::NotListening)
                    {
                        if let Some(auto) = &self.auto_start {
                            if !auto
                                .attempted
                                .swap(true, std::sync::atomic::Ordering::SeqCst)
                            {
                                let confirmed = {
                                    let stdin = std::io::stdin();
                                    let mut reader = stdin.lock();
                                    let mut stderr = std::io::stderr();
                                    connection::prompt_start_daemon(&mut reader, &mut stderr)?
                                };
                                if confirmed {
                                    eprintln!("Starting wx daemon...");
                                    Box::pin(daemon::start_background(&auto.server_config)).await?;
                                    eprintln!("Started wx daemon on {}.", target.endpoint);
                                    if let Ok(fresh) = wechat_api::read_token(&auto.token_file) {
                                        *self.token.write().expect("remote token lock poisoned") =
                                            fresh;
                                    }
                                    retried_after_start = true;
                                    continue;
                                }
                            }
                        }
                    }
                    return Err(diagnosed);
                }
                Err(err) => return Err(err.into()),
            }
        }
    }
    async fn classify_http_error(&self, response: reqwest::Response) -> Result<anyhow::Error> {
        let code = response.status();
        if code == reqwest::StatusCode::UNAUTHORIZED {
            if let Some(target) = &self.target {
                let (diagnosed, _) = connection::diagnose(
                    target,
                    connection::ConnectionFailure::Unauthorized,
                    connection::ClassificationOptions {
                        is_status_command: self.is_status_command,
                    },
                )
                .await;
                return Ok(diagnosed);
            }
        }
        let error: Value = response.json().await.unwrap_or(Value::Null);
        Ok(outcome::daemon_failure(code, &error))
    }
    pub(crate) async fn response_with_revision(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
        key: Option<&str>,
        timeout: Duration,
        revision: Option<&str>,
    ) -> Result<reqwest::Response> {
        let older = renamed_routes::older_path(path);
        let path = self.older_paths.choose(path, older.as_deref());
        let started = std::time::Instant::now();
        let response = self
            .send_with_connect_diagnosis(
                method.clone(),
                path,
                body.as_ref(),
                key,
                timeout,
                revision,
                None,
            )
            .await?;
        if !response.status().is_success() {
            let code = response.status();
            if code == reqwest::StatusCode::UNAUTHORIZED {
                if let Some(target) = &self.target {
                    let (diagnosed, _) = connection::diagnose(
                        target,
                        connection::ConnectionFailure::Unauthorized,
                        connection::ClassificationOptions {
                            is_status_command: self.is_status_command,
                        },
                    )
                    .await;
                    return Err(diagnosed);
                }
            }
            let error: Value = response.json().await.unwrap_or(Value::Null);
            if let Some(older) = self.older_paths.retry(path, older.as_deref(), code, &error) {
                let left = timeout.saturating_sub(started.elapsed());
                let retry = self.response_with_revision(method, older, body, key, left, revision);
                return Box::pin(retry).await;
            }
            return Err(outcome::daemon_failure(code, &error));
        }
        Ok(response)
    }
    pub(crate) async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
        key: Option<&str>,
    ) -> Result<Value> {
        let response = self.response(method, path, body, key).await?;
        let bytes = bounded_bytes(response, 32 * 1024 * 1024).await?;
        Ok(serde_json::from_slice(&bytes)?)
    }
    pub(crate) async fn get(&self, path: &str) -> Result<Value> {
        self.request(reqwest::Method::GET, path, None, None).await
    }
    pub(crate) async fn post(&self, path: &str, body: Value) -> Result<Value> {
        self.request(reqwest::Method::POST, path, Some(body), None)
            .await
    }
}
pub(crate) fn encode(s: &str) -> String {
    reqwest::Url::parse("http://localhost/")
        .unwrap()
        .query_pairs_mut()
        .append_pair("", s)
        .finish()
        .query()
        .unwrap()
        .trim_start_matches('=')
        .replace('+', "%20")
}
pub(crate) fn query(path: String, values: &[(&str, Option<String>)]) -> String {
    let mut url = reqwest::Url::parse(&format!("http://localhost/{path}")).unwrap();
    for (key, value) in values {
        if let Some(value) = value {
            url.query_pairs_mut().append_pair(key, value);
        }
    }
    format!(
        "{}{}",
        url.path().trim_start_matches('/'),
        url.query().map(|q| format!("?{q}")).unwrap_or_default()
    )
}
