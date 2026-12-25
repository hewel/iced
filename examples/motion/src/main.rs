//! Interrupt a layout change, tune a spring, and compare replacement modes.
use iced::widget::motion::{Layout, Mode, Physics};
use iced::widget::{
    button, column, container, layout_group, motion, motion_config, replace, row, slider, space,
    spring, text, toggler,
};
use iced::{Center, Color, Fill, Font, Theme, Vector, Widget, border, color};

fn main() -> iced::Result {
    iced::application(Lab::default, Lab::update, Lab::view)
        .title("Motion study")
        .theme(|_: &Lab| Theme::Light)
        .window_size((780, 612))
        .run()
}

const INK: Color = color!(0x162d32);
const MUTED: Color = color!(0x52646a);
const PAPER: Color = color!(0xf5f5ef);
const ACCENT: Color = color!(0xbef181);

struct Lab {
    open: bool,
    mode: Mode,
    reduced: bool,
    damping: f32,
    target: f32,
}

impl Default for Lab {
    fn default() -> Self {
        Self {
            open: false,
            mode: Mode::Fade,
            reduced: iced::animation::reduced_motion(),
            damping: 21.0,
            target: 0.28,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Message {
    Switch,
    Mode(Mode),
    Reduce(bool),
    Damping(f32),
    Target(f32),
}

impl Lab {
    fn update(&mut self, message: Message) {
        match message {
            Message::Switch => self.open = !self.open,
            Message::Mode(mode) => self.mode = mode,
            Message::Reduce(reduced) => self.reduced = reduced,
            Message::Damping(damping) => self.damping = damping,
            Message::Target(target) => self.target = target,
        }
    }

    fn view(&self) -> impl Widget<Message> {
        let mode = |label, value| {
            let selected = self.mode == value;
            button(text(label).size(15))
                .padding([9, 16])
                .style(move |_, status| control(selected, status))
                .on_press(Message::Mode(value))
        };
        let header = row![
            text("Motion study").size(32).color(INK),
            space().width(Fill),
            toggler(self.reduced)
                .label("Reduce motion")
                .on_toggle(Message::Reduce)
        ]
        .align_y(Center)
        .spacing(16);
        let actions = row![
            mode("Fade", Mode::Fade),
            mode("Fade through", Mode::FadeThrough),
            mode("Slide", Mode::Slide),
            mode("Instant", Mode::Instant),
            space().width(Fill),
            button(text(if self.open { "Collapse" } else { "Expand" }).size(15))
                .padding([9, 22])
                .style(|_, status| control(true, status))
                .on_press(Message::Switch),
        ]
        .spacing(6)
        .align_y(Center);
        let marker = motion(
            container(space())
                .width(44)
                .height(44)
                .style(|_| container::Style {
                    background: Some(ACCENT.into()),
                    border: border::rounded(22),
                    ..container::Style::default()
                }),
        )
        .layout_id("marker");
        let caption = column![
            text(if self.open {
                "02   /   EXPANDED"
            } else {
                "01   /   COMPACT"
            })
            .size(13)
            .font(Font::MONOSPACE)
            .color(ACCENT),
            text(if self.open {
                "Same marker. New position."
            } else {
                "One shared element"
            })
            .size(27)
            .color(Color::WHITE),
        ]
        .spacing(8);
        let page = container(if self.open {
            row![caption, space().width(Fill), marker].align_y(Center)
        } else {
            row![marker, caption].spacing(20).align_y(Center)
        })
        .padding(26)
        .center_y(if self.open { 180 } else { 116 })
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(if self.open { color!(0x245850) } else { INK }.into()),
            ..container::Style::default()
        });
        let preview = layout_group(
            replace(self.open, page)
                .mode(self.mode)
                .radius(18.0)
                .duration(iced::time::milliseconds(380)),
        );
        let track = spring(self.target, |value| {
            motion(
                container(space())
                    .width(20)
                    .height(20)
                    .style(|_| container::Style {
                        background: Some(INK.into()),
                        border: border::rounded(10),
                        ..container::Style::default()
                    }),
            )
            .layout(Layout::None)
            .translate(Vector::new(value * 400.0, 0.0))
        });
        let tuning = motion(
            column![
                text("Drag the target or change direction mid-flight.")
                    .size(16)
                    .color(MUTED),
                row![text("Spring").width(110), track].align_y(Center),
                row![
                    text("Target").width(110),
                    slider(0.0..=1.0, self.target, Message::Target)
                        .width(420)
                        .step(0.01),
                    text(format!("{:>5.0} %", self.target * 100.0)).font(Font::MONOSPACE)
                ]
                .spacing(0)
                .align_y(Center),
                row![
                    text("Damping").width(110),
                    slider(4.0..=40.0, self.damping, Message::Damping).width(420),
                    text(format!("{:>5.0}", self.damping)).font(Font::MONOSPACE)
                ]
                .align_y(Center),
            ]
            .spacing(18),
        )
        .layout(Layout::Position);
        motion_config(
            container(column![header, actions, preview, tuning].spacing(24))
                .padding(36)
                .width(Fill)
                .height(Fill)
                .style(|_| container::Style {
                    background: Some(PAPER.into()),
                    text_color: Some(INK),
                    ..container::Style::default()
                }),
        )
        .spring(Physics {
            damping: self.damping,
            ..Physics::default()
        })
        .reduced_motion(self.reduced)
    }
}

fn control(selected: bool, status: button::Status) -> button::Style {
    let background = match (selected, status) {
        (_, button::Status::Pressed) => color!(0x719590),
        (true, button::Status::Hovered) => color!(0x27564e),
        (true, _) => INK,
        (false, button::Status::Hovered) => color!(0xd7e5df),
        (false, _) => color!(0xe6ebe5),
    };
    button::Style {
        background: Some(background.into()),
        text_color: if selected { Color::WHITE } else { INK },
        border: border::rounded(9),
        ..button::Style::default()
    }
}
