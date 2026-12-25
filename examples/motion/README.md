# Motion study

Run `cargo run -p motion` from the workspace root. Try changing the target
before the dot catches up, switching pages halfway through a transition, and
turning on **Reduce motion** during a resize.

This small slot keeps the same marker while replacing the label. The old
button stops receiving input as soon as the key changes.

```rust
use iced::widget::{button, layout_group, motion, replace, row, space, text};
use iced::widget::motion::Mode;
use iced::Widget;

fn details(open: bool) -> impl Widget<bool> {
    let label = if open { "Hide details" } else { "Details" };
    let marker = motion(text("●")).layout_id("marker");
    layout_group(
        replace(open, row![
            space().width(if open { 80 } else { 0 }),
            marker,
            button(label).on_press(!open),
        ].spacing(8))
        .mode(Mode::Slide),
    )
}
```

## Choosing a widget

- `spring(target, |value| ...)` follows a number. It starts at the first
  target. Use `transition(target, || Spring::new(0.0), |spring, _| ...)` for
  a specific initial position. Both use the window redraw clock.
- `motion(content)` keeps the child mounted. Layout immediately allocates
  its destination size. The presented frame and hit region follow springs.
  Choose `Layout::Position` for a following sibling, `Layout::Size` for
  a stationary panel, or `Layout::None` for direct manipulation. A changed
  `layout_key` discards the old geometry while preserving child state.
- `replace(key, content)` drops the old child on a key change. Only the
  last painted frame is retained. A new interruption starts from the
  visible composite. Use `Mode::Fade`, `FadeThrough`, `Slide` or `Instant`.
  The default duration is 200 ms. Slide crossfades while moving both
  pages by 24 logical pixels to the left by default.
  Use `.layout(Layout::None)` to switch geometry immediately as well.
- `layout_group(content)` matches a single occurrence of each `layout_id`
  across replacements. Keep the group outside the keyed slot. Shared
  elements paint above the pages so that the outgoing image cannot duplicate
  the live element. Matching stops at nested groups.
- `motion_config(content).spring(physics).reduced_motion(true)` supplies
  inherited settings. Omit the override to follow the enclosing scope or the
  host. Linux builds with `linux-theme-detection` read the desktop preference.
  Other hosts can provide it through `iced::animation::set_system_reduced_motion`
  on the UI thread or set it explicitly on a subtree.

Use `.on_finish(message)` for completion or `.id("panel")` with
`iced::widget::motion::is_animating("panel")` to query the last frame.
For a manually driven `iced::Spring`, call `retarget`, `jump`, `impulse` or
`configure` on application state. Call `tick(now)` on redraw until it returns
false. A jump resets velocity and keeps the current target.

## Rendering

Position changes do not rescale text. Wrapping is computed at the destination
width. For a rounded reveal, set `.radius(...)` on the moving slot. Give
the slot room for any decoration that should remain inside its clip.

WGPU and Vello CPU support group opacity and retained paint. Each nesting
level of isolated paint uses a reusable viewport-sized surface. Snapshots
retain just the visible rectangle. A backdrop in an isolated group samples
earlier paint in that group. Place glass outside the slot if it should sample
the whole window. A custom renderer can implement `Renderer::group` to
support compositing. Its default draws the live child directly.
