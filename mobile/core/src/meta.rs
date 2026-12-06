//! The effect list, groups and constants, exported from the desktop app (mobile/tools/export.py).
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use serde::Deserialize;

#[derive(Deserialize, Clone, Debug)]
pub struct Effect {
    pub id: String,
    pub group: String,
    pub name: String,
    pub x: String,
    pub xdef: f64,
    pub y: Option<String>,
    pub ydef: f64,
    pub hint: String,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Group {
    pub key: String,
    pub title: String,
    #[serde(rename = "where")]
    pub where_: String,
    pub tab: String,
    pub color: [f32; 3],
}

#[derive(Deserialize, Clone, Debug)]
pub struct Codec {
    pub id: String,
    pub name: String,
    pub bytes: u32,
}

#[derive(Deserialize, Debug)]
pub struct Pipelines {
    pub pointwise: Vec<String>,
    pub chunked: Vec<String>,
    pub other: Vec<String>,
}

#[derive(Deserialize, Debug)]
#[allow(non_snake_case)]
pub struct Consts {
    pub FX_VEC4: usize,
    pub HMAX: usize,
    pub TAPS: usize,
    pub AUDIO_N: usize,
    pub CHUNK: usize,
    pub LUT_ENC: usize,
    pub LUT_TAPS: usize,
    pub LUT_ROWS: usize,
    pub LUT_SIZE: usize,
    pub PARAMS_SIZE: usize,
    pub BITDELAY_D: usize,
}

#[derive(Deserialize, Debug)]
pub struct Meta {
    pub effects: Vec<Effect>,
    pub groups: Vec<Group>,
    pub chain: Vec<String>,
    pub sets: HashMap<String, HashSet<String>>,
    pub codecs: Vec<Codec>,
    pub resolutions: Vec<String>,
    pub pipelines: Pipelines,
    pub read_only_bindings: Vec<u32>,
    pub bindings: u32,
    #[serde(rename = "const")]
    pub c: Consts,
    #[serde(skip)]
    pub slot: HashMap<String, usize>,
}

impl Meta {
    pub fn set(&self, name: &str) -> &HashSet<String> {
        &self.sets[name]
    }
    pub fn effect(&self, id: &str) -> Option<&Effect> {
        self.slot.get(id).and_then(|i| self.effects.get(*i))
    }
    pub fn sample_bytes(&self, codec: &str) -> u32 {
        self.codecs.iter().find(|c| c.id == codec).map(|c| c.bytes).unwrap_or(1)
    }
    /// (decode table, encode table) of an 8-bit codec.
    pub fn tables(&self, codec: &str) -> Option<(&'static [u8], &'static [u8])> {
        static TABLES: &[u8] = include_bytes!("../data/tables.bin");
        let i = self.codecs.iter().filter(|c| c.bytes == 1).position(|c| c.id == codec)?;
        let one = 1024 + 65536;
        let t = &TABLES[i * one..(i + 1) * one];
        Some((&t[..1024], &t[1024..]))
    }
}

pub static META: LazyLock<Meta> = LazyLock::new(|| {
    let mut m: Meta = serde_json::from_str(include_str!("../data/meta.json")).expect("meta.json");
    m.slot = m.effects.iter().enumerate().map(|(i, e)| (e.id.clone(), i)).collect();
    m
});

pub const COMPUTE_F16: &str = include_str!("../data/compute_f16.wgsl");
pub const COMPUTE_F32: &str = include_str!("../data/compute_f32.wgsl");
pub const COMPOSITE: &str = include_str!("../data/composite.wgsl");
pub const BLIT: &str = include_str!("../data/blit.wgsl");
