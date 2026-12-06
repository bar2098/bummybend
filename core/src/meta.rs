//! The effect list, groups and constants (data/effects.json), the shaders, and the 8-bit codec tables.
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
    /// (decode table: byte -> sample in [-1, 1), encode table: 16-bit sample + 32768 -> nearest byte) of an 8-bit codec.
    pub fn tables(&self, codec: &str) -> Option<&'static (Vec<f32>, Vec<u8>)> {
        static TABLES: LazyLock<HashMap<&'static str, (Vec<f32>, Vec<u8>)>> =
            LazyLock::new(|| ["ulaw", "alaw", "pcm", "s8"].into_iter().map(|c| (c, codec_tables(c))).collect());
        TABLES.get(codec)
    }
}

/// The linear 16-bit value of each byte, for G.711 U-Law / A-Law and 8-bit PCM.
fn linear_values(codec: &str) -> [i32; 256] {
    std::array::from_fn(|i| {
        let i = i as i32;
        match codec {
            "ulaw" => {
                let u = !i & 0xFF;
                let t = (((u & 0x0F) << 3) + 0x84) << ((u & 0x70) >> 4);
                if u & 0x80 != 0 { 0x84 - t } else { t - 0x84 }
            }
            "alaw" => {
                let a = i ^ 0x55;
                let seg = (a & 0x70) >> 4;
                let mut t = (a & 0x0F) << 4;
                t = match seg { 0 => t + 8, 1 => t + 0x108, _ => (t + 0x108) << (seg - 1) };
                if a & 0x80 != 0 { t } else { -t }
            }
            "s8" => ((i ^ 0x80) - 128) * 256,
            _ => (i - 128) * 256,
        }
    })
}

fn codec_tables(codec: &str) -> (Vec<f32>, Vec<u8>) {
    let lin = linear_values(codec);
    let decode = lin.iter().map(|v| (*v as f64 / 32768.0) as f32).collect();
    // bytes sorted by their linear value; each sample goes to the nearest one (ties to the higher
    // neighbour, and among bytes with the same value, to the last)
    let mut order: Vec<usize> = (0..256).collect();
    order.sort_by_key(|i| (lin[*i], *i));
    let vals: Vec<i64> = order.iter().map(|i| lin[*i] as i64).collect();
    let last: Vec<usize> = (0..256).map(|i| (i..256).take_while(|j| vals[*j] == vals[i]).last().unwrap()).collect();
    let encode = (-32768i64..32768).map(|v| {
        let k = vals.partition_point(|x| *x < v).clamp(1, 255);
        let mut pick = if (vals[k] - v).abs() <= (vals[k - 1] - v).abs() { k } else { k - 1 };
        if v <= vals[0] {
            pick = 0;
        }
        order[last[pick]] as u8
    }).collect();
    (decode, encode)
}

pub static META: LazyLock<Meta> = LazyLock::new(|| {
    let mut m: Meta = serde_json::from_str(include_str!("../data/effects.json")).expect("effects.json");
    m.slot = m.effects.iter().enumerate().map(|(i, e)| (e.id.clone(), i)).collect();
    m
});

const BEND: &str = include_str!("../shaders/bend.wgsl");
pub const COMPOSITE: &str = include_str!("../shaders/composite.wgsl");
pub const BLIT: &str = include_str!("../shaders/blit.wgsl");

/// The FFT pass's rotations, two ways. bend.wgsl as written reads them from a table that each block fills
/// once; the other way works each one out with cos / sin where it is used. Measured on the same frames: the
/// table is 1.5x faster on a phone's Adreno 650 and 20% slower on a Steam Deck's Radeon. So phones run the
/// shader as written, and everything else gets these three pieces swapped (table text, cos / sin text).
const FFT_TABLE_TO_TRIG: [(&str, &str); 3] = [
    ("  twc[t] = c0; tws[t] = sin(TAU * f32(t) / 512.0);\n", ""),
    ("    let j = (t % half) << (9u - s);\n    let wr = twc[j]; let wi = -tws[j];\n",
     "    let ang = -TAU * f32(t % half) / f32(m);\n    let wr = cos(ang); let wi = sin(ang);\n"),
    ("    let j = (t % half) << (9u - s);\n    let wr = twc[j]; let wi = tws[j];\n",
     "    let ang = TAU * f32(t % half) / f32(m);\n    let wr = cos(ang); let wi = sin(ang);\n"),
];

