//! [`kumo_core::call::MediaPort`] over the Daily client ([`DailyCall`]): what the call state
//! machine drives. Kumospace's settings go in here (simulcast layers, the recording layout) and
//! the call's raw stats come out as the official client's network quality and as who speaks.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use daily_sfu::call::{CallEvent, CameraVideo, DailyCall, JoinOptions};
use daily_sfu::recording::RecordingEvent;
use daily_sfu::roster::Participant;
use daily_sfu::signal::proto::tags;
use kumo_core::call::{
    AudioLevel, MediaJoin, MediaParticipant, MediaPort, MediaSink, NETWORK_SAMPLE_EVERY,
    NetworkMeter, NetworkQuality, PacketCounts, SPEECH_SAMPLE_EVERY, Speech,
};
use kumo_core::platform::{self, Runtime};
use web_time::Instant;
use webrtc_engine::{AudioLevels, MediaEngine, RtpEncodingParameters};

#[derive(Default)]
struct Slot {
    call: Option<DailyCall>,
    inputs: Option<(bool, bool)>,
    subscribed: Option<Vec<String>>,
}

/// Hears about cloud recordings in the call (the state machine knows nothing of them).
#[cfg(not(target_arch = "wasm32"))]
pub type RecordingListener = Arc<dyn Fn(RecordingEvent) + Send + Sync>;
/// Hears about cloud recordings in the call (the browser's one thread: no `Send`).
#[cfg(target_arch = "wasm32")]
pub type RecordingListener = Arc<dyn Fn(RecordingEvent)>;

/// Joins Daily calls natively for the call state machine.
pub struct DailyMedia<E: MediaEngine> {
    runtime: Runtime,
    http: reqwest::Client,
    engine: Option<Arc<E>>,
    slots: Arc<Mutex<HashMap<u64, Slot>>>,
    recordings: Arc<Mutex<Option<RecordingListener>>>,
    video: Arc<Mutex<CameraVideo>>,
}

/// Kumospace's `daily_simulcast` send settings (low→high), all three sent as the web client
/// does at `maxQuality: high`.
pub fn camera_encodings() -> Vec<RtpEncodingParameters> {
    [
        (90_000, 3.0, 15.0),
        (340_000, 2.0, 24.0),
        (680_000, 1.0, 30.0),
    ]
    .into_iter()
    .map(|(bitrate, down, fps)| RtpEncodingParameters {
        max_bitrate: Some(bitrate),
        scale_resolution_down_by: Some(down),
        max_framerate: Some(fps),
        ..Default::default()
    })
    .collect()
}

/// What the call state machine knows of a participant.
fn media_participant(p: &Participant) -> MediaParticipant {
    MediaParticipant {
        id: p.id.clone(),
        user_id: p.user_id.clone(),
        user_name: p.name.clone(),
        is_local: p.is_local,
        mic_on: p.audio_on,
        has_camera: p.video_on,
        has_screen: p.screen_on || p.has_track(tags::SCREEN_VIDEO),
    }
}

/// The official client's network quality from the call's counter samples: a new set of
/// transports counts from zero, and only changes are reported.
#[derive(Default)]
struct Network {
    meter: NetworkMeter,
    transports: u64,
    quality: Option<NetworkQuality>,
}

impl Network {
    fn sample(
        &mut self,
        counts: webrtc_engine::PacketCounts,
        transports: u64,
    ) -> Option<NetworkQuality> {
        if transports != self.transports {
            self.transports = transports;
            self.meter = NetworkMeter::new();
        }
        let quality = self.meter.sample(PacketCounts {
            received: counts.received,
            lost: counts.lost,
            sent: counts.sent,
            remote_lost: counts.remote_lost,
        });
        (self.quality != Some(quality)).then(|| {
            self.quality = Some(quality);
            quality
        })
    }
}

