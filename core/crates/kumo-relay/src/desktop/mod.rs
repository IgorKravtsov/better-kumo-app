mod cdp;
mod dev_tools;
mod lease;
mod office_mirror;
pub mod replay;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, bail};
use kumo_core::chat::alert::{Alert, space_alert};
use kumo_core::chat::notifications::MyStatus;
use kumo_core::desktop::{
    DesktopCall, DesktopState, Handoff, MediaRequest, NearbyChat, NearbyRoom,
};
use kumo_core::space::{CallCredentials, SpaceUpdate};
use kumo_core::ws::{ClientOp, Command, JoinData, Position};
use serde::Deserialize;
use serde_json::Value;

pub use cdp::Cdp;
pub use dev_tools::{DevTools, PageEvent, PageEvents};
pub use lease::{LeaseTiming, NotInCall, StaleLease};
pub use office_mirror::{Observed, OfficeMirror, Places, Stranger};

use lease::Leases;

const PAGE_JS: &str = include_str!("page.js");
pub const BROADCAST_WATCH: Duration = Duration::from_secs(4);
const BROADCAST_POLL: Duration = Duration::from_millis(400);
const NEARBY_SEND_ATTEMPTS: usize = 3;
/// How long one event waits for the page to name a person the census lacks; deliveries are
/// serial, so a stuck page must not hold the events and alerts behind it (the frame pump never
/// waits on it).
const PAGE_PERSON_WAIT: Duration = Duration::from_millis(1500);
/// How long a page lookup's answer, a miss included, stands in for asking again: each person
/// costs the serial delivery stage at most one lookup per this long.
const PAGE_PERSON_TTL: Duration = Duration::from_secs(10 * 60);
const PAGE_PERSON_CACHE_SIZE: usize = 512;

pub trait AlertSink: Send + Sync {
    fn alert(&self, alert: Alert);

    fn event(&self, _event: kumo_core::events::OfficeEvent) {}
}

pub struct Desktop {
    dev_tools: Arc<dyn DevTools>,
    office: OfficeMirror,
    connected: AtomicBool,
    leases: Mutex<Leases>,
    lease_timing: LeaseTiming,
    broadcast_watch: Duration,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    changes: tokio::sync::watch::Sender<u64>,
    page_people: Mutex<PagePeople>,
    /// Everyone the page has shown since start, so a problem report can still remove their names
    /// from the log after they leave or Kumospace closes.
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    me: Option<String>,
    others: std::collections::BTreeSet<String>,
}

impl Desktop {
    pub fn new(cdp_url: String, space: String) -> Arc<Self> {
        Self::with_dev_tools(Arc::new(Cdp::new(cdp_url, space)))
    }

    pub fn with_dev_tools(dev_tools: Arc<dyn DevTools>) -> Arc<Self> {
        Self::with_lease_timing(dev_tools, LeaseTiming::default())
    }

    pub fn with_lease_timing(dev_tools: Arc<dyn DevTools>, lease_timing: LeaseTiming) -> Arc<Self> {
        Self::with_timing(dev_tools, lease_timing, BROADCAST_WATCH)
    }

