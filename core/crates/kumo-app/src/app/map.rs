//! The map: the camera, walking, Floors, Doors and the people on them.

use web_time::Instant;

use iced::{Point, Size, Task, Vector};
use kumo_core::ClientOp;
use kumo_core::ws::{Command, JoinData, Position};

use super::state::CardHover;
use super::{App, Main, Message, PromptChoice, PromptKind, Screen, walk_log};
use crate::ui::map::{Camera, MapEvent};

impl App {
    pub(super) fn update_map(&mut self, message: Message) -> Task<Message> {
        let backend = self.backend.clone();
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        match message {
            Message::Map(event) => match event {
                MapEvent::Zoom {
                    factor,
                    anchor,
                    size,
                } => {
                    m.card_hover.moved();
                    m.forget_own_hover();
                    m.map_view.set(size);
                    // Following you would centre you again on the next frame, undoing the zoom.
                    m.free_camera();
                    m.camera = m.zoomed_at(size, anchor, factor);
                    m.camera_goal = None;
                    self.settings.zoom = m.camera.zoom;
                    m.redraw_map();
                }
                MapEvent::Pan(delta) => {
                    m.card_hover.moved();
                    m.forget_own_hover();
                    m.free_camera();
                    let (camera, goal) = panned(m.camera, m.camera_goal, delta);
                    m.camera = m.clamped(camera);
                    m.camera_goal = goal.map(|g| m.clamped(g));
                    m.redraw_map();
                }
                MapEvent::Walk(p) => {
                    if let Ok(pos) = Position::new(f64::from(p.x).round(), f64::from(p.y).round()) {
                        backend.send(ClientOp::Command(Command::Destination(pos)));
                        if walk_log() {
                            eprintln!("walk: destination sent");
                            m.walk_sent = Some(Instant::now());
                        }
                        m.walk_target = Some((p, Instant::now()));
                        m.moved_by_user();
                        m.close_card();
                    }
                }
                MapEvent::Door { zone, wall } => {
                    return self.update_main(Message::ToggleDoor(zone, wall));
                }
                MapEvent::Drink => backend.send(ClientOp::ConsumeItem),
                MapEvent::Furniture(id) => {
                    return self.update(Message::Build(crate::build::Msg::Interact(id)));
                }
                MapEvent::FurnitureSettings(id) => {
                    return self.update(Message::Build(crate::build::Msg::SoundSettings(id)));
                }
                MapEvent::Build(action) => {
                    return self.update(Message::Build(crate::build::Msg::Map(action)));
                }
                MapEvent::Person(id) => {
                    if Some(id.as_str()) == m.office.map.me().map(|a| a.id.as_str()) {
                        // Your card takes the button's place, its `mouse_area` with it.
                        m.own_react_hovered = false;
                    }
                    let h = &mut m.card_hover;
                    if m.map_card.as_ref() == Some(&id) && h.opened {
                        // A click on a card that opened by itself keeps it.
                        h.opened = false;
                    } else if m.map_card.as_ref() == Some(&id) {
                        m.close_card();
                    } else {
                        m.map_card = Some(id);
                        h.opened = false;
                        h.over_card = false;
                        h.left = None;
                    }
                }
                MapEvent::Hover(person) => {
                    m.own_avatar_hovered = false;
                    m.hover(person);
                }
                MapEvent::OverMe => {
                    m.own_avatar_hovered = true;
                    m.hover(None);
                }
                MapEvent::Unhover(id) => m.unhover(&id),
                MapEvent::CardPointer(over) => {
                    let h = &mut m.card_hover;
                    h.over_card = over;
                    if over {
                        h.left = None;
                    } else if h.opened && h.on.is_none() {
                        h.left = Some(Instant::now());
                    }
                }
                MapEvent::HoverTick => {
                    let now = Instant::now();
                    // The chat's person card keeps the map card's pace.
                    let office = &m.office;
                    m.chat_card.tick(now, m.row_menu.is_none(), |id| {
                        office.person(id).is_some_and(|p| !p.pending)
                    });
                    let rested = m
                        .card_hover
                        .on
                        .as_ref()
                        .filter(|(_, since)| {
                            now.saturating_duration_since(*since) >= CardHover::REST
                        })
                        .map(|(id, _)| id.clone());
                    if let Some(id) = rested
                        && m.card_may_open()
                    {
                        m.map_card = Some(id);
                        let h = &mut m.card_hover;
                        h.opened = true;
                        h.over_card = false;
                        h.left = None;
                    }
                    let h = &mut m.card_hover;
                    if let Some(left) = h.left
                        && now.saturating_duration_since(left) >= CardHover::GRACE
                    {
                        h.left = None;
                        let still_on = h.on.as_ref().map(|(id, _)| id) == m.map_card.as_ref();
                        if h.opened && !h.over_card && !still_on {
                            m.map_card = None;
                            h.opened = false;
                        }
                    }
                }
                MapEvent::Blank => m.close_card(),
                MapEvent::ViewScreen(key) => {
                    return self.update(crate::present::Msg::View(key).into());
                }
            },
            Message::ZoomBy(factor) => {
                let mut goal = m.camera_goal.unwrap_or(m.camera);
                goal.zoom_at(Size::new(1.0, 1.0), Point::new(0.5, 0.5), factor);
                let goal = m.clamped(goal);
                m.camera_goal = Some(goal);
                self.settings.zoom = goal.zoom;
                self.settings.save(&backend.data_dir);
            }
            Message::CenterOnMe => {
                m.follow_me = true;
                if let Some(me) = m.office.map.me() {
                    let mut goal = m.camera_goal.unwrap_or(m.camera);
                    goal.center = Point::new(me.x as f32, me.y as f32);
                    m.camera_goal = Some(goal);
                }
            }
            Message::ChangeFloor(floor_id) => {
                m.map_menu = None;
                m.moved_by_user();
                m.join_floor(&backend, floor_id, None, None);
            }
            Message::SelectPerson(id) => {
                if id.is_some() {
                    m.chat_card.dismiss();
                }
                m.selected_person = id;
            }
            Message::PeopleQuery(q) => m.people_query = q,
            Message::GoTo(id) => {
                // Following someone holds you beside them: walking elsewhere ends it first.
                if let Some(whom) = m.office.map.me().and_then(|a| a.following.clone())
                    && whom != id
                {
                    trace_follow("stopFollowing before Go to", &whom);
                    backend.send(ClientOp::Command(Command::StopFollowing { user_id: whom }));
                }
                let my_floor = m.office.map.current_floor_id().map(str::to_owned);
                if let Some(mut ops) = m.office.join_person_op(&id, my_floor.as_deref()) {
                    m.moved_by_user();
                    m.follow();
                    let walk = ops.pop();
                    match ops.pop() {
                        // Another Floor: enter it, then walk once there.
                        Some(ClientOp::Join(JoinData {
                            room_name: Some(floor),
                            ..
                        })) => m.join_floor(&backend, floor, None, walk),
                        _ => walk.into_iter().for_each(|op| backend.send(op)),
                    }
                }
            }
            Message::Follow(id) => {
                trace_follow("followUser", &id);
                backend.send(ClientOp::Command(Command::FollowUser { user_id: id }));
                m.moved_by_user();
                m.follow();
            }
            Message::RequestFollow(id) => {
                let name = m.office.person(&id).map(|p| p.name.clone());
                backend.send(ClientOp::RequestFollow { user_id: id });
                self.toast(
                    format!("Asked {} to follow you", name.unwrap_or_default()),
                    "",
                );
            }
            Message::StopFollowing(id) => {
                let now = m.office.map.me().and_then(|a| a.following.clone());
                trace_follow(&format!("stopFollowing (following {now:?})"), &id);
                backend.send(ClientOp::Command(Command::StopFollowing { user_id: id }));
            }
            Message::RemoveFollower(id) => {
                backend.send(ClientOp::Command(Command::RemoveFollower { user_id: id }));
            }
            Message::ToggleDoor(zone, wall) => {
                if let Some((op, knock)) = m.door_op(&zone, &wall) {
                    backend.send(op);
                    if knock {
                        self.toast("You knocked on the Door", "");
                    }
                }
            }
            Message::ToggleMyDoor => {
                let door = m
                    .office
                    .map
                    .my_door()
                    .map(|(z, w)| (z.id.clone(), w.id.clone()));
                if let Some((zone, wall)) = door {
                    return self.update_main(Message::ToggleDoor(zone, wall));
                }
            }
            // The hand shows as the server echoes it: a flip in this copy of the office would be
            // replaced by the next snapshot from the backend and flicker back until then.
            Message::ToggleHand => {
                if let Some(me) = m.office.map.me() {
                    backend.send(ClientOp::SetHandRaised {
                        is_hand_raised: !me.hand_raised,
                    });
                }
            }
            Message::Prompt(id, choice) => {
                let Some(i) = m.prompts.iter().position(|p| p.id == id) else {
                    return Task::none();
                };
                let prompt = m.prompts.remove(i);
                // A meeting's `person` is its event id.
                let office = &m.office;
                m.inbox.mark_read_where(|a| match a {
                    crate::inbox::Action::Person { key } => {
                        *key == prompt.person
                            || office.person(key).is_some_and(|p| p.key == prompt.person)
                    }
                    crate::inbox::Action::Meeting { event, .. } => *event == prompt.person,
                    _ => false,
                });
                match (choice, &prompt.kind) {
                    (PromptChoice::Accept, PromptKind::Follow) => {
                        backend.send(ClientOp::Command(Command::FollowUser {
                            user_id: prompt.person,
                        }));
                        m.moved_by_user();
                        m.follow();
                    }
                    (PromptChoice::Accept, PromptKind::Knock { zone, wall }) => {
                        if let Some((op, _)) = knocked_door(m, zone.as_deref(), wall.as_deref())
                            .and_then(|(z, w)| m.door_op(&z, &w))
                            .filter(|(op, _)| matches!(op, ClientOp::OpenDoor(_)))
                        {
                            backend.send(op);
                        }
                    }
                    (PromptChoice::Accept, PromptKind::Meeting { target, .. }) => {
                        if let Some(target) = target.clone() {
                            self.go_to_meeting(target);
                        }
                    }
                    (PromptChoice::Message, _) if !prompt.uid.is_empty() => {
                        return self.update_main(Message::OpenDirect(prompt.uid));
                    }
                    _ => {}
                }
            }
            Message::PasswordDraft(s) => {
                if let Some(p) = &mut m.password {
                    p.draft = s;
                }
            }
            Message::SubmitPassword => {
                let Some(p) = m.password.as_mut() else {
                    return Task::none();
                };
                if p.draft.is_empty() || p.floor.is_empty() {
                    return Task::none();
                }
                p.wrong = false;
                let pending = m.pending_join.clone();
                backend.send(ClientOp::Join(JoinData {
                    room_name: Some(p.floor.clone()),
                    destination: pending.as_ref().and_then(|j| j.destination),
                    password: Some(std::mem::take(&mut p.draft)),
                    ..JoinData::default()
                }));
                m.moved_by_user();
            }
            Message::CancelPassword => {
                m.password = None;
                m.pending_join = None;
                // A way back to that Floor ends here too.
                m.returning = None;
            }
            Message::GoHome => {
                let uid = m.office.self_uid.clone().unwrap_or_default();
                let home = m.office.map.spawn_homes.get(&uid).cloned();
                match home {
                    Some(h) => {
                        let spot = Position::new(h.x, h.y).ok();
                        m.moved_by_user();
                        m.follow();
                        if m.office.map.current_floor_id() == Some(h.floor_id.as_str()) {
                            if let Some(p) = spot {
                                backend.send(ClientOp::Command(Command::Destination(p)));
                            }
                        } else {
                            m.join_floor(&backend, h.floor_id, spot, None);
                        }
                    }
                    None => self.toast("No Home set", "Set one in the Kumospace app."),
                }
            }
            Message::FindPeople => {
                if !m.people_panel.value() {
                    m.people_panel.go_mut(true, Instant::now());
                }
            }
            Message::ToggleMiniMap => {
                self.settings.show_minimap = !self.settings.show_minimap;
                self.settings.save(&backend.data_dir);
            }
            Message::ToggleShortcuts => m.shortcuts_open = !m.shortcuts_open,
            Message::Nudge(id) => {
                backend.send(ClientOp::Nudge {
                    user_id: id.clone(),
                });
                let name = m
                    .office
                    .person(&id)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                self.toast(format!("You nudged {name}"), "");
            }
            _ => {}
        }
        Task::none()
    }
}

