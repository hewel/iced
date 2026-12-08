# Fork maintenance

This fork's existing `main` is the long-lived product branch. Git commits, not an
application's exported patch, are the source of local modifications. This document
describes maintenance policy; it does not authorize a merge, publication, or Git
configuration change.

## Upstream baseline and provenance

The 2026-12-08 synchronization on `sync/iced-82c1e9ef` integrates official
[`82c1e9ef77dd14182945b6872ab9d92cc447e901`](https://github.com/iced-rs/iced/commit/82c1e9ef77dd14182945b6872ab9d92cc447e901)
into product tip `b91607e042d0e592af192e31fa39e18135bd22c3`.
The target was fetched directly from `https://github.com/iced-rs/iced.git`
(`master`); no remote configuration was changed. The merge base is
`b2fbd3cb6289603f8cbbb2387a5242231f509d13`, with 48 upstream-only and
25 product-only commits before merging. Both histories are retained; this local
sync does not publish the branch, advance `main`, or change an application pin.

Resolution and integration decisions:

- Adopt upstream's `iced_vello_cpu` (`vello_cpu 0.4`, feature `vello-cpu`,
  optional `vello-cpu-multithreading`) and retire `iced_tiny_skia` from the
  shipping tree (retaining `resvg::tiny_skia` transitively for SVG
  rasterization). Keep `wgpu` as primary renderer and preserve all local
  `wgpu`/Vulkan queue synchronization, compositor factory, `mpv_sdr_gpu`, and
  `mpv_preview` changes.
- Migrate all four product software-rendering extensions onto `iced_vello_cpu`:
  a unified target-aware segmented frame executor (window presentation,
  compositor screenshot, and headless screenshot) that initializes damaged
  pixels directly once and materializes pending `vello_cpu::RenderContext`
  batches via `flush()` + `render_with(..., TargetInit::SrcOver)` + `reset()`
  around backdrop barriers and direct CPU pixel kernels.
- Port exact superellipse SDF quads/borders/shadows/reference-bounds linear
  gradients (`vello_cpu/src/engine.rs`), cropped/rotated/blurred raster
  sampling with `BlurCache` and `u32` source dimensions
  (`vello_cpu/src/raster.rs`), scene backdrop blur and glass optics
  (`vello_cpu/src/blur.rs`), and per-surface `Frame` age/scale/backdrop damage
  tracking (`vello_cpu/src/lib.rs`, `vello_cpu/src/layer.rs`). Target surface
  and screenshot dimensions retain `vello_cpu`'s `u16` limit with explicit
  checked validation.
- Fix four upstream `vello_cpu` defects found during integration: expired
  `Text::Raw` weak buffers skip via `continue` instead of returning out of the
  frame, repeated failed image lookups return `Err` instead of panicking on a
  `None` negative-cache entry, `allocate_image` invokes the callback with
  `Error::Unsupported` when `image` is disabled, and `graphics::text::Renderer`
  (`fill_raw`) is implemented. Allow sublogical positive damage rectangles to
  survive `graphics::damage::group` before physical snapping.
- Migrate root product tests (`tests/`), `examples/native_blur`'s
  `sticky_navigation` unit test, `benches/cpu.rs`, `examples/README.md`,
  `core/src/backend.rs`, and `README.md` from `tiny-skia` to `vello-cpu` /
  `"software"` (asserting `"vello_cpu"` headless identity without silent
  fallback). Split `tests/blur_performance.rs` gates so software-only builds
  compile `measure_software_blur`.
- Retire `*-tiny-skia.sha256` snapshots and retain upstream's
  `*-vello_cpu.sha256` files untouched; `styling` and `todos` snapshot hash
  tests report expected mismatches because the fork uses exact SDF quad AA
  rather than upstream's Vello `BezPath` AA and were not auto-regenerated.

Validation of this candidate:

