mod desktop;
mod session_file;

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use kumo_core::chat::{
    ChatEngine, ChatEngineDeps, ChatEvent, ChatListener, ChatStore, SendbirdTransport,
};
use kumo_core::http::build_http_client;
use kumo_core::platform::now_ms;
use kumo_core::sendbird::{
    ChannelListQuery, MessageQuery, SbEvent, SendbirdRest, SendbirdSocket, SocketParams,
};
use kumo_core::{
    Auth, ConnectParams, FirebaseAuth, KumoApi, KumoConfig, PasswordCredentials, Platform,
    ServerOp, SessionStore, SpaceConnection, SpaceEvent,
};
use serde_json::Value;
use session_file::FileSessionStore;

#[derive(Parser)]
#[command(
    name = "kumo",
    about = "Kumospace client CLI over the kumowatch Rust core",
    long_about = "Kumospace client CLI over the kumowatch Rust core.\n\n`kumo-cli desktop …` drives the running Better Kumo Desktop (its own session and window). The other commands open a session of their own, separate from the app (a second you, for testing)."
)]
struct Cli {
    #[arg(long, global = true)]
    session: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Controls the running Better Kumo Desktop in its own session (settings, status, office,
    /// call, chat). Never opens a second session, starts the app or reads its files.
    Desktop(desktop::Desktop),
    Login {
        #[arg(long, conflicts_with = "email")]
        from_desktop: bool,
        #[arg(long, default_value_t = kumo_devtools::DEFAULT_PORT)]
        port: u16,
        #[arg(long)]
        email: Option<String>,
        #[arg(long, conflicts_with_all = ["from_desktop", "email"])]
        token_stdin: bool,
    },
    TransferToken {
        #[arg(long)]
        link: bool,
    },
    Logout,
    Whoami,
    Spaces,
    DefaultSpace,
    Space {
        space: String,
    },
    ChatConfig {
        space: String,
    },
    Members {
        space: String,
    },
    Get {
        path: String,
    },
    Channels {
        space: String,
        #[arg(long)]
        unread: bool,
    },
    Messages {
        space: String,
        channel_url: String,
        #[arg(long, default_value_t = 30)]
        limit: u32,
        #[arg(long)]
        threads: bool,
    },
    Changelog {
        space: String,
        channel_url: String,
        #[arg(long)]
        since_ms: i64,
    },
    TailChat {
        space: String,
    },
    SendSelf {
        space: String,
        text: String,
    },
    JoinTest {
        space: String,
        floor: String,
        zone: String,
        #[arg(long, default_value_t = 8)]
        seconds: u64,
    },
    DeleteSelf {
        space: String,
        ids: Vec<i64>,
    },
    RawSelf {
        space: String,
    },
    SelfOps {
        space: String,
    },
    ProbeFile {
        space: String,
        url: String,
    },
    ChatSync {
        space: String,
        #[arg(long)]
        db: PathBuf,
        #[arg(long, default_value_t = 60)]
        seconds: u64,
    },
    TailSpace {
        space: String,
        #[arg(long)]
        raw: bool,
    },
    /// Shows whether a reconnect keeps the status: sets Focusing on a connection of its own,
    /// drops it as a sleeping computer would, connects again without and then with
    /// `reconnectAs`, and puts the status back. Colleagues see Focusing meanwhile.
    StatusProbe {
        space: String,
        floor: String,
    },
    /// Shows where a reconnect puts you (with `reconnectAs`, with it moved, and without it but
    /// joining with `destination`). Colleagues see a second you on that Floor meanwhile.
    PositionProbe {
        space: String,
        floor: String,
        #[arg(long, default_value_t = 10)]
        wait: u64,
        #[arg(long, default_value_t = 150.0)]
        dx: f64,
    },
    /// Joins a Floor at its entrance and walks at once, printing where it is every second.
    /// Colleagues see a second you on that Floor meanwhile.
    WalkProbe {
        space: String,
        floor: String,
        #[arg(long, value_parser = parse_xy)]
        to: Option<(f64, f64)>,
        #[arg(long, default_value_t = 1500.0)]
        dx: f64,
        /// Milliseconds between being placed and walking.
        #[arg(long, default_value_t = 0)]
        delay: u64,
        #[arg(long, default_value_t = 30)]
        secs: u64,
    },
}

fn parse_xy(s: &str) -> Result<(f64, f64), String> {
    let (x, y) = s.split_once(',').ok_or("x,y")?;
    Ok((
        x.trim().parse().map_err(|e| format!("{e}"))?,
        y.trim().parse().map_err(|e| format!("{e}"))?,
    ))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    // The app does the work: no session, network or config of this CLI is touched.
    let command = match cli.command {
        Command::Desktop(args) => std::process::exit(desktop::run(args)),
        other => other,
    };
    let config = KumoConfig::default();
    let store = Arc::new(FileSessionStore::new(
        cli.session
            .clone()
            .unwrap_or_else(FileSessionStore::default_path),
    ));
    let http = build_http_client()?;
    let auth = Arc::new(Auth::new(FirebaseAuth::new(http.clone()), store.clone()));
    let api = KumoApi::new(http, config.api_base_url.clone(), auth.clone());

    match command {
        Command::Desktop(_) => unreachable!("handled above"),
        Command::Login {
            from_desktop,
            port,
            email,
            token_stdin,
        } => {
            let session = if token_stdin {
                let mut token = String::new();
                std::io::stdin().read_line(&mut token)?;
                let token = token.trim().trim_start_matches("kumospace://login?token=");
                let token = token.split('&').next().unwrap_or_default();
                auth.sign_in_with_custom_token(&config.firebase_api_key, token)
                    .await?
            } else if from_desktop {
                let session = kumo_devtools::import_session(&kumo_devtools::local_url(port))
                    .await
                    .with_context(|| {
                        format!("could not import the session from Kumospace desktop on port {port}; run `node apps/watcher/launcher.js launch`")
                    })?;
                auth.set_session(session).await?;
                auth.refreshed_id_token()
                    .await
                    .context("imported session could not be refreshed")?;
                auth.session().await.context("session missing")?
            } else {
                let email = match email {
                    Some(e) => e,
                    None => bail!("pass --from-desktop or --email"),
                };
                let password = rpassword::prompt_password("Password: ")?;
                auth.sign_in_with_password(PasswordCredentials {
                    api_key: &config.firebase_api_key,
                    email: &email,
                    password: &password,
                })
                .await?
            };
            println!(
                "signed in as {} ({}), session saved to {}",
                session.email.as_deref().unwrap_or("?"),
                session.uid,
                store.path().display()
            );
        }
        Command::TransferToken { link } => {
            let token = api.mint_login_token().await?;
            if link {
                println!("kumospace://login?token={token}");
            } else {
                println!("{token}");
            }
        }
        Command::Logout => {
            auth.sign_out().await?;
            println!("signed out");
        }
        Command::Whoami => match store.load() {
            Some(s) => {
                let left = s.expires_at_ms.saturating_sub(now_ms()) / 1000;
                println!(
                    "uid={} email={} name={} id_token_valid_for={}s",
                    s.uid,
                    s.email.unwrap_or_default(),
                    s.display_name.unwrap_or_default(),
                    left
                );
            }
            None => println!("not signed in"),
        },
        Command::Spaces => print_json(&Value::Array(api.self_spaces().await?)),
        Command::DefaultSpace => println!("{}", api.default_space().await?.unwrap_or_default()),
        Command::Space { space } => print_json(&api.space(&space).await?),
        Command::ChatConfig { space } => {
            let mut config = api.chat_config(&space).await?;
            config.session_token = format!("<redacted, {} chars>", config.session_token.len());
            print_json(&serde_json::to_value(config)?);
        }
        Command::Members { space } => print_json(&Value::Array(api.user_roles(&space).await?)),
        Command::Get { path } => print_json(&api.get_path(&path).await?),
        Command::Channels { space, unread } => {
            let (rest, socket) = chat_session(&api, &config, &space).await?;
            let started = std::time::Instant::now();
            let channels = rest
                .all_group_channels(&ChannelListQuery {
                    unread_only: unread,
                    include_empty: true,
                    limit: 100,
                    ..Default::default()
                })
                .await?;
            eprintln!("{} channels in {:?}", channels.len(), started.elapsed());
            for ch in &channels {
                let last = ch.last_message.as_ref();
                println!(
                    "{:<10} unread={:<3} mention={:<2} members={:<3} {} | {} | {}",
                    ch.custom_type,
                    ch.unread_message_count,
                    ch.unread_mention_count,
                    ch.member_count,
                    ch.channel_url,
                    display_name(ch, &socket.1),
                    last.map(|m| one_line(&m.message, 60)).unwrap_or_default()
                );
            }
            socket.0.close().await;
        }
        Command::Messages {
            space,
            channel_url,
            limit,
            threads,
        } => {
            let (rest, socket) = chat_session(&api, &config, &space).await?;
            let started = std::time::Instant::now();
            let mut query = MessageQuery::latest(limit);
            query.include_threads = threads;
            let messages = rest.messages(&channel_url, &query).await?;
            eprintln!("{} messages in {:?}", messages.len(), started.elapsed());
            for m in &messages {
                print_message(m);
            }
            socket.0.close().await;
        }
        Command::Changelog {
            space,
            channel_url,
            since_ms,
        } => {
            let (rest, socket) = chat_session(&api, &config, &space).await?;
            let log = rest.message_changelogs(&channel_url, since_ms, "").await?;
            println!(
                "updated={} deleted={} has_more={} next={}",
                log.updated.len(),
                log.deleted.len(),
                log.has_more,
                !log.next.is_empty()
            );
            for m in &log.updated {
                print_message(m);
            }
            socket.0.close().await;
        }
        Command::SendSelf { space, text } => {
            let space_uid = api.space(&space).await?["uid"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let uid = auth.uid().await?;
            let url = kumo_core::ChannelUrl::direct_message(&space_uid, [&uid, &uid]);
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let engine = ChatEngine::new(ChatEngineDeps {
                transport: Arc::new(SendbirdTransport::new(
                    api.clone(),
                    &config,
                    build_http_client()?,
                )),
                store: Arc::new(ChatStore::in_memory()?),
                listener: Arc::new(PrintListener {
                    started: std::time::Instant::now(),
                    tx,
                }),
            });
            engine.start(&space, &space_uid);
            for _ in 0..50 {
                if !engine.self_id().is_empty() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            let started = std::time::Instant::now();
            engine.send_text(&url, &text, None).await?;
            let last = engine.messages(&url, 1)?;
            println!(
                "sent in {:?}: id={} state={:?} text={}",
                started.elapsed(),
                last.last().map(|m| m.id).unwrap_or_default(),
                last.last().map(|m| m.state),
                last.last().map(|m| m.text.clone()).unwrap_or_default()
            );
            engine.stop();
        }
        Command::JoinTest {
            space,
            floor,
            zone,
            seconds,
        } => {
            let params = ConnectParams {
                ws_base_url: config.ws_base_url.clone(),
                space_name: space.clone(),
                id_token: auth.id_token().await?,
                time_zone: local_time_zone(),
                platform: Platform::Android,
                reconnect_as: None,
                invite_token: None,
                name: None,
            };
            let mut conn = SpaceConnection::connect(&params).await?;
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            conn.send(&kumo_core::ClientOp::Join(kumo_core::ws::JoinData {
                room_name: Some(floor),
                teleport_target: Some(kumo_core::TeleportTarget::Zone { zone_id: zone }),
                destination: None,
                password: None,
                invite_token: None,
            }))
            .await?;
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(seconds);
            while let Ok(Some(event)) = tokio::time::timeout_at(deadline, conn.next_event()).await {
                let line = match &event {
                    SpaceEvent::Op(ServerOp::Room(r)) => format!(
                        "ROOM roomName={:?} dailyUrl={:?} token_len={}",
                        r.room_name,
                        r.daily_url,
                        r.daily_token.as_ref().map(|t| t.len()).unwrap_or(0)
                    ),
                    SpaceEvent::Op(ServerOp::Entities(list)) => {
                        let me: Vec<_> = list.iter().filter(|e| e.is_self).collect();
                        format!("entities {} self={:?}", list.len(), me)
                    }
                    SpaceEvent::Op(ServerOp::Census(_)) => continue,
                    other => one_line(&format!("{other:?}"), 300),
                };
                println!("{line}");
            }
            conn.send(&kumo_core::ClientOp::leave()).await?;
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            conn.close().await;
        }
        Command::DeleteSelf { space, ids } => {
            let space_uid = api.space(&space).await?["uid"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let uid = auth.uid().await?;
            let url = kumo_core::ChannelUrl::direct_message(&space_uid, [&uid, &uid]);
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let engine = ChatEngine::new(ChatEngineDeps {
                transport: Arc::new(SendbirdTransport::new(
                    api.clone(),
                    &config,
                    build_http_client()?,
                )),
                store: Arc::new(ChatStore::in_memory()?),
                listener: Arc::new(PrintListener {
                    started: std::time::Instant::now(),
                    tx,
                }),
            });
            engine.start(&space, &space_uid);
            for _ in 0..80 {
                if !engine.self_id().is_empty() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            engine.open(&url);
            let _ = engine.load_thread(&url, ids[0]).await;
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            for id in ids {
                match engine.delete_message(&url, id).await {
                    Ok(()) => println!("deleted {id}"),
                    Err(e) => println!("{id}: {e}"),
                }
            }
            engine.stop();
        }
        Command::RawSelf { space } => {
            let space_uid = api.space(&space).await?["uid"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let uid = auth.uid().await?;
            let url = kumo_core::ChannelUrl::direct_message(&space_uid, [&uid, &uid]);
            let chat = api.chat_config(&space).await?;
            let connected = SendbirdSocket::connect(&SocketParams {
                app_id: config.sendbird_app_id.clone(),
                user_id: chat.user_id,
                access_token: chat.session_token,
            })
            .await?;
            let frame = connected
                .socket
                .request("MESG", serde_json::json!({"channel_url": url, "message": "kumowatch raw ack test", "data": "", "custom_type": ""}))
                .await?;
            let p = &frame.payload;
            let ids: serde_json::Map<String, Value> = p
                .as_object()
                .map(|o| {
                    o.iter()
                        .filter(|(k, v)| {
                            k.contains("id")
                                || k.contains("ts")
                                || k.contains("created")
                                || v.is_number()
                        })
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect()
                })
                .unwrap_or_default();
            println!("{} {}", frame.code, Value::Object(ids));
            connected.socket.close().await;
        }
        Command::SelfOps { space } => {
            let space_uid = api.space(&space).await?["uid"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let uid = auth.uid().await?;
            let url = kumo_core::ChannelUrl::direct_message(&space_uid, [&uid, &uid]);
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let engine = ChatEngine::new(ChatEngineDeps {
                transport: Arc::new(SendbirdTransport::new(
                    api.clone(),
                    &config,
                    build_http_client()?,
                )),
                store: Arc::new(ChatStore::in_memory()?),
                listener: Arc::new(PrintListener {
                    started: std::time::Instant::now(),
                    tx,
                }),
            });
            engine.start(&space, &space_uid);
            for _ in 0..80 {
                if !engine.self_id().is_empty() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            if std::env::var("THREAD_TEST").is_ok() {
                engine.open(&url);
                engine
                    .send_text(&url, "kumowatch thread parent", None)
                    .await?;
                let parent = engine.messages(&url, 1)?.pop().context("no parent")?;
                engine
                    .send_text(&url, "kumowatch thread reply", Some(parent.id))
                    .await?;
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                let reply = engine.thread(&url, parent.id)?.pop().context("no reply")?;
                println!("parent={} reply={}", parent.id, reply.id);
                match engine.delete_message(&url, parent.id).await {
                    Ok(()) => println!(
                        "parent soft-deleted: {:?}",
                        engine.messages(&url, 1)?.pop().map(|m| m.text)
                    ),
                    Err(e) => println!("parent delete error: {e}"),
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                match engine.delete_message(&url, reply.id).await {
                    Ok(()) => println!(
                        "reply deleted; parent now: {:?}",
                        engine.messages(&url, 1)?.pop().map(|m| (m.id, m.text))
                    ),
                    Err(e) => println!("reply delete error: {e}"),
                }
                engine.stop();
                return Ok(());
            }
            engine.send_text(&url, "kumowatch ops test", None).await?;
            let msg = engine.messages(&url, 1)?.pop().context("no message")?;
            println!("sent id={}", msg.id);
            engine.toggle_reaction(&url, msg.id, "👍").await?;
            println!(
                "reaction added: {:?}",
                engine.messages(&url, 1)?.pop().map(|m| m.reactions)
            );
            engine.toggle_reaction(&url, msg.id, "👍").await?;
            println!(
                "reaction removed: {:?}",
                engine.messages(&url, 1)?.pop().map(|m| m.reactions)
            );
            engine
                .edit_message(&url, msg.id, "kumowatch ops test (edited)")
                .await?;
            println!(
                "edited: {:?}",
                engine.messages(&url, 1)?.pop().map(|m| m.text)
            );
            let png: Vec<u8> = vec![
                0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, 0x49, 0x48, 0x44,
                0x52, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1F, 0x15, 0xC4, 0x89, 0, 0, 0, 0x0D,
                0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0, 0x05,
                0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0, 0, 0, 0, 0x49, 0x45, 0x4E, 0x44, 0xAE,
                0x42, 0x60, 0x82,
            ];
            engine
                .send(kumo_core::chat::OutgoingMessage {
                    channel_url: url.clone(),
                    text: String::new(),
                    files: vec![kumo_core::chat::Attachment {
                        name: "kumowatch-test.png".into(),
                        mime_type: "image/png".into(),
                        data: png,
                    }],
                    parent_id: None,
                })
                .await?;
            let file = engine.messages(&url, 1)?.pop().context("no file")?;
            println!(
                "file id={} kind={} type={} url_ok={}",
                file.id,
                file.kind,
                file.file_type,
                !file.file_url.is_empty()
            );
            engine.delete_message(&url, file.id).await?;
            engine.delete_message(&url, msg.id).await?;
            println!(
                "deleted both; remaining last: {:?}",
                engine.messages(&url, 1)?.pop().map(|m| (m.id, m.text))
            );
            engine.stop();
        }
        Command::ProbeFile { space, url } => {
            let chat = api.chat_config(&space).await?;
            let connected = SendbirdSocket::connect(&SocketParams {
                app_id: config.sendbird_app_id.clone(),
                user_id: chat.user_id,
                access_token: chat.session_token,
            })
            .await?;
            let http = build_http_client()?;
            let plain = http.get(&url).send().await?.status();
            let authed = http
                .get(format!("{url}?auth={}", connected.login.ekey))
                .send()
                .await?;
            println!(
                "plain={} with_ekey={} content_type={:?}",
                plain,
                authed.status(),
                authed.headers().get("content-type")
            );
            connected.socket.close().await;
        }
        Command::ChatSync { space, db, seconds } => {
            chat_sync(ChatSyncArgs {
                api: &api,
                config: &config,
                space: &space,
                db: &db,
                seconds,
            })
            .await?
        }
        Command::TailChat { space } => {
            let config_ = api.chat_config(&space).await?;
            let mut connected = SendbirdSocket::connect(&SocketParams {
                app_id: config.sendbird_app_id.clone(),
                user_id: config_.user_id.clone(),
                access_token: config_.session_token.clone(),
            })
            .await?;
            eprintln!(
                "sendbird connected as {} ping={:?}s",
                connected.login.user_id, connected.login.ping_interval
            );
            loop {
                let event = tokio::select! {
                    e = connected.events.recv() => e,
                    _ = tokio::signal::ctrl_c() => {
                        connected.socket.close().await;
                        return Ok(());
                    }
                };
                let Some(event) = event else { return Ok(()) };
                match event {
                    SbEvent::Message(m) => print_message(&m),
                    SbEvent::Disconnected { reason } => {
                        eprintln!("disconnected: {reason}");
                        return Ok(());
                    }
                    SbEvent::Other(f) => {
                        println!("{} {}", f.code, one_line(&f.payload.to_string(), 160))
                    }
                    other => println!("{}", one_line(&format!("{other:?}"), 200)),
                }
            }
        }
        Command::TailSpace { space, raw } => tail_space(&auth, &config, &space, raw).await?,
        Command::StatusProbe { space, floor } => {
            status_probe(&auth, &config, &space, &floor).await?
        }
        Command::PositionProbe {
            space,
            floor,
            wait,
            dx,
        } => position_probe(&auth, &config, &space, &floor, wait, dx).await?,
        Command::WalkProbe {
            space,
            floor,
            to,
            dx,
            delay,
            secs,
        } => walk_probe(&auth, &config, &space, &floor, to, dx, delay, secs).await?,
    }
    Ok(())
}

async fn tail_space(
    auth: &Auth,
    config: &KumoConfig,
    space: &str,
    raw: bool,
) -> anyhow::Result<()> {
    let params = ConnectParams {
        ws_base_url: config.ws_base_url.clone(),
        space_name: space.to_string(),
        id_token: auth.id_token().await?,
        time_zone: local_time_zone(),
        platform: Platform::Ios,
        reconnect_as: None,
        invite_token: None,
        name: None,
    };
    let mut conn = SpaceConnection::connect(&params).await?;
    eprintln!("connected to {space}");
    loop {
        let event = tokio::select! {
            e = conn.next_event() => e,
            _ = tokio::signal::ctrl_c() => {
                conn.close().await;
                return Ok(());
            }
        };
        let Some(event) = event else { return Ok(()) };
        match event {
            SpaceEvent::Op(op) if raw => println!("{op:?}"),
            SpaceEvent::Op(op) => println!("{}", summarize(&op)),
            SpaceEvent::Malformed(e) => eprintln!("malformed frame: {e}"),
            SpaceEvent::Closed { code, banned } => {
                eprintln!("closed code={code:?} banned={banned}");
                return Ok(());
            }
        }
    }
}

fn summarize(op: &ServerOp) -> String {
    match op {
        ServerOp::Config(v) => format!(
            "config space={} uid={}",
            v["name"].as_str().unwrap_or("?"),
            v["uid"].as_str().unwrap_or("?")
        ),
        ServerOp::Census(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(id, u)| match u {
                    Some(u) => format!(
                        "{}[{}]",
                        u.name.as_deref().unwrap_or(id),
                        u.user_status
                            .as_ref()
                            .and_then(|s| s.availability.as_deref())
                            .unwrap_or("-")
                    ),
                    None => format!("-{id}"),
                })
                .collect();
            format!("census {}: {}", map.len(), parts.join(", "))
        }
        ServerOp::Entities(list) => format!("entities {}", list.len()),
        ServerOp::SpaceZones(map) => format!("spaceZones {}", map.len()),
        ServerOp::Zones(v) => format!(
            "zones created={} updated={} deleted={}",
            v["created"].as_object().map_or(0, |m| m.len()),
            v["updated"].as_object().map_or(0, |m| m.len()),
            v["deleted"].as_object().map_or(0, |m| m.len())
        ),
        ServerOp::Furniture(v) => format!(
            "furniture {}",
            v["furniture"].as_array().map_or(0, |l| l.len())
        ),
        ServerOp::Room(r) => format!("room {}", r.room_name.as_deref().unwrap_or("-")),
        ServerOp::RefreshDailyToken(_) => "refreshDailyToken".into(),
        ServerOp::Error(e) => format!(
            "error {} {}",
            e.code.as_deref().unwrap_or("?"),
            e.message.as_deref().unwrap_or("")
        ),
        ServerOp::Notification(v) => format!("notification {v}"),
        ServerOp::UserSettings(_) => "userSettings".into(),
        ServerOp::HostMute(_) => "hostMute".into(),
        ServerOp::GuestTimeLimitReached(_) => "guestTimeLimitReached".into(),
        ServerOp::OpenApp { furniture_id } => format!("openApp {furniture_id}"),
        ServerOp::CursorPositionV2(list) => format!("cursorPositionV2 {}", list.len()),
        ServerOp::StampEmoji(s) => format!("stampEmoji {} on {}", s.emoji, s.presenter_id),
        ServerOp::PlaySound(v) => format!("playSound {v}"),
        ServerOp::BroadcastStarted(b) => format!(
            "broadcastStarted {} by {}",
            b.kind.as_deref().unwrap_or("?"),
            b.host_user_id
        ),
        ServerOp::BroadcastEnded(v) => format!(
            "broadcastEnded {}",
            v.as_ref().map(|v| v.to_string()).unwrap_or_default()
        ),
        ServerOp::SharedCalendar(v) => format!(
            "sharedCalendar {} people",
            v.as_object().map_or(0, |m| m.len())
        ),
        ServerOp::UserProfiles(v) => {
            format!("userProfiles {}", v.as_object().map_or(0, |m| m.len()))
        }
        ServerOp::UpdateUserProfile(v) => format!(
            "updateUserProfile {}",
            v["firebaseUid"].as_str().unwrap_or("?")
        ),
        ServerOp::Unknown { op } => format!("unknown op {op}"),
    }
}

struct ChatSyncArgs<'a> {
    api: &'a KumoApi,
    config: &'a KumoConfig,
    space: &'a str,
    db: &'a std::path::Path,
    seconds: u64,
}

struct PrintListener {
    started: std::time::Instant,
    tx: tokio::sync::mpsc::UnboundedSender<ChatEvent>,
}

impl ChatListener for PrintListener {
    fn on_event(&self, event: ChatEvent) {
        if !matches!(
            event,
            ChatEvent::MessagesChanged { .. } | ChatEvent::ChannelsChanged
        ) {
            eprintln!("[{:>6}ms] {event:?}", self.started.elapsed().as_millis());
        }
        let _ = self.tx.send(event);
    }
}

async fn chat_sync(args: ChatSyncArgs<'_>) -> anyhow::Result<()> {
    let started = std::time::Instant::now();
    let store = Arc::new(ChatStore::open(args.db)?);
    let space = args.api.space(args.space).await?;
    let space_uid = space["uid"].as_str().unwrap_or_default().to_string();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let engine = ChatEngine::new(ChatEngineDeps {
        transport: Arc::new(SendbirdTransport::new(
            args.api.clone(),
            args.config,
            build_http_client()?,
        )),
        store,
        listener: Arc::new(PrintListener { started, tx }),
    });
    engine.start(args.space, &space_uid);
    let t = std::time::Instant::now();
    let cached = engine.channels()?;
    let first = cached.first().map(|c| c.url.clone());
    let msgs = first
        .as_deref()
        .map(|u| engine.messages(u, 50))
        .transpose()?
        .unwrap_or_default();
    eprintln!(
        "cache: {} channels, first channel {} messages, read in {:?}",
        cached.len(),
        msgs.len(),
        t.elapsed()
    );
    let mut changed_channels = std::collections::HashSet::new();
    let deadline = tokio::time::sleep(std::time::Duration::from_secs(args.seconds));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => break,
            _ = tokio::signal::ctrl_c() => break,
            e = rx.recv() => match e {
                Some(ChatEvent::MessagesChanged { channel_url }) => { changed_channels.insert(channel_url); }
                Some(ChatEvent::Connection(kumo_core::chat::ConnectionState::Online)) => {
                    eprintln!("[{:>6}ms] online, {} channels got messages", started.elapsed().as_millis(), changed_channels.len());
                }
                Some(_) => {}
                None => break,
            }
        }
    }
    engine.stop();
    for ch in engine.channels()?.iter().take(8) {
        let n = engine.messages(&ch.url, 1000)?.len();
        println!(
            "{:<9} unread={:<3} cached={:<4} {}",
            ch.custom_type,
            ch.unread,
            n,
            one_line(&ch.title, 50)
        );
    }
    Ok(())
}

async fn chat_session(
    api: &KumoApi,
    config: &KumoConfig,
    space: &str,
) -> anyhow::Result<(SendbirdRest, (SendbirdSocket, String))> {
    let started = std::time::Instant::now();
    let chat = api.chat_config(space).await?;
    let connected = SendbirdSocket::connect(&SocketParams {
        app_id: config.sendbird_app_id.clone(),
        user_id: chat.user_id.clone(),
        access_token: chat.session_token.clone(),
    })
    .await?;
    let rest = SendbirdRest::new(build_http_client()?, &config.sendbird_app_id, &chat.user_id);
    rest.set_session_key(&connected.login.key);
    eprintln!("sendbird login in {:?}", started.elapsed());
    Ok((rest, (connected.socket, chat.user_id)))
}

fn display_name(ch: &kumo_core::sendbird::SbChannel, self_id: &str) -> String {
    if !ch.name.is_empty() && ch.custom_type != "user" {
        return ch.name.clone();
    }
    let others: Vec<&str> = ch
        .members
        .iter()
        .filter(|m| m.user_id != self_id)
        .map(|m| m.nickname.as_str())
        .collect();
    if others.is_empty() {
        ch.name.clone()
    } else {
        others.join(", ")
    }
}

fn print_message(m: &kumo_core::sendbird::SbMessage) {
    let who = m.user.as_ref().map(|u| u.nickname.as_str()).unwrap_or("-");
    let thread = m
        .thread_info
        .as_ref()
        .map(|t| format!(" [{} replies]", t.reply_count))
        .unwrap_or_default();
    let parent = if m.is_thread_reply() { " ↳" } else { "" };
    println!(
        "{} {}{} {} {}: {}{}",
        m.created_at,
        m.kind,
        parent,
        m.id(),
        who,
        one_line(&m.message, 120),
        thread
    );
}

fn one_line(s: &str, max: usize) -> String {
    let flat: String = s.chars().map(|c| if c == '\n' { ' ' } else { c }).collect();
    if flat.chars().count() > max {
        format!("{}…", flat.chars().take(max).collect::<String>())
    } else {
        flat
    }
}

fn local_time_zone() -> String {
    if let Ok(tz) = std::env::var("TZ") {
        return tz;
    }
    std::fs::read_link("/etc/localtime")
        .ok()
        .and_then(|p| {
            p.to_string_lossy()
                .split("zoneinfo/")
                .nth(1)
                .map(String::from)
        })
        .unwrap_or_else(|| "UTC".into())
}

fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_default()
    );
}

async fn pump(
    conn: &mut SpaceConnection,
    state: &mut kumo_core::space::session::SpaceState,
    secs: u64,
) {
    let until = tokio::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        match tokio::time::timeout_at(until, conn.next_event()).await {
            Ok(Some(SpaceEvent::Op(op))) => {
                state.apply(op);
            }
            Ok(Some(SpaceEvent::Closed { code, .. })) => {
                eprintln!("  closed {code:?}");
                return;
            }
            Ok(Some(_)) => {}
            _ => return,
        }
    }
}

fn show(label: &str, state: &kumo_core::space::session::SpaceState) {
    let me = state.me();
    eprintln!(
        "{label}: availability={:?} message={:?} idle={:?} floor={:?}",
        me.map(|p| &p.availability),
        me.map(|p| &p.status_message),
        me.map(|p| p.idle),
        me.and_then(|p| p.floor_id.as_ref()),
    );
}

async fn status_probe(
    auth: &Auth,
    config: &KumoConfig,
    space: &str,
    floor: &str,
) -> anyhow::Result<()> {
    use kumo_core::ClientOp;
    use kumo_core::space::session::SpaceState;
    use kumo_core::ws::{Availability, JoinData, UserStatusChange};
    let params = |reconnect_as: Option<String>| async move {
        anyhow::Ok(ConnectParams {
            ws_base_url: config.ws_base_url.clone(),
            space_name: space.to_string(),
            id_token: auth.id_token().await?,
            time_zone: local_time_zone(),
            platform: Platform::Web,
            reconnect_as,
            invite_token: None,
            name: None,
        })
    };
    let join = |state: &SpaceState| {
        let id = state
            .map
            .floors
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case(floor))
            .map(|f| f.id.clone())
            .ok_or_else(|| anyhow::anyhow!("no Floor named {floor}"))?;
        anyhow::Ok(ClientOp::Join(JoinData {
            room_name: Some(id),
            ..JoinData::default()
        }))
    };
    let mut original = None;
    for with in [false, true] {
        eprintln!(
            "== reconnect {} reconnectAs",
            if with { "with" } else { "without" }
        );
        let mut state = SpaceState {
            connected: true,
            ..SpaceState::default()
        };
        let mut conn = SpaceConnection::connect(&params(None).await?).await?;
        pump(&mut conn, &mut state, 4).await;
        conn.send(&join(&state)?).await?;
        pump(&mut conn, &mut state, 4).await;
        show("  joined", &state);
        if original.is_none() {
            original = state.me().and_then(|p| {
                Some((
                    p.availability.parse::<Availability>().ok()?,
                    p.status_message.clone(),
                ))
            });
        }
        let Some((availability, message)) = original.clone() else {
            anyhow::bail!("could not read the status to put back");
        };
        conn.send(&ClientOp::SetUserStatus(UserStatusChange {
            availability: Availability::Focusing,
            message: "reconnect test".into(),
            set_by: None,
        }))
        .await?;
        pump(&mut conn, &mut state, 3).await;
        show("  set focusing", &state);
        let entity = conn.self_entity();
        eprintln!(
            "  self entity: {} bytes",
            entity.as_ref().map_or(0, |e| e.len())
        );
        drop(conn);
        tokio::time::sleep(std::time::Duration::from_secs(8)).await;
        let mut state = SpaceState {
            connected: true,
            ..SpaceState::default()
        };
        let mut conn = SpaceConnection::connect(&params(entity.filter(|_| with)).await?).await?;
        pump(&mut conn, &mut state, 4).await;
        show("  back, before join", &state);
        conn.send(&join(&state)?).await?;
        pump(&mut conn, &mut state, 4).await;
        show("  back, joined", &state);
        conn.send(&ClientOp::SetUserStatus(UserStatusChange {
            availability,
            message,
            set_by: None,
        }))
        .await?;
        pump(&mut conn, &mut state, 3).await;
        show("  restored", &state);
        conn.close().await;
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    }
    Ok(())
}

fn where_am_i(label: &str, state: &kumo_core::space::session::SpaceState) -> Option<(f64, f64)> {
    let floor = state.map.current_floor_id();
    let at = state.map.me().map(|me| (me.x, me.y));
    eprintln!("{label}: floor={floor:?} at={at:?}");
    at
}

async fn position_probe(
    auth: &Auth,
    config: &KumoConfig,
    space: &str,
    floor: &str,
    wait: u64,
    dx: f64,
) -> anyhow::Result<()> {
    use kumo_core::ClientOp;
    use kumo_core::space::session::SpaceState;
    use kumo_core::ws::{Command as Cmd, JoinData, Position};
    let params = |reconnect_as: Option<String>| async move {
        anyhow::Ok(ConnectParams {
            ws_base_url: config.ws_base_url.clone(),
            space_name: space.to_string(),
            id_token: auth.id_token().await?,
            time_zone: local_time_zone(),
            platform: Platform::Web,
            reconnect_as,
            invite_token: None,
            name: None,
        })
    };
    let fresh = || SpaceState {
        connected: true,
        ..SpaceState::default()
    };
    let floor_id = |state: &SpaceState| {
        state
            .map
            .floors
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case(floor))
            .map(|f| f.id.clone())
            .ok_or_else(|| anyhow::anyhow!("no Floor named {floor}"))
    };
    let pause = |secs: u64| tokio::time::sleep(std::time::Duration::from_secs(secs));