/// The bend shader with samples stored as f16 (half the memory traffic) or f32. Maths is always f32.
/// Set BUMMY_BEND_SHADER=/path/to/bend.wgsl to try an edited shader without rebuilding the app, and
/// BUMMY_FFT_TABLE=1 or 0 to pick how the FFT pass gets its rotations (see above) instead of by platform.
pub fn bend_shader(half: bool) -> String {
    let edited = std::env::var("BUMMY_BEND_SHADER").ok().and_then(|p| std::fs::read_to_string(p).ok());
    let table = match std::env::var("BUMMY_FFT_TABLE").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => cfg!(any(target_os = "android", target_os = "ios")),
    };
    let body = bend_body(edited.as_deref().unwrap_or(BEND), table);
    format!("{}{body}", if half { "enable f16;\nalias SF = f16;\n" } else { "alias SF = f32;\n" })
}

/// The shader text in the wanted FFT form. Line ends are made LF first: a checkout on Windows may have turned
/// them into CR LF, and the pieces swapped here are written with LF.
fn bend_body(source: &str, table: bool) -> String {
    let mut body = source.replace("\r\n", "\n");
    if !table {
        for (from, to) in FFT_TABLE_TO_TRIG {
            body = body.replacen(from, to, 1);
        }
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fft_shader_has_both_forms() {
        // each piece of table text is in the shader exactly once, so the swap cannot quietly stop applying
        let table = bend_body(BEND, true);
        for (from, _) in FFT_TABLE_TO_TRIG {
            assert_eq!(table.matches(from).count(), 1, "not exactly once in bend.wgsl: {from:?}");
        }
        assert_eq!(table.matches("twc[j]").count(), 2);
        let trig = bend_body(BEND, false);
        assert!(!trig.contains("twc[j]") && !trig.contains("tws[j]") && !trig.contains("twc[t] ="), "table reads left in the cos / sin form");
        assert_eq!(trig.matches("let wr = cos(ang); let wi = sin(ang);").count(), 2);
        // and it applies whatever line ends the checkout gave the file (git on Windows turns LF into CR LF)
        let windows = table.replace('\n', "\r\n");
        assert_eq!(bend_body(&windows, false), trig);
        assert_eq!(bend_body(&windows, true), table);
    }

    #[test]
    fn g711_tables() {
        let (dec, enc) = META.tables("ulaw").unwrap();
        // silence is byte 0xFF in U-Law, full scale negative is 0x00
        assert_eq!(dec[0xFF], 0.0);
        assert_eq!(dec[0x00], -32124.0 / 32768.0);
        assert_eq!(enc[32768], 0xFF);
        let (dec, enc) = META.tables("alaw").unwrap();
        assert_eq!(dec[0xD5], 8.0 / 32768.0);
        assert_eq!(enc[32768 + 8], 0xD5);
        // every byte survives a decode -> encode round trip (except bytes that share a value with another)
        for codec in ["ulaw", "alaw", "pcm", "s8"] {
            let (dec, enc) = META.tables(codec).unwrap();
            let lin = linear_values(codec);
            for b in 0..256usize {
                let back = enc[(lin[b] + 32768) as usize] as usize;
                assert_eq!(lin[back], lin[b], "{codec} byte {b}");
                assert!((dec[b] * 32768.0 - lin[b] as f32).abs() < 0.01);
            }
        }
    }

    /// One-off check against the tables the Python app generated (kept while data/tables.bin exists).
    #[test]
    fn tables_match_python() {
        let Ok(blob) = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/data/tables.bin")) else { return };
        for (i, codec) in ["ulaw", "alaw", "pcm", "s8"].iter().enumerate() {
            let t = &blob[i * (1024 + 65536)..(i + 1) * (1024 + 65536)];
            let (dec, enc) = META.tables(codec).unwrap();
            let want: Vec<f32> = t[..1024].chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
            assert_eq!(*dec, want, "{codec} decode");
            assert!(enc[..] == t[1024..], "{codec} encode");
        }
    }
}
