//! With `DAILY_SFU_TRACE` set, libwebrtc's warnings and errors, and its notes about audio
//! devices, go to stderr: the call's media problems (a microphone that records nothing) show
//! only there.

struct Stderr;

impl log::Log for Stderr {
    fn enabled(&self, meta: &log::Metadata) -> bool {
        meta.target() == "libwebrtc" && meta.level() <= log::Level::Debug
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let text = record.args().to_string();
        if record.level() <= log::Level::Warn || about_audio(&text) {
            eprintln!("libwebrtc {}: {}", record.level(), text.trim_end());
        }
    }

    fn flush(&self) {}
}

fn about_audio(text: &str) -> bool {
    ["udio", "ecord", "icrophone", "AUHAL", "ADM", "Adm"]
        .iter()
        .any(|w| text.contains(w))
}

static LOGGER: Stderr = Stderr;

pub fn install() {
    if std::env::var_os("DAILY_SFU_TRACE").is_some() && log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(log::LevelFilter::Debug);
    }
}
