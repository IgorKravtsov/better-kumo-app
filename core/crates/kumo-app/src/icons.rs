//! Lucide icons (ISC, `assets/icons/LICENSE.txt`), the set T3 Code uses. Monochrome; tinted
//! at draw time.

use std::sync::LazyLock;

use iced::widget::{Svg, svg};
use iced::{Color, Length};

use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    ArrowDown,
    AtSign,
    Bell,
    ChevronDown,
    ChevronRight,
    Hand,
    Hash,
    LocateFixed,
    LogOut,
    Map,
    MessageCircle,
    MessageSquareText,
    MicOff,
    Minus,
    MonitorUp,
    PanelRight,
    Pencil,
    Plus,
    Repeat,
    Reply,
    Search,
    SendHorizontal,
    Settings,
    SmilePlus,
    TrashTwo,
    Users,
    VideoOff,
    X,
}

impl Icon {
    const ALL: [Icon; 28] = [
        Icon::ArrowDown,
        Icon::AtSign,
        Icon::Bell,
        Icon::ChevronDown,
        Icon::ChevronRight,
        Icon::Hand,
        Icon::Hash,
        Icon::LocateFixed,
        Icon::LogOut,
        Icon::Map,
        Icon::MessageCircle,
        Icon::MessageSquareText,
        Icon::MicOff,
        Icon::Minus,
        Icon::MonitorUp,
        Icon::PanelRight,
        Icon::Pencil,
        Icon::Plus,
        Icon::Repeat,
        Icon::Reply,
        Icon::Search,
        Icon::SendHorizontal,
        Icon::Settings,
        Icon::SmilePlus,
        Icon::TrashTwo,
        Icon::Users,
        Icon::VideoOff,
        Icon::X,
    ];

    fn bytes(self) -> &'static [u8] {
        match self {
            Icon::ArrowDown => include_bytes!("../assets/icons/arrow-down.svg"),
            Icon::AtSign => include_bytes!("../assets/icons/at-sign.svg"),
            Icon::Bell => include_bytes!("../assets/icons/bell.svg"),
            Icon::ChevronDown => include_bytes!("../assets/icons/chevron-down.svg"),
            Icon::ChevronRight => include_bytes!("../assets/icons/chevron-right.svg"),
            Icon::Hand => include_bytes!("../assets/icons/hand.svg"),
            Icon::Hash => include_bytes!("../assets/icons/hash.svg"),
            Icon::LocateFixed => include_bytes!("../assets/icons/locate-fixed.svg"),
            Icon::LogOut => include_bytes!("../assets/icons/log-out.svg"),
            Icon::Map => include_bytes!("../assets/icons/map.svg"),
            Icon::MessageCircle => include_bytes!("../assets/icons/message-circle.svg"),
            Icon::MessageSquareText => include_bytes!("../assets/icons/message-square-text.svg"),
            Icon::MicOff => include_bytes!("../assets/icons/mic-off.svg"),
            Icon::Minus => include_bytes!("../assets/icons/minus.svg"),
            Icon::MonitorUp => include_bytes!("../assets/icons/monitor-up.svg"),
            Icon::PanelRight => include_bytes!("../assets/icons/panel-right.svg"),
            Icon::Pencil => include_bytes!("../assets/icons/pencil.svg"),
            Icon::Plus => include_bytes!("../assets/icons/plus.svg"),
            Icon::Repeat => include_bytes!("../assets/icons/repeat.svg"),
            Icon::Reply => include_bytes!("../assets/icons/reply.svg"),
            Icon::Search => include_bytes!("../assets/icons/search.svg"),
            Icon::SendHorizontal => include_bytes!("../assets/icons/send-horizontal.svg"),
            Icon::Settings => include_bytes!("../assets/icons/settings.svg"),
            Icon::SmilePlus => include_bytes!("../assets/icons/smile-plus.svg"),
            Icon::TrashTwo => include_bytes!("../assets/icons/trash-2.svg"),
            Icon::Users => include_bytes!("../assets/icons/users.svg"),
            Icon::VideoOff => include_bytes!("../assets/icons/video-off.svg"),
            Icon::X => include_bytes!("../assets/icons/x.svg"),
        }
    }

    pub fn handle(self) -> svg::Handle {
        static HANDLES: LazyLock<Vec<svg::Handle>> = LazyLock::new(|| {
            Icon::ALL
                .iter()
                .map(|i| svg::Handle::from_memory(i.bytes()))
                .collect()
        });
        let index = Icon::ALL.iter().position(|i| *i == self).unwrap_or(0);
        HANDLES[index].clone()
    }
}

/// An icon `size` px square in `color`.
pub fn icon<'a>(icon: Icon, size: f32, color: Color) -> Svg<'a> {
    svg(icon.handle())
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(theme::icon_color(color))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_an_svg() {
        for i in Icon::ALL {
            let text = std::str::from_utf8(i.bytes()).unwrap();
            assert!(text.contains("<svg"), "{i:?}");
        }
    }
}
