mod arrivals;
mod attachments;
mod format;
mod http;
mod kumo;
mod local;
mod relay_events;
mod remote;
mod server;
mod watch;

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use clap::{Parser, Subcommand};
use kumo_core::FileSessionStore;
use kumo_core::desktop::AgentAccess;
use kumo_core::events::WatchRules;
use rmcp::ServiceExt;
use tokio_util::sync::CancellationToken;

use crate::kumo::{ConnectOptions, Connection};
use crate::server::{KumoServer, ServerOptions};

const SHUTDOWN_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Parser)]
#[command(
    name = "kumo-mcp",
    version,
    about = "MCP server that gives Claude, Codex and other agents your Kumospace chat"
)]
struct Cli {
    #[arg(long, global = true, help = "Session file (shared with kumo-cli)")]
    session: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        help = "Space name; defaults to the Relay's space, then your default space"
    )]
    space: Option<String>,
    #[arg(long, global = true, help = "Chat cache database")]
    db: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        help = "Kumospace desktop's DevTools port [default: 9222]"
    )]
    devtools_port: Option<u16>,
    #[arg(
        long,
        global = true,
        help = "The on/off switch for AI agents (shared with Better Kumo)"
    )]
    agents_file: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        help = "The rules check_events and watch use by default (shared with Better Kumo settings)"
    )]
    watch_file: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        help = "Bearer token file for serve-http [default: ~/.config/kumowatch/mcp-token]"
    )]
    token_file: Option<PathBuf>,
    #[arg(long, global = true, help = "Expose only the reading tools")]
    read_only: bool,
    #[arg(
        long,
        global = true,
        help = "Write only to your own notes channel (for testing)"
    )]
    self_only: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Serve MCP over stdio (the default)")]
    Serve,
    #[command(
        about = "Serve MCP over HTTP with a bearer token, for agents on other computers on your network"
    )]
    ServeHttp {
        #[arg(
            long,
            help = "Address and port to listen on [default: 0.0.0.0:8788, with --local 127.0.0.1:8789]"
        )]
        listen: Option<String>,
        #[arg(
            long,
            help = "Serve this computer's agents (as Better Kumo Desktop does): loopback only, with local files"
        )]
        local: bool,
        #[arg(long, hide = true, requires = "local")]
        with_app: bool,
        #[arg(
            long,
            requires = "local",
            value_name = "ADDRESS",
            help = "With --local, also serve agents on other computers on this address (e.g. 0.0.0.0:8788)"
        )]
        remote_listen: Option<String>,
    },
    #[command(about = "Print the bearer token for serve-http, creating it if needed")]
    Token {
        #[arg(
            long,
            help = "Replace it with a new one; restart serve-http afterwards"
        )]
        rotate: bool,
    },
    #[command(
        about = "Print matching messages and office events as they happen, one JSON object per line",
        long_about = "Print matching messages and office events as they happen, one JSON object per line, until stopped.\n\nRun it in the background (e.g. under Claude Code's Monitor or a background shell) to watch for events without blocking the agent's conversation (the check_events tool only answers what already happened). --people/--kinds/--places/--label describe one rule (comma-separated lists, empty = any); --rules takes several, as JSON in the shape of check_events' `rules`. Without either it uses the rules saved under \"Watched events\" in Better Kumo settings. It keeps its own chat cache next to the MCP server's."
    )]
    Watch {
        #[arg(long, value_delimiter = ',', help = "User ids or full names")]
        people: Option<Vec<String>>,
        #[arg(
            long,
            value_delimiter = ',',
            help = "message, nudge, knock, entered_room, left_room, joined_floor, online, offline, status, nearby_chat, broadcast"
        )]
        kinds: Option<Vec<String>>,
        #[arg(
            long,
            value_delimiter = ',',
            help = "Room or floor ids or names (office events only)"
        )]
        places: Option<Vec<String>>,
        #[arg(long, help = "A name for the rule, shown in each event's `rules`")]
        label: Option<String>,
        #[arg(
            long,
            conflicts_with_all = ["people", "kinds", "places", "label"],
            help = "Several rules as a JSON array of {label, kinds, people, places}"
        )]
        rules: Option<String>,
        #[arg(
            long,
            help = "Watch the kumo-mcp serve-http saved with `save-remote` instead of this computer's chat"
        )]
        remote: bool,
        #[arg(
            long,
            requires = "remote",
            help = "File saved by `save-remote` [default: ~/.config/kumowatch/mcp-remote.toml]"
        )]
        remote_file: Option<PathBuf>,
    },
    #[command(
        about = "Save the URL and token of a kumo-mcp serve-http on another computer, for `watch --remote`",
        long_about = "Save the URL and bearer token of a kumo-mcp serve-http on another computer, for `watch --remote`.\n\nThe token is read from stdin (pasted, or piped from `kumo-mcp token` on that computer) and saved with the URL in a private file (like the serve-http token), so an agent can start `kumo-mcp watch --remote` without ever seeing the token."
    )]
    SaveRemote {
        #[arg(long, help = "The server's MCP URL, e.g. http://100.84.12.7:8788/mcp")]
        url: String,
        #[arg(
            long,
            help = "Where to save it [default: ~/.config/kumowatch/mcp-remote.toml]"
        )]
        remote_file: Option<PathBuf>,
    },
    #[command(
        about = "Upload a file to the kumo-mcp serve-http saved with `save-remote`, for send_message's `uploads`",
        long_about = "Upload a file (any kind, up to 25 MB) to the kumo-mcp serve-http saved with `save-remote` and print the server's JSON answer; pass its `upload` id in send_message's `uploads`. The token is read from the saved file, never from the agent."
    )]
    Upload {
        file: PathBuf,
        #[arg(
            long,
            help = "File saved by `save-remote` [default: ~/.config/kumowatch/mcp-remote.toml]"
        )]
        remote_file: Option<PathBuf>,
    },
    #[command(
        about = "Save the file of a message from the kumo-mcp serve-http saved with `save-remote`",
        long_about = "Save the file of a message from the kumo-mcp serve-http saved with `save-remote` and print {path, bytes, type} as JSON. Without --output it is saved in the current folder under the name it was sent with; an existing file is never replaced."
    )]
    Download {
        #[arg(long, help = "The conversation's channel URL (as in get_attachment)")]
        channel: String,
        #[arg(long)]
        message_id: i64,
        #[arg(
            long,
            short,
            help = "Where to save it [default: its own name in the current folder]"
        )]
        output: Option<PathBuf>,
        #[arg(
            long,
            help = "File saved by `save-remote` [default: ~/.config/kumowatch/mcp-remote.toml]"
        )]
        remote_file: Option<PathBuf>,
    },
    #[command(about = "Sign in by importing the session from the running Kumospace desktop app")]
    Login,
    #[command(about = "Connect once and print who you are and how many conversations are synced")]
    Check,
}