/// Each participant's level as we hear them: the microphone for us, the camera's audio for
/// the others (only those we are subscribed to have a track, i.e. the people in earshot).
fn heard_levels(levels: &AudioLevels, local: Option<&str>, ids: &[String]) -> Vec<(String, f32)> {
    let mut heard: HashMap<&str, f32> = HashMap::new();
    for l in levels
        .remote
        .iter()
        .filter(|l| l.media_tag == tags::CAM_AUDIO)
    {
        let level = heard.entry(l.peer_id.as_str()).or_default();
        *level = level.max(l.level);
    }
    if let Some(local) = local {
        heard.insert(local, levels.microphone);
    }
    ids.iter()
        .filter_map(|id| heard.get(id.as_str()).map(|l| (id.clone(), *l)))
        .collect()
}

impl<E: MediaEngine> DailyMedia<E> {
    /// `engine: None` joins signalling and the SFU without media (participants only).
    pub fn new(runtime: Runtime, http: reqwest::Client, engine: Option<Arc<E>>) -> Self {
        Self {
            runtime,
            http,
            engine,
            slots: Arc::default(),
            recordings: Arc::default(),
            video: Arc::default(),
        }
    }

    /// Kept for the next call too.
    pub fn camera_video(&self, video: CameraVideo) {
        *self.video.lock().expect("video") = video.clone();
        for call in self
            .slots
            .lock()
            .expect("slots")
            .values()
            .filter_map(|s| s.call.as_ref())
        {
            call.camera_video(video.clone());
        }
    }

    pub fn set_recording_listener(&self, listener: Option<RecordingListener>) {
        *self.recordings.lock().expect("recordings") = listener;
    }

    /// Starts a cloud recording in the joined call; false when there is none.
    /// Kumospace's recording settings (`kumo_core::recording`).
    pub fn start_recording(&self, instance_id: &str) -> bool {
        self.with_call(|c| {
            let instance = instance_id.to_string();
            c.start_recording(
                instance_id.to_string(),
                Box::new(move |ids: &[String]| {
                    kumo_core::recording::start_settings(&instance, ids, false)
                }),
            )
        })
    }

    pub fn stop_recording(&self, instance_id: &str) -> bool {
        self.with_call(|c| c.stop_recording(instance_id.to_string()))
    }

    fn with_call(&self, f: impl Fn(&DailyCall)) -> bool {
        let slots = self.slots.lock().expect("slots");
        let calls: Vec<&DailyCall> = slots.values().filter_map(|s| s.call.as_ref()).collect();
        calls.iter().for_each(|c| f(c));
        !calls.is_empty()
    }

    /// Shares the screen in every call this port has joined (the state machine knows only mic
    /// and camera). A call joined later starts without sharing.
    pub fn set_screen_share(&self, on: bool) {
        for slot in self.slots.lock().expect("slots").values() {
            if let Some(call) = &slot.call {
                call.set_screen_share(on);
            }
        }
    }

    fn with_slot(&self, attempt: u64, f: impl FnOnce(&mut Slot)) {
        if let Some(slot) = self.slots.lock().expect("slots").get_mut(&attempt) {
            f(slot);
        }
    }
}

