//! Lucide icons (ISC, `assets/icons/LICENSE.txt`), the set T3 Code uses. Monochrome; tinted
//! at draw time.

use std::sync::LazyLock;

use iced::widget::{Svg, svg};
use iced::{Color, Length};

use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Airplay,
    Armchair,
    Hammer,
    UndoTwo,
    RedoTwo,
    RotateCcw,
    RotateCw,
    ArrowLeft,
    Bell,
    Calendar,
    Camera,
    Check,
    ChevronDown,
    ChevronRight,
    CircleDot,
    Coffee,
    Copy,
    DoorClosed,
    DoorOpen,
    File,
    Hand,
    Hash,
    Headphones,
    House,
    Keyboard,
    Layers,
    LayoutGrid,
    Link,
    LocateFixed,
    LogOut,
    Mail,
    Map,
    MessageCircle,
    MessageSquareText,
    Mic,
    MicOff,
    Minus,
    Monitor,
    MonitorUp,
    Moon,
    PanelRight,
    Paperclip,
    Pencil,
    PictureInPictureTwo,
    Play,
    Plus,
    Presentation,
    Repeat,
    Reply,
    Search,
    SendHorizontal,
    Settings,
    Smile,
    SmilePlus,
    Sun,
    Tag,
    TrashTwo,
    User,
    Users,
    Video,
    VideoOff,
    VolumeTwo,
    VolumeX,
    WifiLow,
    X,
    Pin,
    PinOff,
    MousePointer,
    Maximize,
    Minimize,
    Expand,
    PictureInPicture,
    Download,
    Square,
}

impl Icon {
    const ALL: [Icon; 74] = [
        Icon::Airplay,
        Icon::Armchair,
        Icon::Hammer,
        Icon::UndoTwo,
        Icon::RedoTwo,
        Icon::RotateCcw,
        Icon::RotateCw,
        Icon::ArrowLeft,
        Icon::Bell,
        Icon::Calendar,
        Icon::Camera,
        Icon::Check,
        Icon::ChevronDown,
        Icon::ChevronRight,
        Icon::CircleDot,
        Icon::Coffee,
        Icon::Copy,
        Icon::DoorClosed,
        Icon::DoorOpen,
        Icon::File,
        Icon::Hand,
        Icon::Hash,
        Icon::Headphones,
        Icon::House,
        Icon::Keyboard,
        Icon::Layers,
        Icon::LayoutGrid,
        Icon::Link,
        Icon::LocateFixed,
        Icon::LogOut,
        Icon::Mail,
        Icon::Map,
        Icon::MessageCircle,
        Icon::MessageSquareText,
        Icon::Mic,
        Icon::MicOff,
        Icon::Minus,
        Icon::Monitor,
        Icon::MonitorUp,
        Icon::Moon,
        Icon::PanelRight,
        Icon::Paperclip,
        Icon::Pencil,
        Icon::PictureInPictureTwo,
        Icon::Play,
        Icon::Plus,
        Icon::Presentation,
        Icon::Repeat,
        Icon::Reply,
        Icon::Search,
        Icon::SendHorizontal,
        Icon::Settings,
        Icon::Smile,
        Icon::SmilePlus,
        Icon::Sun,
        Icon::Tag,
        Icon::TrashTwo,
        Icon::User,
        Icon::Users,
        Icon::Video,
        Icon::VideoOff,
        Icon::VolumeTwo,
        Icon::VolumeX,
        Icon::WifiLow,
        Icon::X,
        Icon::Pin,
        Icon::PinOff,
        Icon::MousePointer,
        Icon::Maximize,
        Icon::Minimize,
        Icon::Expand,
        Icon::PictureInPicture,
        Icon::Download,
        Icon::Square,
    ];

