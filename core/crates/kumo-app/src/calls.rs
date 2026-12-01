//! Calls, as the official app has them: on a Floor you are in its Daily call, and you hear the
//! people in earshot (your room, or near you outside rooms). `kumo-core`'s call machine (the one
//! the phones use) runs it; `kumo-daily` is the media, with no browser engine.
//!
//! The office hands out the Floor's Daily credentials in its `room` frame. Being in the call is
//! visible to colleagues, so it waits for the "Join calls" setting.
//!
//! Without the `calls` feature the ports below are never built and `start` does nothing.
#![cfg_attr(not(feature = "calls"), allow(dead_code, unused_imports))]

use std::sync::{Arc, Mutex, Weak};

use kumo_core::call::{
    CallChanges, CallPorts, CallSession, CallSource, CallView, CallZone, Credentials, Grant,
    HandoffFailure, Mate, OfficeCallSource, RelayCalls, RenewOutcome,
};
use kumo_core::desktop::Presence;
use kumo_core::space::SpaceState;

use crate::backend::{Backend, Event};

/// Is Kumo built with calls (the `calls` feature)?
pub const AVAILABLE: bool = cfg!(feature = "calls");

#[derive(Default)]
pub struct Calls {
    session: Mutex<Option<CallSession>>,
    #[cfg(feature = "calls")]
    media: Mutex<Option<Arc<Media>>>,
    #[cfg(feature = "calls")]
    engine: Mutex<Option<Arc<kumo_daily::media::WebRtcEngine>>>,
    #[cfg(feature = "calls")]
    camera: Mutex<Option<crate::camera::Capture>>,
    screen: std::sync::atomic::AtomicBool,
    /// A phone took the call over (the Relay's handoff); Kumo stays out until it gives it back.
    handed_off: std::sync::atomic::AtomicBool,
}

#[cfg(feature = "calls")]
type Media = kumo_daily::port::DailyMedia<kumo_daily::media::WebRtcEngine>;

impl Calls {
    pub fn view(&self) -> CallView {
        self.session
            .lock()
            .ok()
            .and_then(|s| s.as_ref().map(CallSession::view))
            .unwrap_or_default()
    }

    pub fn active(&self) -> bool {
        self.session.lock().is_ok_and(|s| s.is_some())
    }

