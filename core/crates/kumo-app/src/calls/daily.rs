//! [`kumo_core::call::MediaPort`] over the Daily client ([`DailyCall`]): what the call state
//! machine drives. Kumospace's settings go in here (simulcast layers, the recording layout) and
//! the call's raw stats come out as the official client's network quality.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use kumo_core::call::{
    AudioLevel, MediaJoin, MediaParticipant, MediaPort, MediaSink, NETWORK_SAMPLE_EVERY,
    NetworkMeter, NetworkQuality, PacketCounts,
};
use kumo_daily::call::{CallEvent, DailyCall, JoinOptions, MediaEngine};
use kumo_daily::recording::RecordingEvent;
use kumo_daily::roster::Participant;
use kumo_daily::rtp::RtpEncodingParameters;
use kumo_daily::signal::proto::tags;
use tokio::runtime::Handle;

#[derive(Default)]
struct Slot {
    call: Option<DailyCall>,
    inputs: Option<(bool, bool)>,
    subscribed: Option<Vec<String>>,
}

/// Hears about cloud recordings in the call (the state machine knows nothing of them).
pub type RecordingListener = Arc<dyn Fn(RecordingEvent) + Send + Sync>;

/// Joins Daily calls natively for the call state machine.
pub struct DailyMedia<E: MediaEngine> {
    runtime: Handle,
    http: reqwest::Client,
    engine: Option<Arc<E>>,
    slots: Arc<Mutex<HashMap<u64, Slot>>>,
    recordings: Arc<Mutex<Option<RecordingListener>>>,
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
        counts: kumo_daily::transport::PacketCounts,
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

impl<E: MediaEngine> DailyMedia<E> {
    /// `engine: None` joins signalling and the SFU without media (participants only).
    pub fn new(runtime: Handle, http: reqwest::Client, engine: Option<Arc<E>>) -> Self {
        Self {
            runtime,
            http,
            engine,
            slots: Arc::default(),
            recordings: Arc::default(),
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
        self.runtime.spawn(async move {
            let (call, mut events) = match DailyCall::join(options, engine, http).await {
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
                if let Some(ids) = slot.subscribed.clone() {
                    call.subscribe(ids);
                }
                slot.call = Some(call);
            }
            let mut ids: Vec<String> = Vec::new();
            let mut network = Network::default();
            while let Some(event) = events.recv().await {
                match event {
                    CallEvent::Joined { .. } => sink.joined(),
                    CallEvent::Participants(ps) => {
                        ids = ps.iter().map(|p| p.id.clone()).collect();
                        sink.participants(ps.iter().map(media_participant).collect());
                    }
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
                    CallEvent::Error(message) => sink.error(message),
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
        let counts = |received, lost| kumo_daily::transport::PacketCounts {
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