    let mut state = fresh();
    let mut conn = SpaceConnection::connect(&params(None).await?).await?;
    pump(&mut conn, &mut state, 4).await;
    let id = floor_id(&state)?;
    conn.send(&ClientOp::Join(JoinData {
        room_name: Some(id.clone()),
        ..JoinData::default()
    }))
    .await?;
    pump(&mut conn, &mut state, 4).await;
    let entry = where_am_i("entered", &state).ok_or_else(|| anyhow::anyhow!("not placed"))?;
    conn.send(&ClientOp::Command(Cmd::Destination(Position::new(
        entry.0 + dx,
        entry.1,
    )?)))
    .await?;
    pump(&mut conn, &mut state, 6).await;
    let spot = where_am_i("walked", &state).ok_or_else(|| anyhow::anyhow!("lost"))?;
    let entity = conn.self_entity();
    drop(conn);

    for (label, kept) in [
        ("reconnectAs as kept", entity.clone()),
        (
            "reconnectAs moved 100 px down",
            entity.as_deref().and_then(|e| {
                let mut v: serde_json::Value = serde_json::from_str(e).ok()?;
                v["y"] = serde_json::json!(spot.1 + 100.0);
                Some(v.to_string())
            }),
        ),
    ] {
        eprintln!("== waiting {wait} s, then {label}");
        pause(wait).await;
        let mut state = fresh();
        let mut conn = SpaceConnection::connect(&params(kept).await?).await?;
        pump(&mut conn, &mut state, 5).await;
        where_am_i("  back", &state);
        drop(conn);
    }