| Command | Result |
| --- | --- |
| `cargo check -p iced --features advanced,image,svg` | Passed |
| `cargo check -p iced --features debug,tester,hot,advanced,image,svg` | Passed |
| `cargo check -p iced --no-default-features --features wgpu,advanced,image,svg,x11,wayland,thread-pool` | Passed |
| `cargo build -p mpv_sdr_gpu` | Passed |
| `cargo check -p iced --lib --no-default-features --features vello-cpu,advanced,image,svg,canvas,x11,wayland,thread-pool` | Passed |
| `cargo check -p iced --bench cpu --features canvas,vello-cpu` | Passed |
| `cargo test -p iced_vello_cpu --lib --features image,svg,geometry` | 24 passed |
| `cargo test -p iced_vello_cpu --lib --features image,svg,geometry,multithreading` | 24 passed |
| `cargo test -p iced_graphics --lib shape::tests` / `glass::tests` | 4 / 2 passed |
| `cargo test -p iced_winit --lib --features x11,wayland window::tests` | 5 passed |
| `cargo test -p iced_widget --lib --tests` | 169 passed, 2 ignored |
| `ICED_TEST_BACKEND=software WGPU_BACKEND=vulkan cargo test -p iced --features advanced,image,svg,canvas --tests` | 65 passed, 2 ignored |
| `ICED_TEST_BACKEND=wgpu WGPU_BACKEND=vulkan cargo test -p iced --features advanced,image,svg,canvas --tests` | 65 passed, 2 ignored |
| `ICED_TEST_BACKEND=software cargo test -p iced --no-default-features --features vello-cpu,advanced,image,svg,canvas,x11,wayland,thread-pool --tests` | 65 passed, 2 ignored |
| `ICED_TEST_BACKEND=software` & `wgpu` `cargo test -p native_blur --bin sticky_navigation` | 1 passed each |
| `WGPU_BACKEND=vulkan cargo test -p iced_wgpu --features image image::cache::tests -- --ignored` | 3 passed |
| `cargo test -p mpv_sdr_gpu --lib` / `cargo test -p iced_mpv_preview --lib` | 8 passed / 4 passed, 3 ignored |
| `cargo test --release -p iced --features image,vello-cpu --test blur_performance measure_software_blur -- --ignored --nocapture` | Passed (1280x720 direct 39.0ms, scene-hit 55.1ms, 1080p resize-hit 119.9ms, retained 45.2MB) |

All modified/added Rust files passed `rustfmt --edition 2024 --check`.
Upstream `styling` and `todos` `*-vello_cpu.sha256` snapshot hash tests failed
as expected under fork SDF quad rendering and were left unregenerated pending
separate visual acceptance. Native `mpv_sdr_gpu` `native_smoke`, application
joint acceptance, tray/locale regressions, and manual three-way color
comparison were not re-run in this local merge.

