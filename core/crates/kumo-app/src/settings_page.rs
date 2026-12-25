//! Settings' pages: the sidebar lists them (in groups, as T3 Code does), its search finds
//! settings by their titles and the words in them.

use crate::icons::Icon;
use crate::ui::grab::Edges;
use serde::{Deserialize, Serialize};

/// The margin of resize grips around the dialog, part of its `Frame`.
pub const GRIP: f32 = 6.0;
/// The dialog's size when it first opens (and after a double-click on its title).
pub const DEFAULT_SIZE: (f32, f32) = (900.0 + 2.0 * GRIP, 700.0 + 2.0 * GRIP);
pub const MIN_SIZE: (f32, f32) = (560.0 + 2.0 * GRIP, 380.0 + 2.0 * GRIP);
/// How far the pointer goes before a press on the dialog moves it: a click is not a drag.
const DRAG_START: f32 = 3.0;
/// The room left around a dialog that opens in the middle of the window.
const MARGIN: f32 = 40.0;

/// The settings dialog's outer edge, its resize grips included, in window coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// What a press on the dialog holds: its title (to move it) or its edges (to resize it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grip {
    Move,
    Resize(Edges),
}

/// A press on the dialog being dragged.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drag {
    pub grip: Grip,
    pub start: Frame,
    pub anchor: (f32, f32),
    pub moved: bool,
}

impl Drag {
    pub fn new(grip: Grip, start: Frame, anchor: (f32, f32)) -> Self {
        Self {
            grip,
            start,
            anchor,
            moved: false,
        }
    }

    /// The frame with the pointer at `to`, once it has gone further than a click's jitter.
    pub fn to(&mut self, to: (f32, f32), window: (f32, f32)) -> Option<Frame> {
        let (dx, dy) = (to.0 - self.anchor.0, to.1 - self.anchor.1);
        self.moved |= dx.abs() >= DRAG_START || dy.abs() >= DRAG_START;
        self.moved
            .then(|| self.start.dragged(self.grip, dx, dy, window))
    }
}

impl Frame {
    /// The default size, smaller if the window is, in the middle of the window.
    pub fn centered(window: (f32, f32)) -> Self {
        let width = DEFAULT_SIZE
            .0
            .min(window.0 - 2.0 * MARGIN)
            .max(MIN_SIZE.0.min(window.0));
        let height = DEFAULT_SIZE
            .1
            .min(window.1 - 2.0 * MARGIN)
            .max(MIN_SIZE.1.min(window.1));
        Self {
            x: ((window.0 - width) / 2.0).max(0.0),
            y: ((window.1 - height) / 2.0).max(0.0),
            width,
            height,
        }
    }

    pub fn resolve(saved: Option<Frame>, window: (f32, f32)) -> Self {
        saved.map_or_else(|| Self::centered(window), |f| f.fit(window))
    }

    /// No larger than the window and inside it, as much as its smallest size allows.
    pub fn fit(self, window: (f32, f32)) -> Self {
        let width = self.width.min(window.0).max(MIN_SIZE.0.min(window.0));
        let height = self.height.min(window.1).max(MIN_SIZE.1.min(window.1));
        Self {
            x: self.x.min(window.0 - width).max(0.0),
            y: self.y.min(window.1 - height).max(0.0),
            width,
            height,
        }
    }

