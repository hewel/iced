//! Reconcile real widgets, then compare presented pixels and input at controlled instants.
#![cfg(any(feature = "vello-cpu", feature = "wgpu"))]
use iced::widget::motion::{Layout, Mode};
use iced::widget::{
    button, container, layout_group, motion, motion_config, replace, row, space, spring,
};
use iced::{Color, Point, Rectangle, Size, Theme, Vector, mouse, window};
use iced_core::renderer::{self, Headless, Renderer as _};
use iced_core::shell::{Bus, Diff, Invalidation, Waker};
use iced_core::time::{Instant, milliseconds};
use iced_core::widget::{Operation, Tree, operation};
use iced_core::{Event, Layout as Bounds, Shell, Widget, layout};

const SIZE: Size<u32> = Size::new(200, 60);
const RED: Color = Color::from_rgb(1.0, 0.0, 0.0);
const BLUE: Color = Color::from_rgb(0.0, 0.0, 1.0);

struct Scene {
    renderer: iced::Renderer,
    tree: Tree,
    origin: Instant,
    bus: Bus<u8>,
    viewport: Rectangle,
    redraw: window::RedrawRequest,
}

type View = iced::Element<'static, u8>;

impl Scene {
    fn new() -> Self {
        let backend = std::env::var("ICED_TEST_BACKEND").unwrap_or_else(|_| {
            if cfg!(feature = "vello-cpu") {
                "software"
            } else {
                "wgpu"
            }
            .into()
        });
        let renderer = iced::futures::executor::block_on(iced::Renderer::new(
            renderer::Settings::default(),
            Some(&backend),
        ))
        .expect("requested renderer must be available");
        assert_eq!(
            renderer.name(),
            if backend == "software" {
                "vello_cpu"
            } else {
                &backend
            }
        );
        Self {
            renderer,
            tree: Tree::empty(),
            origin: Instant::now(),
            bus: Bus::new(),
            viewport: Rectangle::from(Rectangle::with_size(SIZE)),
            redraw: window::RedrawRequest::Wait,
        }
    }

    fn mount(&mut self, mut view: View) -> View {
        self.tree.diff(&mut view);
        self.layout(&mut view);
        view
    }

    fn layout(&mut self, view: &mut View) {
        view.layout(
            &mut self.tree,
            &self.renderer,
            &layout::Limits::new(Size::ZERO, self.viewport.size()),
        );
    }

    fn send(&mut self, view: &mut View, event: Event, cursor: mouse::Cursor) {
        let mut shell = Shell::new(&window::Headless, Waker::noop(), &mut self.bus);
        let layout = Bounds::new(self.tree.size);
        view.update(
            &mut self.tree,
            &event,
            layout,
            cursor,
            &self.renderer,
            &mut shell,
            &self.viewport,
        );
        self.redraw = shell.redraw_request();
        if let Invalidation::Layout(diff) = shell.invalidation() {
            if diff == Diff::Perform {
                self.tree.diff(view);
            }
            self.layout(view);
        }
    }

    fn animating(&mut self, view: &mut View, id: &'static str) -> bool {
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut query = operation::map(motion::is_animating_raw(id), move |active| {
            sender.send(active).unwrap();
        });
        let layout = Bounds::new(self.tree.size);
        view.operate(
            &mut self.tree,
            layout,
            &self.viewport,
            &self.renderer,
            &mut query,
        );
        assert!(matches!(query.finish(), operation::Outcome::Some(())));
        receiver.try_recv().unwrap()
    }

    fn click(&mut self, view: &mut View, x: f32) -> Vec<u8> {
        let cursor = mouse::Cursor::Available(Point::new(x, 15.0));
        self.send(
            view,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            cursor,
        );
        self.send(
            view,
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            cursor,
        );
        self.bus.drain().map(|(m, _)| m).collect()
    }

    fn step(&mut self, view: &mut View, ms: u64) {
        self.send(
            view,
            Event::Window(window::Event::RedrawRequested(
                self.origin + milliseconds(ms),
            )),
            mouse::Cursor::Unavailable,
        );
    }

