//! Start the agent-wechat backend inside your own Rust program.
//!
//! [`start`] runs the same backend as `wx serve` in your process and serves the HTTP
//! API on a loopback port. Your program then uses the API like any other client: send
//! requests to [`Hub::address`] with [`Hub::token`] as the bearer token.
//!
//! This crate and the HTTP API are the supported interfaces. The crates it depends on
//! (`wechat-api`, `wechat-core`, `wechat-store` and the others) are internal and change
//! between releases, so don't call them directly, and write your own types for the
//! JSON. `interfaces/http/openapi.json` in the repository describes every route.
//!
//! The crate is not on crates.io. Depend on it by Git at a release tag:
//!
//! ```toml
//! [dependencies]
//! wechat-hub = { git = "https://github.com/thisnick/agent-wechat", tag = "vVERSION" }
//! ```
//!
//! ```no_run
//! # async fn example() -> anyhow::Result<()> {
//! let hub = wechat_hub::start(wechat_hub::Options::new("/path/to/data")).await?;
//! let accounts = format!("http://{}/v1/accounts", hub.address());
//! // Send requests to `accounts` with the header `Authorization: Bearer <hub.token()>`.
//! hub.shutdown().await?;
//! # Ok(())
//! # }
//! ```
//!
//! The backend runs on its own Tokio runtime and threads, so [`start`] can be called
//! from any async context. One backend at a time can use a data folder, whether it
//! runs in your program or as `wx serve`.

use anyhow::{anyhow, ensure, Context, Result};
use axum_server::tls_rustls::RustlsConfig;
use std::{
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{atomic::Ordering, Arc},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    runtime::Runtime,
    sync::{oneshot, watch},
};
use wechat_core::Core;
use wechat_store::Store;
use zeroize::Zeroizing;

#[cfg(any(windows, test))]
mod shutdown_sockets;

/// How long a stopping backend waits for blocking work, such as a store write, to finish.
const BLOCKING_GRACE: Duration = Duration::from_secs(5);
/// How long a stopping backend waits for in-progress TLS requests to finish before
/// closing remaining network connections.
const TLS_SHUTDOWN_GRACE: Duration = Duration::from_secs(30);
/// On Windows, how long shutdown waits for closing peers to send `FIN` before closing
/// leftover sockets abortively (`SO_LINGER=0`) so `SO_EXCLUSIVEADDRUSE` can rebind at once.
#[cfg(windows)]
const SHUTDOWN_SOCKET_DRAIN: Duration = Duration::from_millis(500);

/// Settings for [`start`]. Each one matches a `wx serve` setting.
#[derive(Clone)]
pub struct Options {
    data_dir: PathBuf,
    listen: SocketAddr,
    token: Option<String>,
    storage_key_file: Option<PathBuf>,
    profile_format_key: Option<Zeroizing<[u8; 16]>>,
    network: Option<NetworkListener>,
    session_renewal: Option<Duration>,
    computer_name: Option<String>,
    allow_unsafe_protocol: bool,
}

#[derive(Clone)]
struct NetworkListener {
    address: SocketAddr,
    certificate_pem: Vec<u8>,
    key_pem: Zeroizing<Vec<u8>>,
}