    fn bytes(self) -> &'static [u8] {
        match self {
            Icon::Armchair => include_bytes!("../assets/icons/armchair.svg"),
            Icon::Hammer => include_bytes!("../assets/icons/hammer.svg"),
            Icon::UndoTwo => include_bytes!("../assets/icons/undo-2.svg"),
            Icon::RedoTwo => include_bytes!("../assets/icons/redo-2.svg"),
            Icon::RotateCcw => include_bytes!("../assets/icons/rotate-ccw.svg"),
            Icon::RotateCw => include_bytes!("../assets/icons/rotate-cw.svg"),
            Icon::ArrowLeft => include_bytes!("../assets/icons/arrow-left.svg"),
            Icon::Bell => include_bytes!("../assets/icons/bell.svg"),
            Icon::Calendar => include_bytes!("../assets/icons/calendar.svg"),
            Icon::Camera => include_bytes!("../assets/icons/camera.svg"),
            Icon::Check => include_bytes!("../assets/icons/check.svg"),
            Icon::Copy => include_bytes!("../assets/icons/copy.svg"),
            Icon::Link => include_bytes!("../assets/icons/link.svg"),
            Icon::Mail => include_bytes!("../assets/icons/mail.svg"),
            Icon::ChevronDown => include_bytes!("../assets/icons/chevron-down.svg"),
            Icon::ChevronRight => include_bytes!("../assets/icons/chevron-right.svg"),
            Icon::CircleDot => include_bytes!("../assets/icons/circle-dot.svg"),
            Icon::Coffee => include_bytes!("../assets/icons/coffee.svg"),
            Icon::DoorClosed => include_bytes!("../assets/icons/door-closed.svg"),
            Icon::DoorOpen => include_bytes!("../assets/icons/door-open.svg"),
            Icon::File => include_bytes!("../assets/icons/file.svg"),
            Icon::Hand => include_bytes!("../assets/icons/hand.svg"),
            Icon::Hash => include_bytes!("../assets/icons/hash.svg"),
            Icon::Headphones => include_bytes!("../assets/icons/headphones.svg"),
            Icon::House => include_bytes!("../assets/icons/house.svg"),
            Icon::Keyboard => include_bytes!("../assets/icons/keyboard.svg"),
            Icon::Layers => include_bytes!("../assets/icons/layers.svg"),
            Icon::LayoutGrid => include_bytes!("../assets/icons/layout-grid.svg"),
            Icon::LocateFixed => include_bytes!("../assets/icons/locate-fixed.svg"),
            Icon::LogOut => include_bytes!("../assets/icons/log-out.svg"),
            Icon::Map => include_bytes!("../assets/icons/map.svg"),
            Icon::MessageCircle => include_bytes!("../assets/icons/message-circle.svg"),
            Icon::MessageSquareText => include_bytes!("../assets/icons/message-square-text.svg"),
            Icon::Mic => include_bytes!("../assets/icons/mic.svg"),
            Icon::MicOff => include_bytes!("../assets/icons/mic-off.svg"),
            Icon::Minus => include_bytes!("../assets/icons/minus.svg"),
            Icon::Monitor => include_bytes!("../assets/icons/monitor.svg"),
            Icon::MonitorUp => include_bytes!("../assets/icons/monitor-up.svg"),
            Icon::Moon => include_bytes!("../assets/icons/moon.svg"),
            Icon::PanelRight => include_bytes!("../assets/icons/panel-right.svg"),
            Icon::Paperclip => include_bytes!("../assets/icons/paperclip.svg"),
            Icon::Pencil => include_bytes!("../assets/icons/pencil.svg"),
            Icon::PictureInPictureTwo => include_bytes!("../assets/icons/picture-in-picture-2.svg"),
            Icon::Play => include_bytes!("../assets/icons/play.svg"),
            Icon::Plus => include_bytes!("../assets/icons/plus.svg"),
            Icon::Airplay => include_bytes!("../assets/icons/airplay.svg"),
            Icon::Presentation => include_bytes!("../assets/icons/presentation.svg"),
            Icon::Repeat => include_bytes!("../assets/icons/repeat.svg"),
            Icon::Reply => include_bytes!("../assets/icons/reply.svg"),
            Icon::Search => include_bytes!("../assets/icons/search.svg"),
            Icon::SendHorizontal => include_bytes!("../assets/icons/send-horizontal.svg"),
            Icon::Settings => include_bytes!("../assets/icons/settings.svg"),
            Icon::Smile => include_bytes!("../assets/icons/smile.svg"),
            Icon::SmilePlus => include_bytes!("../assets/icons/smile-plus.svg"),
            Icon::Sun => include_bytes!("../assets/icons/sun.svg"),
            Icon::Tag => include_bytes!("../assets/icons/tag.svg"),
            Icon::TrashTwo => include_bytes!("../assets/icons/trash-2.svg"),
            Icon::User => include_bytes!("../assets/icons/user.svg"),
            Icon::Users => include_bytes!("../assets/icons/users.svg"),
            Icon::Video => include_bytes!("../assets/icons/video.svg"),
            Icon::VideoOff => include_bytes!("../assets/icons/video-off.svg"),
            Icon::VolumeTwo => include_bytes!("../assets/icons/volume-2.svg"),
            Icon::VolumeX => include_bytes!("../assets/icons/volume-x.svg"),
            Icon::WifiLow => include_bytes!("../assets/icons/wifi-low.svg"),
            Icon::X => include_bytes!("../assets/icons/x.svg"),
            Icon::Pin => include_bytes!("../assets/icons/pin.svg"),
            Icon::PinOff => include_bytes!("../assets/icons/pin-off.svg"),
            Icon::MousePointer => include_bytes!("../assets/icons/mouse-pointer-2.svg"),
            Icon::Maximize => include_bytes!("../assets/icons/maximize-2.svg"),
            Icon::Minimize => include_bytes!("../assets/icons/minimize-2.svg"),
            Icon::Expand => include_bytes!("../assets/icons/expand.svg"),
            Icon::PictureInPicture => include_bytes!("../assets/icons/picture-in-picture-2.svg"),
            Icon::Download => include_bytes!("../assets/icons/download.svg"),
            Icon::Square => include_bytes!("../assets/icons/square.svg"),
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
