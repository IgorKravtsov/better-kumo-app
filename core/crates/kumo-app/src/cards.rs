//! Message cards: the official app's notification at the top right when someone writes to you,
//! with the sender, a one-line preview, Reply and Go to; and a card for each nudge, with Message
//! and Go to, that stays until you close it. The state machine lives here, apart from the view,
//! so it can be tested without a window.

use std::time::Duration;

use iced::animation::Animation;
use iced::widget::text_editor;
use kumo_core::chat::MessageRow;
use kumo_core::space::SessionChat;
use web_time::Instant;

use crate::anim;

/// At most this many message cards at once; the oldest leaves for a new one. Nudges do not
/// count: each stays until closed.
pub const MAX: usize = 3;
/// A flood of nudges (a script, a server bug) stops piling up here: the oldest leaves.
pub const MAX_NUDGES: usize = 200;
const PREVIEW_CHARS: usize = 160;

/// Where a card's message was written, and where Reply sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A direct message, group or channel (Sendbird), and the thread when it is a reply in one.
    Chat {
        channel_url: String,
        parent_id: Option<i64>,
    },
    /// The Floor's Public or Nearby chat, and where you were when it arrived: Floor chat goes
    /// to whoever is around you when you send, so a reply is only sent from the same place.
    Floor {
        chat: SessionChat,
        space: String,
        floor: Option<String>,
        /// Who wrote it (census key): a Nearby reply needs them still in earshot.
        sender: String,
    },
    /// Someone nudged you: Message opens the direct conversation with `uid` (their chat user
    /// id); Go to walks to them (`Note::person_key`).
    Nudge { uid: String },
    /// The finished-recording message: opens it in Settings → Recordings. `channel` is your
    /// notes, where it came, marked read once it is seen here.
    Recording { id: String, channel: String },
}

impl Target {
    pub fn is_nudge(&self) -> bool {
        matches!(self, Target::Nudge { .. })
    }
}

impl Note {
    /// Who nudged: the chat user id, which outlives a census key (a new one after a re-join).
    fn nudger(&self) -> Option<&str> {
        match &self.target {
            Target::Nudge { uid } if !uid.is_empty() => Some(uid),
            Target::Nudge { .. } => Some(&self.sender_id),
            _ => None,
        }
    }