impl Options {
    /// Keep the backend's data in `data_dir`, which is created if missing. Every other
    /// setting starts at its default.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            listen: (Ipv4Addr::LOCALHOST, 0).into(),
            token: None,
            storage_key_file: None,
            profile_format_key: None,
            network: None,
            session_renewal: Some(Core::DEFAULT_SESSION_RENEWAL),
            computer_name: None,
            allow_unsafe_protocol: false,
        }
    }

    /// Serve the HTTP API on this loopback address. The default is 127.0.0.1 on a free
    /// port; [`Hub::address`] reports the port it got.
    pub fn listen(mut self, address: SocketAddr) -> Self {
        self.listen = address;
        self
    }

    /// Accept this owner token: 32 to 1024 printable ASCII characters. Without one,
    /// [`start`] makes a new token each time it runs, and [`Hub::token`] returns it.
    pub fn token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    /// Read the key that encrypts the backend's protected state from this file, which
    /// must exist. By default the key is `storage-key` in the data folder, created on the
    /// first start.
    pub fn storage_key_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.storage_key_file = Some(path.into());
        self
    }

    /// Use this key when the backend creates an official-format profile for an account.
    /// Without it, those accounts wait with the reason `profile_format_key_required`.
    pub fn profile_format_key(mut self, key: [u8; 16]) -> Self {
        self.profile_format_key = Some(Zeroizing::new(key));
        self
    }

    /// Also serve the HTTP API over HTTPS on `address`, for other devices, with this PEM
    /// certificate chain and private key. The port must be nonzero and differ from
    /// [`Options::listen`]. If your process hasn't installed a rustls crypto provider,
    /// [`start`] installs ring's.
    pub fn network_listener(
        mut self,
        address: SocketAddr,
        certificate_pem: Vec<u8>,
        key_pem: Vec<u8>,
    ) -> Self {
        self.network = Some(NetworkListener {
            address,
            certificate_pem,
            key_pem: Zeroizing::new(key_pem),
        });
        self
    }

    /// Ask WeChat for a new session for each signed-in account every `interval`, with
    /// its saved login, the way the backend also does when WeChat rejects a session.
    /// `None` turns this off. The default is 24 hours; the interval must be at least 5
    /// minutes. A renewal waits while the account has a call, a send, another change or
    /// another request to WeChat under way. When WeChat doesn't accept one, the account
    /// stays signed in and the backend tries again after 10 minutes, then twice as long
    /// each time, up to 6 hours.
    pub fn session_renewal(mut self, interval: Option<Duration>) -> Self {
        self.session_renewal = interval;
        self
    }

    /// Set the device name reported to WeChat for every login and session renewal on this
    /// daemon. Must be 1 to 100 UTF-8 bytes after trimming and contain no control characters.
    /// When omitted, the daemon reports `agent-wechat`.
    pub fn computer_name(mut self, name: impl Into<String>) -> Self {
        self.computer_name = Some(name.into());
        self
    }

    /// Enable the opt-in `/v1/accounts/{account}/unsafe/*` routes. Off by default; even when
    /// enabled, those routes refuse the owner token and require a dedicated scoped token
    /// (`unsafe-rpc` or `unsafe-save`).
    pub fn allow_unsafe_protocol(mut self, allow: bool) -> Self {
        self.allow_unsafe_protocol = allow;
        self
    }
}

/// A running backend, returned by [`start`]. Call [`Hub::shutdown`] to stop it.
///
/// Dropping a `Hub` also stops the backend, without waiting: the data folder stays in
/// use until it has finished stopping.
pub struct Hub {
    address: SocketAddr,
    token: String,
    server_id: String,
    stop: watch::Sender<bool>,
    stopped: watch::Receiver<bool>,
    result: oneshot::Receiver<Result<()>>,
}

impl Hub {
    /// The loopback address that serves the HTTP API, including the port it got.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// The owner token. Send it as `Authorization: Bearer <token>`.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// The data folder's server ID, the same `serverId` that `GET /v1/status` returns.
    pub fn server_id(&self) -> &str {
        &self.server_id
    }

    /// Completes once the backend has stopped by itself, for example after a
    /// `POST /v1/daemon/shutdown` request. Call [`Hub::shutdown`] afterwards to get the
    /// result.
    pub async fn stopped(&self) {
        let mut stopped = self.stopped.clone();
        // An error means the backend thread ended without reporting, so it has stopped too.
        let _ = stopped.wait_for(|done| *done).await;
    }

    /// Stop the backend and wait until it has released the data folder. Requests that
    /// are in progress finish first. It returns an error if work that outlasts the
    /// shutdown grace period still holds the folder; the folder is released when that
    /// work ends.
    pub async fn shutdown(self) -> Result<()> {
        self.stop.send_replace(true);
        self.result
            .await
            .unwrap_or_else(|_| Err(anyhow!("the backend thread panicked")))
    }
}

/// Start the backend: open the data folder, start the account workers and serve the
/// HTTP API.
///
/// It fails if a setting is invalid, another backend is using the data folder, a listener
/// can't be bound or a key can't be used. When it fails, the data folder has already been
/// released.
pub async fn start(options: Options) -> Result<Hub> {
    let token = checked_token(&options)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("wechat-hub")
        .build()
        .context("cannot start the backend runtime")?;
    let (started, ready) = oneshot::channel();
    let (stop, stop_requested) = watch::channel(false);
    let (finished, stopped) = watch::channel(false);
    let (report, result) = oneshot::channel();
    let thread_token = token.clone();
    std::thread::Builder::new()
        .name("wechat-hub".into())
        .spawn(move || {
            let outcome = run(runtime, &options, &thread_token, started, stop_requested);
            finished.send_replace(true);
            let _ = report.send(outcome);
        })
        .context("cannot start the backend thread")?;
    let (address, server_id) = ready
        .await
        .map_err(|_| anyhow!("the backend thread panicked while starting"))??;
    Ok(Hub {
        address,
        token,
        server_id,
        stop,
        stopped,
        result,
    })
}

