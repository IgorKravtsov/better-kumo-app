//! Who is in the call and what they publish: presence from signalling, tracks from the SFU.

use std::collections::BTreeMap;

use kumo_core::call::MediaParticipant;

use crate::signal::proto::{Presence, TrackUpdate, tags};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Participant {
    /// Daily session id (`peerId`).
    pub id: String,
    /// For Kumospace, the census key (the per-session entity id).
    pub user_id: Option<String>,
    pub name: Option<String>,
    pub is_local: bool,
    pub audio_on: bool,
    pub video_on: bool,
    pub screen_on: bool,
    /// Media tags the SFU has for this participant (`cam-audio`, `cam-video`, …).
    pub tracks: Vec<String>,
}

impl Participant {
    pub fn has_track(&self, tag: &str) -> bool {
        self.tracks.iter().any(|t| t == tag)
    }

    pub fn to_media(&self) -> MediaParticipant {
        MediaParticipant {
            id: self.id.clone(),
            user_id: self.user_id.clone(),
            user_name: self.name.clone(),
            is_local: self.is_local,
            mic_on: self.audio_on,
            has_camera: self.video_on,
            has_screen: self.screen_on || self.has_track(tags::SCREEN_VIDEO),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Roster {
    local: Participant,
    remote: BTreeMap<String, Participant>,
    /// Tracks can be announced before the presence arrives.
    tracks: BTreeMap<String, Vec<String>>,
}

impl Roster {
    pub fn new(local: Participant) -> Self {
        Self {
            local: Participant {
                is_local: true,
                ..local
            },
            ..Default::default()
        }
    }

    pub fn local(&self) -> &Participant {
        &self.local
    }

    pub fn local_mut(&mut self) -> &mut Participant {
        &mut self.local
    }

    pub fn get(&self, peer_id: &str) -> Option<&Participant> {
        self.remote.get(peer_id)
    }

    pub fn remote(&self) -> impl Iterator<Item = &Participant> {
        self.remote.values()
    }

    /// Applies a presence; `None` removes the participant. Returns whether anything changed.
    pub fn apply_presence(&mut self, peer_id: &str, presence: Option<&Presence>) -> bool {
        match presence.filter(|p| p.is_full()) {
            None => self.remote.remove(peer_id).is_some(),
            Some(p) => {
                let next = Participant {
                    id: peer_id.to_string(),
                    user_id: p.user_id.clone().filter(|u| !u.is_empty()),
                    name: p.name.clone().filter(|n| !n.is_empty()),
                    is_local: false,
                    audio_on: p.audio_on(),
                    video_on: p.video_on(),
                    screen_on: p.screen_on(),
                    tracks: self.tracks.get(peer_id).cloned().unwrap_or_default(),
                };
                let changed = self.remote.get(peer_id) != Some(&next);
                self.remote.insert(peer_id.to_string(), next);
                changed
            }
        }
    }

    /// Applies the SFU's track list. Returns whether anything changed.
    pub fn apply_tracks(&mut self, update: &TrackUpdate) -> bool {
        match update {
            TrackUpdate::All(all) => self.tracks = all.clone(),
            TrackUpdate::Peers(peers) => {
                for (peer, tags) in peers {
                    if tags.is_empty() {
                        self.tracks.remove(peer);
                    } else {
                        self.tracks.insert(peer.clone(), tags.clone());
                    }
                }
            }
        }
        let mut changed = false;
        for p in self.remote.values_mut() {
            let tracks = self.tracks.get(&p.id).cloned().unwrap_or_default();
            if p.tracks != tracks {
                p.tracks = tracks;
                changed = true;
            }
        }
        changed
    }

    /// The local participant first, then everyone else.
    pub fn snapshot(&self) -> Vec<Participant> {
        std::iter::once(self.local.clone())
            .chain(self.remote.values().cloned())
            .collect()
    }

    pub fn media_participants(&self) -> Vec<MediaParticipant> {
        self.snapshot().iter().map(Participant::to_media).collect()
    }

    /// Everyone in the call is exactly `presences` (a rejoin's `sig-ack`): whoever left while
    /// we were away is gone, and track lists wait for the SFU to send them again.
    pub fn replace_remote<'a>(
        &mut self,
        presences: impl IntoIterator<Item = (&'a str, &'a Presence)>,
    ) {
        self.clear_remote();
        for (peer_id, presence) in presences {
            if peer_id != self.local.id {
                self.apply_presence(peer_id, Some(presence));
            }
        }
    }

    pub fn clear_remote(&mut self) {
        self.remote.clear();
        self.tracks.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signal::proto;

    #[test]
    fn merges_presence_and_tracks() {
        let mut r = Roster::new(Participant {
            id: "me".into(),
            ..Default::default()
        });
        let mut tracks = BTreeMap::new();
        tracks.insert(
            "p1".to_string(),
            vec!["cam-audio".to_string(), "screen-video".to_string()],
        );
        assert!(!r.apply_tracks(&TrackUpdate::All(tracks)));
        let p = proto::Presence::from_value(
            &serde_json::json!({"id": "p1", "name": "Bo", "user_id": "e2", "audioState": ""}),
        )
        .unwrap();
        assert!(r.apply_presence("p1", Some(&p)));
        assert!(!r.apply_presence("p1", Some(&p)));
        let m = r.media_participants();
        assert_eq!(m.len(), 2);
        assert!(m[0].is_local);
        assert_eq!(m[1].user_id.as_deref(), Some("e2"));
        assert!(m[1].mic_on && !m[1].has_camera && m[1].has_screen);
        let mut peers = BTreeMap::new();
        peers.insert("p1".to_string(), vec![]);
        assert!(r.apply_tracks(&TrackUpdate::Peers(peers)));
        assert!(r.get("p1").unwrap().tracks.is_empty());
        let hidden = proto::Presence::from_value(
            &serde_json::json!({"id": "p1", "participationType": "hidden"}),
        )
        .unwrap();
        assert!(r.apply_presence("p1", Some(&hidden)));
        assert!(r.get("p1").is_none());
    }

    #[test]
    fn a_rejoin_keeps_only_who_is_still_there() {
        let mut r = Roster::new(Participant {
            id: "me".into(),
            ..Default::default()
        });
        let presence = |id: &str| {
            proto::Presence::from_value(&serde_json::json!({"id": id, "name": id})).unwrap()
        };
        let (p1, p2, me) = (presence("p1"), presence("p2"), presence("me"));
        r.apply_presence("p1", Some(&p1));
        r.apply_presence("p2", Some(&p2));
        let mut tracks = BTreeMap::new();
        tracks.insert("p1".to_string(), vec!["cam-audio".to_string()]);
        r.apply_tracks(&TrackUpdate::All(tracks));
        r.replace_remote([("p1", &p1), ("me", &me)]);
        let ids: Vec<_> = r.snapshot().into_iter().map(|p| p.id).collect();
        assert_eq!(ids, ["me", "p1"]);
        assert!(r.get("p1").unwrap().tracks.is_empty());
    }
}
