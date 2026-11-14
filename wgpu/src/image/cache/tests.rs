use crate::core::image;
use crate::graphics::{Shell, shell::Notifier};
use crate::{Engine, QueueGuard, QueueSynchronization};

use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::{self, ThreadId};
use std::time::Duration;

// One more than the old result capacity. Consumers deliberately do not receive
// anything until the worker has reached this backlog.
const BACKLOG: usize = 1_001;

struct Notify(mpsc::Sender<()>);

impl Notifier for Notify {
    fn tick(&self) {
        self.0.send(()).unwrap();
    }

    fn request_redraw(&self) {}
    fn invalidate_layout(&self) {}
}

struct Gate {
    owner: Mutex<Option<ThreadId>>,
    available: Condvar,
    entered: mpsc::Sender<()>,
}

// SAFETY: the owner is assigned under a mutex and retained until unlock on that
// same thread. The condition variable blocks contenders without spinning.
#[allow(unsafe_code)]
unsafe impl QueueSynchronization for Gate {
    fn lock(&self) {
        let current = thread::current().id();
        let mut owner = self.owner.lock().unwrap();
        assert_ne!(*owner, Some(current), "queue gate reentry");

        while owner.is_some() {
            owner = self.available.wait(owner).unwrap();
        }

        *owner = Some(current);
        let _ = self.entered.send(());
    }

    unsafe fn unlock(&self) {
        let mut owner = self.owner.lock().unwrap();
        assert_eq!(owner.take(), Some(thread::current().id()));
        self.available.notify_one();
    }
}

fn engine(shell: Shell, gate: Option<Arc<dyn QueueSynchronization>>) -> Engine {
    futures::executor::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .unwrap();
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();

        match gate {
            Some(gate) => Engine::new_with_queue_synchronization(
                &adapter,
                device,
                queue,
                wgpu::TextureFormat::Rgba8Unorm,
                None,
                shell,
                gate,
            ),
            None => Engine::new(
                &adapter,
                device,
                queue,
                wgpu::TextureFormat::Rgba8Unorm,
                None,
                shell,
            ),
        }
    })
}

// The deadline only turns a deadlock into a test failure. All ordering within
// the scenario comes from channels and actual upload completion, never sleeps.
fn completes(scenario: impl FnOnce() + Send + 'static) {
    let (done, completion) = mpsc::channel();
    let thread = thread::spawn(move || {
        scenario();
        done.send(()).unwrap();
    });

    completion
        .recv_timeout(Duration::from_secs(30))
        .expect("image worker scenario did not complete");
    thread.join().unwrap();
}

fn image() -> image::Handle {
    image::Handle::from_rgba(1, 1, [1, 231, 77, 255].to_vec())
}

#[test]
#[ignore = "requires a native GPU adapter"]
fn unread_upload_backlog_does_not_block_cache_drop() {
    completes(|| {
        let (entered, submissions) = mpsc::channel();
        let gate = Arc::new(Gate {
            owner: Mutex::new(None),
            available: Condvar::new(),
            entered,
        });
        let (tick, ticks) = mpsc::channel();
        let engine = engine(Shell::new(Notify(tick)), Some(gate.clone()));
        let mut cache = engine.create_image_cache();

        for _ in 0..BACKLOG {
            cache.allocate_image(&image(), |_| panic!("cache has not received yet"));
        }

        for _ in 0..BACKLOG {
            submissions.recv().unwrap();
        }
        for _ in 0..BACKLOG - 1 {
            ticks.recv().unwrap();
        }

        // The final upload has entered its submit transaction, so quit cannot
        // cancel it before it sends the result that overflowed the old channel.
        drop(cache);
        ticks.recv().unwrap();

        // Shutdown releases the gate and joins the worker outside it. Retaining
        // the engine also exercises destruction of unreceived GPU resources.
        let submission = {
            let _guard = QueueGuard::acquire(gate.as_ref());
            engine.queue.submit([])
        };
        let _ = engine
            .device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: None,
            })
            .unwrap();
    });
}

#[test]
#[ignore = "requires a native GPU adapter"]
fn upload_and_error_backlogs_deliver_every_allocation_once() {
    completes(|| {
        let (tick, ticks) = mpsc::channel();
        let engine = engine(Shell::new(Notify(tick)), None);
        let mut cache = engine.create_image_cache();
        let (result, results) = mpsc::channel();

        for index in 0..BACKLOG * 2 {
            let valid = index % 2 == 1;
            let handle = if valid {
                image()
            } else {
                image::Handle::from_rgba(1, 1, Vec::new())
            };
            let result = result.clone();
            cache.allocate_image(&handle, move |allocation| {
                assert_eq!(allocation.is_ok(), valid);
                if let Ok(allocation) = &allocation {
                    assert_eq!(allocation.size(), crate::core::Size::new(1, 1));
                }
                result.send(index).unwrap();
            });
        }

        // Each pair ends with a real upload. Its tick follows the result send,
        // so this proves the entire mixed backlog is ready before reception.
        for _ in 0..BACKLOG {
            ticks.recv().unwrap();
        }
        assert_eq!(results.try_recv(), Err(mpsc::TryRecvError::Empty));

        cache.receive();
        assert_eq!(
            results.try_iter().collect::<Vec<_>>(),
            (0..BACKLOG * 2).collect::<Vec<_>>()
        );
        cache.receive();
        assert_eq!(results.try_recv(), Err(mpsc::TryRecvError::Empty));

        cache.worker.quit();
        cache.worker.quit();
        drop(cache);
    });
}

#[test]
#[ignore = "requires a native GPU adapter"]
fn idle_worker_can_quit_repeatedly() {
    completes(|| {
        let engine = engine(Shell::headless(), None);
        let mut cache = engine.create_image_cache();
        cache.worker.quit();
        cache.worker.quit();
        drop(cache);
    });
}