impl Cli {
    fn standalone(&self) -> bool {
        self.session.is_some()
            || self.space.is_some()
            || self.db.is_some()
            || self.agents_file.is_some()
            || self.watch_file.is_some()
            || self.self_only
            || self.devtools_port.is_some()
    }

    fn connect_options(&self) -> ConnectOptions {
        ConnectOptions {
            session_path: self
                .session
                .clone()
                .unwrap_or_else(FileSessionStore::default_path),
            space: self.space.clone(),
            db_path: self.db.clone(),
            devtools_port: self.devtools_port.unwrap_or(kumo_devtools::DEFAULT_PORT),
            agents_path: self
                .agents_file
                .clone()
                .unwrap_or_else(AgentAccess::default_path),
            watch_path: self
                .watch_file
                .clone()
                .unwrap_or_else(WatchRules::default_path),
            cache_tag: "",
        }
    }

    /// `kumo-mcp watch` for the same account, space, switch and saved rules as this process.
    fn watch_command(&self) -> String {
        let exe = std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "kumo-mcp".into());
        let mut words = vec![exe];
        let mut flag = |name: &str, value: Option<String>| {
            if let Some(value) = value {
                words.push(name.into());
                words.push(value);
            }
        };
        // The monitor may start in another directory than this server did.
        let path = |p: &Option<PathBuf>| {
            p.as_ref()
                .map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone()))
                .map(|p| p.display().to_string())
        };
        flag("--session", path(&self.session));
        flag("--space", self.space.clone());
        flag("--devtools-port", self.devtools_port.map(|p| p.to_string()));
        flag("--agents-file", path(&self.agents_file));
        flag("--watch-file", path(&self.watch_file));
        words.push("watch".into());
        words
            .iter()
            .map(|w| server::shell_quote(w))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn token_path(&self) -> PathBuf {
        self.token_file
            .clone()
            .unwrap_or_else(http::default_token_path)
    }

    fn server_options(&self, remote: bool) -> ServerOptions {
        ServerOptions {
            read_only: self.read_only,
            self_only: self.self_only,
            remote,
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let options = cli.connect_options();
    match cli.command.as_ref().unwrap_or(&Command::Serve) {
        Command::Serve => {
            if let Some(app) = local::in_use(cli.standalone()) {
                let own = KumoServer::new(
                    Arc::new(Connection::new(options)),
                    cli.server_options(false),
                );
                let proxy =
                    local::Proxy::new(app, rmcp::ServerHandler::get_info(&own), own.tools());
                return local::serve(proxy).await;
            }
            serve(options, cli.server_options(false), cli.watch_command()).await
        }
        Command::ServeHttp {
            listen,
            local,
            with_app,
            remote_listen,
        } => {
            let listen = listen.clone().unwrap_or_else(|| {
                if *local {
                    kumo_core::desktop::LOCAL_MCP_LISTEN.into()
                } else {
                    http::DEFAULT_LISTEN.into()
                }
            });
            serve_http(HttpOptions {
                connect: options,
                server: cli.server_options(!*local),
                watch_command: local.then(|| cli.watch_command()),
                listen,
                token_path: cli.token_path(),
                with_app: *with_app,
                remote: remote_listen
                    .clone()
                    .map(|listen| (listen, cli.server_options(true))),
            })
            .await
        }
        Command::Token { rotate } => {
            let path = cli.token_path();
            let token = if *rotate {
                http::create_token(&path)?
            } else {
                http::load_or_create_token(&path)?
            };
            println!("{token}");
            Ok(())
        }
        Command::Watch {
            people,
            kinds,
            places,
            label,
            rules,
            remote,
            remote_file,
        } => {
            let args = watch::WatchArgs {
                people: people.clone(),
                kinds: kinds.clone(),
                places: places.clone(),
                label: label.clone(),
                rules: rules.clone(),
            };
            if *remote {
                let path = remote_file.clone().unwrap_or_else(remote::default_path);
                return remote::watch(&path, args).await;
            }
            if let Some(app) = local::in_use(cli.standalone()) {
                return remote::watch_with(|| local::remote(&app), args).await;
            }
            let db_path = options.db_path.as_ref().map(|db| {
                let stem = db.file_stem().unwrap_or_default().to_string_lossy();
                db.with_file_name(format!("{stem}-watch.db"))
            });
            let connection = Arc::new(Connection::new(ConnectOptions {
                cache_tag: "-watch",
                db_path,
                ..options
            }));
            let watcher = connection.clone();
            tokio::spawn(async move { watcher.watch_access().await });
            watch::watch(connection, args).await
        }
        Command::SaveRemote { url, remote_file } => remote::save(
            &remote_file.clone().unwrap_or_else(remote::default_path),
            url,
        ),
        Command::Upload { file, remote_file } => {
            remote::upload(
                &remote_file.clone().unwrap_or_else(remote::default_path),
                file,
            )
            .await
        }
        Command::Download {
            channel,
            message_id,
            output,
            remote_file,
        } => {
            remote::download(
                &remote_file.clone().unwrap_or_else(remote::default_path),
                channel,
                *message_id,
                output.clone(),
            )
            .await
        }
        Command::Login => login(&options).await,
        Command::Check => check(options).await,
    }
}

struct HttpOptions {
    connect: ConnectOptions,
    server: ServerOptions,
    watch_command: Option<String>,
    listen: String,
    token_path: PathBuf,
    with_app: bool,
    remote: Option<(String, ServerOptions)>,
}

fn start_connection(options: ConnectOptions) -> Arc<Connection> {
    let connection = Arc::new(Connection::new(options));
    let warm = connection.clone();
    tokio::spawn(async move {
        if let Err(e) = warm.get().await {
            eprintln!("kumo-mcp: {e:#}");
        }
    });
    let watcher = connection.clone();
    tokio::spawn(async move { watcher.watch_access().await });
    connection
}

async fn serve(
    options: ConnectOptions,
    server_options: ServerOptions,
    watch_command: String,
) -> anyhow::Result<()> {
    let connection = start_connection(options);
    let service = KumoServer::new(connection, server_options)
        .with_watch_command(watch_command)
        .serve(rmcp::transport::stdio())
        .await?;
    service.waiting().await?;
    Ok(())
}

async fn serve_http(options: HttpOptions) -> anyhow::Result<()> {
    let local = options.watch_command.is_some();
    let token = http::load_or_create_token(&options.token_path)?;
    let listener = tokio::net::TcpListener::bind(&options.listen)
        .await
        .with_context(|| format!("cannot listen on {}", options.listen))?;
    let address = listener.local_addr()?;
    if local && !address.ip().is_loopback() {
        anyhow::bail!("--local serves only this computer: listen on 127.0.0.1, not {address}");
    }
    let shutdown = CancellationToken::new();
    if options.with_app {
        // The OS closes the parent's end of the pipe even when the app is killed.
        let app_gone = shutdown.clone();
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let mut stdin = tokio::io::stdin();
            let mut buf = [0u8; 64];
            while matches!(stdin.read(&mut buf).await, Ok(n) if n > 0) {}
            eprintln!("kumo-mcp: Better Kumo Desktop ended; stopping");
            app_gone.cancel();
        });
    }
    let server_file = local.then(|| {
        let path = kumo_core::desktop::LocalMcpServer::default_path();
        let me = kumo_core::desktop::LocalMcpServer {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").into(),
            listen: address.to_string(),
            with_app: options.with_app,
            started: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or_default(),
            exe: std::env::current_exe().unwrap_or_default(),
            remote_listen: options.remote.as_ref().map(|(l, _)| l.clone()),
        };
        if let Err(e) = me.save(&path) {
            eprintln!("kumo-mcp: cannot write {}: {e}", path.display());
        }
        ServerFile(path)
    });
    let connection = start_connection(options.connect);
    let mut server = KumoServer::new(connection.clone(), options.server);
    if let Some(command) = options.watch_command {
        server = server.with_watch_command(command);
    }
    let sweeper = server.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(std::time::Duration::from_secs(5 * 60));
        loop {
            every.tick().await;
            sweeper.uploads().prune();
        }
    });
    let mut remote_task = None;
    if let Some((listen, server_options)) = options.remote {
        let remote = KumoServer::new(connection.clone(), server_options);
        let sweeper = remote.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(std::time::Duration::from_secs(5 * 60));
            loop {
                every.tick().await;
                sweeper.uploads().prune();
            }
        });
        let router = http::router(remote, token.clone(), shutdown.clone());
        remote_task = Some(tokio::spawn(serve_remote(listen, router, shutdown.clone())));
    }
    let router = http::router(server, token, shutdown.clone());
    eprintln!(
        "kumo-mcp: serving MCP on http://{address}{}; bearer token in {} (print it with `kumo-mcp token`)",
        http::MCP_PATH,
        options.token_path.display()
    );
    let stopping = shutdown.clone();
    let server = axum::serve(listener, router).with_graceful_shutdown(async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminated() => {}
            _ = stopping.cancelled() => {}
        }
        stopping.cancel();
    });
    let remote_abort = remote_task.as_ref().map(|t| t.abort_handle());
    let both = async move {
        let local = server.await;
        if let Some(remote) = remote_task {
            let _ = remote.await;
        }
        local
    };
    tokio::select! {
        result = both => result?,
        _ = async {
            shutdown.cancelled().await;
            tokio::time::sleep(SHUTDOWN_GRACE).await;
        } => {
            eprintln!("kumo-mcp: closing connections that did not finish in time");
            if let Some(remote) = remote_abort {
                remote.abort();
            }
        }
    }
    if tokio::time::timeout(SHUTDOWN_GRACE, connection.close())
        .await
        .is_err()
    {
        eprintln!("kumo-mcp: Kumospace did not disconnect in time");
    }
    drop(server_file);
    Ok(())
}