    pub fn handed_off(&self) -> bool {
        self.handed_off.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// A phone takes the call: Kumo leaves it and stays out until `reclaim`.
    pub fn hand_off(&self) {
        self.handed_off
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.leave();
    }

    /// The phone is done; Kumo may join again (it does on the next office update when calls are
    /// on). False when no phone had it.
    pub fn reclaim(&self) -> bool {
        self.handed_off
            .swap(false, std::sync::atomic::Ordering::SeqCst)
    }

    pub fn sharing_screen(&self) -> bool {
        self.screen.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Joins the Floor's call once the office has given its credentials.
    #[cfg(not(feature = "calls"))]
    pub fn start(&self, _: &Arc<Backend>) {}

    /// Joins the Floor's call once the office has given its credentials.
    #[cfg(feature = "calls")]
    pub fn start(&self, backend: &Arc<Backend>) {
        let Ok(mut slot) = self.session.lock() else {
            return;
        };
        if slot.is_some() {
            return;
        }
        let Ok(mut media) = self.media.lock() else {
            return;
        };
        let media = media
            .get_or_insert_with(|| {
                let handle = backend.handle();
                let engine = kumo_daily::media::WebRtcEngine::new(handle.clone());
                if let Ok(mut e) = self.engine.lock() {
                    *e = Some(engine.clone());
                }
                Arc::new(kumo_daily::port::DailyMedia::new(
                    handle,
                    backend.http.clone(),
                    Some(engine),
                ))
            })
            .clone();
        let weak = Arc::downgrade(backend);
        let ports = CallPorts {
            media,
            office: Arc::new(Office(weak.clone())),
            relay: Arc::new(NoRelay),
            changes: Arc::new(Changes(weak)),
        };
        let _rt = backend.handle().enter();
        *slot = Some(CallSession::start(
            CallSource::Office,
            ports,
            backend.handle(),
        ));
    }

    pub fn leave(&self) {
        self.screen
            .store(false, std::sync::atomic::Ordering::SeqCst);
        #[cfg(feature = "calls")]
        if let Ok(mut c) = self.camera.lock() {
            *c = None;
        }
        if let Some(session) = self.session.lock().ok().and_then(|mut s| s.take()) {
            session.leave();
        }
    }

    pub fn set_mic(&self, on: bool) {
        if let Ok(s) = self.session.lock()
            && let Some(s) = s.as_ref()
        {
            s.set_mic(on);
        }
    }

    /// The camera on or off: its track in the call, and the capture that feeds it.
    pub fn set_camera(&self, backend: &Arc<Backend>, on: bool) {
        #[cfg(not(feature = "calls"))]
        let _ = backend;
        if let Ok(s) = self.session.lock()
            && let Some(s) = s.as_ref()
        {
            s.set_camera(on);
        }
        #[cfg(feature = "calls")]
        if let Ok(mut capture) = self.camera.lock() {
            *capture = None;
            let engine = self.engine.lock().ok().and_then(|e| e.clone());
            if on && let Some(engine) = engine {
                let weak = Arc::downgrade(backend);
                *capture = Some(crate::camera::Capture::start(engine, move |problem| {
                    if let Some(b) = weak.upgrade() {
                        b.notify(Event::CallProblem(problem));
                    }
                }));
            }
        }
    }

    pub fn camera_on(&self) -> bool {
        #[cfg(feature = "calls")]
        return self.camera.lock().is_ok_and(|c| c.is_some());
        #[cfg(not(feature = "calls"))]
        false
    }

    pub fn set_screen_share(&self, on: bool) {
        self.screen.store(on, std::sync::atomic::Ordering::SeqCst);
        #[cfg(feature = "calls")]
        if let Ok(m) = self.media.lock()
            && let Some(m) = m.as_ref()
        {
            m.set_screen_share(on);
        }
    }

    /// The office moved on (people walked, credentials arrived): who to hear may have changed.
    pub fn office_changed(&self) {
        if let Ok(s) = self.session.lock()
            && let Some(s) = s.as_ref()
        {
            s.office_changed();
        }
    }
}

/// Who you hear, as the official app decides it: everyone in your room, or, outside rooms,
/// everyone within the Floor's audio range who is outside rooms too.
pub fn earshot_zone(state: &SpaceState) -> CallZone {
    let mate = |a: &kumo_core::space::Avatar| Mate {
        key: a.id.clone(),
        name: a.name.clone(),
        avatar: a.avatar_url.clone(),
        presence: Presence::of(a.availability.parse().ok(), false),
    };
    let map = &state.map;
    let me = map.me();
    let room_name = me
        .and_then(|m| m.zone_id.as_ref())
        .and_then(|z| map.zones.get(z))
        .map(|z| z.name.clone())
        .or_else(|| map.current_floor().map(|f| f.name.clone()))
        .unwrap_or_default();
    CallZone {
        room_name,
        me: me.map(mate),
        mates: map.in_earshot().into_iter().map(mate).collect(),
    }
}

struct Office(Weak<Backend>);

impl OfficeCallSource for Office {
    fn credentials(&self) -> Option<Credentials> {
        self.0.upgrade()?.space_snapshot_quiet()?.call_credentials()
    }

    fn zone(&self) -> CallZone {
        self.0
            .upgrade()
            .and_then(|b| b.space_snapshot_quiet())
            .map(|s| earshot_zone(&s))
            .unwrap_or_default()
    }

    fn refresh_token(&self) {
        if let Some(b) = self.0.upgrade() {
            b.send(kumo_core::ClientOp::RefreshDailyToken);
        }
    }

    /// Leaving the call doesn't leave the office: Kumo is the office.
    fn leave(&self) {}
}

/// Kumo is the desktop; there is no other one to take a call over from.
struct NoRelay;

impl RelayCalls for NoRelay {
    fn handoff(&self) -> futures_util::future::BoxFuture<'static, Result<Grant, HandoffFailure>> {
        Box::pin(async { Err(HandoffFailure::Unreachable) })
    }

    fn renew(&self, _: String) -> futures_util::future::BoxFuture<'static, RenewOutcome> {
        Box::pin(async { RenewOutcome::Unreachable })
    }

    fn reclaim(&self, _: String) -> futures_util::future::BoxFuture<'static, ()> {
        Box::pin(async {})
    }

    fn zone(&self) -> futures_util::future::BoxFuture<'static, Option<CallZone>> {
        Box::pin(async { None })
    }
}

struct Changes(Weak<Backend>);

impl CallChanges for Changes {
    fn call_changed(&self) {
        if let Some(b) = self.0.upgrade() {
            b.notify(Event::CallChanged);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kumo_core::space::{Avatar, FloorMap};

    fn avatar(id: &str, x: f64, zone: Option<&str>, is_self: bool) -> (String, Avatar) {
        (
            id.into(),
            Avatar {
                id: id.into(),
                uid: format!("uid-{id}"),
                name: id.to_uppercase(),
                avatar_url: String::new(),
                availability: "available".into(),
                x,
                y: 0.0,
                zone_id: zone.map(Into::into),
                floor_id: None,
                emoji: None,
                hand_raised: false,
                is_self,
                ..Avatar::default()
            },
        )
    }

    #[test]
    fn hears_the_people_near_you_outside_rooms_and_your_room_inside_one() {
        let mut map = FloorMap {
            self_id: Some("me".into()),
            ..FloorMap::default()
        };
        map.avatars = [
            avatar("me", 0.0, None, true),
            avatar("near", 50.0, None, false),
            avatar("far", 100_000.0, None, false),
            avatar("in-room", 10.0, Some("z"), false),
        ]
        .into_iter()
        .collect();
        let state = SpaceState {
            map: map.clone(),
            ..SpaceState::default()
        };
        let zone = earshot_zone(&state);
        let keys: Vec<_> = zone.mates.iter().map(|m| m.key.as_str()).collect();
        assert_eq!(keys, ["near"]);
        assert_eq!(zone.me.map(|m| m.name), Some("ME".into()));

        map.avatars.get_mut("me").unwrap().zone_id = Some("z".into());
        let state = SpaceState {
            map,
            ..SpaceState::default()
        };
        let keys: Vec<_> = earshot_zone(&state)
            .mates
            .iter()
            .map(|m| m.key.clone())
            .collect();
        assert_eq!(keys, ["in-room"]);
    }
}
