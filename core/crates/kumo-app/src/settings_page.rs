//! Settings' pages: the sidebar lists them (in groups, as T3 Code does), its search finds
//! settings by their titles and the words in them.

use crate::icons::Icon;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Profile,
    Invite,
    Space,
    Appearance,
    Avatars,
    Office,
    Notifications,
    Sounds,
    Calls,
    Recordings,
    Computer,
    Advanced,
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
            Page::Notifications,
            Page::Sounds,
            Page::Calls,
            Page::Recordings,
        ],
    ),
    ("Space", &[Page::Invite, Page::Space]),
    ("", &[Page::Computer, Page::Advanced, Page::Account]),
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
            Page::Notifications => "Notifications",
            Page::Sounds => "Sounds",
            Page::Calls => "Calls",
            Page::Recordings => "Recordings",
            Page::Computer => "This computer",
            Page::Advanced => "Phones and agents",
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
            Page::Notifications => Icon::Bell,
            Page::Sounds => Icon::VolumeTwo,
            Page::Calls => Icon::Video,
            Page::Recordings => Icon::Disc,
            Page::Computer => Icon::Monitor,
            Page::Advanced => Icon::Smartphone,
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
                 backdrop background where you are floor room keyboard shortcuts keys"
            }
            Page::Notifications => {
                "direct messages dms group mentions @here @channel nudges knocks people \
                 joining your floor toasts system notifications"
            }
            Page::Sounds => {
                "play sounds volume direct messages mentions floor messages nearby public chat \
                 nudge knock door opens door closes enters earshot recording starts sound \
                 effects ambient sounds music furniture campfire alerts mute"
            }
            Page::Calls => {
                "join calls floor broadcasts mirror videos camera screen share window stop \
                 microphone mic speakers audio devices daily"
            }
            Page::Recordings => "recordings record video transcript",
            Page::Computer => {
                "start at login keep running menu bar tray close away when idle updates update \
                 launch"
            }
            Page::Advanced => {
                "relay phones pair iphone android meetings meeting recording transcripts ai \
                 agents mcp another computer remote watch rules storage report a problem \
                 advanced"
            }
            Page::Account => "signed in sign out email space switch version data",
        }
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

    #[test]
    fn finds_pages_by_title_and_by_the_settings_on_them() {
        assert!(Page::Sounds.matches("sound"));
        assert!(Page::Sounds.matches("Ambient"));
        assert!(Page::Sounds.matches("  campfire "));
        assert!(!Page::Calls.matches("campfire"));
        assert!(Page::Computer.matches("tray"));
        assert!(Page::Office.matches("double-click"));
        assert!(
            Page::Calls.matches("mic speakers"),
            "every word must be found"
        );
        assert!(!Page::Calls.matches("mic campfire"));
        assert!(Page::Account.matches(""));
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
            Page::Computer,
            Page::Advanced,
            Page::Account,
        ] {
            assert_eq!(listed.iter().filter(|p| **p == page).count(), 1, "{page:?}");
        }
    }
}