/// The Door a knock was on: the frame's, else the room I am in (a knock prompt offers
/// "Open Door" only for my own room, as the web client does).
fn knocked_door(m: &Main, zone: Option<&str>, wall: Option<&str>) -> Option<(String, String)> {
    let map = &m.office.map;
    let mine = map.me()?.zone_id.clone()?;
    if zone.is_some_and(|z| z != mine) {
        return None;
    }
    let room = map.zones.get(&mine)?;
    let wall = wall
        .filter(|w| room.walls.iter().any(|x| x.door && x.id == *w))
        .map(String::from)
        .or_else(|| room.door().map(|w| w.id.clone()))?;
    Some((mine, wall))
}

/// With `DAILY_SFU_TRACE` set, the follow commands Kumo sends, for diagnosing them.
fn trace_follow(what: &str, whom: &str) {
    if std::env::var_os("DAILY_SFU_TRACE").is_some() {
        eprintln!("kumo: office: {what} {whom}");
    }
}

/// The camera after a drag or a scroll of `delta` screen pixels, and the glide it was on: that
/// keeps its zoom but no longer moves the view, which would pull it back under the user's hand.
fn panned(camera: Camera, goal: Option<Camera>, delta: Vector) -> (Camera, Option<Camera>) {
    let mut camera = camera;
    camera.center -= delta * (1.0 / camera.zoom);
    let goal = goal.map(|g| Camera {
        center: camera.center,
        ..g
    });
    (camera, goal)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam(x: f32, y: f32, zoom: f32) -> Camera {
        Camera {
            center: Point::new(x, y),
            zoom,
        }
    }

    #[test]
    fn a_scroll_during_a_glide_is_not_pulled_back() {
        // Centring on you (a glide to x = 1000) when the user scrolls.
        let (camera, goal) = panned(
            cam(500.0, 500.0, 0.5),
            Some(cam(1000.0, 500.0, 1.0)),
            Vector::new(50.0, 0.0),
        );
        assert_eq!(camera.center, Point::new(400.0, 500.0));
        let goal = goal.expect("the zoom still eases");
        assert_eq!(goal.center, camera.center);
        assert_eq!(goal.zoom, 1.0);
        assert_eq!(panned(camera, None, Vector::new(0.0, 10.0)).1, None);
    }
}
