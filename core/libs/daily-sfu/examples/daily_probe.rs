//! Joins a Daily room without media, lists the participants and their tracks, and leaves.
//! For manual testing of the signalling and SFU join.
//!
//!     DAILY_URL=https://acme.daily.co/<id> DAILY_TOKEN=<jwt> \
//!         cargo run -p daily-sfu --example daily_probe
//!
//! Without the variables it reads the URL and then the token from stdin (one per line).
//! `DAILY_PROBE_SECS` (default 5) is how long it stays.
//!
//! WARNING: this really joins the call. Everyone in the room sees you (with the name in the
//! token) for as long as the probe runs.

use std::io::BufRead;
use std::sync::Arc;
use std::time::Duration;

use daily_sfu::call::{CallEvent, DailyCall, JoinOptions};
use webrtc_engine::NoMedia;

fn input(var: &str, lines: &mut impl Iterator<Item = String>) -> String {
    std::env::var(var)
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| lines.next())
        .unwrap_or_default()
        .trim()
        .to_string()
}

#[tokio::main(flavor = "multi_thread")]
async fn main() {
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines().map_while(Result::ok);
    let url = input("DAILY_URL", &mut lines);
    let token = input("DAILY_TOKEN", &mut lines);
    let secs: u64 = std::env::var("DAILY_PROBE_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5);
    if url.is_empty() || token.is_empty() {
        eprintln!("usage: DAILY_URL=… DAILY_TOKEN=… daily_probe   (or both on stdin)");
        std::process::exit(2);
    }
    let options = JoinOptions {
        url,
        token,
        mic: false,
        camera: false,
        lookup_base: None,
        camera_encodings: None,
        stats_every: Duration::from_secs(2),
    };
    let (call, mut events) =
        match DailyCall::join(options, None::<Arc<NoMedia>>, reqwest::Client::new()).await {
            Ok(joined) => joined,
            Err(e) => {
                eprintln!("join failed: {e}");
                std::process::exit(1);
            }
        };
    println!("joined as {}", call.local_id());
    let deadline = tokio::time::sleep(Duration::from_secs(secs));
    tokio::pin!(deadline);
    let mut leaving = false;
    loop {
        tokio::select! {
            _ = &mut deadline, if !leaving => {
                leaving = true;
                call.leave();
            }
            event = events.recv() => match event {
                Some(CallEvent::Participants(ps)) => {
                    println!("{} participant(s):", ps.len());
                    for p in ps {
                        println!(
                            "  {}{} {:?} user_id={:?} mic={} cam={} screen={} tracks={:?}",
                            p.id,
                            if p.is_local { " (me)" } else { "" },
                            p.name.unwrap_or_default(),
                            p.user_id,
                            p.audio_on,
                            p.video_on,
                            p.screen_on,
                            p.tracks
                        );
                    }
                }
                Some(CallEvent::Left { reason }) => {
                    println!("left{}", reason.map(|r| format!(": {r}")).unwrap_or_default());
                    break;
                }
                Some(other) => println!("{other:?}"),
                None => break,
            },
        }
    }
}
