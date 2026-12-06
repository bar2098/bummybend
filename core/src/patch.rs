//! The patch: every knob and switch (the desktop app's `P`).
use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::meta::META;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Patch {
    /// `<id>` (0 = off .. 1 = max), `<id>_x`, `<id>_y` and `mix`, all 0..1
    pub k: HashMap<String, f64>,
    pub enc: String,
    pub enc_out: String,
    pub channels: u32,
    pub yuv: bool,
    pub drift: bool,
    pub pixel: bool,
    pub freeze: bool,
    pub res: String,
}

impl Default for Patch {
    fn default() -> Self {
        let mut k = HashMap::new();
        for e in &META.effects {
            k.insert(e.id.clone(), 0.0);
            k.insert(format!("{}_x", e.id), e.xdef);
            if e.y.is_some() {
                k.insert(format!("{}_y", e.id), e.ydef);
            }
        }
        k.insert("mix".into(), 1.0);
        Patch { k, enc: "ulaw".into(), enc_out: "same".into(), channels: 3, yuv: false, drift: true, pixel: false,
                freeze: false, res: "1920x1080".into() }
    }
}

impl Patch {
    pub fn g(&self, name: &str) -> f64 {
        self.k.get(name).copied().unwrap_or(0.0)
    }
    pub fn gd(&self, name: &str, default: f64) -> f64 {
        self.k.get(name).copied().unwrap_or(default)
    }
    pub fn on(&self, name: &str) -> bool {
        self.g(name) > 0.0
    }
    pub fn set(&mut self, name: &str, v: f64) {
        self.k.insert(name.to_string(), v);
    }
    pub fn any_on<'a>(&self, names: impl IntoIterator<Item = &'a String>) -> bool {
        names.into_iter().any(|n| self.on(n))
    }
    pub fn kill(&mut self) {
        for e in &META.effects {
            self.k.insert(e.id.clone(), 0.0);
        }
    }
    /// The write codec, forced to the same sample width as the read codec.
    pub fn out_codec(&self) -> &str {
        if self.enc_out == "same" || META.sample_bytes(&self.enc_out) != META.sample_bytes(&self.enc) {
            &self.enc
        } else {
            &self.enc_out
        }
    }
    pub fn size(&self) -> (u32, u32) {
        let mut it = self.res.split('x').filter_map(|v| v.parse().ok());
        (it.next().unwrap_or(1280), it.next().unwrap_or(720))
    }
    /// Apply a JSON object of overrides (golden cases, scenes): numbers are knobs, the rest are named settings.
    pub fn apply(&mut self, patch: &serde_json::Value) {
        let Some(obj) = patch.as_object() else { return };
        for (key, v) in obj {
            match key.as_str() {
                "enc" => self.enc = v.as_str().unwrap_or("ulaw").into(),
                "enc_out" => self.enc_out = v.as_str().unwrap_or("same").into(),
                "channels" => self.channels = v.as_u64().unwrap_or(3) as u32,
                "bytes" => self.yuv = v.as_str() == Some("yuv"),
                "drift" => self.drift = v.as_bool().unwrap_or(true),
                "pixel" => self.pixel = v.as_bool().unwrap_or(false),
                "res" => self.res = v.as_str().unwrap_or("1920x1080").into(),
                _ => {
                    if let Some(f) = v.as_f64() {
                        if self.k.contains_key(key) {
                            self.k.insert(key.clone(), f);
                        }
                    }
                }
            }
        }
    }
}