    /// `self` with the `grip` dragged by `(dx, dy)`; the edges not held stay put.
    pub fn dragged(self, grip: Grip, dx: f32, dy: f32, window: (f32, f32)) -> Self {
        match grip {
            Grip::Move => Self {
                x: self.x + dx,
                y: self.y + dy,
                ..self
            }
            .fit(window),
            Grip::Resize(Edges {
                left,
                right,
                top,
                bottom,
            }) => {
                let (mut x0, mut y0) = (self.x, self.y);
                let (mut x1, mut y1) = (self.x + self.width, self.y + self.height);
                if left {
                    x0 = (x0 + dx).clamp(0.0, (x1 - MIN_SIZE.0).max(0.0));
                }
                if right {
                    x1 = (x1 + dx).clamp(x0 + MIN_SIZE.0, window.0.max(x0 + MIN_SIZE.0));
                }
                if top {
                    y0 = (y0 + dy).clamp(0.0, (y1 - MIN_SIZE.1).max(0.0));
                }
                if bottom {
                    y1 = (y1 + dy).clamp(y0 + MIN_SIZE.1, window.1.max(y0 + MIN_SIZE.1));
                }
                Self {
                    x: x0,
                    y: y0,
                    width: x1 - x0,
                    height: y1 - y0,
                }
                .fit(window)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Profile,
    Invite,
    Space,
    Appearance,
    Avatars,
    Office,
    Chat,
    Notifications,
    Sounds,
    Calls,
    Recordings,
    /// Hidden until `others_privacy::SECRET` is typed in Settings, again after a restart.
    OthersPrivacy,
    Computer,
    Phones,
    Agents,
    Account,
}

/// The sidebar's groups, in order: a heading (none for the first) and its pages.
pub const GROUPS: [(&str, &[Page]); 4] = [
    (
        "",
        &[Page::Profile, Page::Appearance, Page::Avatars, Page::Office],
    ),
    (
        "Communication",
        &[
            Page::Chat,
            Page::Notifications,
            Page::Sounds,
            Page::Calls,
            Page::Recordings,
            Page::OthersPrivacy,
        ],
    ),
    ("Space", &[Page::Invite, Page::Space]),
    (
        "",
        &[Page::Computer, Page::Phones, Page::Agents, Page::Account],
    ),
];

impl Page {
    pub fn title(self) -> &'static str {
        match self {
            Page::Profile => "Profile",
            Page::Invite => "Invite people",
            Page::Space => "Space settings",
            Page::Appearance => "Appearance",
            Page::Avatars => "Avatars and names",
            Page::Office => "Office",
            Page::Chat => "Chat",
            Page::Notifications => "Notifications",
            Page::Sounds => "Sounds",
            Page::Calls => "Calls",
            Page::Recordings => "Recordings",
            Page::OthersPrivacy => "Others Privacy",
            Page::Computer => "This computer",
            Page::Phones => "Phones",
            Page::Agents => "AI agents (MCP)",
            Page::Account => "Account",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Page::Profile => Icon::User,
            Page::Invite => Icon::UserPlus,
            Page::Space => Icon::BuildingTwo,
            Page::Appearance => Icon::Palette,
            Page::Avatars => Icon::CircleUser,
            Page::Office => Icon::Map,
            Page::Chat => Icon::MessageSquareText,
            Page::Notifications => Icon::Bell,
            Page::Sounds => Icon::VolumeTwo,
            Page::Calls => Icon::Video,
            Page::Recordings => Icon::Disc,
            Page::OthersPrivacy => Icon::Eye,
            Page::Computer => Icon::Monitor,
            Page::Phones => Icon::Smartphone,
            Page::Agents => Icon::Bot,
            Page::Account => Icon::ShieldCheck,
        }
    }

    /// The settings on the page, as the search reads them: their titles and the words in
    /// their hints.
    fn words(self) -> &'static str {
        match self {
            Page::Profile => {
                "name photo picture profile picture status message calendar meeting google \
                 outlook event"
            }
            Page::Invite => "invite people email guest link member",
            Page::Space => "space name description admin",
            Page::Appearance => "theme dark light system colours colors palette accent edit theme",
            Page::Avatars => {
                "avatar size preset corners square round name weight name size name colour \
                 color plate colour plate opacity plate corners status badges readable names \
                 far out font look"
            }
            Page::Office => {
                "names on the map room names double-click to walk click map minimap \
                 backdrop background where you are floor room keyboard shortcuts keys \
                 people shared screen presentation cameras"
            }
            Page::Chat => {
                "quick reactions emoji react hover message actions text font size larger bigger \
                 picker nearby public"
            }
            Page::Notifications => {
                "direct messages dms group mentions @here @channel reactions nudges knocks people \
                 joining your floor toasts system notifications"
            }
            Page::Sounds => {
                "play sounds volume direct messages mentions floor messages nearby public chat \
                 nudge knock door opens door closes enters earshot recording starts sound \
                 effects ambient sounds music furniture campfire alerts mute speakers headphones output"
            }
            Page::Calls => {
                "join calls floor broadcasts mirror videos camera background blur blurred picture \
                 virtual screen share window stop \
                 microphone mic speakers audio devices daily"
            }
            Page::Recordings => {
                "recordings record video transcript transcripts meetings meeting recording \
                 automatically whisper speech model language keep audio compress flac folder"
            }
            Page::OthersPrivacy => {
                "others privacy away focusing closed doors door room cameras camera screens \
                 screen share peek hide broadcasts outside inside"
            }
            Page::Computer => {
                "start at login keep running menu bar tray icon black-and-white monochrome \
                 coloured colored colour color close away when idle updates update launch"
            }
            Page::Phones => {
                "relay phones and ai agents status better kumo pair qr code scan tailscale \
                 wi-fi iphone android storage meeting audio delete log \
                 report a problem advanced"
            }
            Page::Agents => {
                "relay phones and ai agents status better kumo mcp kumo-mcp claude code codex \
                 chat messages sent by ai note another computer remote tailscale watch rules \
                 advanced"
            }
            Page::Account => {
                "signed in sign out email space switch version data setup guide welcome \
                 onboarding"
            }
        }
    }

    /// Whether the page shows the bundled Relay's settings (read from it only while open).
    pub fn relay(self) -> bool {
        matches!(self, Page::Phones | Page::Agents)
            || (self == Page::Recordings && cfg!(not(target_arch = "wasm32")))
    }

    /// Whether the search `query` finds this page (by its title or the settings on it).
    pub fn matches(self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return true;
        }
        let title = self.title().to_lowercase();
        let words = self.words();
        query
            .split_whitespace()
            .all(|q| title.contains(q) || words.contains(q))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: (f32, f32) = (1400.0, 900.0);

    #[test]
    fn opens_in_the_middle_and_smaller_in_a_small_window() {
        let f = Frame::centered(WINDOW);
        assert_eq!((f.width, f.height), DEFAULT_SIZE);
        assert_eq!((f.x, f.y), (244.0, 94.0));
        let f = Frame::centered((800.0, 600.0));
        assert_eq!((f.x, f.y, f.width, f.height), (40.0, 40.0, 720.0, 520.0));
    }

    #[test]
    fn moves_but_stays_in_the_window() {
        let f = Frame::centered(WINDOW);
        let moved = f.dragged(Grip::Move, -100.0, 30.0, WINDOW);
        assert_eq!((moved.x, moved.y, moved.width), (144.0, 124.0, 912.0));
        let far = f.dragged(Grip::Move, 5000.0, -5000.0, WINDOW);
        assert_eq!((far.x, far.y), (488.0, 0.0));
    }

    #[test]
    fn resizes_by_an_edge_or_a_corner_down_to_its_smallest() {
        let f = Frame::centered(WINDOW);
        let corner = Grip::Resize(Edges {
            left: false,
            right: true,
            top: false,
            bottom: true,
        });
        let big = f.dragged(corner, 200.0, 50.0, WINDOW);
        assert_eq!(
            (big.x, big.y, big.width, big.height),
            (244.0, 94.0, 1112.0, 762.0)
        );
        let small = f.dragged(corner, -2000.0, -2000.0, WINDOW);
        assert_eq!((small.width, small.height), MIN_SIZE);
        let left = Grip::Resize(Edges {
            left: true,
            right: false,
            top: false,
            bottom: false,
        });
        let wider = f.dragged(left, -300.0, 0.0, WINDOW);
        assert_eq!((wider.x, wider.width), (0.0, 1156.0));
        let narrow = f.dragged(left, 900.0, 0.0, WINDOW);
        assert_eq!(
            (narrow.x + narrow.width, narrow.width),
            (1156.0, MIN_SIZE.0)
        );
    }

    #[test]
    fn a_window_smaller_than_the_smallest_dialog_is_filled() {
        let f = Frame::centered((400.0, 300.0));
        assert_eq!((f.x, f.y, f.width, f.height), (0.0, 0.0, 400.0, 300.0));
        let top = Grip::Resize(Edges {
            left: false,
            right: false,
            top: true,
            bottom: false,
        });
        let g = f.dragged(top, 50.0, 50.0, (400.0, 300.0));
        assert_eq!((g.x, g.y, g.width, g.height), (0.0, 0.0, 400.0, 300.0));
        // A minimized window on Windows reports 0×0.
        let z = Frame::centered(WINDOW).dragged(Grip::Move, 10.0, 10.0, (0.0, 0.0));
        assert_eq!((z.x, z.y, z.width, z.height), (0.0, 0.0, 0.0, 0.0));
    }

    #[test]
    fn the_top_edge_resizes_down_to_the_smallest_and_up_to_the_window() {
        let f = Frame::centered(WINDOW);
        let top = Grip::Resize(Edges {
            left: false,
            right: false,
            top: true,
            bottom: false,
        });
        let taller = f.dragged(top, 0.0, -500.0, WINDOW);
        assert_eq!((taller.y, taller.height), (0.0, 806.0));
        let shorter = f.dragged(top, 0.0, 500.0, WINDOW);
        assert_eq!(
            (shorter.y + shorter.height, shorter.height),
            (806.0, MIN_SIZE.1)
        );
    }

    #[test]
    fn a_click_with_a_little_jitter_does_not_move_it() {
        let f = Frame::centered(WINDOW);
        let mut drag = Drag::new(Grip::Move, f, (500.0, 120.0));
        assert_eq!(drag.to((501.0, 122.0), WINDOW), None);
        let moved = drag.to((510.0, 120.0), WINDOW).unwrap();
        assert_eq!((moved.x, moved.y), (254.0, 94.0));
        assert_eq!(
            drag.to((500.0, 120.0), WINDOW),
            Some(f),
            "then it follows exactly"
        );
    }

    #[test]
    fn a_kept_frame_fits_a_smaller_window() {
        let kept = Frame {
            x: 900.0,
            y: 600.0,
            width: 1300.0,
            height: 850.0,
        };
        let f = Frame::resolve(Some(kept), (1000.0, 700.0));
        assert_eq!((f.x, f.y, f.width, f.height), (0.0, 0.0, 1000.0, 700.0));
    }

    #[test]
    fn finds_pages_by_title_and_by_the_settings_on_them() {
        assert!(Page::Sounds.matches("sound"));
        assert!(Page::Sounds.matches("Ambient"));
        assert!(Page::Sounds.matches("  campfire "));
        assert!(!Page::Calls.matches("campfire"));
        assert!(Page::Computer.matches("tray"));
        assert!(Page::Computer.matches("black-and-white icon"));
        assert!(Page::Computer.matches("coloured"));
        assert!(Page::Office.matches("double-click"));
        assert!(
            Page::Calls.matches("mic speakers"),
            "every word must be found"
        );
        assert!(!Page::Calls.matches("mic campfire"));
        assert!(Page::Account.matches(""));
        assert!(Page::Phones.matches("pair"));
        assert!(!Page::Phones.matches("mcp"));
        assert!(Page::Agents.matches("mcp"));
        assert!(!Page::Agents.matches("iphone"));
        assert!(Page::Phones.matches("qr"));
        assert!(Page::Phones.matches("phones and agents"));
        assert!(Page::Agents.matches("phones and agents"));
        assert!(Page::Phones.relay() && Page::Agents.relay() && !Page::Computer.relay());
        assert!(
            Page::Recordings.matches("meeting recording") && Page::Recordings.matches("whisper")
        );
        assert!(!Page::Phones.matches("transcripts") && Page::Phones.matches("meeting audio"));
        #[cfg(not(target_arch = "wasm32"))]
        assert!(Page::Recordings.relay());
    }

    #[test]
    fn every_page_is_in_the_sidebar_once() {
        let listed: Vec<Page> = GROUPS.iter().flat_map(|(_, p)| p.iter().copied()).collect();
        for page in [
            Page::Profile,
            Page::Invite,
            Page::Space,
            Page::Appearance,
            Page::Avatars,
            Page::Office,
            Page::Notifications,
            Page::Sounds,
            Page::Calls,
            Page::Recordings,
            Page::OthersPrivacy,
            Page::Computer,
            Page::Phones,
            Page::Agents,
            Page::Account,
        ] {
            assert_eq!(listed.iter().filter(|p| **p == page).count(), 1, "{page:?}");
        }
    }
}