/// Checks the settings that need no I/O, and returns the token the backend will accept.
fn checked_token(options: &Options) -> Result<String> {
    ensure!(
        options.listen.ip().is_loopback(),
        "the listen address must be loopback; use a network listener with TLS for other devices"
    );
    if let Some(network) = &options.network {
        let port = network.address.port();
        ensure!(
            port != 0 && port != options.listen.port(),
            "the network listener needs its own nonzero port"
        );
    }
    Core::check_session_renewal(options.session_renewal)?;
    if let Some(name) = &options.computer_name {
        Core::check_computer_name(name)?;
    }
    match &options.token {
        Some(token) => {
            ensure!(
                (32..=1024).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_graphic()),
                "the API token must be 32 to 1024 printable ASCII characters"
            );
            Ok(token.clone())
        }
        None => Ok(wechat_api::generate_token()),
    }
}

type Network = (std::net::TcpListener, RustlsConfig);

struct Opened {
    store: Arc<Store>,
    core: Arc<Core>,
    router: axum::Router,
    listener: TcpListener,
    address: SocketAddr,
    network: Option<Network>,
}

/// The backend thread: opens the backend on `runtime`, reports to [`start`], serves
/// until asked to stop, then shuts the runtime down, which ends the tasks still holding
/// the store, and closes the store.
fn run(
    runtime: Runtime,
    options: &Options,
    token: &str,
    started: oneshot::Sender<Result<(SocketAddr, String)>>,
    stop: watch::Receiver<bool>,
) -> Result<()> {
    let opened = match runtime.block_on(open(options, token)) {
        Ok(opened) => opened,
        Err(error) => {
            runtime.shutdown_timeout(BLOCKING_GRACE);
            let _ = started.send(Err(error));
            return Ok(());
        }
    };
    let Opened {
        store,
        core,
        router,
        listener,
        address,
        network,
    } = opened;
    let _ = started.send(Ok((address, store.server_id.clone())));
    let served = runtime.block_on(serve(core, router, listener, network, stop));
    runtime.shutdown_timeout(BLOCKING_GRACE);
    let released = close_store(store, BLOCKING_GRACE);
    served?;
    released
}

/// Closes the store once no one else holds it, waiting up to `grace` for holders that
/// outlived the runtime, such as a long blocking task or a core thread. The folder lock
/// belongs to the store and is released when the last holder drops it.
fn close_store(store: Arc<Store>, grace: Duration) -> Result<()> {
    let deadline = std::time::Instant::now() + grace;
    while Arc::strong_count(&store) > 1 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let closed = store.close();
    // Unwrapping drops the last handle, which releases the folder lock.
    let held = Arc::try_unwrap(store).is_err();
    closed?;
    ensure!(
        !held,
        "the backend stopped, but work that is still running holds the data folder"
    );
    Ok(())
}

/// Opens the store and core, binds the listeners and starts the account workers.
async fn open(options: &Options, token: &str) -> Result<Opened> {
    let store = Arc::new(Store::open(&options.data_dir)?);
    let core = Core::new(store.clone(), options.storage_key_file.as_deref())?;
    let bound = async {
        if let Some(key) = &options.profile_format_key {
            core.configure_profile_format_key(&key[..])?;
        }
        core.configure_session_renewal(options.session_renewal)?;
        if let Some(name) = &options.computer_name {
            core.configure_computer_name(name)?;
        }
        core.configure_allow_unsafe_protocol(options.allow_unsafe_protocol);
        let (listener, address, network) = if options.listen.port() == 0 {
            // Bind the explicit network port first so an OS-assigned ephemeral
            // local port cannot land on the network listener's port.
            let network = match &options.network {
                Some(network) => Some(bind_network(network).await?),
                None => None,
            };
            let mut listener = TcpListener::from_std(bind_listener(options.listen)?)?;
            let mut address = listener.local_addr()?;
            if let Some(net) = &options.network {
                if address.port() == net.address.port() {
                    // Hold the collided socket open while asking the OS for a
                    // distinct ephemeral port (for example across IPv4/IPv6 or
                    // a specific LAN interface address).
                    let _collided = listener;
                    listener = TcpListener::from_std(bind_listener(options.listen)?)?;
                    address = listener.local_addr()?;
                }
                ensure!(
                    address.port() != net.address.port(),
                    "the network listener needs its own nonzero port"
                );
            }
            (listener, address, network)
        } else {
            let listener = TcpListener::from_std(bind_listener(options.listen)?)?;
            let address = listener.local_addr()?;
            let network = match &options.network {
                Some(network) => Some(bind_network(network).await?),
                None => None,
            };
            (listener, address, network)
        };
        core.start_workers()?;
        Ok((listener, address, network))
    }
    .await;
    let (listener, address, network) = match bound {
        Ok(bound) => bound,
        Err(error) => {
            core.shutdown();
            return Err(error);
        }
    };
    let router = wechat_api::router(core.clone(), token);
    Ok(Opened {
        store,
        core,
        router,
        listener,
        address,
        network,
    })
}

