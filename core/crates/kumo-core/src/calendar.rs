//! The calendar as the official web client uses it (`SharedSettingsModal`/`SpacePage` bundles,
//! read 2026-12-01; see `docs/kumospace-api.md` §3 "Calendar"):
//!
//! - `GET /v1/calendar/events` lists today's events of the calendar the user connected on
//!   kumospace.com (Google or Microsoft; connecting needs OAuth there, not in Kumo).
//! - The client sends them to the Office as `uploadSelfCalendar {events}` whenever they change;
//!   the server shares everyone's lists back as `sharedCalendar` (`{firebaseUid: [event]}`),
//!   which profile cards show as "Today".
//! - Every minute it works out the meeting going on now and sends `setCensusCalendarEvent
//!   {calendarEvent}`; others see it as the census entry's `calendarEvent` (a 🗓 by the name).
//! - Five minutes before a meeting it offers "Go to Room" (the event's `kumoRoom`), "Go to"
//!   (another space) or "Join Meeting" (a Zoom/Meet/Teams/Skype link in `location`).

use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan, Zoned};
use serde::{Deserialize, Serialize};

/// How often the web client fetches the events (`refetchInterval`, 5 minutes).
pub const REFRESH_SECS: u64 = 300;
/// How often it recomputes the meeting going on now.
pub const CURRENT_EVENT_SECS: u64 = 60;
/// A meeting is announced this long before it starts.
pub const ANNOUNCE_BEFORE_MINUTES: i64 = 5;

const VIDEO_HOSTS: &[&str] = &[
    "zoom.us",
    "meet.google.com",
    "teams.live.com",
    "teams.microsoft.com",
    "join.skype.com",
];

/// An attendee: an object from the calendar API, or just an email (census events).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Attendee {
    Email(String),
    Full {
        #[serde(default)]
        email: Option<String>,
        #[serde(default, rename = "firebaseUid")]
        firebase_uid: Option<String>,
        #[serde(default, rename = "replyStatus")]
        reply_status: Option<String>,
    },
}

impl Attendee {
    pub fn email(&self) -> Option<&str> {
        match self {
            Attendee::Email(e) => Some(e),
            Attendee::Full { email, .. } => email.as_deref(),
        }
    }

    fn reply(&self) -> Option<&str> {
        match self {
            Attendee::Email(_) => None,
            Attendee::Full { reply_status, .. } => reply_status.as_deref(),
        }
    }

    fn uid(&self) -> Option<&str> {
        match self {
            Attendee::Email(_) => None,
            Attendee::Full { firebase_uid, .. } => firebase_uid.as_deref(),
        }
    }
}

/// Where an event happens in Kumospace (`kumoRoom`): a space, a Floor (`roomId`), a Zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct KumoRoom {
    #[serde(default)]
    pub space_name: String,
    #[serde(default)]
    pub room_id: Option<String>,
    #[serde(default)]
    pub zone_id: Option<String>,
}

/// One event, as `GET /v1/calendar/events` and `sharedCalendar` carry it. Only the fields the
/// web client reads; the raw JSON is what goes back up in `uploadSelfCalendar`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEvent {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub start_time: String,
    #[serde(default)]
    pub end_time: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub is_all_day_event: bool,
    #[serde(default)]
    pub organizer_email: Option<String>,
    #[serde(default)]
    pub attendees: Vec<Attendee>,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub is_private: bool,
    #[serde(default)]
    pub should_show_as_busy: bool,
    #[serde(default)]
    pub kumo_room: Option<KumoRoom>,
}

/// The meeting going on now, as `setCensusCalendarEvent` sends it and census entries carry it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CensusCalendarEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub start_time: String,
    #[serde(default)]
    pub end_time: String,
    #[serde(default)]
    pub attendees: Vec<String>,
    #[serde(default)]
    pub is_private: bool,
    #[serde(default)]
    pub should_show_as_busy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organizer_email: Option<String>,
}