    fn frame(&mut self, view: &mut View, ms: u64) -> Vec<u8> {
        self.step(view, ms);
        self.renderer.reset(self.viewport);
        view.draw(
            &self.tree,
            &mut self.renderer,
            &Theme::Dark,
            &renderer::Style::default(),
            Bounds::new(self.tree.size),
            mouse::Cursor::Unavailable,
            &self.viewport,
        );
        self.renderer.screenshot(SIZE, 1.0, Color::BLACK)
    }
}

fn pixel(image: &[u8], x: usize, y: usize) -> [u8; 3] {
    let offset = (y * SIZE.width as usize + x) * 4;
    image[offset..offset + 3].try_into().unwrap()
}

fn tile(id: u8, width: f32) -> impl iced::Widget<u8> {
    button(space())
        .width(width)
        .height(32)
        .padding(0)
        .on_press(id)
        .style(move |_, _| button::Style {
            background: Some(if id == 1 { RED } else { BLUE }.into()),
            ..button::Style::default()
        })
}

fn page(id: u8, mode: Mode) -> View {
    replace(id, tile(id, 100.0))
        .id("page")
        .mode(mode)
        .distance(100.0)
        .on_finish(9)
        ._boxed()
}

#[test]
fn spring_rebuilds_the_presented_view_and_settles_on_a_policy_change() {
    let view = |target, reduced| {
        motion_config(
            spring(target, |x| {
                motion(tile(1, 20.0))
                    .layout(Layout::None)
                    .translate(Vector::new(x, 0.0))
            })
            .id("dot")
            .on_finish(7),
        )
        .reduced_motion(reduced)
        ._boxed()
    };
    let mut scene = Scene::new();
    let mut initial = scene.mount(view(0.0, false));
    assert_eq!(pixel(&scene.frame(&mut initial, 0), 10, 15), [255, 0, 0]);
    let mut moving = scene.mount(view(120.0, false));
    for time in [16, 32, 48, 64, 80] {
        scene.step(&mut moving, time);
    }
    let mid = scene.frame(&mut moving, 96);
    let x = (0..200).find(|&x| pixel(&mid, x, 15)[0] > 200).unwrap();
    assert!(x > 0 && x < 120);
    assert_eq!(scene.redraw, window::RedrawRequest::NextFrame);
    assert!(scene.animating(&mut moving, "dot"));
    assert!(!scene.animating(&mut moving, "missing"));
    assert_eq!(scene.click(&mut moving, x as f32 + 5.0), [1]);
    let mut reduced = scene.mount(view(140.0, true));
    let end = scene.frame(&mut reduced, 112);
    assert_eq!(pixel(&end, 150, 15), [255, 0, 0]);
    assert_eq!(scene.redraw, window::RedrawRequest::Wait);
    assert!(!scene.animating(&mut reduced, "dot"));
    scene.step(&mut reduced, 128);
    assert_eq!(scene.bus.into_iter().collect::<Vec<_>>(), [7]);
}

#[test]
fn replacement_drops_old_input_and_replays_only_presented_paint() {
    let mut scene = Scene::new();
    let mut old = scene.mount(page(1, Mode::Slide));
    let before = scene.frame(&mut old, 0);
    assert_eq!(pixel(&before, 10, 15), [255, 0, 0]);
    drop(old);
    let mut new = scene.mount(page(2, Mode::Slide));
    assert_eq!(before, scene.frame(&mut new, 20));
    assert!(scene.animating(&mut new, "page"));
    assert!(scene.click(&mut new, 10.0).is_empty());
    let mid = scene.frame(&mut new, 120);
    let [red, _, blue] = pixel(&mid, 25, 15);
    assert!(red > 90 && red < 200 && blue == 0);
    assert_eq!(pixel(&mid, 75, 15), [0, 0, red]);
    assert_eq!(pixel(&mid, 125, 15), [0, 0, 0]);
    assert!(scene.click(&mut new, 25.0).is_empty());
    assert!(scene.click(&mut new, 125.0).is_empty());
    assert_eq!(scene.click(&mut new, 75.0), [2]);
    let mut reversed = scene.mount(page(1, Mode::Fade));
    assert_eq!(mid, scene.frame(&mut reversed, 120));
    let fade = scene.frame(&mut reversed, 220);
    let [red, _, blue] = pixel(&fade, 75, 15);
    assert!(red > 0 && blue > 0);
    assert_eq!(before, scene.frame(&mut reversed, 320));
    assert_eq!(scene.redraw, window::RedrawRequest::Wait);
    assert!(!scene.animating(&mut reversed, "page"));
    scene.step(&mut reversed, 350);
    assert_eq!(scene.bus.into_iter().collect::<Vec<_>>(), [9]);
}

