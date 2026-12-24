//! Others' privacy: whose cameras and shared screens you do not see, as in the Kumospace app.
//! While you are Away or Focusing you see nobody's; a closed Door hides the people on its other side,
//! from outside and from inside. Each rule can be turned off on a hidden Settings page ("Others
//! Privacy"), shown once [`SECRET`] is typed in Settings, until the app quits. Your status counts once
//! the office echoes it.
//! Broadcasts are for the whole office: by default only Focusing hides them (picture and sound).

use std::collections::BTreeSet;

use kumo_core::call::CallView;
use kumo_core::space::FloorMap;
use kumo_core::ws::Availability;
use serde::{Deserialize, Serialize};

/// Typed anywhere in Settings, it shows the Others Privacy page.
pub const SECRET: &str = "hesoyam";

/// The rules, by default as the Kumospace app behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OthersPrivacy {
    /// Away: no one's camera or screen.
    pub hide_when_away: bool,
    /// Focusing: no one's camera or screen.
    pub hide_when_focusing: bool,
    /// No camera or screen of someone in a room with its Door closed, unless you are in it too.
    pub hide_behind_closed_doors: bool,
    /// In a room with its Door closed: no camera or screen of anyone outside it.
    pub hide_outside_closed_room: bool,
    /// Away: no Broadcast.
    pub hide_broadcasts_when_away: bool,
    /// Focusing: no Broadcast.
    pub hide_broadcasts_when_focusing: bool,
}

impl Default for OthersPrivacy {
    fn default() -> Self {
        Self {
            hide_when_away: true,
            hide_when_focusing: true,
            hide_behind_closed_doors: true,
            hide_outside_closed_room: true,
            hide_broadcasts_when_away: false,
            hide_broadcasts_when_focusing: true,
        }
    }
}

/// Whose cameras and screens are hidden now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hidden {
    /// Everyone's but your own.
    pub everyone: bool,
    /// These people's (census keys).
    pub keys: BTreeSet<String>,
    /// Everyone's but these people's: you are in a closed room with them.
    pub all_but: Option<BTreeSet<String>>,
    /// Broadcasts too: their channels are left.
    pub broadcasts: bool,
}

impl OthersPrivacy {
    /// `None` while your own avatar is unknown (a reconnect): keep what was hidden before.
    /// `mates`: the census's people in your room, as the call's tiles are; the map can lag.
    pub fn hidden(&self, map: &FloorMap, mates: &[String]) -> Option<Hidden> {
        let me = map.me()?;
        let (everyone, broadcasts) = match me.availability.parse::<Availability>() {
            Ok(Availability::Away) => (self.hide_when_away, self.hide_broadcasts_when_away),
            Ok(Availability::Focusing) => {
                (self.hide_when_focusing, self.hide_broadcasts_when_focusing)
            }
            _ => (false, false),
        };
        if everyone {
            return Some(Hidden {
                everyone,
                broadcasts,
                ..Hidden::default()
            });
        }
        let my_zone = me.zone_id.as_deref();
        if self.hide_outside_closed_room
            && let Some(zone) = my_zone.filter(|z| map.zones.get(*z).is_some_and(|z| !z.open))
        {
            let inside = map
                .avatars
                .values()
                .filter(|a| a.zone_id.as_deref() == Some(zone))
                .map(|a| a.id.clone())
                .chain(mates.iter().cloned())
                .collect();
            return Some(Hidden {
                all_but: Some(inside),
                broadcasts,
                ..Hidden::default()
            });
        }
        let mut keys = BTreeSet::new();
        if self.hide_behind_closed_doors {
            for a in map.avatars.values().filter(|a| !a.is_self) {
                let Some(zone) = a.zone_id.as_deref() else {
                    continue;
                };
                if my_zone != Some(zone) && map.zones.get(zone).is_some_and(|z| !z.open) {
                    keys.insert(a.id.clone());
                }
            }
        }
        Some(Hidden {
            keys,
            broadcasts,
            ..Hidden::default()
        })
    }
}

impl Hidden {
    pub fn hides(&self, key: &str) -> bool {
        self.everyone
            || self.keys.contains(key)
            || self
                .all_but
                .as_ref()
                .is_some_and(|inside| !inside.contains(key))
    }

