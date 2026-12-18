//! The person card in the chat, with the map card's timing ([`CardHover`]). An anchor is one
//! place a person is shown, so the card opens beside that place only.

use std::cell::Cell;

use web_time::Instant;

use crate::app::CardHover;

#[derive(Debug, Clone)]
pub enum Msg {
    /// `id`: the person's user id or people key.
    Enter {
        anchor: String,
        id: String,
    },
    Exit(String),
    OverCard(bool),
    /// Dismissed by the user.
    Close,
}

#[derive(Debug, Default)]
pub struct ChatCard {
    /// The anchor under the pointer, its person's id, since when.
    on: Option<(String, String, Instant)>,
    /// The shown card's anchor and person.
    shown: Option<(String, String)>,
    /// Cleared by the card's `on_exit`, which never comes when the card goes away under the
    /// pointer: every way of closing it resets this.
    over_card: bool,
    left: Option<Instant>,
    /// The anchor under the pointer when the card was dismissed, or when its person turned out
    /// to have none: it opens no card until the pointer leaves it.
    dismissed: Option<String>,
    /// An anchor that leaves the screen sends no exit: the view marks the shown card as drawn,
    /// and a tick that finds it was not, with a view since the last tick, closes it.
    drawn: Cell<bool>,
    /// Several ticks can come in one batch of messages, with no view between them.
    viewed: Cell<bool>,
}

impl ChatCard {
    pub fn update(&mut self, msg: Msg, now: Instant) {
        match msg {
            Msg::Enter { anchor, id } => self.enter(anchor, id, now),
            Msg::Exit(anchor) => self.exit(&anchor, now),
            Msg::OverCard(over) => {
                self.over_card = over;
                if over {
                    self.left = None;
                } else if self.on.is_none() && self.shown.is_some() {
                    self.left = Some(now);
                }
            }
            Msg::Close => self.dismiss(),
        }
    }

    fn enter(&mut self, anchor: String, uid: String, now: Instant) {
        if self.dismissed.as_ref() == Some(&anchor) {
            return;
        }
        self.dismissed = None;
        if self.on.as_ref().is_some_and(|(a, _, _)| *a == anchor) {
            // Still resting there: the rest keeps its start.
            return;
        }
        if self.shown_at(&anchor) {
            self.left = None;
        } else if self.shown.is_some() && !self.over_card {
            self.left = Some(now);
        }
        self.on = Some((anchor, uid, now));
    }

    /// One move onto another anchor can report leaving the first after entering the second.
    fn exit(&mut self, anchor: &str, now: Instant) {
        if self.dismissed.as_deref() == Some(anchor) {
            self.dismissed = None;
        }
        if !self.on.as_ref().is_some_and(|(a, _, _)| a == anchor) {
            return;
        }
        self.on = None;
        if self.shown.is_some() && !self.over_card {
            self.left = Some(now);
        }
    }

    /// `may_open` is false while something else (a menu) is open over the chat; `has_card` says
    /// whether a person's id has a card (someone not in the office has none).
    pub fn tick(&mut self, now: Instant, may_open: bool, has_card: impl Fn(&str) -> bool) {
        // Both flags are read every tick: a stale pair from before the card opened must not
        // judge the card.
        let (viewed, drawn) = (self.viewed.replace(false), self.drawn.replace(false));
        if self.shown.is_some() && viewed && !drawn {
            self.close();
            return;
        }
        if let Some((anchor, uid, since)) = &self.on
            && may_open
            && !self.shown_at(anchor)
            && now.saturating_duration_since(*since) >= CardHover::REST
        {
            if has_card(uid) {
                self.shown = Some((anchor.clone(), uid.clone()));
                self.over_card = false;
                self.left = None;
            } else {
                // Not again until the pointer leaves, or the tick would run for as long as it
                // rests there.
                self.dismissed = Some(anchor.clone());
                self.on = None;
            }
        }
        if let Some(left) = self.left
            && now.saturating_duration_since(left) >= CardHover::GRACE
        {
            self.left = None;
            let still_on = self.on.as_ref().is_some_and(|(a, _, _)| self.shown_at(a));
            if !self.over_card && !still_on {
                self.shown = None;
            }
        }
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }

    /// Closes the card, keeping it from opening again on the anchor under the pointer.
    pub fn dismiss(&mut self) {
        let under = self.on.take().map(|(a, _, _)| a).or(self.dismissed.take());
        self.close();
        self.dismissed = under;
    }

