//! [`kumo_core::call::MediaPort`] over [`DailyCall`]: what the call state machine drives.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use kumo_core::call::{AudioLevel, MediaJoin, MediaPort, MediaSink};
use tokio::runtime::Handle;

use crate::call::{CallEvent, DailyCall, JoinOptions, MediaEngine};

#[derive(Default)]
struct Slot {
    call: Option<DailyCall>,
    inputs: Option<(bool, bool)>,
    subscribed: Option<Vec<String>>,
}

/// Hears about cloud recordings in the call (the state machine knows nothing of them).
pub type RecordingListener = Arc<dyn Fn(crate::recording::RecordingEvent) + Send + Sync>;

/// Joins Daily calls natively for the call state machine.
pub struct DailyMedia<E: MediaEngine> {
    runtime: Handle,
    http: reqwest::Client,
    engine: Option<Arc<E>>,
    lookup_base: Option<String>,
    slots: Arc<Mutex<HashMap<u64, Slot>>>,
    recordings: Arc<Mutex<Option<RecordingListener>>>,
}

impl<E: MediaEngine> DailyMedia<E> {
    /// `engine: None` joins signalling and the SFU without media (participants only).
    pub fn new(runtime: Handle, http: reqwest::Client, engine: Option<Arc<E>>) -> Self {
        Self {
            runtime,
            http,
            engine,
            lookup_base: None,
            slots: Arc::default(),
            recordings: Arc::default(),
        }
    }

    pub fn set_recording_listener(&self, listener: Option<RecordingListener>) {
        *self.recordings.lock().expect("recordings") = listener;
    }

    /// Starts a cloud recording in the joined call; false when there is none.
    pub fn start_recording(&self, instance_id: &str) -> bool {
        self.with_call(|c| c.start_recording(instance_id.to_string()))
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

    /// For tests: a room-lookup server other than `https://gs.daily.co`.
    pub fn with_lookup_base(mut self, base: impl Into<String>) -> Self {
        self.lookup_base = Some(base.into());
        self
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
            lookup_base: self.lookup_base.clone(),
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
            while let Some(event) = events.recv().await {
                match event {
                    CallEvent::Joined { .. } => sink.joined(),
                    CallEvent::Participants(ps) => {
                        ids = ps.iter().map(|p| p.id.clone()).collect();
                        sink.participants(ps.iter().map(|p| p.to_media()).collect());
                    }
                    CallEvent::ActiveSpeaker { peer_id, volume } => sink.audio_levels(
                        ids.iter()
                            .map(|id| AudioLevel {
                                participant_id: id.clone(),
                                level: if *id == peer_id { volume as f32 } else { 0.0 },
                            })
                            .collect(),
                    ),
                    CallEvent::Network(quality) => sink.network(quality),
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
