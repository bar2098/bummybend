//! bummybend's core, shared by every platform: the GPU engine, the controls, MIDI, scenes and the self-test.
pub mod app;
pub mod convert;
pub mod derived;
pub mod engine;
#[cfg(feature = "h264")]
pub mod h264;
pub mod jpeg;
pub mod meta;
pub mod midi;
pub mod mosh;
pub mod patch;
pub mod pyrandom;
pub mod selftest;
pub mod ui;

pub use egui_wgpu::wgpu;

/// Minimal block_on for wgpu's setup futures (they resolve without a reactor).
pub fn block_on<F: std::future::Future>(f: F) -> F::Output {
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    fn raw() -> RawWaker {
        fn no(_: *const ()) {}
        fn clone(_: *const ()) -> RawWaker {
            raw()
        }
        static VT: RawWakerVTable = RawWakerVTable::new(clone, no, no, no);
        RawWaker::new(std::ptr::null(), &VT)
    }
    let waker = unsafe { Waker::from_raw(raw()) };
    let mut cx = Context::from_waker(&waker);
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}
