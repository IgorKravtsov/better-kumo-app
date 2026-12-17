mod whisper;

use std::path::PathBuf;

use anyhow::{Context, bail};
use jiff::tz::TimeZone;
use kumo_meetings::module::PROTOCOL;
use kumo_meetings::transcript::{setup, transcribe_dir};

struct Args {
    model: PathBuf,
    language: String,
    threads: Option<usize>,
    meeting: PathBuf,
}

fn parse(mut args: impl Iterator<Item = String>) -> anyhow::Result<Option<Args>> {
    let usage = "usage: better-kumo-transcriber --model <ggml model> [--language auto] [--threads N] <meeting folder>";
    let mut model = None;
    let mut language = "auto".to_string();
    let mut threads = None;
    let mut meeting = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" => {
                println!("{} {PROTOCOL}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--model" => model = Some(PathBuf::from(args.next().context(usage)?)),
            "--language" => language = args.next().context(usage)?,
            "--threads" => {
                let n: usize = args.next().context(usage)?.parse().context(usage)?;
                threads = Some(n.max(1));
            }
            _ if arg.starts_with("--") => bail!("unknown option {arg}\n{usage}"),
            _ => meeting = Some(PathBuf::from(arg)),
        }
    }
    Ok(Some(Args {
        model: model.context(usage)?,
        language,
        threads,
        meeting: meeting.context(usage)?,
    }))
}

/// On macOS and Linux, ends this process once the app that started it is gone (killed, say),
/// instead of transcribing on unseen; the journal keeps what is done.
fn exit_with_parent() {
    #[cfg(unix)]
    {
        let parent = std::os::unix::process::parent_id();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(2));
                if std::os::unix::process::parent_id() != parent {
                    // Not `exit`: its destructors would run under whisper's threads.
                    unsafe { libc::_exit(3) };
                }
            }
        });
    }
}

fn main() -> anyhow::Result<()> {
    let Some(args) = parse(std::env::args().skip(1))? else {
        return Ok(());
    };
    exit_with_parent();
    let started = std::time::Instant::now();
    let mut engine = whisper::Whisper::load(&args.model, &args.language, args.threads)?;
    let setup = setup(&args.model, &args.language);
    let (_, lines) = transcribe_dir(
        &args.meeting,
        &mut engine,
        &setup,
        &TimeZone::system(),
        &mut |at| {
            use std::io::Write;
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{}", at.line());
            let _ = out.flush();
        },
    )?;
    eprintln!("{lines} lines in {:.1} s", started.elapsed().as_secs_f64());
    Ok(())
}