impl<E: MediaEngine> MediaPort for DailyMedia<E> {
    fn join(&self, request: MediaJoin, sink: MediaSink) {
        let attempt = request.attempt;
        self.slots
            .lock()
            .expect("slots")
            .insert(attempt, Slot::default());
        let options = JoinOptions {
            url: request.url,
            token: request.token,
            mic: request.mic,
            camera: request.camera,
            lookup_base: None,
            camera_encodings: Some(camera_encodings()),
            stats_every: NETWORK_SAMPLE_EVERY,
        };
        let (engine, http, slots) = (self.engine.clone(), self.http.clone(), self.slots.clone());
        let recordings = self.recordings.clone();
        let video = self.video.clone();
        platform::spawn_on(&self.runtime, async move {
            let (call, mut events) = match DailyCall::join(options, engine.clone(), http).await {
                Ok(joined) => joined,
                Err(e) => {
                    slots.lock().expect("slots").remove(&attempt);
                    sink.join_failed(e.code, e.message);
                    return;
                }
            };
            {
                let mut slots = slots.lock().expect("slots");
                let Some(slot) = slots.get_mut(&attempt) else {
                    // Left while joining.
                    call.leave();
                    return;
                };
                if let Some((mic, camera)) = slot.inputs {
                    call.set_inputs(mic, camera);
                }
                call.camera_video(video.lock().expect("video").clone());
                if let Some(ids) = slot.subscribed.clone() {
                    call.subscribe(ids);
                }
                slot.call = Some(call);
            }
            let mut ids: Vec<String> = Vec::new();
            let mut local: Option<String> = None;
            let mut network = Network::default();
            let mut speech = Speech::default();
            // Daily's active speaker (one person, late) stands in until levels are measured here.
            let mut measured = false;
            let trace = std::env::var_os("DAILY_SFU_TRACE").is_some();
            let mut traced = 0u32;
            // Levels are sampled this often (as an interval that delays missed ticks).
            let mut next_sample = platform::time::Instant::now() + SPEECH_SAMPLE_EVERY;
            loop {
                let event = tokio::select! {
                    event = events.recv() => match event {
                        Some(event) => event,
                        None => break,
                    },
                    _ = platform::time::sleep_until(next_sample), if engine.is_some() => {
                        next_sample = platform::time::Instant::now() + SPEECH_SAMPLE_EVERY;
                        let Some(engine) = &engine else { continue };
                        let Some(levels) = engine.audio_levels().await else {
                            continue;
                        };
                        measured = true;
                        if trace && levels.microphone >= 0.0 {
                            traced += 1;
                            if traced % 20 == 1 {
                                eprintln!("kumo: call: microphone level {:.3}", levels.microphone);
                            }
                        }
                        let heard = heard_levels(&levels, local.as_deref(), &ids);
                        if let Some(changed) = speech.sample(heard, Instant::now()) {
                            sink.audio_levels(changed);
                        }
                        continue;
                    }
                };
                match event {
                    CallEvent::Joined { .. } => sink.joined(),
                    CallEvent::Participants(ps) => {
                        ids = ps.iter().map(|p| p.id.clone()).collect();
                        local = ps.iter().find(|p| p.is_local).map(|p| p.id.clone());
                        sink.participants(ps.iter().map(media_participant).collect());
                    }
                    CallEvent::ActiveSpeaker { .. } if measured => {}
                    CallEvent::ActiveSpeaker { peer_id, volume } => sink.audio_levels(
                        ids.iter()
                            .map(|id| AudioLevel {
                                participant_id: id.clone(),
                                level: if *id == peer_id { volume as f32 } else { 0.0 },
                            })
                            .collect(),
                    ),
                    CallEvent::Stats { counts, transports } => {
                        if let Some(quality) = network.sample(counts, transports) {
                            sink.network(quality);
                        }
                    }
                    CallEvent::Error(message) => {
                        // The call machine acts only on token problems; a track that cannot be
                        // sent or received would otherwise leave no trace at all.
                        eprintln!("kumo: call: {message}");
                        sink.error(message);
                    }
                    CallEvent::Recording(news) => {
                        let listener = recordings.lock().expect("recordings").clone();
                        if let Some(listener) = listener {
                            listener(news);
                        }
                    }
                    CallEvent::Reconnecting | CallEvent::Reconnected => {}
                    CallEvent::Left { .. } => {
                        slots.lock().expect("slots").remove(&attempt);
                        sink.left();
                        break;
                    }
                }
            }
        });
    }

    fn leave(&self, attempt: u64) {
        if let Some(slot) = self.slots.lock().expect("slots").remove(&attempt)
            && let Some(call) = slot.call
        {
            call.leave();
        }
    }