#[test]
fn presentation_moves_interaction_and_reduction_settles_without_an_extra_frame() {
    let view = |x, width, reduced| {
        motion_config(row![space().width(x), motion(tile(1, width)).radius(8.0)])
            .reduced_motion(reduced)
            ._boxed()
    };
    let mut scene = Scene::new();
    let mut initial = scene.mount(view(0, 40.0, false));
    let before = scene.frame(&mut initial, 0);
    assert_eq!(pixel(&before, 0, 0), [0, 0, 0]);
    let mut moving = scene.mount(view(100, 80.0, false));
    assert_eq!(before, scene.frame(&mut moving, 10));
    for time in [26, 42, 58, 74, 90, 106] {
        scene.step(&mut moving, time);
    }
    let mid = scene.frame(&mut moving, 106);
    let visible: Vec<_> = (0..200).filter(|&x| pixel(&mid, x, 15)[0] > 200).collect();
    assert!(visible.len() > 40 && visible.len() < 80);
    assert!(visible[0] > 0 && visible[0] < 100);
    assert_eq!(scene.click(&mut moving, visible[0] as f32 + 4.0), [1]);
    assert!(scene.click(&mut moving, 175.0).is_empty());
    let mut reduced = scene.mount(view(100, 80.0, true));
    let after = scene.frame(&mut reduced, 120);
    assert_eq!(pixel(&after, 175, 15), [255, 0, 0]);
    assert_eq!(scene.redraw, window::RedrawRequest::Wait);
}

#[test]
fn unmatched_layout_ids_fade_with_their_own_page() {
    let view = |page, id: &'static str| {
        layout_group(replace(page, motion(tile(page, 80.0)).layout_id(id)))._boxed()
    };
    let mut scene = Scene::new();
    let mut old = scene.mount(view(1, "old"));
    let initial = scene.frame(&mut old, 0);
    let mut new = scene.mount(view(2, "new"));
    // The runtime may reconcile again before presenting a single frame.
    scene.tree.diff(&mut new);
    scene.layout(&mut new);
    assert_eq!(initial, scene.frame(&mut new, 10));
    assert!(scene.click(&mut new, 20.0).is_empty());
    let mut current = scene.mount(view(2, "new"));
    let mid = scene.frame(&mut current, 110);
    let [red, _, blue] = pixel(&mid, 20, 15);
    assert!(red > 0 && blue > 0);
    assert_eq!(pixel(&scene.frame(&mut current, 210), 20, 15), [0, 0, 255]);
    assert_eq!(scene.click(&mut current, 20.0), [2]);
}

#[test]
fn nested_groups_keep_same_named_elements_separate_through_a_slide_reversal() {
    let view = |next: bool| {
        let group = |right: bool| {
            layout_group(
                replace(
                    next,
                    container(row![
                        space().width(if next == right { 4 } else { 74 }),
                        motion(tile(1, 20.0)).layout_id("art"),
                    ])
                    .width(100),
                )
                .mode(Mode::Slide),
            )
        };
        layout_group(row![group(false), group(true)])._boxed()
    };
    let mut scene = Scene::new();
    let mut old = scene.mount(view(false));
    let before = scene.frame(&mut old, 0);
    let mut new = scene.mount(view(true));
    assert_eq!(before, scene.frame(&mut new, 20));
    for time in [36, 52, 68, 84] {
        scene.step(&mut new, time);
    }
    let mid = scene.frame(&mut new, 100);
    for start in [0, 100] {
        let ink: Vec<_> = (start..start + 100)
            .filter(|&x| pixel(&mid, x, 15)[0] > 240)
            .collect();
        assert_eq!(ink.len(), 20);
        assert!(ink[0] > start + 4 && ink[0] < start + 74);
    }
    let mut reversed = scene.mount(view(false));
    assert_eq!(mid, scene.frame(&mut reversed, 100));
}