    pub fn with_timing(
        dev_tools: Arc<dyn DevTools>,
        lease_timing: LeaseTiming,
        broadcast_watch: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            dev_tools,
            office: OfficeMirror::default(),
            connected: AtomicBool::new(false),
            leases: Mutex::new(Leases::default()),
            lease_timing,
            broadcast_watch,
            tasks: Mutex::new(Vec::new()),
            changes: tokio::sync::watch::Sender::new(0),
            page_people: Mutex::new(PagePeople::default()),
            seen: Mutex::new(Seen::default()),
        })
    }

    pub fn connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    /// Readers poll Daily state too: its changes (Earshot, the call) send no Office frame.
    pub fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn changed(&self) {
        self.changes.send_modify(|n| *n = n.wrapping_add(1));
    }

    pub fn handed_off(&self) -> bool {
        self.leases.lock().ok().is_some_and(|l| l.is_held())
    }

    pub async fn my_status(&self) -> MyStatus {
        if !self.connected() {
            return MyStatus::Unknown;
        }
        self.state()
            .await
            .map(|s| s.my_status())
            .unwrap_or(MyStatus::Unknown)
    }

    pub async fn evaluate(&self, expression: &str) -> anyhow::Result<Value> {
        self.dev_tools.evaluate(expression).await
    }

    pub async fn state(&self) -> anyhow::Result<DesktopState> {
        let state =
            DesktopState::from_page(self.dev_tools.evaluate("window.__kumo.state()").await?)?;
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        for person in &state.people {
            if person.is_self {
                seen.me = Some(person.name.clone());
            } else {
                seen.others.insert(person.name.clone());
            }
        }
        Ok(state)
    }

    /// The names [`Self::state`] has shown since start: everyone else, then this person's own.
    pub fn seen_names(&self) -> (Vec<String>, Option<String>) {
        let seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        (seen.others.iter().cloned().collect(), seen.me.clone())
    }

    pub async fn nearby_chat(&self) -> anyhow::Result<NearbyChat> {
        Ok(self.nearby_room().await?.chat())
    }

    pub async fn send_nearby(&self, text: &str) -> anyhow::Result<()> {
        for _ in 0..NEARBY_SEND_ATTEMPTS {
            let room = self.nearby_room().await?;
            let expression = format!(
                "window.__kumo.sendNearby({}, {})",
                Value::String(room.outgoing(text).to_frame()),
                Value::from(room.floor_id())
            );
            if self.deliver(&expression).await? != "moved" {
                return Ok(());
            }
        }
        bail!("the people near the desktop keep changing, try again")
    }

    async fn nearby_room(&self) -> anyhow::Result<NearbyRoom> {
        let page = self.dev_tools.evaluate("window.__kumo.nearby()").await?;
        Ok(NearbyRoom::from_page(page)?)
    }

    pub async fn call_info(&self) -> anyhow::Result<DesktopCall> {
        let page = self.dev_tools.evaluate("window.__kumo.call()").await?;
        let mut info = DesktopCall::from_page(page)?;
        if token_seconds_left(&info.token) > 60 {
            return Ok(info);
        }
        let usable = |c: &CallCredentials| {
            token_seconds_left(&c.daily_token) > 60 && c.daily_url == info.url
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        let mut asked = false;
        // Any `room` wakes the waiter, so wait on until a token for this call comes.
        let fresh = loop {
            let waiter = self.office.call_ready();
            if let Some(call) = self.office.call().filter(usable) {
                break call;
            }
            if !asked {
                self.send(&ClientOp::RefreshDailyToken).await?;
                asked = true;
            }
            tokio::time::timeout_at(deadline, waiter)
                .await
                .context("Kumospace did not send a fresh call token")?;
        };
        info.url = fresh.daily_url;
        info.token = fresh.daily_token;
        Ok(info)
    }

    pub async fn handoff(&self) -> anyhow::Result<Handoff> {
        if self.dev_tools.evaluate("window.__kumo.handoff()").await? != Value::Bool(true) {
            return Err(NotInCall.into());
        }
        let lease_id = self
            .leases
            .lock()
            .map_err(|_| anyhow::anyhow!("lease table is poisoned"))?
            .grant();
        match self.call_info().await {
            Ok(call) => Ok(Handoff { lease_id, call }),
            Err(e) => {
                self.give_back_failed_handoff(&lease_id).await;
                Err(e)
            }
        }
    }

    /// The desktop already left the call. The lease is released only once the desktop has it
    /// back, so a failed give-back is retried once when the lease lapses.
    async fn give_back_failed_handoff(&self, lease_id: &str) {
        // A newer handoff took it over: that phone has the call now.
        if !self.leases.lock().is_ok_and(|l| l.is_current(lease_id)) {
            return;
        }
        match self.give_back().await {
            Ok(()) => {
                if let Ok(mut l) = self.leases.lock() {
                    let _ = l.release(lease_id);
                }
            }
            Err(e) => eprintln!("desktop: giving the call back after a failed handoff: {e:#}"),
        }
    }

    pub fn renew(&self, lease_id: &str) -> Result<(), StaleLease> {
        self.leases.lock().map_err(|_| StaleLease)?.renew(lease_id)
    }

    pub async fn reclaim(&self, lease_id: &str) -> anyhow::Result<()> {
        self.leases
            .lock()
            .map_err(|_| StaleLease)?
            .release(lease_id)?;
        self.give_back().await
    }

    pub async fn reclaim_held(&self) -> anyhow::Result<()> {
        let held = self.leases.lock().ok().and_then(|mut l| l.take());
        if held.is_some() {
            self.give_back().await?;
        }
        Ok(())
    }

    async fn give_back(&self) -> anyhow::Result<()> {
        if self.dev_tools.evaluate("window.__kumo.reclaim()").await? == Value::Bool(true) {
            self.send(&ClientOp::RefreshDailyToken).await?;
        }
        Ok(())
    }

    pub async fn send(&self, op: &ClientOp) -> anyhow::Result<()> {
        let expression = format!("window.__kumo.send({})", Value::String(op.to_frame()));
        self.deliver(&expression).await.map(|_| ())
    }

    async fn deliver(&self, expression: &str) -> anyhow::Result<Value> {
        let reply = self.dev_tools.evaluate(expression).await?;
        if reply != Value::Bool(false) && !reply.is_null() {
            return Ok(reply);
        }
        if self.dev_tools.bind_office_socket().await? {
            let reply = self.dev_tools.evaluate(expression).await?;
            if reply != Value::Bool(false) && !reply.is_null() {
                return Ok(reply);
            }
        }
        bail!("the desktop app is not connected to the office")
    }

    pub async fn go_home(&self) -> anyhow::Result<()> {
        let home = self.dev_tools.evaluate("window.__kumo.home()").await?;
        if home.is_null() {
            bail!("no home is set for you in this space");
        }
        let position = Position::new(
            home["x"].as_f64().unwrap_or(-1.0),
            home["y"].as_f64().unwrap_or(-1.0),
        )?;
        let op = if home["roomId"] == home["currentFloor"] {
            ClientOp::Command(Command::Destination(position))
        } else {
            ClientOp::Join(JoinData {
                room_name: home["roomId"].as_str().map(String::from),
                destination: Some(position),
                ..JoinData::default()
            })
        };
        self.send(&op).await
    }

    pub async fn join_person(&self, user_id: &str) -> anyhow::Result<()> {
        let floor = self.state().await?.floor_id;
        let ops = self
            .office
            .join_person(user_id, floor.as_deref())
            .context("that person is not in the office")?;
        for op in &ops {
            self.send(op).await?;
        }
        Ok(())
    }

    pub async fn media(&self, media: MediaRequest) -> anyhow::Result<()> {
        let js = |v: Option<bool>| v.map(|b| b.to_string()).unwrap_or_else(|| "null".into());
        let ok = self
            .dev_tools
            .evaluate(&format!(
                "window.__kumo.media({}, {})",
                js(media.audio),
                js(media.video)
            ))
            .await?;
        if ok == Value::Bool(true) {
            Ok(())
        } else {
            bail!("the desktop app is not in a call")
        }
    }

    pub fn spawn(self: &Arc<Self>, alerts: Arc<dyn AlertSink>) {
        self.spawn_lease_watch();
        let me = self.clone();
        let task = tokio::spawn(async move {
            loop {
                let result = match me.dev_tools.attach().await {
                    Ok(events) => me.attached(events, alerts.as_ref()).await,
                    Err(e) => Err(e),
                };
                me.dev_tools.detach();
                if let Err(e) = result
                    && me.connected.swap(false, Ordering::SeqCst)
                {
                    eprintln!("desktop: disconnected ({e})");
                }
                me.connected.store(false, Ordering::SeqCst);
                me.changed();
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });
        self.track(task);
    }

    pub fn stop(&self) {
        if let Ok(mut tasks) = self.tasks.lock() {
            for task in tasks.drain(..) {
                task.abort();
            }
        }
        self.dev_tools.detach();
    }

    fn track(&self, task: tokio::task::JoinHandle<()>) {
        if let Ok(mut tasks) = self.tasks.lock() {
            tasks.push(task);
        }
    }

    fn spawn_lease_watch(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let timing = self.lease_timing;
        let task = tokio::spawn(async move {
            loop {
                tokio::time::sleep(timing.check_every).await;
                let Some(desktop) = weak.upgrade() else {
                    return;
                };
                let lapsed = desktop
                    .leases
                    .lock()
                    .ok()
                    .and_then(|l| l.lapsed(timing.lapse));
                if let Some(lease_id) = lapsed {
                    eprintln!(
                        "desktop: the phone's lease lapsed, giving the call back to the desktop"
                    );
                    if let Err(e) = desktop.reclaim(&lease_id).await {
                        eprintln!("desktop: reclaim failed: {e:#}");
                    }
                }
            }
        });
        self.track(task);
    }

    async fn inject(&self) -> anyhow::Result<()> {
        self.office.reset();
        self.dev_tools.evaluate(PAGE_JS).await?;
        match self.dev_tools.evaluate("window.__kumo.census()").await {
            Ok(page) => self.office.seed(&page),
            Err(e) => eprintln!("desktop: could not read who is in the office: {e:#}"),
        }
        Ok(())
    }

    pub fn places(&self) -> Places {
        self.office.places()
    }

    /// The frame pump only updates the mirror and wakes waiters (call tokens, watchers); anything
    /// that may wait on the page (naming strangers, the on-screen broadcast check) runs in one
    /// delivery stage that takes each frame's events and alerts strictly in frame order.
    async fn attached(&self, mut events: PageEvents, alerts: &dyn AlertSink) -> anyhow::Result<()> {
        self.inject().await?;
        if !self.connected.swap(true, Ordering::SeqCst) {
            eprintln!("desktop: connected");
        }
        self.changed();
        let (observed, deliveries) = tokio::sync::mpsc::unbounded_channel();
        let pump = async move {
            while let Some(event) = events.recv().await {
                match event {
                    PageEvent::OfficeFrame(frame) => {
                        let seen = self.office.observe(&frame);
                        self.changed();
                        if !seen.updates.is_empty() || !seen.events.is_empty() {
                            let _ = observed.send(seen);
                        }
                    }
                    PageEvent::Reloaded => {
                        if let Err(e) = self.inject().await {
                            eprintln!("desktop: page reloaded, injecting failed: {e:#}");
                        }
                    }
                }
            }
            // Dropping the sender lets the delivery stage finish what was already observed.
            drop(observed);
            bail!("desktop page closed")
        };
        let (result, ()) = tokio::join!(pump, self.deliver_all(deliveries, alerts));
        result
    }

    async fn deliver_all(
        &self,
        mut deliveries: tokio::sync::mpsc::UnboundedReceiver<Observed>,
        alerts: &dyn AlertSink,
    ) {
        while let Some(observed) = deliveries.recv().await {
            self.deliver_observed(observed, alerts).await;
        }
    }

    async fn deliver_observed(&self, observed: Observed, alerts: &dyn AlertSink) {
        let Observed {
            updates,
            mut events,
            strangers,
        } = observed;
        // One cached page lookup per stranger serves both the event (UID and name) and the alert.
        for Stranger { event, ids } in strangers {
            let person = self.page_person(&ids).await;
            if let (Some(person), Some(event)) = (person, events.get_mut(event)) {
                if !person.uid.is_empty() {
                    event.person.user_id = person.uid;
                }
                if event.person.name.is_empty() {
                    event.person.name = person.name;
                }
            }
        }
        for event in events {
            alerts.event(event);
        }
        for update in updates {
            if space_alert(&update).is_none() {
                continue;
            }
            if matches!(update, SpaceUpdate::Broadcast { .. }) && self.watching_broadcast().await {
                eprintln!("desktop: the broadcast is already on screen, no alert");
                continue;
            }
            let update = self.named(update).await;
            if let Some(alert) = space_alert(&update) {
                // The kind only: a title names people and quotes chat, and the log can be reported.
                eprintln!("desktop: {:?} alert", alert.kind);
                alerts.alert(alert);
            }
        }
    }

    async fn watching_broadcast(&self) -> bool {
        if !matches!(
            self.my_status().await,
            MyStatus::Available | MyStatus::Focusing
        ) {
            return false;
        }
        let deadline = tokio::time::Instant::now() + self.broadcast_watch;
        loop {
            let shown = self
                .dev_tools
                .evaluate("window.__kumo.broadcastShown()")
                .await;
            if matches!(shown, Ok(Value::Bool(true))) {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(BROADCAST_POLL).await;
        }
    }

    async fn named(&self, update: SpaceUpdate) -> SpaceUpdate {
        let ids = update.unnamed_sender();
        if ids.is_empty() {
            return update;
        }
        let name = self.page_name(&ids).await;
        update.named(name)
    }

    async fn page_name(&self, ids: &[String]) -> Option<String> {
        self.page_person(ids)
            .await
            .map(|p| p.name)
            .filter(|n| !n.is_empty())
    }

    /// The page's answer for these ids, from the cache when one of them was asked about lately.
    async fn page_person(&self, ids: &[String]) -> Option<PagePerson> {
        let now = std::time::Instant::now();
        if let Some(cached) = self
            .page_people
            .lock()
            .ok()
            .and_then(|people| people.get(ids, now))
        {
            return cached;
        }
        // Fields still cached under some alias survive a lookup that misses or times out.
        let mut known = self
            .page_people
            .lock()
            .map(|people| people.merged(ids, now))
            .unwrap_or_default();
        let found = tokio::time::timeout(PAGE_PERSON_WAIT, self.ask_page(ids))
            .await
            .ok()
            .flatten();
        if let Some(found) = found {
            if known.uid.is_empty() {
                known.uid = found.uid;
            }
            if known.name.is_empty() {
                known.name = found.name;
            }
        }
        let person = (!(known.uid.is_empty() && known.name.is_empty())).then_some(known);
        if let Ok(mut people) = self.page_people.lock() {
            people.put(ids, person.clone(), std::time::Instant::now());
        }
        person
    }

    /// Asks under every alias until both the UID and the name are known: one alias's record can
    /// lack a field another's has.
    async fn ask_page(&self, ids: &[String]) -> Option<PagePerson> {
        let mut person = PagePerson::default();
        for id in ids {
            let expression = format!("window.__kumo.personOf({})", Value::String(id.clone()));
            let Ok(found) = self.dev_tools.evaluate(&expression).await else {
                continue;
            };
            let Ok(found) = serde_json::from_value::<PagePerson>(found) else {
                continue;
            };
            if person.uid.is_empty() {
                person.uid = found.uid;
            }
            if person.name.is_empty() {
                person.name = found.name;
            }
            if !person.uid.is_empty() && !person.name.is_empty() {
                break;
            }
        }
        (!(person.uid.is_empty() && person.name.is_empty())).then_some(person)
    }
}

/// Page lookups by id, misses and timeouts included, each good for `PAGE_PERSON_TTL`.
#[derive(Default)]
struct PagePeople {
    by_id: HashMap<String, (std::time::Instant, Option<PagePerson>)>,
}

impl PagePeople {
    /// The unexpired cached fields for these aliases, merged.
    fn merged(&self, ids: &[String], now: std::time::Instant) -> PagePerson {
        self.fresh(ids, now).0
    }

    fn fresh(&self, ids: &[String], now: std::time::Instant) -> (PagePerson, bool) {
        let mut merged = PagePerson::default();
        let mut all_asked = !ids.is_empty();
        for id in ids {
            match self
                .by_id
                .get(id)
                .filter(|(at, _)| now.duration_since(*at) < PAGE_PERSON_TTL)
            {
                Some((_, Some(found))) => {
                    if merged.uid.is_empty() {
                        merged.uid = found.uid.clone();
                    }
                    if merged.name.is_empty() {
                        merged.name = found.name.clone();
                    }
                }
                Some((_, None)) => {}
                None => all_asked = false,
            }
        }
        (merged, all_asked)
    }

    /// The cached answers for these aliases merged, or `None` when a field is still missing and
    /// some alias has not been asked yet: a partial hit must not hide another alias's UID.
    fn get(&self, ids: &[String], now: std::time::Instant) -> Option<Option<PagePerson>> {
        let (merged, all_asked) = self.fresh(ids, now);
        let complete = !merged.uid.is_empty() && !merged.name.is_empty();
        (complete || all_asked)
            .then(|| (!(merged.uid.is_empty() && merged.name.is_empty())).then_some(merged))
    }

    fn put(&mut self, ids: &[String], person: Option<PagePerson>, now: std::time::Instant) {
        if self.by_id.len() + ids.len() > PAGE_PERSON_CACHE_SIZE {
            self.by_id
                .retain(|_, (at, _)| now.duration_since(*at) < PAGE_PERSON_TTL);
        }
        if self.by_id.len() + ids.len() > PAGE_PERSON_CACHE_SIZE {
            self.by_id.clear();
        }
        for id in ids {
            self.by_id.insert(id.clone(), (now, person.clone()));
        }
    }
}

/// A person as the Kumospace page knows them: `uid` is their Firebase UID when it has one.
#[derive(Debug, Clone, Default, Deserialize)]
struct PagePerson {
    #[serde(default)]
    uid: String,
    #[serde(default)]
    name: String,
}

fn token_seconds_left(token: &str) -> i64 {
    let Some(payload) = token.split('.').nth(1) else {
        return 0;
    };
    let Some(bytes) = base64_url_decode(payload) else {
        return 0;
    };
    let exp = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|v| v["exp"].as_i64())
        .unwrap_or_default();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    exp - now
}

fn base64_url_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut buf, mut bits) = (0u32, 0u32);
    for c in input.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' => continue,
            _ => return None,
        } as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_jwt_expiry() {
        let payload = base64_url_encode(br#"{"exp":4102444800}"#);
        assert!(token_seconds_left(&format!("h.{payload}.s")) > 1_000_000);
        assert!(token_seconds_left("garbage") <= 0);
    }

    fn base64_url_encode(data: &[u8]) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let b = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
            for i in 0..=chunk.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            }
        }
        out
    }
}