    /// Your own tile is never touched.
    pub fn apply(&self, view: &mut CallView) {
        for t in view.tiles.iter_mut().filter(|t| !t.is_local) {
            if self.hides(&t.key) {
                t.has_camera = false;
                t.has_screen = false;
            }
        }
        for b in &mut view.beyond {
            if self.hides(&b.key) {
                b.has_camera = false;
                b.has_screen = false;
            }
        }
    }
}

/// The last letters typed in Settings, to find [`SECRET`] in them.
#[derive(Debug, Clone, Default)]
pub struct Typed(String);

impl Typed {
    /// Adds a typed letter; true once the last ones spell [`SECRET`].
    pub fn push(&mut self, c: char) -> bool {
        if !c.is_ascii_alphabetic() {
            self.0.clear();
            return false;
        }
        self.0.push(c.to_ascii_lowercase());
        if self.0.len() > SECRET.len() {
            let cut = self.0.len() - SECRET.len();
            self.0.drain(..cut);
        }
        if self.0 == SECRET {
            self.0.clear();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use kumo_core::call::{CallPhase, CallTile, FarMedia};
    use kumo_core::desktop::Presence;
    use kumo_core::space::{Avatar, ZoneShape};

    use super::*;

    fn avatar(id: &str, zone: Option<&str>, me: bool, availability: &str) -> Avatar {
        Avatar {
            id: id.into(),
            zone_id: zone.map(Into::into),
            is_self: me,
            availability: availability.into(),
            ..Avatar::default()
        }
    }

    fn map(mine: &str, zone: Option<&str>, others: &[(&str, Option<&str>)]) -> FloorMap {
        let mut avatars = HashMap::new();
        avatars.insert("me".into(), avatar("me", zone, true, mine));
        for (id, z) in others {
            avatars.insert((*id).into(), avatar(id, *z, false, "available"));
        }
        let zones = [("open", true), ("shut", false)]
            .into_iter()
            .map(|(id, open)| {
                (
                    id.to_string(),
                    ZoneShape {
                        id: id.into(),
                        open,
                        ..ZoneShape::default()
                    },
                )
            })
            .collect();
        FloorMap {
            avatars,
            zones: Arc::new(zones),
            self_id: Some("me".into()),
            ..FloorMap::default()
        }
    }

    fn tile(key: &str, local: bool) -> CallTile {
        CallTile {
            key: key.into(),
            participant_id: Some(format!("p-{key}")),
            name: key.into(),
            avatar: String::new(),
            presence: Presence::Available,
            is_local: local,
            in_call: true,
            mic_on: true,
            has_camera: true,
            has_screen: true,
            speaking: false,
        }
    }

    fn hide(rules: &OthersPrivacy, map: FloorMap) -> Hidden {
        rules.hidden(&map, &[]).expect("your avatar is known")
    }

    fn keys(h: &Hidden) -> Vec<&str> {
        h.keys.iter().map(String::as_str).collect()
    }

    #[test]
    fn away_or_focusing_hides_everyone_by_default() {
        let rules = OthersPrivacy::default();
        let others = [("a", None)];
        assert!(hide(&rules, map("away", None, &others)).everyone);
        assert!(hide(&rules, map("focusing", None, &others)).everyone);
        assert!(!hide(&rules, map("available", None, &others)).everyone);
        assert!(!hide(&rules, map("busy", None, &others)).everyone);
        let off = OthersPrivacy {
            hide_when_away: false,
            ..rules
        };
        assert!(!hide(&off, map("away", None, &others)).everyone);
        assert!(hide(&off, map("focusing", None, &others)).everyone);
    }

    #[test]
    fn broadcasts_hide_while_focusing_but_not_while_away_by_default() {
        let rules = OthersPrivacy::default();
        assert!(hide(&rules, map("focusing", None, &[])).broadcasts);
        assert!(!hide(&rules, map("away", None, &[])).broadcasts);
        assert!(!hide(&rules, map("available", None, &[])).broadcasts);
        let flipped = OthersPrivacy {
            hide_broadcasts_when_away: true,
            hide_broadcasts_when_focusing: false,
            ..rules
        };
        assert!(hide(&flipped, map("away", None, &[])).broadcasts);
        assert!(!hide(&flipped, map("focusing", None, &[])).broadcasts);
        let cameras_shown = OthersPrivacy {
            hide_when_away: false,
            ..flipped
        };
        let away = hide(&cameras_shown, map("away", None, &[]));
        assert!(away.broadcasts && !away.everyone, "each rule on its own");
    }

    #[test]
    fn closed_doors_hide_the_people_behind_them() {
        let rules = OthersPrivacy::default();
        let others = [
            ("in-shut", Some("shut")),
            ("in-open", Some("open")),
            ("out", None),
        ];
        assert_eq!(
            keys(&hide(&rules, map("available", None, &others))),
            ["in-shut"]
        );
        assert_eq!(
            keys(&hide(&rules, map("available", Some("open"), &others))),
            ["in-shut"]
        );
        let off = OthersPrivacy {
            hide_behind_closed_doors: false,
            ..rules
        };
        assert_eq!(
            hide(&off, map("available", None, &others)),
            Hidden::default()
        );
        // A room missing from the map hides nobody.
        assert!(
            hide(&rules, map("available", None, &[("x", Some("gone"))]))
                .keys
                .is_empty()
        );
    }

    #[test]
    fn inside_a_closed_room_you_see_only_the_people_in_it() {
        let rules = OthersPrivacy::default();
        let others = [
            ("mate", Some("shut")),
            ("in-open", Some("open")),
            ("out", None),
        ];
        let h = hide(&rules, map("available", Some("shut"), &others));
        assert!(!h.hides("mate") && !h.hides("me"));
        assert!(h.hides("in-open") && h.hides("out"));
        assert!(
            h.hides("on-another-floor"),
            "unknown to the map: outside too"
        );
        let just_in = rules
            .hidden(&map("available", Some("shut"), &others), &["late".into()])
            .unwrap();
        assert!(
            !just_in.hides("late"),
            "in the room for the census, not yet on the map"
        );
        let off = OthersPrivacy {
            hide_outside_closed_room: false,
            ..rules
        };
        assert_eq!(
            hide(&off, map("available", Some("shut"), &others)),
            Hidden::default()
        );
    }

    #[test]
    fn nothing_is_decided_while_your_avatar_is_unknown() {
        let mut m = map("away", None, &[("a", Some("shut"))]);
        m.self_id = None;
        assert_eq!(OthersPrivacy::default().hidden(&m, &[]), None);
    }

    #[test]
    fn hidden_people_lose_their_cameras_and_screens_but_you_keep_yours() {
        let mut view = CallView {
            phase: CallPhase::Joined,
            tiles: vec![tile("me", true), tile("a", false), tile("b", false)],
            beyond: vec![FarMedia {
                key: "c".into(),
                participant_id: "p-c".into(),
                has_camera: true,
                has_screen: true,
            }],
            ..CallView::idle()
        };
        let mut some = view.clone();
        Hidden {
            everyone: false,
            keys: ["a".to_string(), "c".to_string()].into(),
            ..Hidden::default()
        }
        .apply(&mut some);
        let shown = |v: &CallView| -> Vec<(String, bool, bool)> {
            v.tiles
                .iter()
                .map(|t| (t.key.clone(), t.has_camera, t.has_screen))
                .chain(
                    v.beyond
                        .iter()
                        .map(|b| (b.key.clone(), b.has_camera, b.has_screen)),
                )
                .collect()
        };
        assert_eq!(
            shown(&some),
            [
                ("me".into(), true, true),
                ("a".into(), false, false),
                ("b".into(), true, true),
                ("c".into(), false, false),
            ]
        );
        Hidden {
            everyone: true,
            ..Hidden::default()
        }
        .apply(&mut view);
        assert_eq!(
            shown(&view),
            [
                ("me".into(), true, true),
                ("a".into(), false, false),
                ("b".into(), false, false),
                ("c".into(), false, false),
            ]
        );
        assert!(
            view.tiles.iter().all(|t| t.in_call && t.mic_on),
            "the rest of the call stays as it is"
        );
    }

    #[test]
    fn the_secret_shows_once_typed_in_a_row_in_any_case() {
        let mut typed = Typed::default();
        let mut found = 0;
        for c in "xxhesoyaHESOYAMhesoyam".chars() {
            found += usize::from(typed.push(c));
        }
        assert_eq!(found, 2);
        for c in "hesoyäam".chars() {
            assert!(!typed.push(c), "anything but a letter starts again");
        }
    }
}
