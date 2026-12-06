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
                "enc" => {
                    if let Some(c) = v.as_str().filter(|c| META.codecs.iter().any(|k| k.id == *c)) {
                        self.enc = c.to_string();
                    }
                }
                "enc_out" => {
                    if let Some(c) = v.as_str().filter(|c| *c == "same" || META.codecs.iter().any(|k| k.id == *c)) {
                        self.enc_out = c.to_string();
                    }
                }
                "channels" => self.channels = (v.as_u64().unwrap_or(3) as u32).clamp(1, 3),
                "bytes" => self.yuv = v.as_str() == Some("yuv"),
                "drift" => self.drift = v.as_bool().unwrap_or(true),
                "pixel" => self.pixel = v.as_bool().unwrap_or(false),
                "res" => {
                    // only the sizes the engine is built for (buffer layouts depend on it)
                    if let Some(r) = v.as_str().filter(|r| META.resolutions.iter().any(|k| k == r)) {
                        self.res = r.to_string();
                    }
                }
                _ => {
                    if let Some(f) = v.as_f64().filter(|f| f.is_finite()) {
                        if self.k.contains_key(key) {
                            self.k.insert(key.clone(), f.clamp(0.0, 1.0)); // every knob runs 0..1
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_only_accepts_what_the_engine_supports() {
        let mut p = Patch::default();
        p.apply(&serde_json::json!({"res": "123x45", "enc": "mp3", "enc_out": "nope", "channels": 9, "phaser": 7.5, "wah": -2, "nosuchknob": 1.0}));
        assert_eq!(p.res, Patch::default().res);
        assert_eq!((p.enc.as_str(), p.enc_out.as_str(), p.channels), ("ulaw", "same", 3));
        assert_eq!((p.g("phaser"), p.g("wah")), (1.0, 0.0));
        assert!(!p.k.contains_key("nosuchknob"));
        p.apply(&serde_json::json!({"res": "1280x720", "enc": "s16be", "channels": 1, "phaser": 0.4}));
        assert_eq!((p.res.as_str(), p.enc.as_str(), p.channels, p.g("phaser")), ("1280x720", "s16be", 1, 0.4));
    }
}