/// What a meeting reminder offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeetingTarget {
    /// "Go to Room": this space; enter the Floor first when it is another one.
    Zone { floor: Option<String>, zone: String },
    /// "Go to": a Floor of this space without a room (Kumo's addition; the web client opens a
    /// link to it).
    Floor(String),
    /// "Go to": another space, opened on kumospace.com.
    KumospaceUrl(String),
    /// "Join Meeting": a Zoom, Meet, Teams or Skype link.
    Video(String),
}

/// Reads a census `calendarEvent`, or `None` when it is missing or not understood.
pub fn lenient<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<CensusCalendarEvent>, D::Error> {
    let v = Option::<serde_json::Value>::deserialize(d)?;
    Ok(v.and_then(|v| serde_json::from_value(v).ok()))
}

/// The events of a `sharedCalendar` list or an API answer; ones Kumo cannot read are skipped.
pub fn events_of(v: &serde_json::Value) -> Vec<CalendarEvent> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|e| serde_json::from_value(e.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_time(s: &str) -> Option<Timestamp> {
    s.parse::<Timestamp>().ok()
}

/// `startOf('day')`/`endOf('day')` of `day` in `tz`, as `toISOString()` writes them: the
/// `startDateTime`/`endDateTime` of `GET /v1/calendar/events`.
pub fn day_bounds(day: jiff::civil::Date, tz: &TimeZone) -> Option<(String, String)> {
    let start = day.to_zoned(tz.clone()).ok()?;
    let end = start.checked_add(1.day()).ok()?.timestamp() - 1.millisecond();
    Some((iso(start.timestamp()), iso(end)))
}

fn iso(t: Timestamp) -> String {
    t.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

impl CalendarEvent {
    pub fn start(&self) -> Option<Timestamp> {
        parse_time(&self.start_time)
    }

    pub fn end(&self) -> Option<Timestamp> {
        parse_time(&self.end_time)
    }

    /// Not cancelled and not all day: the events the web client shows and acts on.
    pub fn counts(&self) -> bool {
        self.status.as_deref() != Some("cancelled") && !self.is_all_day_event
    }

    fn involves(&self, emails: &[String]) -> bool {
        let has = |e: Option<&str>| e.is_some_and(|e| emails.contains(&e.to_lowercase()));
        has(self.organizer_email.as_deref())
            || self
                .attendees
                .iter()
                .any(|a| has(a.email()) && a.reply() == Some("accepted"))
    }

    fn declined_by(&self, uid: &str) -> bool {
        self.attendees
            .iter()
            .any(|a| a.uid() == Some(uid) && a.reply() == Some("declined"))
    }

    /// The title others may see: "Busy" for a private event they are not in.
    pub fn title_for(&self, viewer_email: Option<&str>) -> String {
        let viewer = viewer_email.map(str::to_lowercase);
        let organizer =
            viewer.is_some() && self.organizer_email.as_deref().map(str::to_lowercase) == viewer;
        let attendee = viewer.as_deref().is_some_and(|v| {
            self.attendees
                .iter()
                .any(|a| a.email().is_some_and(|e| e.eq_ignore_ascii_case(v)))
        });
        if !organizer && !attendee && self.is_private && self.should_show_as_busy {
            return "Busy".into();
        }
        self.summary
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "(No Title)".into())
    }

    /// Where the reminder sends you. `space` is the open space, `floor` the Floor you are on.
    pub fn target(&self, space: &str, floor: Option<&str>) -> Option<MeetingTarget> {
        if let Some(room) = &self.kumo_room {
            if room.space_name == space {
                if let Some(zone) = &room.zone_id {
                    return Some(MeetingTarget::Zone {
                        floor: room.room_id.clone().filter(|r| Some(r.as_str()) != floor),
                        zone: zone.clone(),
                    });
                }
                if let Some(r) = room.room_id.as_ref().filter(|r| Some(r.as_str()) != floor) {
                    return Some(MeetingTarget::Floor(r.clone()));
                }
            } else {
                return Some(MeetingTarget::KumospaceUrl(kumospace_url(room)));
            }
        }
        let location = self.location.as_deref()?.trim();
        let url = url::Url::parse(location)
            .ok()
            .filter(|u| matches!(u.scheme(), "https" | "http"))?;
        let host = url.host_str()?;
        VIDEO_HOSTS
            .iter()
            .any(|h| host == *h || host.ends_with(&format!(".{h}")))
            .then(|| MeetingTarget::Video(url.to_string()))
    }

    /// "9:00 AM - 9:30 AM (in 4m) at Room 2", as the reminder's second line.
    pub fn reminder_line(&self, now: Timestamp, tz: &TimeZone) -> String {
        let clock = |t: Option<Timestamp>| {
            t.map(|t| t.to_zoned(tz.clone()).strftime("%-I:%M %p").to_string())
                .unwrap_or_default()
        };
        let minutes = self
            .start()
            .map(|s| ((s.as_millisecond() - now.as_millisecond()) as f64 / 60_000.0).ceil() as i64)
            .unwrap_or(0);
        let mut line = format!(
            "{} - {} ({})",
            clock(self.start()),
            clock(self.end()),
            if minutes > 0 {
                format!("in {minutes}m")
            } else {
                "now".into()
            }
        );
        if let Some(l) = self.location.as_deref().filter(|l| !l.trim().is_empty()) {
            line.push_str(&format!(" at {l}"));
        }
        line
    }
}

fn kumospace_url(room: &KumoRoom) -> String {
    let mut url = url::Url::parse("https://www.kumospace.com/").expect("static url");
    url.path_segments_mut()
        .expect("base url")
        .clear()
        .push(&room.space_name);
    if let Some(r) = &room.room_id {
        url.query_pairs_mut().append_pair("roomId", r);
        if let Some(z) = &room.zone_id {
            url.query_pairs_mut().append_pair("zoneId", z);
        }
    }
    url.to_string()
}

/// The meeting going on now, for `setCensusCalendarEvent`: events the user organises or has
/// accepted (by any of `self_emails`, lower case), latest start first.
pub fn current_event(
    events: &[CalendarEvent],
    self_emails: &[String],
    now: Timestamp,
) -> Option<CensusCalendarEvent> {
    let e = events
        .iter()
        .filter(|e| e.counts() && e.involves(self_emails))
        .filter(|e| e.start().is_some_and(|s| now > s) && e.end().is_some_and(|end| now < end))
        .max_by_key(|e| e.start())?;
    Some(CensusCalendarEvent {
        name: e.summary.clone(),
        start_time: e.start_time.clone(),
        end_time: e.end_time.clone(),
        attendees: e
            .attendees
            .iter()
            .filter_map(|a| a.email().map(String::from))
            .collect(),
        is_private: e.is_private,
        should_show_as_busy: e.should_show_as_busy,
        organizer_email: e.organizer_email.clone(),
    })
}

/// Meetings to announce now: from five minutes before the start until the end, not declined,
/// not announced before (`announced` holds event ids).
pub fn due<'a>(
    events: &'a [CalendarEvent],
    self_uid: &str,
    now: Timestamp,
    announced: &[String],
) -> Vec<&'a CalendarEvent> {
    events
        .iter()
        .filter(|e| e.counts() && !e.declined_by(self_uid))
        .filter(|e| {
            e.start()
                .is_some_and(|s| s - ANNOUNCE_BEFORE_MINUTES.minutes() < now)
                && e.end().is_some_and(|end| end > now)
        })
        .filter(|e| !announced.contains(&e.id))
        .collect()
}