    eprintln!("== waiting {wait} s, then no reconnectAs, join with destination");
    pause(wait).await;
    let mut state = fresh();
    let mut conn = SpaceConnection::connect(&params(None).await?).await?;
    pump(&mut conn, &mut state, 4).await;
    where_am_i("  before join", &state);
    conn.send(&ClientOp::Join(JoinData {
        room_name: Some(id),
        destination: Some(Position::new(spot.0, spot.1)?),
        ..JoinData::default()
    }))
    .await?;
    pump(&mut conn, &mut state, 5).await;
    where_am_i("  joined", &state);
    conn.close().await;
    Ok(())
}

/// Joins `floor` at its entrance and, as soon as it is placed, walks to `to` (or `dx` right of
/// the entrance after `delay` ms), printing where it is every second. `PROBE_ZONES` also lists
/// the Floor's Rooms, `PROBE_RECONNECT` then reconnects with `reconnectAs` and prints each frame
/// until you are placed, and `PROBE_PEOPLE` only prints where your sessions are.
#[allow(clippy::too_many_arguments)]
async fn walk_probe(
    auth: &Auth,
    config: &KumoConfig,
    space: &str,
    floor: &str,
    to: Option<(f64, f64)>,
    dx: f64,
    delay: u64,
    secs: u64,
) -> anyhow::Result<()> {
    use kumo_core::ClientOp;
    use kumo_core::space::session::SpaceState;
    use kumo_core::ws::{Command as Cmd, JoinData, Position};
    let params = ConnectParams {
        ws_base_url: config.ws_base_url.clone(),
        space_name: space.to_string(),
        id_token: auth.id_token().await?,
        time_zone: local_time_zone(),
        platform: Platform::Web,
        reconnect_as: None,
        invite_token: None,
        name: None,
    };
    let mut state = SpaceState {
        connected: true,
        ..SpaceState::default()
    };
    let mut conn = SpaceConnection::connect(&params).await?;
    pump(&mut conn, &mut state, 4).await;
    if std::env::var_os("PROBE_PEOPLE").is_some() {
        let uid = auth.uid().await.unwrap_or_default();
        for p in state.people.values().filter(|p| p.uid == uid) {
            eprintln!(
                "{} floor={:?} zone={:?} away_since={:?}",
                p.key,
                p.floor_id
                    .as_ref()
                    .and_then(|f| state.map.floors.iter().find(|x| &x.id == f))
                    .map(|f| &f.name),
                p.zone_id
                    .as_ref()
                    .and_then(|z| state.zones.get(z))
                    .map(|z| &z.name),
                p.availability_since
            );
        }
        conn.close().await;
        return Ok(());
    }
    let id = state
        .map
        .floors
        .iter()
        .find(|f| f.name.eq_ignore_ascii_case(floor))
        .map(|f| f.id.clone())
        .ok_or_else(|| anyhow::anyhow!("no Floor named {floor}"))?;
    conn.send(&ClientOp::Join(JoinData {
        room_name: Some(id),
        ..JoinData::default()
    }))
    .await?;
    let started = std::time::Instant::now();
    let entry = loop {
        match tokio::time::timeout(std::time::Duration::from_secs(10), conn.next_event()).await {
            Ok(Some(SpaceEvent::Op(op))) => {
                state.apply(op);
                if state.map.current_floor_id().is_some()
                    && let Some(me) = state.map.me()
                {
                    break (me.x, me.y);
                }
            }
            _ => anyhow::bail!("not placed"),
        }
    };
    eprintln!("placed at {entry:?} after {:?}", started.elapsed());
    if std::env::var_os("PROBE_ZONES").is_some() {
        for z in state.map.zones.values() {
            eprintln!(
                "  zone {:?} kind={} open={} at ({}, {}) {}x{} door={}",
                z.name,
                z.kind,
                z.open,
                z.x,
                z.y,
                z.width,
                z.height,
                z.door().is_some()
            );
        }
    }
    pump(&mut conn, &mut state, 0).await;
    if delay > 0 {
        pump_ms(&mut conn, &mut state, delay).await;
    }
    let to = to.unwrap_or((entry.0 + dx, entry.1));
    conn.send(&ClientOp::Command(Cmd::Destination(Position::new(
        to.0, to.1,
    )?)))
    .await?;
    eprintln!("walking to {to:?}");
    for s in 1..=secs {
        pump(&mut conn, &mut state, 1).await;
        let at = state.map.me().map(|me| (me.x.round(), me.y.round()));
        eprintln!("  {s:>3}s at {at:?}");
    }
    if std::env::var_os("PROBE_RECONNECT").is_some() {
        let entity = conn.self_entity();
        drop(conn);
        let mut state = SpaceState {
            connected: true,
            ..SpaceState::default()
        };
        let mut conn = SpaceConnection::connect(&ConnectParams {
            reconnect_as: entity,
            ..params
        })
        .await?;
        let started = std::time::Instant::now();
        let until = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while let Ok(Some(SpaceEvent::Op(op))) =
            tokio::time::timeout_at(until, conn.next_event()).await
        {
            let name = format!("{op:?}");
            let name = name.split(['(', ' ', '{']).next().unwrap_or("").to_string();
            state.apply(op);
            eprintln!(
                "  {:>5}ms {name}: floors={} placed={:?} at={:?}",
                started.elapsed().as_millis(),
                state.map.floors.len(),
                state.map.current_floor_id().is_some(),
                state.map.me().map(|m| (m.x.round(), m.y.round()))
            );
        }
        conn.close().await;
        return Ok(());
    }
    conn.close().await;
    Ok(())
}

async fn pump_ms(
    conn: &mut SpaceConnection,
    state: &mut kumo_core::space::session::SpaceState,
    ms: u64,
) {
    let until = tokio::time::Instant::now() + std::time::Duration::from_millis(ms);
    while let Ok(Some(SpaceEvent::Op(op))) = tokio::time::timeout_at(until, conn.next_event()).await
    {
        state.apply(op);
    }
}
