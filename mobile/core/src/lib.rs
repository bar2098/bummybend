//! bummybend's core for phones and tablets: the GPU engine and (soon) the touch UI.
pub mod app;
pub mod derived;
pub mod engine;
pub mod meta;
pub mod midi;
pub mod patch;
pub mod pyrandom;
pub mod ui;

pub use egui_wgpu::wgpu;