/// A person's events of today (`sharedCalendar`), counted ones only, by start time.
pub fn today<'a>(events: &'a [CalendarEvent], now: &Zoned) -> Vec<&'a CalendarEvent> {
    let Ok(start) = now.start_of_day() else {
        return Vec::new();
    };
    let Ok(end) = start.checked_add(1.day()) else {
        return Vec::new();
    };
    let (start, end) = (start.timestamp(), end.timestamp());
    let mut list: Vec<_> = events
        .iter()
        .filter(|e| e.counts() && e.start().is_some_and(|s| s > start && s < end))
        .collect();
    list.sort_by_key(|e| e.start());
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(json: &str) -> CalendarEvent {
        serde_json::from_str(json).unwrap()
    }

    fn at(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    #[test]
    fn day_bounds_are_local_midnights_in_utc() {
        let tz = TimeZone::get("Europe/Kyiv").unwrap();
        let (start, end) = day_bounds(jiff::civil::date(2026, 12, 1), &tz).unwrap();
        assert_eq!(start, "2026-11-30T22:00:00.000Z");
        assert_eq!(end, "2026-12-01T21:59:59.999Z");
    }

    #[test]
    fn parses_api_events_and_census_events() {
        let e = event(
            r#"{"id":"e1","summary":"Standup","startTime":"2026-12-01T09:00:00.000Z",
                "endTime":"2026-12-01T09:30:00.000Z","status":"confirmed","organizerEmail":"a@x.io",
                "attendees":[{"email":"me@x.io","replyStatus":"accepted","firebaseUid":"u0"}],
                "location":"https://meet.google.com/abc-defg-hij","extra":1}"#,
        );
        assert_eq!(e.attendees[0].email(), Some("me@x.io"));
        let census: CensusCalendarEvent = serde_json::from_str(
            r#"{"name":"Standup","startTime":"s","endTime":"e","attendees":["me@x.io"]}"#,
        )
        .unwrap();
        assert_eq!(census.attendees, vec!["me@x.io".to_string()]);
    }

    #[test]
    fn current_event_is_the_latest_started_one_i_take_part_in() {
        let me = vec!["me@x.io".to_string()];
        let events = vec![
            event(
                r#"{"id":"1","summary":"Long","startTime":"2026-12-01T08:00:00Z","endTime":"2026-12-01T12:00:00Z","organizerEmail":"Me@X.io"}"#,
            ),
            event(
                r#"{"id":"2","summary":"Sync","startTime":"2026-12-01T09:00:00Z","endTime":"2026-12-01T10:00:00Z","attendees":[{"email":"me@x.io","replyStatus":"accepted"}],"isPrivate":true}"#,
            ),
            event(
                r#"{"id":"3","summary":"Maybe","startTime":"2026-12-01T09:10:00Z","endTime":"2026-12-01T10:00:00Z","attendees":[{"email":"me@x.io","replyStatus":"tentative"}]}"#,
            ),
            event(
                r#"{"id":"4","summary":"Gone","startTime":"2026-12-01T09:20:00Z","endTime":"2026-12-01T10:00:00Z","organizerEmail":"me@x.io","status":"cancelled"}"#,
            ),
        ];
        let now = at("2026-12-01T09:30:00Z");
        let current = current_event(&events, &me, now).unwrap();
        assert_eq!(current.name.as_deref(), Some("Sync"));
        assert!(current.is_private);
        assert_eq!(current.attendees, vec!["me@x.io".to_string()]);
        assert_eq!(
            current_event(&events, &me, at("2026-12-01T13:00:00Z")),
            None
        );
        // The op leaves `calendarEvent` out when nothing is on (`undefined` in the web client).
        let op = crate::ws::ClientOp::SetCensusCalendarEvent {
            calendar_event: None,
        };
        assert_eq!(
            op.to_frame(),
            r#"{"op":"setCensusCalendarEvent","data":{}}"#
        );
    }

    #[test]
    fn announces_five_minutes_ahead_once_unless_declined() {
        let events = vec![
            event(
                r#"{"id":"a","summary":"Soon","startTime":"2026-12-01T10:04:00Z","endTime":"2026-12-01T10:30:00Z"}"#,
            ),
            event(
                r#"{"id":"b","summary":"Later","startTime":"2026-12-01T10:06:00Z","endTime":"2026-12-01T10:30:00Z"}"#,
            ),
            event(
                r#"{"id":"c","summary":"No","startTime":"2026-12-01T10:00:00Z","endTime":"2026-12-01T10:30:00Z","attendees":[{"firebaseUid":"u0","replyStatus":"declined"}]}"#,
            ),
        ];
        let now = at("2026-12-01T10:00:00Z");
        let due_now: Vec<_> = due(&events, "u0", now, &[])
            .iter()
            .map(|e| e.id.clone())
            .collect();
        assert_eq!(due_now, vec!["a".to_string()]);
        assert!(due(&events, "u0", now, &["a".into()]).is_empty());
    }

    #[test]
    fn reminder_targets_follow_the_web_client() {
        let room = event(
            r#"{"kumoRoom":{"spaceName":"acme","roomId":"f2","zoneId":"z9"},"location":"https://zoom.us/j/1"}"#,
        );
        assert_eq!(
            room.target("acme", Some("f1")),
            Some(MeetingTarget::Zone {
                floor: Some("f2".into()),
                zone: "z9".into()
            })
        );
        assert_eq!(
            room.target("acme", Some("f2")),
            Some(MeetingTarget::Zone {
                floor: None,
                zone: "z9".into()
            })
        );
        assert_eq!(
            room.target("other", Some("f2")),
            Some(MeetingTarget::KumospaceUrl(
                "https://www.kumospace.com/acme?roomId=f2&zoneId=z9".into()
            ))
        );
        let video = event(r#"{"location":"https://acme.zoom.us/j/123"}"#);
        assert_eq!(
            video.target("acme", None),
            Some(MeetingTarget::Video("https://acme.zoom.us/j/123".into()))
        );
        assert_eq!(
            event(r#"{"location":"https://evilzoom.us/x"}"#).target("acme", None),
            None
        );
        assert_eq!(event(r#"{"location":"Room 2"}"#).target("acme", None), None);
        for other_scheme in [
            r#"{"location":"file://zoom.us/share"}"#,
            r#"{"location":"search-ms://zoom.us/?crumb=x"}"#,
            r#"{"location":"ms-officecmd://zoom.us/x"}"#,
        ] {
            assert_eq!(
                event(other_scheme).target("acme", None),
                None,
                "{other_scheme}"
            );
        }
    }

    #[test]
    fn private_events_read_busy_to_outsiders() {
        let e = event(
            r#"{"summary":"1:1","isPrivate":true,"shouldShowAsBusy":true,"organizerEmail":"a@x.io","attendees":[{"email":"b@x.io"}]}"#,
        );
        assert_eq!(e.title_for(Some("c@x.io")), "Busy");
        assert_eq!(e.title_for(Some("B@x.io")), "1:1");
        assert_eq!(event("{}").title_for(None), "(No Title)");
    }

    #[test]
    fn reminder_line_and_today() {
        let tz = TimeZone::UTC;
        let e = event(
            r#"{"id":"a","summary":"S","startTime":"2026-12-01T10:04:00Z","endTime":"2026-12-01T10:30:00Z","location":"Room 2"}"#,
        );
        assert_eq!(
            e.reminder_line(at("2026-12-01T10:00:30Z"), &tz),
            "10:04 AM - 10:30 AM (in 4m) at Room 2"
        );
        let events = vec![
            e.clone(),
            event(
                r#"{"id":"y","startTime":"2026-11-30T10:00:00Z","endTime":"2026-11-30T11:00:00Z"}"#,
            ),
            event(
                r#"{"id":"z","startTime":"2026-12-01T08:00:00Z","endTime":"2026-12-01T09:00:00Z"}"#,
            ),
        ];
        let now = at("2026-12-01T12:00:00Z").to_zoned(tz);
        let ids: Vec<_> = today(&events, &now).iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["z", "a"]);
    }
}