/// At login the network may not be up yet, and an older server may still hold the port.
async fn serve_remote(listen: String, router: axum::Router, shutdown: CancellationToken) {
    let mut said = false;
    let listener = loop {
        match tokio::net::TcpListener::bind(&listen).await {
            Ok(l) => break l,
            Err(e) => {
                if !said {
                    eprintln!("kumo-mcp: cannot listen on {listen} yet ({e}); trying again");
                    said = true;
                }
            }
        }
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(std::time::Duration::from_secs(5)) => {}
        }
    };
    eprintln!(
        "kumo-mcp: serving other computers on http://{listen}{}",
        http::MCP_PATH
    );
    let stopping = shutdown.clone();
    if let Err(e) = axum::serve(listener, router)
        .with_graceful_shutdown(async move { stopping.cancelled().await })
        .await
    {
        eprintln!("kumo-mcp: serving {listen}: {e}");
    }
}

struct ServerFile(PathBuf);

impl Drop for ServerFile {
    fn drop(&mut self) {
        kumo_core::desktop::LocalMcpServer::remove_if(&self.0, std::process::id());
    }
}

async fn terminated() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        term.recv().await;
        return;
    }
    std::future::pending::<()>().await
}

async fn login(options: &ConnectOptions) -> anyhow::Result<()> {
    let sign_in = kumo::SignIn::new(options.session_path.clone())?;
    kumo::import_from_desktop(&sign_in.auth, options.devtools_port).await?;
    let session = sign_in.auth.session().await;
    println!(
        "signed in as {} ({}); session saved to {}",
        session
            .as_ref()
            .and_then(|s| s.display_name.clone())
            .unwrap_or_default(),
        session.map(|s| s.uid).unwrap_or_default(),
        options.session_path.display()
    );
    Ok(())
}

async fn check(options: ConnectOptions) -> anyhow::Result<()> {
    let connection = Connection::new(options);
    let kumo = connection.ready().await?;
    let channels = kumo.engine.channels()?;
    println!(
        "{} ({}) in space {}: chat {:?}, {} conversations, {} unread, {} people in the directory",
        kumo.self_name,
        kumo.self_id(),
        kumo.space_name,
        kumo.connection(),
        channels.len(),
        channels.iter().filter(|c| c.unread > 0).count(),
        kumo.engine.directory_snapshot().len()
    );
    kumo.engine.stop();
    Ok(())
}
