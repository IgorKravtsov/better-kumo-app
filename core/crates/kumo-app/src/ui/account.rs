//! Settings sections for the account work (`crate::account`): Profile, Calendar, Invite
//! people and Space (admins), and the photo crop dialog. Same rows and cards as the rest of
//! Settings.

use iced::widget::{
    Space, button, column, container, image, pick_list, row, slider, text, text_input,
};
use iced::{Alignment, Element, Length};
use kumo_core::admin::{self, InviteExpiry, Privacy};

use crate::account::{Crop, Msg, PREVIEW_SIDE, PlaceKind};
use crate::app::{App, Main, Message};
use crate::icons::Icon;
use crate::theme::{self, t};
use crate::ui::motion;
use crate::ui::settings::{section, setting_row};
use crate::ui::widgets::{avatar, heading, icon_label, label, muted, subtle};

fn input<'a>(
    placeholder: &'a str,
    value: &'a str,
    on: impl Fn(String) -> Msg + 'a,
) -> Element<'a, Message> {
    text_input(placeholder, value)
        .on_input(move |v| Message::Account(on(v)))
        .size(theme::TEXT)
        .padding([7, 10])
        .width(280)
        .style(theme::input)
        .into()
}

fn action<'a>(
    glyph: Icon,
    label: &'a str,
    msg: Option<Msg>,
    primary: bool,
) -> Element<'a, Message> {
    let color = if primary {
        theme::on(t().primary)
    } else {
        t().muted
    };
    button(icon_label(glyph, label, color))
        .padding([6, 10])
        .style(if primary {
            theme::primary
        } else {
            theme::outline
        })
        .on_press_maybe(msg.map(Message::Account))
        .into()
}

fn error_line(e: &Option<String>) -> Option<Element<'_, Message>> {
    e.as_ref()
        .map(|e| text(e).size(theme::TEXT_SM).color(t().destructive).into())
}

/// Name, job title, phone, about you and the photo, as the official app's profile.
pub fn profile_section<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let d = &m.account.profile;
    let me = m.office.me();
    let photo: Element<'a, Message> = match &m.account.photo {
        Some(h) => image(h.clone())
            .width(56)
            .height(56)
            .opacity(crate::theme::fade())
            .into(),
        None => avatar(
            &app.images,
            me.map(|p| p.avatar_url.as_str()).unwrap_or_default(),
            &d.name,
            56.0,
        ),
    };
    let id_card = container(
        row![
            photo,
            column![
                text(if d.name.is_empty() { "You" } else { &d.name })
                    .size(theme::TITLE)
                    .font(theme::SEMIBOLD),
                muted(if d.job.is_empty() {
                    "Drop a photo on this window, or choose one".to_string()
                } else {
                    d.job.clone()
                }),
            ]
            .spacing(2)
            .width(Length::Fill),
            action(Icon::Camera, "Change photo", Some(Msg::PickPhoto), false),
        ]
        .spacing(14)
        .align_y(Alignment::Center),
    )
    .padding([12, 16]);
    let about_hint = format!(
        "{}/{}",
        d.about.chars().count(),
        kumo_core::profile::ABOUT_MAX
    );
    let mut footer = row![].spacing(12).align_y(Alignment::Center);
    footer = footer.push(match error_line(&d.error) {
        Some(e) => container(e).width(Length::Fill),
        None => container(subtle(format!(
            "Job title, phone and about you are for {}",
            m.space.display_name
        )))
        .width(Length::Fill),
    });
    footer = footer.push(action(
        Icon::Check,
        if d.busy { "Saving…" } else { "Save" },
        (d.dirty() && !d.busy).then_some(Msg::SaveProfile),
        true,
    ));
    section(
        "Profile",
        "What colleagues see on your name tag and profile card.",
        vec![
            id_card.into(),
            setting_row(
                "Name",
                "Up to 24 characters",
                input("Your name", &d.name, Msg::Name),
            ),
            setting_row("Job title", "", input("", &d.job, Msg::Job)),
            setting_row(
                "Phone number",
                "",
                input("(555) 555-5555", &d.phone, Msg::Phone),
            ),
            setting_row("About you", about_hint, input("", &d.about, Msg::About)),
            container(footer).padding([10, 16]).into(),
        ],
    )
}