    /// The census key to walk to now: the nudger's current one when they re-joined since.
    pub fn person_key(&self, office: &kumo_core::space::SpaceState) -> String {
        match &self.target {
            // The key from the nudge is usually still theirs; the scan is for after a re-join.
            Target::Nudge { uid } if !uid.is_empty() => office
                .person(&self.sender_id)
                .filter(|p| p.uid == *uid)
                .or_else(|| office.person_by_uid(uid))
                .map_or_else(|| self.sender_id.clone(), |p| p.key.clone()),
            _ => self.sender_id.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub target: Target,
    pub sender_id: String,
    pub sender_name: String,
    pub avatar_url: String,
    /// The conversation's name, for a group or channel; `None` for a direct message.
    pub place: Option<String>,
    pub preview: String,
}

pub struct Card {
    pub id: u64,
    pub note: Note,
    /// When the card was shown, or last left by the pointer: its time counts from here.
    pub since: Instant,
    pub anim: Animation<bool>,
    pub hovered: bool,
    /// The reply being typed: the card stays open while there is one.
    pub reply: Option<text_editor::Content>,
    history: crate::undo::History,
    /// A reaction's card replaces only another reaction's, never a message's.
    reaction: bool,
    /// Its entries in the notification center (one per message it showed), read once the
    /// card is clicked or closed.
    entries: Vec<u64>,
}

impl Card {
    pub fn is_reaction(&self) -> bool {
        self.reaction
    }

    pub fn open(&self) -> bool {
        self.anim.value()
    }

    fn counts_toward_max(&self) -> bool {
        self.open() && !self.note.target.is_nudge()
    }

    fn held(&self) -> bool {
        self.hovered || self.reply.is_some() || self.note.target.is_nudge()
    }
}

/// What the card's buttons and fields ask for.
#[derive(Debug, Clone)]
pub enum Msg {
    Open(u64),
    Dismiss(u64),
    Hover(u64, bool),
    Reply(u64),
    Edit(u64, text_editor::Action),
    Step(u64, crate::undo::Step),
    /// Enter in the reply field.
    Send(u64),
    /// Escape in the reply field.
    Cancel(u64),
    GoTo(u64),
    /// A nudge's Message: the direct conversation with whoever nudged you.
    Message(u64),
    /// Closes every nudge card.
    DismissNudges,
}

/// Whether "Go to" can walk to the sender: they are on a Floor of this office (not you).
pub fn can_go_to(office: &kumo_core::space::SpaceState, sender_id: &str) -> bool {
    !sender_id.is_empty()
        && office
            .join_person_op(sender_id, office.map.current_floor_id())
            .is_some()
}

/// Floor chat has no thread or channel to answer in privately, so a private line gets no Reply;
/// a nudge has Message instead.
pub fn can_reply(target: &Target) -> bool {
    !matches!(
        target,
        Target::Floor {
            chat: SessionChat::Private,
            ..
        } | Target::Nudge { .. }
            | Target::Recording { .. }
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub target: Target,
    pub text: String,
}

#[derive(Default)]
pub struct Cards {
    /// Newest first.
    pub list: Vec<Card>,
    next: u64,
}

impl Cards {
    /// Shows a card on top. A new message in a conversation that already has a card of the same
    /// kind replaces that card's text, unless a reply is being typed in it. Every nudge gets a card of its own.
    pub fn push(&mut self, note: Note, now: Instant) -> u64 {
        self.push_kind(note, now, false)
    }

    pub fn push_reaction(&mut self, note: Note, now: Instant) -> u64 {
        self.push_kind(note, now, true)
    }

    fn push_kind(&mut self, note: Note, now: Instant, reaction: bool) -> u64 {
        if !note.target.is_nudge()
            && let Some(i) = self.list.iter().position(|c| {
                c.open()
                    && c.reply.is_none()
                    && c.reaction == reaction
                    && c.note.target == note.target
            })
        {
            let mut card = self.list.remove(i);
            card.note = note;
            card.since = now;
            let id = card.id;
            self.list.insert(0, card);
            return id;
        }
        self.next += 1;
        self.list.insert(
            0,
            Card {
                id: self.next,
                note,
                since: now,
                anim: anim::toggle(false, anim::QUICK).go(true, now),
                hovered: false,
                reply: None,
                history: crate::undo::History::default(),
                reaction,
                entries: Vec::new(),
            },
        );
        let mut open = self.list.iter().filter(|c| c.counts_toward_max()).count();
        for card in self.list.iter_mut().rev() {
            if open <= MAX {
                break;
            }
            if card.counts_toward_max() && card.reply.is_none() {
                card.anim.go_mut(false, now);
                open -= 1;
            }
        }
        let mut nudges = self.nudges();
        for card in self.list.iter_mut().rev() {
            if nudges <= MAX_NUDGES {
                break;
            }
            if card.open() && card.note.target.is_nudge() {
                card.anim.go_mut(false, now);
                nudges -= 1;
            }
        }
        self.next
    }

    pub fn get(&self, id: u64) -> Option<&Card> {
        self.list.iter().find(|c| c.id == id)
    }

    fn get_mut(&mut self, id: u64) -> Option<&mut Card> {
        self.list.iter_mut().find(|c| c.id == id)
    }

    pub fn link(&mut self, id: u64, entry: Option<u64>) {
        if let (Some(card), Some(entry)) = (self.get_mut(id), entry)
            && !card.entries.contains(&entry)
        {
            card.entries.push(entry);
        }
    }

    pub fn entries(&self, id: u64) -> &[u64] {
        self.get(id).map_or(&[], |c| &c.entries)
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Whether the tick must keep running: a card is leaving, or (`timed`) a message card can
    /// time out.
    pub fn expiring(&self, timed: bool) -> bool {
        self.list
            .iter()
            .any(|c| !c.open() || (timed && !c.note.target.is_nudge()))
    }

    /// Cards left alone for `ttl` start to leave.
    pub fn tick(&mut self, now: Instant, ttl: Option<Duration>) {
        let Some(ttl) = ttl else {
            return;
        };
        for card in &mut self.list {
            if card.open() && !card.held() && now.saturating_duration_since(card.since) >= ttl {
                card.anim.go_mut(false, now);
            }
        }
    }

    /// Drops the cards that finished leaving.
    pub fn sweep(&mut self, now: Instant) {
        self.list.retain(|c| c.open() || c.anim.is_animating(now));
    }

    /// Every card's time starts again from `now`.
    pub fn restart(&mut self, now: Instant) {
        for card in &mut self.list {
            card.since = now;
        }
    }

    pub fn animating(&self, now: Instant) -> bool {
        self.list.iter().any(|c| c.anim.is_animating(now))
    }

    /// The pointer over a card holds it; once it leaves, the card gets its full time again.
    pub fn hover(&mut self, id: u64, hovered: bool, now: Instant) {
        if let Some(card) = self.get_mut(id) {
            if card.hovered && !hovered {
                card.since = now;
            }
            card.hovered = hovered;
        }
    }

    pub fn dismiss(&mut self, id: u64, now: Instant) {
        if let Some(card) = self.get_mut(id) {
            card.reply = None;
            card.anim.go_mut(false, now);
        }
    }

    /// Closes the nudge cards: all of them, or the ones from the same person as card `like`.
    /// Returns their notification-center entries.
    pub fn dismiss_nudges(&mut self, like: Option<u64>, now: Instant) -> Vec<u64> {
        let who = like.and_then(|id| Some(self.get(id)?.note.nudger()?.to_owned()));
        if like.is_some() && who.is_none() {
            return Vec::new();
        }
        let mut entries = Vec::new();
        for card in &mut self.list {
            if card.open()
                && card.note.target.is_nudge()
                && who.as_deref().is_none_or(|w| card.note.nudger() == Some(w))
            {
                card.anim.go_mut(false, now);
                entries.extend_from_slice(&card.entries);
            }
        }
        entries
    }

    pub fn nudges(&self) -> usize {
        self.list
            .iter()
            .filter(|c| c.open() && c.note.target.is_nudge())
            .count()
    }

    /// One reply at a time: the field closes on any other card, so at most one card is held
    /// open past [`MAX`].
    pub fn start_reply(&mut self, id: u64) -> bool {
        if !self.get(id).is_some_and(Card::open) {
            return false;
        }
        for card in &mut self.list {
            if card.id == id {
                if card.reply.is_none() {
                    card.history = crate::undo::History::default();
                }
                card.reply.get_or_insert_with(text_editor::Content::new);
            } else {
                card.reply = None;
            }
        }
        true
    }

    pub fn edit_reply(&mut self, id: u64, action: text_editor::Action) {
        if let Some(card) = self.get_mut(id)
            && let Some(reply) = card.reply.as_mut()
        {
            card.history.perform(reply, action);
        }
    }

    pub fn step_reply(&mut self, id: u64, step: crate::undo::Step) {
        if let Some(card) = self.get_mut(id)
            && let Some(reply) = card.reply.as_mut()
        {
            card.history.step(reply, step);
        }
    }

    /// Enter: the reply to send, and the card closes. Nothing for an empty reply.
    pub fn submit(&mut self, id: u64, now: Instant) -> Option<Reply> {
        let card = self.get_mut(id)?;
        let text = card.reply.as_ref()?.text().trim().to_string();
        if text.is_empty() {
            return None;
        }
        let target = card.note.target.clone();
        self.dismiss(id, now);
        Some(Reply { target, text })
    }

    /// The card whose reply field is open, newest first.
    #[cfg(test)]
    fn replying(&self) -> Option<u64> {
        self.list
            .iter()
            .find(|c| c.open() && c.reply.is_some())
            .map(|c| c.id)
    }

    /// Closes the cards of a conversation you just opened.
    pub fn seen(&mut self, target: &Target, now: Instant) {
        for card in &mut self.list {
            let same = match (&card.note.target, target) {
                (Target::Chat { channel_url: a, .. }, Target::Chat { channel_url: b, .. }) => {
                    a == b
                }
                (Target::Floor { chat: a, .. }, Target::Floor { chat: b, .. }) => a == b,
                _ => false,
            };
            if same && card.open() && card.reply.is_none() {
                card.anim.go_mut(false, now);
            }
        }
    }

    /// Closes the cards of Floor chat `chat` (Nearby or Public) and the private ones, which it
    /// shows too.
    pub fn seen_floor(&mut self, chat: SessionChat, now: Instant) {
        for chat in [chat, SessionChat::Private] {
            let target = Target::Floor {
                chat,
                space: String::new(),
                floor: None,
                sender: String::new(),
            };
            self.seen(&target, now);
        }
    }

    pub fn clear(&mut self) {
        self.list.clear();
    }
}

/// One line of readable text from a message: mentions as `@Name`, Markdown without its marks,
/// GIFs as "GIF", files as "📎 name", whitespace folded, long text cut with "…".
pub fn preview(
    text: &str,
    file: Option<&MessageRow>,
    name_of: impl Fn(&str) -> Option<String>,
) -> String {
    let text = kumo_core::chat::mention_text(text, name_of);
    let parsed = kumo_core::chat::markdown::parse(&text);
    let mut plain = String::new();
    for inline in &parsed.inlines {
        match inline {
            kumo_core::chat::markdown::Inline::Text { text, .. }
            | kumo_core::chat::markdown::Inline::Link { text, .. } => plain.push_str(text),
            kumo_core::chat::markdown::Inline::Mention { kind, .. } => {
                plain.push('@');
                plain.push_str(kind);
            }
        }
    }
    let mut line = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        line = match file {
            Some(f) if f.file_type == "image/gif" => "GIF".into(),
            Some(f) if f.file_type.starts_with("image/") => "📷 Photo".into(),
            Some(f) if f.file_type.starts_with("video/") => "🎬 Video".into(),
            Some(f) if !f.file_name.is_empty() => format!("📎 {}", f.file_name),
            _ => "📎 File".into(),
        };
    }
    if line.chars().count() > PREVIEW_CHARS {
        line = line
            .chars()
            .take(PREVIEW_CHARS - 1)
            .collect::<String>()
            .trim_end()
            .to_string();
        line.push('…');
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    const TTL: Duration = Duration::from_secs(8);

    fn floor_target(chat: SessionChat) -> Target {
        Target::Floor {
            chat,
            space: "acme".into(),
            floor: Some("f1".into()),
            sender: "c-amy".into(),
        }
    }

    fn note(url: &str, text: &str) -> Note {
        Note {
            target: Target::Chat {
                channel_url: url.into(),
                parent_id: None,
            },
            sender_id: "a".into(),
            sender_name: "Avery".into(),
            avatar_url: String::new(),
            place: None,
            preview: text.into(),
        }
    }

    fn type_reply(cards: &mut Cards, id: u64, text: &str) {
        if let Some(card) = cards.get_mut(id) {
            card.reply = Some(text_editor::Content::with_text(text));
        }
    }

    fn open_ids(cards: &Cards) -> Vec<u64> {
        cards
            .list
            .iter()
            .filter(|c| c.open())
            .map(|c| c.id)
            .collect()
    }

    #[test]
    fn a_reaction_never_replaces_a_message_and_the_other_way_round() {
        let now = Instant::now();
        let mut cards = Cards::default();
        let message = cards.push(note("c", "Can you call me?"), now);
        let reaction = cards.push_reaction(note("c", "Reacted 👍"), now);
        assert_ne!(message, reaction);
        assert_eq!(cards.push_reaction(note("c", "Reacted 🎉"), now), reaction);
        assert_eq!(cards.push(note("c", "Now?"), now), message);
        assert_eq!(cards.get(reaction).unwrap().note.preview, "Reacted 🎉");
    }

    #[test]
    fn newest_is_on_top_and_at_most_three_stay() {
        let now = Instant::now();
        let mut cards = Cards::default();
        let ids: Vec<u64> = (0..4)
            .map(|i| cards.push(note(&format!("c{i}"), "hi"), now))
            .collect();
        assert_eq!(open_ids(&cards), vec![ids[3], ids[2], ids[1]]);
        // The fourth from the top is leaving, then gone.
        assert!(!cards.get(ids[0]).unwrap().open());
        cards.sweep(now + Duration::from_secs(1));
        assert!(cards.get(ids[0]).is_none());
    }

    #[test]
    fn a_new_message_in_the_same_conversation_updates_its_card() {
        let now = Instant::now();
        let mut cards = Cards::default();
        let first = cards.push(note("dm", "one"), now);
        cards.push(note("other", "x"), now);
        let again = cards.push(note("dm", "two"), now + Duration::from_secs(3));
        assert_eq!(first, again);
        assert_eq!(open_ids(&cards)[0], first);
        assert_eq!(cards.get(first).unwrap().note.preview, "two");
        assert_eq!(cards.list.len(), 2);
    }

    #[test]
    fn cards_leave_after_a_while_unless_hovered_or_replying() {
        let t0 = Instant::now();
        let mut cards = Cards::default();
        let idle = cards.push(note("a", "x"), t0);
        let hovered = cards.push(note("b", "x"), t0);
        let replying = cards.push(note("c", "x"), t0);
        cards.hover(hovered, true, t0);
        assert!(cards.start_reply(replying));
        cards.tick(t0 + TTL - Duration::from_millis(1), Some(TTL));
        assert_eq!(open_ids(&cards).len(), 3);
        let late = t0 + TTL + Duration::from_secs(5);
        cards.tick(late, Some(TTL));
        assert!(!cards.get(idle).unwrap().open());
        assert!(cards.get(hovered).unwrap().open());
        assert!(cards.get(replying).unwrap().open());
        // Leaving the card restarts its time.
        cards.hover(hovered, false, late);
        cards.tick(late + TTL - Duration::from_millis(1), Some(TTL));
        assert!(cards.get(hovered).unwrap().open());
        cards.tick(late + TTL, Some(TTL));
        assert!(!cards.get(hovered).unwrap().open());
        assert!(cards.get(replying).unwrap().open());
    }

    #[test]
    fn without_a_time_cards_stay_until_closed() {
        let t0 = Instant::now();
        let mut cards = Cards::default();
        let id = cards.push(note("a", "x"), t0);
        cards.tick(t0 + Duration::from_secs(24 * 60 * 60), None);
        assert!(cards.get(id).unwrap().open());
        cards.dismiss(id, t0);
        assert!(!cards.get(id).unwrap().open());
    }

    #[test]
    fn one_reply_at_a_time_keeps_the_stack_bounded() {
        let now = Instant::now();
        let mut cards = Cards::default();
        let ids: Vec<u64> = (0..MAX)
            .map(|n| {
                cards.push(
                    Note {
                        target: Target::Chat {
                            channel_url: format!("c{n}"),
                            parent_id: None,
                        },
                        ..note("", "")
                    },
                    now,
                )
            })
            .collect();
        for id in &ids {
            assert!(cards.start_reply(*id));
        }
        assert_eq!(
            cards.list.iter().filter(|c| c.reply.is_some()).count(),
            1,
            "starting a reply closes the others"
        );
        cards.push(
            Note {
                target: Target::Chat {
                    channel_url: "new".into(),
                    parent_id: None,
                },
                ..note("", "")
            },
            now,
        );
        assert!(cards.list.iter().filter(|c| c.open()).count() <= MAX);
    }

    #[test]
    fn a_reply_on_the_oldest_card_still_leaves_three_open() {
        let now = Instant::now();
        let mut cards = Cards::default();
        let push = |cards: &mut Cards, n: usize| {
            cards.push(
                Note {
                    target: Target::Chat {
                        channel_url: format!("c{n}"),
                        parent_id: None,
                    },
                    ..note("", "")
                },
                now,
            )
        };
        let oldest = push(&mut cards, 0);
        push(&mut cards, 1);
        push(&mut cards, 2);
        assert!(cards.start_reply(oldest));
        push(&mut cards, 3);
        let open: Vec<u64> = cards
            .list
            .iter()
            .filter(|c| c.open())
            .map(|c| c.id)
            .collect();
        assert_eq!(open.len(), MAX, "{open:?}");
        assert!(open.contains(&oldest), "the reply stays");
    }

    #[test]
    fn submitting_a_reply_hands_it_over_and_closes_the_card() {
        let now = Instant::now();
        let mut cards = Cards::default();
        let id = cards.push(
            Note {
                target: Target::Chat {
                    channel_url: "group".into(),
                    parent_id: Some(7),
                },
                ..note("", "")
            },
            now,
        );
        assert_eq!(cards.submit(id, now), None, "no reply field yet");
        cards.start_reply(id);
        assert_eq!(cards.replying(), Some(id));
        type_reply(&mut cards, id, "   ");
        assert_eq!(cards.submit(id, now), None, "an empty reply is not sent");
        assert!(cards.get(id).unwrap().open());
        type_reply(&mut cards, id, "  on my way \n");
        assert_eq!(
            cards.submit(id, now),
            Some(Reply {
                target: Target::Chat {
                    channel_url: "group".into(),
                    parent_id: Some(7),
                },
                text: "on my way".into(),
            })
        );
        assert!(!cards.get(id).unwrap().open());
        assert_eq!(cards.replying(), None);
        assert_eq!(cards.submit(id, now), None, "sent once");
    }

    #[test]
    fn escape_cancels_the_reply_and_closes_the_card() {
        let now = Instant::now();
        let mut cards = Cards::default();
        let id = cards.push(note("dm", "x"), now);
        cards.start_reply(id);
        cards.edit_reply(
            id,
            text_editor::Action::Edit(text_editor::Edit::Insert('d')),
        );
        assert_eq!(cards.get(id).unwrap().reply.as_ref().unwrap().text(), "d");
        cards.dismiss(id, now);
        assert!(!cards.get(id).unwrap().open());
        assert_eq!(cards.replying(), None);
    }

    #[test]
    fn a_card_being_replied_to_is_not_pushed_out_or_replaced() {
        let now = Instant::now();
        let mut cards = Cards::default();
        let id = cards.push(note("dm", "one"), now);
        cards.start_reply(id);
        let newer = cards.push(note("dm", "two"), now);
        assert_ne!(id, newer);
        for i in 0..4 {
            cards.push(note(&format!("x{i}"), "x"), now);
        }
        assert!(cards.get(id).unwrap().open());
        assert_eq!(cards.get(id).unwrap().note.preview, "one");
    }

    #[test]
    fn opening_the_conversation_closes_its_cards() {
        let now = Instant::now();
        let mut cards = Cards::default();
        let thread = cards.push(
            Note {
                target: Target::Chat {
                    channel_url: "dm".into(),
                    parent_id: Some(3),
                },
                ..note("", "")
            },
            now,
        );
        let other = cards.push(note("other", "x"), now);
        cards.seen(
            &Target::Chat {
                channel_url: "dm".into(),
                parent_id: None,
            },
            now,
        );
        assert!(!cards.get(thread).unwrap().open());
        assert!(cards.get(other).unwrap().open());
    }

    #[test]
    fn a_card_keeps_the_entries_it_showed() {
        let mut cards = Cards::default();
        let now = Instant::now();
        let dm = cards.push(note("dm", "one"), now);
        cards.link(dm, Some(1));
        // The next message in it takes the same card.
        assert_eq!(cards.push(note("dm", "two"), now), dm);
        cards.link(dm, Some(2));
        cards.link(dm, Some(2));
        cards.link(dm, None);
        assert_eq!(cards.entries(dm), [1, 2]);
        assert!(cards.entries(dm + 1).is_empty());

        let amy = cards.push(nudge("amy"), now);
        cards.link(amy, Some(3));
        let again = cards.push(nudge("amy"), now);
        cards.link(again, Some(4));
        let ben = cards.push(nudge("ben"), now);
        cards.link(ben, Some(5));
        assert_eq!(cards.dismiss_nudges(Some(amy), now), [4, 3]);
    }

    fn nudge(sender: &str) -> Note {
        Note {
            target: Target::Nudge {
                uid: format!("uid-{sender}"),
            },
            sender_id: sender.into(),
            sender_name: "Avery".into(),
            avatar_url: String::new(),
            place: None,
            preview: "Nudged you".into(),
        }
    }

    #[test]
    fn every_nudge_gets_a_card_that_stays_until_closed() {
        let t0 = Instant::now();
        let mut cards = Cards::default();
        let ids: Vec<u64> = (0..10).map(|_| cards.push(nudge("amy"), t0)).collect();
        // Messages after them do not push them out.
        for i in 0..5 {
            cards.push(note(&format!("c{i}"), "x"), t0);
        }
        assert_eq!(cards.nudges(), 10);
        assert_eq!(open_ids(&cards).len(), 10 + MAX);
        assert!(cards.expiring(true), "messages still open");
        // Pushed out by the time, the messages finish leaving; the nudges keep no tick going.
        cards.tick(t0 + TTL, Some(TTL));
        cards.sweep(t0 + TTL + Duration::from_secs(1));
        assert!(!cards.expiring(true));
        let late = t0 + Duration::from_secs(24 * 60 * 60);
        cards.tick(late, Some(TTL));
        assert_eq!(
            open_ids(&cards),
            ids.iter().rev().copied().collect::<Vec<_>>()
        );
        cards.dismiss(ids[0], late);
        assert_eq!(cards.nudges(), 9);
    }

    #[test]
    fn nudges_close_per_person_or_all_at_once() {
        let now = Instant::now();
        let mut cards = Cards::default();
        cards.push(nudge("amy"), now);
        // Amy again after a re-join: a new census key, the same chat user.
        let amy = cards.push(
            Note {
                sender_id: "amy-rejoined".into(),
                ..nudge("amy")
            },
            now,
        );
        let ben = cards.push(nudge("ben"), now);
        cards.link(ben, Some(7));
        let msg = cards.push(note("dm", "x"), now);
        cards.dismiss_nudges(Some(amy), now);
        assert_eq!(open_ids(&cards), vec![msg, ben]);
        assert_eq!(cards.dismiss_nudges(None, now), [7]);
        assert_eq!(open_ids(&cards), vec![msg]);
        assert!(cards.dismiss_nudges(None, now).is_empty());
        assert!(!can_reply(&nudge("amy").target));
    }

    #[test]
    fn nudges_pile_up_to_a_bound_and_keep_a_reply_open() {
        let now = Instant::now();
        let mut cards = Cards::default();
        let replying = cards.push(note("dm", "x"), now);
        cards.start_reply(replying);
        let first = cards.push(nudge("amy"), now);
        for i in 0..MAX_NUDGES {
            cards.push(nudge("amy"), now);
            cards.push(note(&format!("c{i}"), "x"), now);
        }
        assert_eq!(cards.nudges(), MAX_NUDGES);
        assert!(!cards.get(first).unwrap().open(), "the oldest nudge left");
        assert!(cards.get(replying).unwrap().open());
        assert_eq!(
            cards.list.iter().filter(|c| c.counts_toward_max()).count(),
            MAX
        );
    }

    #[test]
    fn go_to_is_offered_only_for_people_on_a_floor() {
        let office = crate::demo::load(std::path::Path::new(crate::demo::BUILTIN));
        assert!(can_go_to(&office, "amy"));
        assert!(!can_go_to(&office, crate::demo::SELF_ID), "not yourself");
        assert!(!can_go_to(&office, "someone-not-here"));
        assert!(!can_go_to(&office, ""));
    }

    #[test]
    fn private_floor_lines_get_no_reply() {
        assert!(can_reply(&floor_target(SessionChat::Public)));
        assert!(can_reply(&floor_target(SessionChat::Nearby)));
        assert!(!can_reply(&floor_target(SessionChat::Private)));
        assert!(can_reply(&note("dm", "").target));
    }

    fn file(kind: &str, name: &str) -> MessageRow {
        MessageRow {
            channel_url: String::new(),
            id: 1,
            state: kumo_core::chat::MessageState::Sent,
            kind: "FILE".into(),
            created_at: 0,
            updated_at: 0,
            sender_id: String::new(),
            sender_name: String::new(),
            sender_avatar: String::new(),
            text: String::new(),
            parent_id: 0,
            reply_count: 0,
            reactions: Vec::new(),
            file_url: String::new(),
            file_name: name.into(),
            file_type: kind.into(),
        }
    }

    #[test]
    fn previews_read_as_plain_text() {
        let none = |_: &str| None;
        assert_eq!(
            preview("**Ship** it _today_,\n`cargo` ~~now~~", None, none),
            "Ship it today, cargo now"
        );
        assert_eq!(
            preview(
                "hey @mention(type=user&id=u1&name=Sam%20Okafor) look",
                None,
                |id: &str| (id == "u1").then(|| "Sam O.".to_string())
            ),
            "hey @Sam O. look"
        );
        assert_eq!(
            preview("@mention(type=here) standup", None, none),
            "@here standup"
        );
        assert_eq!(
            preview("![party](https://media.giphy.com/x.gif)", None, none),
            "GIF"
        );
        assert_eq!(
            preview("see [the doc](https://example.com/d)", None, none),
            "see the doc"
        );
        assert_eq!(preview("", Some(&file("image/gif", "a.gif")), none), "GIF");
        assert_eq!(
            preview("", Some(&file("image/png", "a.png")), none),
            "📷 Photo"
        );
        assert_eq!(
            preview("", Some(&file("application/pdf", "Plan.pdf")), none),
            "📎 Plan.pdf"
        );
        assert_eq!(preview("  ", None, none), "📎 File");
        let long = preview(&"word ".repeat(100), None, none);
        assert!(long.ends_with('…'));
        assert_eq!(long.chars().count(), PREVIEW_CHARS);
    }
}