#[test]
fn shared_element_is_drawn_once_across_a_key_change() {
    let view = |next: bool| {
        layout_group(
            replace(
                next,
                container(row![
                    space().width(if next { 110 } else { 10 }),
                    motion(tile(1, 20.0)).layout_id("art"),
                ])
                .width(160)
                .style(|_| container::Style {
                    background: Some(BLUE.into()),
                    ..container::Style::default()
                }),
            )
            .layout(Layout::None),
        )
        ._boxed()
    };
    let mut scene = Scene::new();
    let mut old = scene.mount(view(false));
    let before = scene.frame(&mut old, 0);
    assert_eq!(pixel(&before, 100, 15), [0, 0, 255]);
    let mut new = scene.mount(view(true));
    assert_eq!(before, scene.frame(&mut new, 10));
    for time in [26, 42, 58, 74, 90] {
        scene.step(&mut new, time);
    }
    let mid = scene.frame(&mut new, 106);
    let ink: Vec<_> = (0..200).filter(|&x| pixel(&mid, x, 15)[0] > 0).collect();
    assert_eq!(ink.len(), 20);
    assert!(ink[0] > 10 && ink[0] < 110);
    assert_eq!(pixel(&mid, ink[0] + 5, 15), [255, 0, 0]);
}

#[test]
fn nested_motion_only_applies_parent_travel_once_and_layout_key_resets_geometry() {
    let view = |x, key| {
        row![
            space().width(x),
            motion(container(motion(tile(1, 30.0))).padding([0, 10])).layout_key(key)
        ]
        ._boxed()
    };
    let mut scene = Scene::new();
    let mut initial = scene.mount(view(0, 1));
    let before = scene.frame(&mut initial, 0);
    let mut moving = scene.mount(view(120, 1));
    assert_eq!(before, scene.frame(&mut moving, 20));
    assert_eq!(scene.click(&mut moving, 20.0), [1]);
    let mut reset = scene.mount(view(120, 2));
    let final_frame = scene.frame(&mut reset, 50);
    assert_eq!(pixel(&final_frame, 140, 15), [255, 0, 0]);
    assert_eq!(scene.redraw, window::RedrawRequest::Wait);
}

#[test]
fn fade_through_blocks_invisible_content_and_instant_skips_the_exit() {
    let mut scene = Scene::new();
    let mut old = scene.mount(page(1, Mode::FadeThrough));
    let _ = scene.frame(&mut old, 0);
    let mut new = scene.mount(page(2, Mode::FadeThrough));
    scene.step(&mut new, 20);
    let gap = scene.frame(&mut new, 120);
    assert_eq!(pixel(&gap, 10, 15), [0, 0, 0]);
    assert!(scene.click(&mut new, 10.0).is_empty());
    let mut instant = scene.mount(page(1, Mode::Instant));
    assert_eq!(pixel(&scene.frame(&mut instant, 130), 10, 15), [255, 0, 0]);
    assert_eq!(scene.redraw, window::RedrawRequest::Wait);
}

#[test]
fn opacity_is_applied_after_the_children_overlap() {
    let mut scene = Scene::new();
    let mut view = scene.mount(
        motion(
            container(tile(2, 50.0))
                .width(100)
                .style(|_| container::Style {
                    background: Some(RED.into()),
                    ..container::Style::default()
                }),
        )
        .opacity(0.5)
        ._boxed(),
    );
    let pixels = scene.frame(&mut view, 0);
    let [red, _, blue] = pixel(&pixels, 20, 15);
    assert_eq!(
        red, 0,
        "the lower red quad must not bleed through the opaque blue button"
    );
    assert!(blue > 90 && blue < 200);
    assert_eq!(pixel(&pixels, 80, 15), [blue, 0, 0]);
}