    /// The pointer is known to be on this anchor: moves on it have nothing to report.
    pub fn tracks(&self, anchor: &str) -> bool {
        self.on.as_ref().is_some_and(|(a, _, _)| a == anchor)
            || self.dismissed.as_deref() == Some(anchor)
    }

    /// The shown card's anchor.
    pub fn shown(&self) -> Option<&str> {
        self.shown.as_ref().map(|(a, _)| a.as_str())
    }

    /// The person whose card is shown at this anchor.
    pub fn at(&self, anchor: &str) -> Option<&str> {
        self.shown
            .as_ref()
            .filter(|(a, _)| a == anchor)
            .map(|(_, uid)| uid.as_str())
    }

    /// From the view, when it draws the shown card.
    pub fn drawn(&self) {
        self.drawn.set(true);
    }

    /// From the main window's view, every time it runs.
    pub fn viewed(&self) {
        self.viewed.set(true);
    }

    fn shown_at(&self, anchor: &str) -> bool {
        self.at(anchor).is_some()
    }

    /// The tick runs only while this holds: a card may open, may close, or is shown (to see
    /// it is still drawn).
    pub fn waiting(&self) -> bool {
        self.shown.is_some()
            || self.left.is_some()
            || self.on.as_ref().is_some_and(|(a, _, _)| !self.shown_at(a))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// A tick after a view that drew the shown card.
    fn tick(c: &mut ChatCard, now: Instant) {
        c.viewed();
        c.drawn();
        c.tick(now, true, |_| true);
    }

    fn enter(c: &mut ChatCard, anchor: &str, now: Instant) {
        c.update(
            Msg::Enter {
                anchor: anchor.into(),
                id: format!("u-{anchor}"),
            },
            now,
        );
    }

    #[test]
    fn the_card_opens_after_a_rest_and_goes_after_the_pointer_leaves() {
        let t0 = Instant::now();
        let mut c = ChatCard::default();
        enter(&mut c, "a", t0);
        tick(&mut c, t0 + Duration::from_millis(300));
        assert_eq!(c.at("a"), None, "not yet");
        assert!(c.waiting());
        tick(&mut c, t0 + CardHover::REST);
        assert_eq!(c.at("a"), Some("u-a"));
        assert!(c.waiting(), "a shown card is checked for being drawn");
        let t1 = t0 + Duration::from_secs(2);
        c.update(Msg::Exit("a".into()), t1);
        tick(&mut c, t1 + Duration::from_millis(100));
        assert_eq!(
            c.at("a"),
            Some("u-a"),
            "the grace lets the pointer reach the card"
        );
        tick(&mut c, t1 + CardHover::GRACE);
        assert_eq!(c.at("a"), None);
        assert!(!c.waiting());
    }

    #[test]
    fn the_card_stays_while_the_pointer_is_on_it() {
        let t0 = Instant::now();
        let mut c = ChatCard::default();
        enter(&mut c, "a", t0);
        tick(&mut c, t0 + CardHover::REST);
        let t1 = t0 + Duration::from_secs(1);
        c.update(Msg::Exit("a".into()), t1);
        c.update(Msg::OverCard(true), t1 + Duration::from_millis(50));
        tick(&mut c, t1 + Duration::from_secs(5));
        assert_eq!(c.at("a"), Some("u-a"));
        let t2 = t1 + Duration::from_secs(6);
        c.update(Msg::OverCard(false), t2);
        tick(&mut c, t2 + CardHover::GRACE);
        assert_eq!(c.at("a"), None);
    }

    #[test]
    fn coming_back_to_the_anchor_keeps_the_card() {
        let t0 = Instant::now();
        let mut c = ChatCard::default();
        enter(&mut c, "a", t0);
        tick(&mut c, t0 + CardHover::REST);
        let t1 = t0 + Duration::from_secs(1);
        c.update(Msg::Exit("a".into()), t1);
        enter(&mut c, "a", t1 + Duration::from_millis(100));
        tick(&mut c, t1 + Duration::from_secs(1));
        assert_eq!(c.at("a"), Some("u-a"));
    }

    #[test]
    fn moving_to_another_person_swaps_the_card() {
        let t0 = Instant::now();
        let mut c = ChatCard::default();
        enter(&mut c, "a", t0);
        tick(&mut c, t0 + CardHover::REST);
        let t1 = t0 + Duration::from_secs(1);
        // The enter can come before the exit.
        enter(&mut c, "b", t1);
        c.update(Msg::Exit("a".into()), t1);
        assert_eq!(c.on.as_ref().map(|(a, _, _)| a.as_str()), Some("b"));
        tick(&mut c, t1 + CardHover::GRACE);
        assert_eq!(c.at("a"), None, "the old card goes");
        tick(&mut c, t1 + CardHover::REST);
        assert_eq!(c.at("b"), Some("u-b"), "the new one comes");
    }

    #[test]
    fn closing_forgets_everything() {
        let t0 = Instant::now();
        let mut c = ChatCard::default();
        enter(&mut c, "a", t0);
        tick(&mut c, t0 + CardHover::REST);
        c.update(Msg::OverCard(true), t0 + CardHover::REST);
        c.update(Msg::Close, t0 + CardHover::REST);
        assert!(c.shown.is_none() && c.on.is_none() && !c.over_card && !c.waiting());
    }

    #[test]
    fn a_card_no_longer_drawn_closes() {
        let t0 = Instant::now();
        let mut c = ChatCard::default();
        enter(&mut c, "a", t0);
        tick(&mut c, t0 + CardHover::REST);
        tick(&mut c, t0 + Duration::from_secs(1));
        assert_eq!(c.at("a"), Some("u-a"));
        // Its anchor went (a row filtered out): no exit, and the view did not draw it.
        c.viewed();
        c.tick(t0 + Duration::from_secs(2), true, |_| true);
        assert_eq!(c.at("a"), None);
        assert!(!c.waiting());
    }

    #[test]
    fn no_card_opens_while_a_menu_is_open() {
        let t0 = Instant::now();
        let mut c = ChatCard::default();
        enter(&mut c, "a", t0);
        c.tick(t0 + CardHover::REST, false, |_| true);
        assert_eq!(c.at("a"), None);
        tick(&mut c, t0 + Duration::from_secs(1));
        assert_eq!(c.at("a"), Some("u-a"), "it opens once the menu closed");
    }

    #[test]
    fn two_ticks_without_a_view_between_keep_the_card() {
        let t0 = Instant::now();
        let mut c = ChatCard::default();
        enter(&mut c, "a", t0);
        tick(&mut c, t0 + CardHover::REST);
        c.tick(t0 + Duration::from_secs(1), true, |_| true);
        assert_eq!(c.at("a"), Some("u-a"));
    }

    #[test]
    fn two_ticks_at_the_opening_without_a_view_between_keep_the_card() {
        let t0 = Instant::now();
        let mut c = ChatCard::default();
        enter(&mut c, "a", t0);
        c.viewed();
        c.tick(t0 + CardHover::REST, true, |_| true);
        c.tick(
            t0 + CardHover::REST + Duration::from_millis(100),
            true,
            |_| true,
        );
        assert_eq!(c.at("a"), Some("u-a"));
    }

    #[test]
    fn someone_with_no_card_opens_none_and_stops_the_tick() {
        let t0 = Instant::now();
        let mut c = ChatCard::default();
        enter(&mut c, "a", t0);
        c.tick(t0 + CardHover::REST, true, |_| false);
        assert_eq!(c.at("a"), None);
        assert!(!c.waiting() && c.tracks("a"));
    }

    #[test]
    fn a_dismissed_card_stays_closed_until_the_pointer_leaves() {
        let t0 = Instant::now();
        let mut c = ChatCard::default();
        enter(&mut c, "a", t0);
        tick(&mut c, t0 + CardHover::REST);
        c.update(Msg::Close, t0 + Duration::from_secs(1));
        c.update(Msg::Close, t0 + Duration::from_secs(1));
        enter(&mut c, "a", t0 + Duration::from_secs(1));
        assert!(c.tracks("a"));
        tick(&mut c, t0 + Duration::from_secs(3));
        assert_eq!(c.at("a"), None);
        c.update(Msg::Exit("a".into()), t0 + Duration::from_secs(4));
        enter(&mut c, "a", t0 + Duration::from_secs(5));
        tick(&mut c, t0 + Duration::from_secs(6));
        assert_eq!(c.at("a"), Some("u-a"));
    }
}