fn bind_listener(address: SocketAddr) -> Result<std::net::TcpListener> {
    let socket = wechat_platform::bind_tcp_exclusive(address).map_err(|error| {
        #[cfg(windows)]
        if wechat_platform::is_port_unavailable(&error) {
            return anyhow::Error::new(error).context(format!(
                "address already in use by another process or reserved by Windows ({address})"
            ));
        }
        anyhow::Error::new(error)
    })?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

async fn bind_network(network: &NetworkListener) -> Result<Network> {
    // rustls can't choose a provider by itself when a process builds in more than one.
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let tls =
        RustlsConfig::from_pem(network.certificate_pem.clone(), network.key_pem.to_vec()).await?;
    let socket = bind_listener(network.address)?;
    Ok((socket, tls))
}

/// Serves until a stop is requested (by [`Hub::shutdown`], dropping the [`Hub`] or the
/// HTTP API), then stops the core gracefully before the local listener closes.
async fn serve(
    core: Arc<Core>,
    router: axum::Router,
    listener: TcpListener,
    network: Option<Network>,
    stop: watch::Receiver<bool>,
) -> Result<()> {
    let core_for_shutdown = core.clone();
    serve_with_core_shutdown(core, router, listener, network, stop, move || async move {
        core_for_shutdown.shutdown_gracefully().await;
    })
    .await
}

async fn serve_with_core_shutdown<F, Fut>(
    core: Arc<Core>,
    router: axum::Router,
    listener: TcpListener,
    network: Option<Network>,
    mut stop: watch::Receiver<bool>,
    shutdown_core: F,
) -> Result<()>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    #[cfg(windows)]
    let tracker = shutdown_sockets::ShutdownSockets::with_external_stop({
        let core = core.clone();
        move || core.stopping.load(Ordering::Acquire)
    });
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let trigger = tokio::spawn({
        let core = core.clone();
        #[cfg(windows)]
        let tracker = Arc::clone(&tracker);
        async move {
            tokio::select! {
                // An error means the Hub was dropped, which also asks for a stop.
                _ = stop.wait_for(|requested| *requested) => {}
                _ = stopping(&core) => {}
            }
            #[cfg(windows)]
            tracker.begin_shutdown();
            shutdown_core().await;
            shutdown_tx.send_replace(true);
        }
    });

    let local_signal = {
        let mut rx = shutdown_rx;
        async move {
            let _ = rx.wait_for(|started| *started).await;
        }
    };
    #[cfg(windows)]
    let local = axum::serve(
        shutdown_sockets::TrackedListener::new(listener, Arc::clone(&tracker)),
        router.clone(),
    )
    .with_graceful_shutdown(local_signal);
    #[cfg(not(windows))]
    let local = axum::serve(listener, router.clone()).with_graceful_shutdown(local_signal);

    let served: Result<()> = async {
        let Some((socket, tls)) = network else {
            return Ok(local.await?);
        };
        let handle = axum_server::Handle::new();
        #[cfg(windows)]
        let tls_server = axum_server::from_tcp(socket)?
            .acceptor(shutdown_sockets::TrackedAcceptor::new(
                axum_server::tls_rustls::RustlsAcceptor::new(tls),
                Arc::clone(&tracker),
            ))
            .handle(handle.clone())
            .serve(router.into_make_service());
        #[cfg(not(windows))]
        let tls_server = axum_server::tls_rustls::from_tcp_rustls(socket, tls)?
            .handle(handle.clone())
            .serve(router.into_make_service());
        let watcher = tokio::spawn({
            let core = core.clone();
            #[cfg(windows)]
            let tracker = Arc::clone(&tracker);
            async move {
                stopping(&core).await;
                #[cfg(windows)]
                tracker.begin_shutdown();
                handle.graceful_shutdown(Some(TLS_SHUTDOWN_GRACE));
            }
        });
        let result = tokio::try_join!(async { local.await }, tls_server);
        watcher.abort();
        result?;
        Ok(())
    }
    .await;
    trigger.abort();
    #[cfg(windows)]
    tracker.drain_or_abort(SHUTDOWN_SOCKET_DRAIN).await;
    core.shutdown();
    served
}

async fn stopping(core: &Core) {
    while !core.stopping.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(test)]
mod tests;