    fn set_inputs(&self, attempt: u64, mic: bool, camera: bool) {
        if std::env::var_os("DAILY_SFU_TRACE").is_some() {
            let slots = self.slots.lock().expect("slots");
            eprintln!(
                "kumo: call: inputs mic={mic} camera={camera} attempt={attempt}, slots {:?}, has call {}",
                slots.keys().collect::<Vec<_>>(),
                slots.get(&attempt).is_some_and(|s| s.call.is_some())
            );
        }
        self.with_slot(attempt, |slot| match &slot.call {
            Some(call) => call.set_inputs(mic, camera),
            None => slot.inputs = Some((mic, camera)),
        });
    }

    fn subscribe(&self, attempt: u64, participant_ids: Vec<String>) {
        self.with_slot(attempt, |slot| match &slot.call {
            Some(call) => call.subscribe(participant_ids),
            None => slot.subscribed = Some(participant_ids),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_is_sent_in_kumospaces_three_layers() {
        let layers: Vec<_> = camera_encodings()
            .into_iter()
            .map(|e| (e.max_bitrate, e.scale_resolution_down_by, e.max_framerate))
            .collect();
        assert_eq!(
            layers,
            [
                (Some(90_000), Some(3.0), Some(15.0)),
                (Some(340_000), Some(2.0), Some(24.0)),
                (Some(680_000), Some(1.0), Some(30.0)),
            ]
        );
    }

    #[test]
    fn network_quality_restarts_with_new_transports_and_reports_changes() {
        let counts = |received, lost| webrtc_engine::PacketCounts {
            received,
            lost,
            ..Default::default()
        };
        let mut n = Network::default();
        // A clean line is good, and said once.
        assert_eq!(n.sample(counts(0, 0), 0), Some(NetworkQuality::Good));
        assert_eq!(n.sample(counts(100, 0), 0), None);
        // 3 % lost twice (said once), then 10 %.
        assert_eq!(n.sample(counts(197, 3), 0), Some(NetworkQuality::Low));
        assert_eq!(n.sample(counts(294, 6), 0), None);
        assert_eq!(n.sample(counts(384, 16), 0), Some(NetworkQuality::VeryLow));
        // New transports count from zero: a baseline, not a drop of every packet.
        assert_eq!(n.sample(counts(0, 0), 1), Some(NetworkQuality::Good));
    }

    #[test]
    fn levels_are_the_microphone_for_us_and_the_camera_audio_for_others_in_the_call() {
        let remote = |peer: &str, tag: &str, level| webrtc_engine::RemoteAudioLevel {
            peer_id: peer.into(),
            media_tag: tag.into(),
            level,
        };
        let levels = AudioLevels {
            microphone: 0.4,
            remote: vec![
                remote("amy", tags::CAM_AUDIO, 0.3),
                remote("amy", tags::SCREEN_AUDIO, 0.9),
                remote("bo", tags::SCREEN_AUDIO, 0.9),
                remote("agora:camera:7", tags::CAM_AUDIO, 0.9),
            ],
        };
        let ids: Vec<String> = ["me", "amy", "bo", "cy"].map(String::from).to_vec();
        assert_eq!(
            heard_levels(&levels, Some("me"), &ids),
            [("me".to_string(), 0.4), ("amy".to_string(), 0.3)]
        );
        assert_eq!(
            heard_levels(&levels, None, &ids),
            [("amy".to_string(), 0.3)]
        );
    }

    #[test]
    fn participants_map_to_the_call_machines() {
        let p = Participant {
            id: "s1".into(),
            user_id: Some("e2".into()),
            name: Some("Bo".into()),
            audio_on: true,
            tracks: vec!["cam-audio".into(), "screen-video".into()],
            ..Default::default()
        };
        let m = media_participant(&p);
        assert_eq!(m.user_id.as_deref(), Some("e2"));
        assert_eq!(m.user_name.as_deref(), Some("Bo"));
        assert!(m.mic_on && !m.has_camera && m.has_screen && !m.is_local);
    }
}