The 2026-11-14 synchronization on `sync/iced-b2fbd3cb` integrates official
[`b2fbd3cb6289603f8cbbb2387a5242231f509d13`](https://github.com/iced-rs/iced/commit/b2fbd3cb6289603f8cbbb2387a5242231f509d13)
into product tip `8c2068b4eb007cd0b7eeb5f462d996cf31d7928f`.
The target was fetched directly from `https://github.com/iced-rs/iced.git`
(`master`); no remote configuration was changed. The merge base is
`cd04b74ca7073766f654535d6e72c452ef749d07`, with 68 upstream-only and
23 product-only commits before merging. Both histories are retained; this local
sync does not publish the branch, advance `main`, or change an application pin.

Resolution and integration decisions:

- Keep the nine product renderer/scroll regressions in root `tests/`: they use
  the root package's renderer features and dependencies, not the widget crate's
  test environment. Accept upstream's move of `layout.rs` to `widget/tests/`.
  Retain `half` and the root self-dev-dependency's `advanced` feature for the
  product tests.
- Adopt upstream's separate surface creation/configuration contract in the mpv
  compositor. Configuration remains queue-gated; host resize remains outside
  that gate. The runtime, not `create_surface`, configures the surface.
- Preserve the nonzero-size check on initial window configuration. A backend
  replacement or surface recovery must not acknowledge a pending resize:
  advance `surface_version` only after redraw has updated the layout.
- Preserve the image worker's unbounded completion channel, shared queue
  synchronization, compositor factory, and local rendering/preview extensions.
  Upstream also introduces popovers, tooltip positioning changes, frame-time
  quantization, and the daemon's `font`/`fonts` API migration.
- Migrate the two product scrollable unit-test callers to the new `Size`
  argument without changing their geometry assertions.

Validation of this candidate:

| Command | Result |
| --- | --- |
| `cargo check -p iced --features advanced,image,svg` | Passed |
| `cargo check -p iced --features debug,tester,hot,advanced,image,svg` | Passed |
| `cargo check -p iced --no-default-features --features wgpu,advanced,image,svg,x11,wayland,thread-pool` | Passed |
| `cargo build -p mpv_sdr_gpu` | Passed |
| `cargo test -p iced_winit --lib --features x11,wayland window::tests` | 5 passed |
| `cargo test -p iced_widget --lib --tests` | 167 passed, 2 ignored |
| `WGPU_BACKEND=vulkan cargo test -p iced --features advanced,image,svg --tests` | 62 passed, 2 timing tests ignored |
| `WGPU_BACKEND=vulkan cargo test -p iced_wgpu --features image image::cache::tests -- --ignored` | 3 passed |

The four manually resolved Rust files passed targeted `rustfmt --check`.
The native `mpv_sdr_gpu` `native_smoke` example passed with host ABI v3 on the
active, unlocked Wayland session: playback, image upload, five screenshots,
paused resize/seek, zero-window reopen, stop/reload, and shutdown. Resized and
reloaded captures were visually inspected for video and the image overlay, not
for color accuracy. The report and raw captures are at
`/tmp/iced-sync-b2fbd3cb-native-O0jd9I`.

Native inputs were `/home/hewel/Codes/mpv/build/libmpv.so`, the same checkout's
`TOOLS/gpu-next-host-baseline.conf`, and
`/home/hewel/Data/jellypilot/test-videos/bbb_h264_aac_1080p.mp4` (H264, 1920x1080,
8-bit YUV420, no explicit color tags). The mpv checkout was at
`6c3a8adc37e7bee5ec5b2f129bb1138db999a1f0` with no tracked changes. SHA-256:

- libmpv: `e3f4b991c191cf0794a889ab2e0103d073bf22aff2bd3bb574319ee4cdbc0900`
- baseline: `d04a1fcac8765a5306080b2d98d25ab9ba2639b8a595192b295428530b3a3f39`
- media: `120794371208679049a29bd554ffb675fbf837cc1746ad10b6bc098a670a4c52`

Independent static review checked queue exclusion and surface lifecycle; the
zero-sized initial/reopened surface and resize/backend-replacement interleaving
are not directly exercised by the existing native smoke. Legacy host ABIs,
application tray/locale/external-player regressions, and manual three-way color
acceptance were not run. The application's joint gate requires a published
candidate and updated application pin; neither publication nor application
changes are part of this local merge. Existing visual references were retained.

The 2026-10-22 synchronization merged official
[`cd04b74ca7073766f654535d6e72c452ef749d07`](https://github.com/iced-rs/iced/commit/cd04b74ca7073766f654535d6e72c452ef749d07)
into product tip `cc2a15bf5de21c29308e707847ffabab24adf934`, preserving both
parents in `d1fa18b199453d4aa43ce647778ad0109d05a70e`. All four compile groups
below passed. Cargo repaired the upstream lockfile's `clap_derive` dependency
reference from `syn 3.0.6` to the already locked `syn 3.0.9`.

The preceding official baseline for the 2026-10-04 synchronization was
[`82acd61ea207d6f85b99da5e95b66f9a968de3f2`](https://github.com/iced-rs/iced/commit/82acd61ea207d6f85b99da5e95b66f9a968de3f2),
verified against the official repository's `refs/heads/master` before merging.
The previous upstream baseline was `c756d97e98c67b0be78ffdf6f71b577a44fe394c`;
the pre-sync product tip was `25607290dbb60a1365850f7e2afb5ec1b3201063`.
The synchronization retains both histories with a real merge. These are recorded
revisions, not a promise that upstream's moving branch still points there.

Recheck evidence rather than inferring ancestry from a release number or subject:

```sh
git remote -v
git log --merges -n 1 --format='%H %P' HEAD
git merge-base HEAD 82c1e9ef77dd14182945b6872ab9d92cc447e901
git log --oneline 82c1e9ef77dd14182945b6872ab9d92cc447e901..HEAD
git ls-remote https://github.com/iced-rs/iced.git refs/heads/master
```

The inspected checkout has only `origin = git@github.com:hewel/iced.git`, no
`upstream`. If history or official remote evidence is unavailable, record the
baseline as unverified; do not substitute an assumed tag or latest release.

This baseline changes custom widget contracts (`Meta`, generic widget content,
layout stored in `widget::Tree`, and overlay invalidation) and includes upstream
wgpu 30 support. The 2026-10-22 sync uses official `iced-rs/cryoglyph` revision
`cf38ed5ea0cfe95270b31ced2910560a7fcc5003`; the temporary `hewel/cryoglyph` wgpu-30
pin is retired. Custom compositor and shared queue contracts below still apply.

The existing fork hashes under `examples/styling/snapshots` and
`examples/todos/snapshots` remain reference artifacts from before this sync.
They were not regenerated to accept the new layout/text output. Visual snapshot
acceptance and the application's joint native/color acceptance remain separate
from compilation and the focused behavioral regression tests.

## Local changes to preserve

The following are integration changes, not an exhaustive inventory of this fork.
The baseline-to-main history also contains native corner smoothing and image/scene
backdrop blur (`bc93c1f1`, `f812ae50`); preserve them during synchronization.
Use `git show <commit>` for rationale and the exact changed-file set.

| Commit / concern | Source and interface | Why it exists |
| --- | --- | --- |
| [`2f114f845d9ba0a8489364edf752be6234ba8f73`](https://github.com/hewel/iced/commit/2f114f845d9ba0a8489364edf752be6234ba8f73): generic compositor factory | [src/daemon.rs](src/daemon.rs), [program/src/lib.rs](program/src/lib.rs), [winit/src/lib.rs](winit/src/lib.rs): `Daemon::run_with_compositor<C, F, Fut>` and `iced_winit::run_with_compositor` | Let an application retain an external device/host and construct its compositor without replacing its existing renderer or ordinary widget tree. |
| Same commit: shared queue synchronization | [wgpu/src/queue.rs](wgpu/src/queue.rs), [engine.rs](wgpu/src/engine.rs), [lib.rs](wgpu/src/lib.rs), [image/mod.rs](wgpu/src/image/mod.rs), [image/cache.rs](wgpu/src/image/cache.rs), [window/compositor.rs](wgpu/src/window/compositor.rs): `QueueSynchronization`, `QueueGuard`, `Engine::new_with_queue_synchronization` | Exclude concurrent native queue use across iced submissions, background uploads, surfaces, and an external renderer. |
| [`3e32da72f7faf6e9b16f0b259756aba3c3ed0b96`](https://github.com/hewel/iced/commit/3e32da72f7faf6e9b16f0b259756aba3c3ed0b96): committed isolation example | [examples/mpv_sdr_gpu](examples/mpv_sdr_gpu): `Cargo.toml`, `src/{main,controls,gpu,interop,video}.rs`, `src/video.wgsl`; root `Cargo.lock` | Exercise shared-device Vulkan SDR playback, bounded GPU copies, a required 10-bit surface, and ordinary iced controls before application integration. It predates the generic hook and is not evidence that a consumer has opted into it. |

### Contracts at the synchronization boundary

The isolation example optionally enables supported `VK_KHR_external_memory_fd`,
`VK_EXT_external_memory_dma_buf`, and `VK_EXT_image_drm_format_modifier` extensions
on its actual Vulkan device. The same enabled set is used for HAL import and
reported to mpv; missing optional extensions do not reject device creation.
This permits testing direct VAAPI import with a matching mpv host, but does not
establish hardware decoding or support for a particular plane format/modifier.
The application's separate device creation path requires its own integration.

- The factory is application-scoped, not called once per window. It receives owned
  backend settings, display handle, `Arc<Window>`, and graphics `Shell`; its owned
  `'static` future returns `Result<C, backend::Error>`. Neither factory nor future
  requires `Send`. `C::Renderer = P::Renderer` is preserved through daemon builders
  and program decorators, including the default fallback renderer type.
- Creation is lazy on first window, repeats after the last window closes, and is
  reused for native backend reconfiguration. Capture shared host/device ownership
  in the factory if it must survive a zero-window daemon. Surfaces/renderers are
  recreated; ordinary exit drops window resources before the compositor. This
  does not make `Compositor::create_surface` or `configure_surface` fallible.
- `unsafe trait QueueSynchronization: Send + Sync` has safe `lock` and unsafe
  `unlock`. Implementers guarantee real exclusion, current-thread ownership, and
  acquire/release visibility. `lock` must not panic after acquiring; `unlock` must
  not panic. The gate is non-reentrant.
- Safe `QueueGuard::acquire` constructs the allocation-free guard only after lock
  succeeds. Private fields and `PhantomData<Rc<()>>` make it **neither Send nor
  Sync**; Drop releases on the acquiring thread. Do not retain it across an iced
  operation that locks the same gate.
- Install the same `Arc<dyn QueueSynchronization>` before creating renderers and
  image workers. Guard actual renderer/screenshot/image submissions; the worker's
  submit and completion registration form one guarded transaction. Queue writes
  stage data for submission. Do not put an outer guard around draw, present, or
  primitive preparation: that would nest internal acquisition.
- Surface configure, dropping a configured surface, present, and abandoned or
  suboptimal frame discard each need exclusion. Native Vulkan swapchain image
  acquisition (`get_current_texture`) synchronizes on its exclusively-owned
  swapchain/semaphore/fence outside the shared queue gate so blocking WSI waits
  do not starve concurrent queue submissions; non-Vulkan backends keep the
  conservative acquisition gate. The stock helper guards its own drop path, but
  wgpu may suppress native texture discard during panic unwinding; this is not a
  native cleanup guarantee. Custom compositor surface operations and
  independent/raw primitive submissions must acquire the same gate themselves.
- Submission callbacks can run while the guard is held: CPU-only, nonblocking
  wake/send, no native queue calls or gate reentry. Device polling, mpv API calls,
  termination, and thread joins stay **outside** the guard. The application owns
  the enabled device feature chain and must retain native device/queue/image resources until
  mpv shutdown and outstanding GPU work are complete. A guard is not a GPU fence.
- Ordinary `run` still constructs the default compositor; `Engine::new` installs
  no hook. There is no global gate registry. The stock `Rgb10a2Unorm` /
  `Rgb10a2Uint` format blacklist is unchanged. A custom compositor, not a global
  blacklist edit, owns strict 10-bit capability selection and failure reporting.

### Image worker completion and shutdown

The native image worker keeps its bounded job queue, but its completion channel
is unbounded. The upstream baseline used a second bounded queue for results;
after 1,000 unread results, the next upload callback could block a queue submit
or device poll. Cache destruction then joined a worker that needed the cache's
own thread to drain results. Draining only during destruction would not fix a
callback running inside another guarded submit during normal operation.

Completion sends must never wait for consumer capacity, and must not drop
results to make space. Successful uploads still retain their atlas entry and
bind group until `Cache::receive` delivers allocation callbacks or the cache is
destroyed. Errors use the same completion channel. The worker's submission wait
and shutdown join remain outside the queue gate; quit still cancels queued jobs
and finishes an upload already in progress. Repeated quit is supported.

This deliberately trades result-queue backpressure for memory: if an application
keeps accepting images without receiving completions, queued results and their
GPU resources can grow. The bounded job queue limits pending jobs, not total
retained images. Ordinary renderer ticks drain results; callers of the cache
must likewise receive them. No timeout, polling loop, or notification loss is
used to break the dependency cycle.

The focused native GPU regressions in `wgpu/src/image/cache/tests.rs` coordinate
on submission entry and completion notifications. They cover destruction past
the former result capacity, complete ordered success/error delivery without a
concurrent consumer, and repeated/idle quit. They are opt-in because they require
a native GPU adapter. Run with an available native backend:

```sh
WGPU_BACKEND=vulkan cargo test -p iced_wgpu --features image image::cache::tests -- --ignored
```

### Business boundary and upstream proposals

iced owns generic rendering/lifecycle extension points. mpv owns playback timing,
scheduling and its host ABI; JellyPilot owns host lifetime, IPC, playback policy,
settings, tray, locale, packaging and capability errors. Do not import those
business rules into iced. See [mpv fork maintenance](https://github.com/hewel/mpv/blob/iced-player/DOCS/fork-maintenance.md)
and the [application maintenance contract][app-maintenance].

The generic factory and optional queue hook are **candidates for discussion with
upstream**, not accepted upstream APIs or promises of acceptance. Follow
[CONTRIBUTING.md](CONTRIBUTING.md); propose independently reviewable generic needs,
not an mpv-specific renderer or a stock format-policy change.

### Native example integration

[`examples/mpv_sdr_gpu`](examples/mpv_sdr_gpu/README.md) now provides a reusable
`Player` library, normal shader widget, and custom compositor using the existing
daemon factory and queue hook. Its application no longer implements the winit
event loop or `UserInterface` lifecycle itself. Playback policy remains in this
example, not in core iced.

- ABI v1 remains the default; `--host-abi v2` exercises the color-capable legacy
  prefix and `--host-abi v3` opts into asynchronous timeline handoff. This requires
  the corresponding mpv fork API; there is no silent ABI fallback.
- Each of three slots owns a timeline semaphore for the entire host session.
  mpv waits at `2*n` and signals `2*n+1`; the host copy waits for `2*n+1` and
  signals `2*n+2`. Only scheduled successful release authorizes a copy. Errors
  promise no signal and quarantine the session instead of enqueueing a wait.
- The wgpu 30 Vulkan HAL's one-shot wait/signal attachments and matching submit
  are one queue-gated transaction. Unconsumed attachments are removed on unwind.
  The renderer and its image worker share the same `QueueSynchronization`.
- mpv's wakeup callback drives events. A completion worker sleeps on a channel
  and waits for specific submitted copies, outside the queue gate. It recycles
  capacity and wakes the UI only for retry, resize, or failure. There is no 5 ms
  poll timer, nor any polling, mpv API call, or thread join inside the queue gate.
- Shutdown stops acquisition, joins mpv, drains and joins the completion worker,
  then completes outstanding wgpu work before destroying images and semaphores.
  Resize replaces only idle images and retains semaphore values. The `Player`
  retains its session when the daemon temporarily has no windows.

The opt-in `native_smoke` executable exercises actual playback, concurrent image
uploads and screenshots, paused resize/seek, zero-window reopen, stop/reload and
shutdown. It is separate from ordinary headless tests. Its framebuffer checks
are not human color/HDR acceptance or the application's joint acceptance.

## Synchronizing one dependency group

Start from a clean, preserved product `main`; do not discard someone else's
changes. Use a `sync/*` branch and a **real merge of an exact official commit**.
Never squash an upstream sync or rewrite published history. Keep unrelated iced,
mpv, and other dependency upgrades separate so failures have an attributable
change set. If an ABI/type-compatible dependency group must move together, explain
that coupling in its PR and validate it as one unit; do not mix iced crate sources.

The following are maintainer instructions, not commands run by this document:

1. Inspect `git remote -v`. Only if `upstream` is absent and configuration is
   intentionally approved, add it explicitly:
   `git remote add upstream https://github.com/iced-rs/iced.git`.
   If it exists, verify its URL; do not silently replace it.
2. Fetch with `git fetch upstream master`. Record the full target SHA from
   `git rev-parse upstream/master`, verify it against the official source/history,
   and record `git merge-base main upstream/master`. A moving branch is not a pin.
3. Set `UPSTREAM_SHA` to the reviewed full SHA. Create
   `git switch -c sync/iced-SHORT_SHA main` (replace `SHORT_SHA`), then run
   `git merge --no-ff --no-commit "$UPSTREAM_SHA"`. Resolve conflicts against the
   contracts above and the full local commit history, not only the example.
4. Run the gates below, inspect the resolution, and commit the merge preserving
   both parents. Submit a PR into existing `main` with the report below. Retain
   that merge ancestry when integrating the PR: no squash/rebase integration.
   Publication and PR merge require their own authorization.

`rerere` is optional: a maintainer may deliberately enable repository-local
`git config --local rerere.enabled true` and
`git config --local rerere.autoupdate false`. Never enable it automatically.
Review reused resolutions and rerun acceptance; a remembered resolution is not proof.

## Synchronization acceptance

Run the existing four compile groups from this repository. The no-default-features
case explicitly retains `thread-pool` so it tests an actual native executor:

```sh
cargo check -p iced --features advanced,image,svg
cargo check -p iced --features debug,tester,hot,advanced,image,svg
cargo check -p iced --no-default-features --features wgpu,advanced,image,svg,x11,wayland,thread-pool
cargo build -p mpv_sdr_gpu
```

Then use the application's maintained [joint acceptance entry point][app-maintenance]
and [opt-in native regressions][app-regressions] as the **single source of commands,
media requirements, report paths and pass criteria**. Do not copy its command
catalog or dependency/version inventory here. Compile/startup smoke alone does
not cover joint GPU playback, concurrent images/screenshots, resize and reopen,
external playback, or real desktop tray/locale behavior. Run the actual native
regressions, not a headless substitute for tray interaction.

Perform the separate [manual three-way color comparison][app-color] against the
accepted native/iced/application surfaces. Record its evidence separately; never
silently regenerate the reference or retune color to make a sync pass. Report
unavailable GPU/desktop/media prerequisites as unverified, not passing.

### Sync PR report template

- **Scope:** dependency group, reason for any coupled updates, excluded changes.
- **Provenance:** old product SHA; old/new official full SHAs; remote URL;
  merge-base; resulting merge SHA/parents; local commits retained or intentionally
  changed, with rationale and conflict-resolution notes.
- **Boundary:** factory/renderer identity, queue ownership and lock/callback
  changes, device/surface teardown, format behavior and host ABI compatibility.
- **Evidence:** four compile commands/results; application revision and maintained
  acceptance command/report locations; GPU/desktop/media environment; manual
  color evidence; real tray/locale result; failures and checks not performed.
- **Consumption:** published fork revision, application pin/lockfile change,
  vendor provenance and complete artifact manifest/hash references.
- **Rollback:** known-good application revision and matching complete artifact
  set; exact restoration path and any remaining risks. Approval/publication state
  is explicit, never inferred from green checks.

## Application pinning and rollback

JellyPilot's cutover target is published commit
`2f114f845d9ba0a8489364edf752be6234ba8f73`, replacing its former
`3e32da72` base plus exported extension patch. This records the cutover, not a
second maintained dependency inventory. The application's
[iced source pin][app-pin], lockfile, vendor preparation and
[maintenance instructions][app-maintenance] remain authoritative. Keep the vendor
workflow and route all iced crates to that one verified source. Do not edit
`target/vendor/iced` or revive the old patch as an independent source of changes.
Future iced fixes are commits, then a published full-SHA application pin update.

Rollback the **whole known-good application pin/artifact set**: application
revision, source pins and lockfile, corresponding prepared vendor source, and
matching executable/libmpv/baseline/manifest artifacts. Use the application's
maintained preparation/build/recovery commands; never combine a new executable
with an old native library or stale vendor tree. Record artifact provenance and
hashes from the existing manifest, not a new version system. Reverting a published
application cutover is a new commit, not a reset or history rewrite; an emergency
previous release uses its complete matching artifacts. An explicit external-mode
recovery is a user choice, not evidence that embedded acceptance passed.

[app-maintenance]: https://github.com/hewel/jellypilot/blob/main/README.md#fork-maintenance-and-joint-acceptance
[app-regressions]: https://github.com/hewel/jellypilot/blob/main/docs/agents/validation.md#opt-in-native-regressions
[app-color]: https://github.com/hewel/jellypilot/blob/main/README.md#manual-three-way-color-comparison
[app-pin]: https://github.com/hewel/jellypilot/blob/main/tools/embedded-mpv/iced-source.json