/// Whether a calendar is connected, and what Kumo does with it.
pub fn calendar_section<'a>(m: &'a Main) -> Element<'a, Message> {
    let c = &m.account.calendar;
    let (status, hint) = match c.connected {
        Some(true) => (
            format!(
                "Connected · {} event{} today",
                c.events.len(),
                if c.events.len() == 1 { "" } else { "s" }
            ),
            "Colleagues see when you are in a meeting and your day on your profile card. \
             Kumo reminds you five minutes before a meeting and takes you to its room.",
        ),
        Some(false) => (
            "No calendar connected".to_string(),
            "Connect Google Calendar or Outlook on kumospace.com (Profile → Connected \
             accounts); Kumo picks it up within five minutes.",
        ),
        None => ("Checking…".to_string(), ""),
    };
    let open = button(icon_label(Icon::Link, "kumospace.com", t().muted))
        .padding([6, 10])
        .style(theme::outline)
        .on_press(Message::OpenUrl("https://www.kumospace.com/profile".into()));
    section(
        "Calendar",
        "",
        vec![setting_row(
            "Your calendar",
            format!("{status}. {hint}"),
            open,
        )],
    )
}

/// Invite by email and invite links (members and up).
pub fn invite_section<'a>(m: &'a Main) -> Element<'a, Message> {
    let d = &m.account.admin;
    let mut email_hint = column![muted("Comma-separated. Your own email must be verified.")];
    if let Some(e) = error_line(&d.invite_error) {
        email_hint = email_hint.push(e);
    }
    let emails = container(
        column![
            row![
                column![label("Invite by email").font(theme::MEDIUM), email_hint]
                    .spacing(2)
                    .width(Length::Fill),
            ],
            row![
                text_input("name@company.com, …", &d.emails)
                    .on_input(|v| Message::Account(Msg::InviteEmails(v)))
                    .on_submit(Message::Account(Msg::SendInvites))
                    .size(theme::TEXT)
                    .padding([7, 10])
                    .style(theme::input),
                action(
                    Icon::Mail,
                    if d.inviting { "Sending…" } else { "Invite" },
                    (!d.emails.trim().is_empty() && !d.inviting).then_some(Msg::SendInvites),
                    true,
                ),
                action(
                    Icon::File,
                    "Upload .csv",
                    (!d.inviting).then_some(Msg::PickCsv),
                    false,
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(8),
    )
    .padding([12, 16]);
    let pick = |list: &'a [PlaceKind], chosen: PlaceKind| {
        pick_list(list, Some(chosen), |p| Message::Account(Msg::LinkPlace(p)))
            .text_size(theme::TEXT)
            .style(theme::pick)
            .menu_style(theme::pick_menu)
    };
    let places: &'static [PlaceKind] = if m.office.self_zone_id.is_some() {
        &PlaceKind::ALL
    } else {
        &PlaceKind::ALL[..2]
    };
    let mut link = column![
        column![
            label("Invite link").font(theme::MEDIUM),
            muted("Anyone with the link can ask to join; a link that never expires opens the space itself."),
        ]
        .spacing(2),
        row![
            pick(places, d.place),
            pick_list(&InviteExpiry::ALL[..], Some(d.expiry), |e| {
                Message::Account(Msg::LinkExpiry(e))
            })
            .text_size(theme::TEXT)
            .style(theme::pick)
            .menu_style(theme::pick_menu),
            Space::new().width(Length::Fill),
            action(
                Icon::Link,
                if d.linking { "Making…" } else { "Make link" },
                (!d.linking).then_some(Msg::MakeLink),
                false,
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(8);
    if let Some(url) = &d.link {
        link = link.push(
            row![
                text_input("", url)
                    .size(theme::TEXT)
                    .padding([7, 10])
                    .style(theme::input),
                action(Icon::Copy, "Copy", Some(Msg::CopyLink), true),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }
    section(
        "Invite people",
        "",
        vec![emails.into(), container(link).padding([12, 16]).into()],
    )
}

/// Settings and Privacy, for the space's owner and admins.
pub fn space_section<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let d = &m.account.admin;
    let s = &d.settings;
    let email = app.backend.session().and_then(|s| s.email);
    let mut kinds: Vec<Privacy> = d.loaded_choices(email.as_deref());
    if let Some(p) = d.was.filter(|p| !kinds.contains(p)) {
        kinds.push(p);
    }
    let switch = |on: bool, f: fn(bool) -> Msg| {
        motion::switch(on).on_toggle(move |v| Message::Account(f(v)))
    };
    let mut rows = vec![
        setting_row(
            "Space name",
            format!("kumospace.com/{}", m.space.name),
            input("Space name", &s.display_name, Msg::SpaceName),
        ),
        setting_row(
            "Description",
            "",
            input("What this space is for", &s.description, Msg::SpaceAbout),
        ),
        setting_row(
            "Who can enter",
            match s.privacy {
                Some(Privacy::EmailDomain) => {
                    "Only signed-in people with an address at your domain"
                }
                Some(Privacy::GuestList) => "Only signed-in people on the Guest List",
                Some(Privacy::Jwt | Privacy::Saml) => {
                    "Single sign-on; Kumospace sets it up (hello@kumospace.com)"
                }
                _ => "Others knock and wait for an admin",
            },
            pick_list(kinds, s.privacy, |p| Message::Account(Msg::SpacePrivacy(p)))
                .placeholder("—")
                .text_size(theme::TEXT)
                .width(280)
                .style(theme::pick)
                .menu_style(theme::pick_menu),
        ),
    ];
    if s.privacy == Some(Privacy::Password) {
        rows.push(setting_row(
            "Password",
            if d.was == Some(Privacy::Password) {
                "Leave empty to keep the current one"
            } else {
                ""
            },
            text_input("New password", &d.password)
                .on_input(|v| Message::Account(Msg::SpacePassword(v)))
                .secure(true)
                .size(theme::TEXT)
                .padding([7, 10])
                .width(280)
                .style(theme::input),
        ));
    }
    if matches!(
        s.privacy,
        Some(Privacy::GuestList | Privacy::Jwt | Privacy::Saml)
    ) {
        let what = if s.privacy == Some(Privacy::GuestList) {
            "Guest List"
        } else {
            "Who may bypass single sign-on"
        };
        rows.push(
            container(
                column![
                    column![
                        label(what).font(theme::MEDIUM),
                        muted(format!(
                            "Addresses separated by commas, up to {}; {} now",
                            admin::GUEST_LIST_MAX,
                            s.guest_list.len()
                        )),
                    ]
                    .spacing(2),
                    text_input("name@company.com, name@other.org, …", &d.guest_list)
                        .on_input(|v| Message::Account(Msg::GuestList(v)))
                        .size(theme::TEXT)
                        .padding([7, 10])
                        .style(theme::input),
                ]
                .spacing(8),
            )
            .padding([12, 16])
            .into(),
        );
    }
    rows.push(setting_row(
        "Guests see who is here",
        "Guests can see the people in the space before they are let in",
        switch(s.allow_guests_present, Msg::GuestsPresent),
    ));
    rows.push(setting_row(
        "Desktop app only",
        "Members must use a desktop app (Kumo counts)",
        switch(s.require_desktop_app, Msg::DesktopOnly),
    ));
    let mut footer = row![].spacing(12).align_y(Alignment::Center);
    footer = footer.push(match error_line(&d.error) {
        Some(e) => container(e).width(Length::Fill),
        None => container(subtle("Admins only")).width(Length::Fill),
    });
    footer = footer.push(action(
        Icon::Check,
        if d.busy { "Saving…" } else { "Save" },
        (d.dirty() && !d.busy).then_some(Msg::SaveSpace),
        true,
    ));
    rows.push(container(footer).padding([10, 16]).into());
    section("Space", "Settings and Privacy, as on kumospace.com.", rows)
}

/// Every account section Settings shows for this user.
pub fn sections<'a>(app: &'a App, m: &'a Main) -> Vec<Element<'a, Message>> {
    let role = m.office.my_role();
    let mut out = vec![profile_section(app, m), calendar_section(m)];
    if admin::can_invite(role) {
        out.push(invite_section(m));
    }
    if admin::is_admin(role) {
        out.push(space_section(app, m));
    }
    out
}

/// "Profile Picture": the square that will be uploaded, moved and zoomed with sliders.
pub fn crop_dialog(c: &Crop) -> Element<'_, Message> {
    let slide =
        |name: &'static str, range: std::ops::RangeInclusive<f32>, v: f32, f: fn(f32) -> Msg| {
            row![
                text(name).size(theme::TEXT).width(90),
                slider(range, v, move |x| Message::Account(f(x)))
                    .step(0.01_f32)
                    .width(Length::Fill),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
        };
    let side = PREVIEW_SIDE as f32;
    container(
        column![
            heading("Profile Picture", 18.0),
            muted("Crop and upload a photo to be your profile picture."),
            container(image(c.preview.clone()).width(side).height(side))
                .width(Length::Fill)
                .center_x(Length::Fill),
            slide("Zoom", 1.0..=4.0, c.zoom, Msg::CropZoom),
            slide("Left – right", 0.0..=1.0, c.x, Msg::CropX),
            slide("Up – down", 0.0..=1.0, c.y, Msg::CropY),
            row![
                action(Icon::Camera, "Another photo", Some(Msg::PickPhoto), false),
                Space::new().width(Length::Fill),
                action(Icon::X, "Cancel", Some(Msg::CropCancel), false),
                action(
                    Icon::Check,
                    if c.busy { "Uploading…" } else { "Upload" },
                    (!c.busy).then_some(Msg::CropSave),
                    true,
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(14),
    )
    .padding(20)
    .width(420)
    .style(theme::popover(1.0))
    .into()
}
