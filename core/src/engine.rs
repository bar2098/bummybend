//! GPU engine: uploads a frame, runs the bend pipeline as compute passes, composites the picture.
//! A port of bummybend/engine.py; the shaders are the desktop app's own (see data/).
use std::collections::HashMap;

use egui_wgpu::wgpu;
use wgpu::{BufferUsages as BU, TextureUsages as TU};

use crate::derived::Derived;
use crate::meta::{bend_shader, BLIT, COMPOSITE, META};
use crate::patch::Patch;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum B {
    A,
    B,
    ByteA,
    ByteB,
    S2,
    Dummy,
}

/// Open the GPU: the one wgpu prefers or, if that one cannot be used, any other this machine has.
pub async fn request_device(instance: &wgpu::Instance, surface: Option<&wgpu::Surface<'_>>) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue), String> {
    let first = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: surface,
            force_fallback_adapter: false,
            ..Default::default()
        })
        .await
        .map_err(|e| format!("no GPU found: {e}"))?;
    let why = match open(&first).await {
        Ok((device, queue)) => return Ok((first, device, queue)),
        Err(e) => e,
    };
    // The preferred GPU cannot be used (a driver that fails to start, or a translation layer listing a GPU
    // it cannot open): try whatever else is there, real GPUs before software ones.
    let skip = first.get_info();
    let mut others = instance.enumerate_adapters(wgpu::Backends::all()).await;
    others.sort_by_key(|a| match a.get_info().device_type {
        wgpu::DeviceType::DiscreteGpu => 0,
        wgpu::DeviceType::IntegratedGpu => 1,
        wgpu::DeviceType::Other => 2,
        wgpu::DeviceType::VirtualGpu => 3,
        wgpu::DeviceType::Cpu => 4,
    });
    for adapter in others {
        let info = adapter.get_info();
        let same = (info.backend, info.device, &info.name) == (skip.backend, skip.device, &skip.name);
        if same || surface.is_some_and(|s| !adapter.is_surface_supported(s)) {
            continue;
        }
        if let Ok((device, queue)) = open(&adapter).await {
            log::warn!("{} ({:?}) cannot be used: {why}. Using {} ({:?})", skip.name, skip.backend, info.name, info.backend);
            return Ok((adapter, device, queue));
        }
    }
    Err(why)
}

async fn open(adapter: &wgpu::Adapter) -> Result<(wgpu::Device, wgpu::Queue), String> {
    let lim = adapter.limits();
    if lim.max_storage_buffers_per_shader_stage < META.bindings - 1 {
        return Err(format!("this GPU allows {} storage buffers per shader, bummybend needs {}",
                           lim.max_storage_buffers_per_shader_stage, META.bindings - 1));
    }
    // f16 sample storage halves the memory traffic of every pass, where the GPU supports it
    // (BUMMY_NO_F16=1 forces the f32 path, to test what GPUs without f16 run)
    let no_f16 = std::env::var("BUMMY_NO_F16").is_ok_and(|v| v == "1");
    let feats = if no_f16 { wgpu::Features::empty() } else { adapter.features() & wgpu::Features::SHADER_F16 };
    adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("bummybend"),
            required_features: feats,
            required_limits: lim,
            ..Default::default()
        })
        .await
        .map_err(|e| format!("could not open the GPU: {e}"))
}

struct Sized {
    a: wgpu::Buffer,
    b: wgpu::Buffer,
    s2: wgpu::Buffer,
    echo_prev: wgpu::Buffer,
    melt_mem: wgpu::Buffer,
    slip_prev: wgpu::Buffer,
    byte_a: wgpu::Buffer,
    byte_b: wgpu::Buffer,
    scan_w: wgpu::Buffer,
    scan_b: wgpu::Buffer,
    inpix: wgpu::Buffer,
    inpix2: wgpu::Buffer,
    outpix: wgpu::Buffer,
    hist: Option<wgpu::Buffer>,
    spec_mem: Option<wgpu::Buffer>,
    fft_t: Option<wgpu::Buffer>,
    dram_mem: Option<wgpu::Buffer>,
    bent: wgpu::Texture,
    clean: wgpu::Texture,
}

struct Out {
    w: u32,
    h: u32,
    cur: wgpu::Texture,
    prev: wgpu::Texture,
    cur_view: wgpu::TextureView,
    cgroup: wgpu::BindGroup,
    bgroup: wgpu::BindGroup,
}

pub struct Engine {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub half: bool,
    es: u64,
    layout: wgpu::BindGroupLayout,
    pipes: HashMap<String, wgpu::ComputePipeline>,
    params: wgpu::Buffer,
    lut: wgpu::Buffer,
    audio: wgpu::Buffer,
    grab: wgpu::Buffer,
    dummy: wgpu::Buffer,
    no_hist: wgpu::Buffer,
    no_spec: wgpu::Buffer,
    no_fft: wgpu::Buffer,
    no_dram: wgpu::Buffer,
    enc_name: String,
    taps_key: Option<(u64, i64)>,
    lin: wgpu::Sampler,
    near: wgpu::Sampler,
    cuni: wgpu::Buffer,
    clayout: wgpu::BindGroupLayout,
    cpipe: wgpu::RenderPipeline,
    blayout: wgpu::BindGroupLayout,
    bmodule: wgpu::ShaderModule,
    bpipes: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    pub w: u32,
    pub h: u32,
    s: Option<Sized>,
    groups: HashMap<(B, B, B, B, B), wgpu::BindGroup>,
    out: Option<Out>,
    /// bumped whenever the composited texture is recreated (the UI re-registers its preview)
    pub out_version: u64,
    melt_ready: bool,
    slip_ready: bool,
    dram_ready: bool,
    new_input: bool,
    has_src2: bool,
    hhead: usize,
    pub hcount: usize,
    /// SOUND CARD LOOP ran this frame: `read_grab` has the samples to play
    pub loop_active: bool,
}

fn storage(device: &wgpu::Device, size: u64, usage: BU) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage, mapped_at_creation: false })
}

impl Engine {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        let d = &device;
        let m = &*META;
        let mut entries = vec![wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        }];
        for b in 1..m.bindings {
            let read_only = m.read_only_bindings.contains(&b);
            entries.push(wgpu::BindGroupLayoutEntry {
                binding: b,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            });
        }
        let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("bend"), entries: &entries });
        let half = d.features().contains(wgpu::Features::SHADER_F16);
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("bend"),
            source: wgpu::ShaderSource::Wgsl(bend_shader(half).into()),
        });
        let pl = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], ..Default::default() });
        let mut pipes = HashMap::new();
        for name in m.pipelines.pointwise.iter().chain(&m.pipelines.chunked).chain(&m.pipelines.other) {
            pipes.insert(name.clone(), d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(name),
                layout: Some(&pl),
                module: &module,
                entry_point: Some(name),
                // No zeroing of the passes' scratch memory (`var<workgroup>`: the FFT and SORT passes) before
                // they run: one thread would clear some 14 KB per block while the rest wait. Those passes
                // write every entry before they read it.
                compilation_options: wgpu::PipelineCompilationOptions { zero_initialize_workgroup_memory: false, ..Default::default() },
                cache: None,
            }));
        }
        let c = &m.c;
        let sc = BU::STORAGE | BU::COPY_DST;
        let params = storage(d, c.PARAMS_SIZE as u64, BU::UNIFORM | BU::COPY_DST);
        let lut = storage(d, c.LUT_SIZE as u64 * 4, sc);
        let audio = storage(d, c.AUDIO_N as u64 * 4, sc);
        let grab = storage(d, 800 * 4, BU::COPY_DST | BU::COPY_SRC);
        // small placeholders until the big buffers are needed (one each: a buffer can't be bound read-only and writable at once)
        let [dummy, no_hist, no_spec, no_fft, no_dram] = [(); 5].map(|_| storage(d, 1024, sc));

        let sampler = |f| d.create_sampler(&wgpu::SamplerDescriptor { mag_filter: f, min_filter: f, ..Default::default() });
        let (lin, near) = (sampler(wgpu::FilterMode::Linear), sampler(wgpu::FilterMode::Nearest));
        let cuni = storage(d, 32, BU::UNIFORM | BU::COPY_DST);
        let tex = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let samp = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let clayout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("composite"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                tex(1), tex(2), tex(3), samp(4), samp(5),
            ],
        });
        let cm = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("composite"), source: wgpu::ShaderSource::Wgsl(COMPOSITE.into()) });
        let cpipe = Self::quad_pipeline(d, &clayout, &cm, wgpu::TextureFormat::Rgba8Unorm);
        let blayout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("blit"), entries: &[tex(0), samp(1)] });
        let bmodule = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("blit"), source: wgpu::ShaderSource::Wgsl(BLIT.into()) });
        Engine {
            half, es: if half { 2 } else { 4 }, layout, pipes, params, lut, audio, grab, dummy, no_hist, no_spec, no_fft, no_dram,
            enc_name: String::new(), taps_key: None, lin, near, cuni, clayout, cpipe, blayout, bmodule, bpipes: HashMap::new(),
            w: 0, h: 0, s: None, groups: HashMap::new(), out: None, out_version: 0,
            melt_ready: false, slip_ready: false, dram_ready: false, new_input: false, has_src2: false, hhead: 0, hcount: 0, loop_active: false,
            device, queue,
        }
    }

    fn quad_pipeline(d: &wgpu::Device, layout: &wgpu::BindGroupLayout, module: &wgpu::ShaderModule, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
        let pl = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(layout)], ..Default::default() });
        d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&pl),
            vertex: wgpu::VertexState { module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState { module, entry_point: Some("fs"), targets: &[Some(format.into())], compilation_options: Default::default() }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    // ---- sizing -------------------------------------------------------------

    pub fn configure(&mut self, w: u32, h: u32) {
        if (w, h) == (self.w, self.h) && self.s.is_some() {
            return;
        }
        assert!((w * 4) % 256 == 0, "width must be a multiple of 64");
        let d = &self.device;
        let nb = (w * h * 3) as u64; // largest byte stream (RGB)
        let stor = BU::STORAGE | BU::COPY_SRC | BU::COPY_DST;
        let big = || storage(d, nb * 4, stor);
        let pix = || storage(d, (w * h * 4) as u64, stor);
        let texture = || d.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: TU::TEXTURE_BINDING | TU::COPY_DST | TU::COPY_SRC,
            view_formats: &[],
        });
        self.s = Some(Sized {
            a: big(), b: big(), s2: big(), echo_prev: big(), melt_mem: big(), slip_prev: big(), byte_a: big(), byte_b: big(),
            scan_w: big(), scan_b: storage(d, (nb / 1024 + 1024) * 4, stor),
            inpix: pix(), inpix2: pix(), outpix: pix(),
            hist: None, spec_mem: None, fft_t: None, dram_mem: None,
            bent: texture(), clean: texture(),
        });
        self.w = w;
        self.h = h;
        self.groups.clear();
        self.melt_ready = false;
        self.slip_ready = false;
        self.dram_ready = false;
        self.hhead = 0;
        self.hcount = 0;
        self.has_src2 = false;
        self.out = None; // rebuild composite bindings
    }

    /// Forget everything carried from earlier frames (echo tails, history, frozen spectra...), as if just
    /// started. The compiled shaders are kept: building them is the slow part, above all on phones.
    pub fn reset(&mut self) {
        let (w, h) = (self.w, self.h);
        self.s = None;
        self.enc_name.clear();
        self.taps_key = None;
        self.loop_active = false;
        self.new_input = false;
        if w > 0 {
            self.configure(w, h);
        }
    }

    /// frame: the input frame's bytes (RGBA pixels, or packed YUYV).
    pub fn upload(&mut self, frame: &[u8]) {
        if let Some(s) = &self.s {
            self.queue.write_buffer(&s.inpix, 0, &frame[..frame.len().min((self.w * self.h * 4) as usize)]);
            self.new_input = true;
        }
    }

    pub fn upload2(&mut self, frame: &[u8]) {
        if let Some(s) = &self.s {
            self.queue.write_buffer(&s.inpix2, 0, &frame[..frame.len().min((self.w * self.h * 4) as usize)]);
            self.has_src2 = true;
        }
    }

    pub fn set_audio(&mut self, samples: &[f32]) {
        let n = samples.len().min(META.c.AUDIO_N);
        self.queue.write_buffer(&self.audio, 0, bytemuck::cast_slice(&samples[..n]));
    }

    // ---- bend ---------------------------------------------------------------

    fn group(&mut self, src: B, dst: B, bsrc: B, bdst: B, s2: B) -> wgpu::BindGroup {
        let key = (src, dst, bsrc, bdst, s2);
        if let Some(g) = self.groups.get(&key) {
            return g.clone();
        }
        let s = self.s.as_ref().unwrap();
        let buf = |b: B| match b {
            B::A => &s.a,
            B::B => &s.b,
            B::ByteA => &s.byte_a,
            B::ByteB => &s.byte_b,
            B::S2 => &s.s2,
            B::Dummy => &self.dummy,
        };
        let res: [&wgpu::Buffer; 20] = [
            &self.params, buf(src), buf(dst), &s.inpix, &s.outpix, &self.lut, &s.echo_prev, &s.melt_mem, buf(bsrc), buf(bdst),
            &s.scan_w, &s.scan_b, s.hist.as_ref().unwrap_or(&self.no_hist), &s.inpix2, buf(s2), &s.slip_prev,
            s.spec_mem.as_ref().unwrap_or(&self.no_spec), &self.audio, s.fft_t.as_ref().unwrap_or(&self.no_fft),
            s.dram_mem.as_ref().unwrap_or(&self.no_dram),
        ];
        let entries: Vec<_> = res.iter().enumerate()
            .map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() }).collect();
        let g = self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.layout, entries: &entries });
        self.groups.insert(key, g.clone());
        g
    }

    /// Record one frame of the bend pipeline. Returns false if nothing is switched on (the picture is passed through).
    pub fn run(&mut self, enc: &mut wgpu::CommandEncoder, p: &Patch, frame: u64) -> bool {
        let (w, h) = (self.w, self.h);
        let c = &META.c;
        let pixbytes = (w * h * 4) as u64;
        if p.any_on(META.set("NEEDS_HIST")) {
            if self.s.as_ref().unwrap().hist.is_none() {
                let hist = storage(&self.device, c.HMAX as u64 * pixbytes, BU::STORAGE | BU::COPY_DST);
                self.s.as_mut().unwrap().hist = Some(hist);
                self.groups.clear();
                self.hcount = 0;
            }
            if self.new_input {
                self.hhead = (self.hhead + 1) % c.HMAX;
                let s = self.s.as_ref().unwrap();
                enc.copy_buffer_to_buffer(&s.inpix, 0, s.hist.as_ref().unwrap(), self.hhead as u64 * pixbytes, Some(pixbytes));
                self.hcount = (self.hcount + 1).min(c.HMAX);
            }
        }
        self.new_input = false;
        let mut d = Derived::new(p, w, h, frame, self.hcount);
        let lay = d.lay;

        let mut need_src2 = self.has_src2 && p.any_on(META.set("NEEDS_SRC2"));
        if need_src2 && p.on("xor2") && !META.set("NEEDS_SRC2").iter().any(|n| n != "xor2" && p.on(n)) {
            need_src2 = false; // XOR reads the bytes directly; no decode needed
        }
        let has_src2 = self.has_src2;
        d.active.retain(|n| (n != "mul2" && n != "add2") || has_src2);
        let bend = !d.active.is_empty() || d.read_side || d.byte_side || d.edits || d.show_side || d.dram;

        let span = d.loop_span;
        let loop_start = ((lay.pl - span) / 2).max(0);
        let nspec = (lay.ns as u64).div_ceil(256) as u32;
        let nblk = (lay.nb as u64).div_ceil(1024) as u32;
        let melt_on = d.active.iter().any(|n| n == "melt");
        let slip_on = d.active.iter().any(|n| n == "slip");
        if d.dram {
            // RAM NOT REFRESHED keeps its own frame store
            if self.s.as_ref().unwrap().dram_mem.is_none() {
                let mem = storage(&self.device, (w * h * 3 * 4) as u64, BU::STORAGE);
                self.s.as_mut().unwrap().dram_mem = Some(mem);
                self.groups.clear();
            }
            d.fx[2 * META.slot["dram"]][2] = if self.dram_ready { 0.0 } else { 1.0 };
        }
        if let Some(rows) = &d.hsync_rows {
            self.queue.write_buffer(&self.lut, c.LUT_ROWS as u64 * 4, bytemuck::cast_slice(rows));
        }
        let head: [u32; 24] = [
            w, h, lay.ns as u32, lay.l as u32, lay.rows as u32, lay.unit as u32, lay.c as u32, frame as u32,
            lay.pl as u32, p.drift as u32, (melt_on && self.melt_ready) as u32, c.CHUNK as u32,
            lay.nb as u32, lay.sb as u32, lay.yuv as u32, p.enc.ends_with("be") as u32,
            self.hhead as u32, self.hcount as u32, lay.words as u32, nblk, nspec, loop_start as u32,
            p.out_codec().ends_with("be") as u32, 0,
        ];
        let mut block: Vec<u8> = bytemuck::cast_slice(&head).to_vec();
        block.extend_from_slice(bytemuck::cast_slice(&d.fx));
        self.queue.write_buffer(&self.params, 0, &block);

        let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let texcopy = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) };
        let pix_groups = (w * h).div_ceil(256);
        let mut pass = Pass { enc, cp: None };

        // clean picture
        if lay.yuv {
            let g = self.group(B::A, B::B, B::ByteB, B::ByteA, B::S2);
            pass.dispatch(&self.pipes["pack_clean"], &g, pix_groups);
            let s = self.s.as_ref().unwrap();
            pass.enc().copy_buffer_to_texture(wgpu::TexelCopyBufferInfo { buffer: &s.byte_a, layout: texcopy }, s.clean.as_image_copy(), size);
        } else {
            let s = self.s.as_ref().unwrap();
            pass.enc().copy_buffer_to_texture(wgpu::TexelCopyBufferInfo { buffer: &s.inpix, layout: texcopy }, s.clean.as_image_copy(), size);
        }
        if !bend {
            let s = self.s.as_ref().unwrap();
            pass.enc().copy_texture_to_texture(s.clean.as_image_copy(), s.bent.as_image_copy(), size);
            self.melt_ready = false;
            self.slip_ready = false;
            self.loop_active = false;
            return false;
        }

        // tables
        if lay.sb == 1 {
            let oc = p.out_codec().to_string();
            if oc != self.enc_name {
                let (_, enc_table) = META.tables(&oc).expect("8-bit codec table");
                let words: Vec<u32> = enc_table.iter().map(|b| *b as u32).collect();
                self.queue.write_buffer(&self.lut, c.LUT_ENC as u64 * 4, bytemuck::cast_slice(&words));
                self.enc_name = oc;
            }
        }
        self.queue.write_buffer(&self.lut, 0, bytemuck::cast_slice(&d.decode));
        let tk = (p.g("reverb_x").to_bits(), lay.l);
        if p.on("reverb") && self.taps_key != Some(tk) {
            self.queue.write_buffer(&self.lut, c.LUT_TAPS as u64 * 4, bytemuck::cast_slice(&d.taps));
            self.taps_key = Some(tk);
        }
        if d.active.iter().any(|n| n == "spectral") {
            let need = nspec as u64 * 512 * 4;
            let s = self.s.as_mut().unwrap();
            if s.fft_t.as_ref().map_or(true, |b| b.size() < need) {
                s.fft_t = Some(storage(&self.device, need, BU::STORAGE));
                s.spec_mem = Some(storage(&self.device, nspec as u64 * 1024 * 4, BU::STORAGE));
                self.groups.clear();
            }
        }

        let pts = (lay.ns as u64).div_ceil(256) as u32;
        let bpts = (lay.nb as u64).div_ceil(256) as u32;
        let chunks = ((lay.ns as u64).div_ceil(c.CHUNK as u64)).div_ceil(64) as u32;
        let es = self.es;
        if need_src2 {
            let g = self.group(B::A, B::S2, B::ByteB, B::ByteA, B::Dummy);
            pass.dispatch(&self.pipes["decode2"], &g, pts);
        }
        if lay.sb == 1 {
            let g = self.group(B::B, B::A, B::ByteB, B::ByteA, B::S2);
            pass.dispatch(&self.pipes["decode"], &g, pts);
        } else {
            // 16-bit: bytes first (into ByteB), then pairs of them into samples
            let g = self.group(B::B, B::A, B::ByteA, B::ByteB, B::S2);
            pass.dispatch(&self.pipes["readbytes"], &g, bpts);
            let g = self.group(B::B, B::A, B::ByteB, B::ByteA, B::S2);
            pass.dispatch(&self.pipes["decode16"], &g, pts);
        }
        let (mut cur, mut other) = (B::A, B::B);
        for name in &d.active {
            let g = self.group(cur, other, B::ByteB, B::ByteA, B::S2);
            if name == "spectral" {
                pass.dispatch(&self.pipes["spec_block"], &g, nspec);
                pass.dispatch(&self.pipes["spec_combine"], &g, pts);
            } else if META.pipelines.chunked.contains(name) {
                pass.dispatch(&self.pipes[name.as_str()], &g, chunks);
            } else {
                if name == "soundloop" {
                    pass.dispatch(&self.pipes["loopgrab"], &g, 4);
                    let s = self.s.as_ref().unwrap();
                    pass.enc().copy_buffer_to_buffer(&s.scan_b, 0, &self.grab, 0, Some(800 * 4));
                }
                pass.dispatch(&self.pipes[name.as_str()], &g, pts);
            }
            let s = self.s.as_ref().unwrap();
            let sbuf = |b: B| if b == B::A { &s.a } else { &s.b };
            let n = lay.ns as u64 * es;
            if name == "slip" {
                pass.enc().copy_buffer_to_buffer(sbuf(cur), 0, &s.slip_prev, 0, Some(n));
            }
            if name == "echo" && p.drift {
                pass.enc().copy_buffer_to_buffer(sbuf(cur), 0, &s.echo_prev, 0, Some(n));
            }
            if name == "melt" {
                pass.enc().copy_buffer_to_buffer(sbuf(other), 0, &s.melt_mem, 0, Some(n));
            }
            std::mem::swap(&mut cur, &mut other);
        }
        self.melt_ready = melt_on;
        self.slip_ready = slip_on;
        self.loop_active = d.active.iter().any(|n| n == "soundloop");

        // samples -> bytes, then the byte stage
        let g = self.group(cur, other, B::ByteB, B::ByteA, B::S2);
        pass.dispatch(&self.pipes["encode"], &g, bpts);
        let (mut bcur, mut bother) = (B::ByteA, B::ByteB);
        if p.on("carry") {
            let g = self.group(cur, other, bcur, bother, B::S2);
            pass.dispatch(&self.pipes["carry"], &g, bpts);
            std::mem::swap(&mut bcur, &mut bother);
        }
        if d.edits {
            let s = self.s.as_ref().unwrap();
            pass.enc().clear_buffer(if bother == B::ByteA { &s.byte_a } else { &s.byte_b }, 0, Some(lay.nb as u64 * 4));
            let g = self.group(cur, other, bcur, bother, B::S2);
            pass.dispatch(&self.pipes["edit_scan1"], &g, nblk);
            pass.dispatch(&self.pipes["edit_scan2"], &g, 1);
            pass.dispatch(&self.pipes["edit_scatter"], &g, bpts);
            std::mem::swap(&mut bcur, &mut bother);
        }
        if d.dram {
            let g = self.group(cur, other, bcur, bother, B::S2);
            pass.dispatch(&self.pipes["dram"], &g, bpts);
            std::mem::swap(&mut bcur, &mut bother);
        }
        self.dram_ready = d.dram;
        let g = self.group(cur, other, bcur, bother, B::S2);
        pass.dispatch(&self.pipes["pack"], &g, pix_groups);
        let s = self.s.as_ref().unwrap();
        pass.enc().copy_buffer_to_texture(wgpu::TexelCopyBufferInfo { buffer: &s.outpix, layout: texcopy }, s.bent.as_image_copy(), size);
        true
    }

    // ---- composite ----------------------------------------------------------

    /// Mix the bent and clean pictures (and video feedback) into the output picture, `out_w` x `out_h`.
    pub fn composite(&mut self, enc: &mut wgpu::CommandEncoder, out_w: u32, out_h: u32, p: &Patch) {
        let (out_w, out_h) = (out_w.max(1), out_h.max(1));
        let Some(s) = self.s.as_ref() else { return };
        if self.out.as_ref().map_or(true, |o| (o.w, o.h) != (out_w, out_h)) {
            let d = &self.device;
            let tex = || d.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d { width: out_w, height: out_h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: TU::RENDER_ATTACHMENT | TU::TEXTURE_BINDING | TU::COPY_SRC | TU::COPY_DST,
                view_formats: &[],
            });
            let (cur, prev) = (tex(), tex());
            let cur_view = cur.create_view(&Default::default());
            let views = [s.bent.create_view(&Default::default()), s.clean.create_view(&Default::default()), prev.create_view(&Default::default())];
            let cgroup = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.clayout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.cuni.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&views[0]) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&views[1]) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&views[2]) },
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.lin) },
                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::Sampler(&self.near) },
                ],
            });
            let bgroup = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.blayout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&cur_view) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.lin) },
                ],
            });
            self.out = Some(Out { w: out_w, h: out_h, cur, prev, cur_view, cgroup, bgroup });
            self.out_version += 1;
        }
        let o = self.out.as_ref().unwrap();
        let (img_ar, out_ar) = (self.w as f32 / self.h as f32, out_w as f32 / out_h as f32);
        let fit = if img_ar < out_ar { (img_ar / out_ar, 1.0) } else { (1.0, out_ar / img_ar) };
        let (ta, tx) = (p.g("trails") as f32, p.g("trails_x") as f32);
        let uni: [f32; 8] = [fit.0, fit.1, p.g("mix") as f32, 0.55 + 0.44 * ta, (tx - 0.5) * 0.08,
                             p.pixel as u32 as f32, (ta > 0.0) as u32 as f32, 0.0];
        self.queue.write_buffer(&self.cuni, 0, bytemuck::cast_slice(&uni));
        {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &o.cur_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            rp.set_pipeline(&self.cpipe);
            rp.set_bind_group(0, &o.cgroup, &[]);
            rp.draw(0..3, 0..1);
        }
        enc.copy_texture_to_texture(o.cur.as_image_copy(), o.prev.as_image_copy(),
                                    wgpu::Extent3d { width: out_w, height: out_h, depth_or_array_layers: 1 });
    }

    /// The composited output picture (for the UI's preview).
    pub fn out_view(&self) -> Option<&wgpu::TextureView> {
        self.out.as_ref().map(|o| &o.cur_view)
    }

    /// Draw the output picture to a screen (the HDMI output, or the desktop test window).
    pub fn blit(&mut self, enc: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, format: wgpu::TextureFormat) {
        let Some(o) = self.out.as_ref() else { return };
        if !self.bpipes.contains_key(&format) {
            let p = Self::quad_pipeline(&self.device, &self.blayout, &self.bmodule, format);
            self.bpipes.insert(format, p);
        }
        let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        rp.set_pipeline(&self.bpipes[&format]);
        rp.set_bind_group(0, &o.bgroup, &[]);
        rp.draw(0..3, 0..1);
    }

    // ---- readback -----------------------------------------------------------

    /// The 800 samples SOUND CARD LOOP sends to the sound card this frame.
    pub fn read_grab(&self) -> Vec<f32> {
        let buf = storage(&self.device, 800 * 4, BU::COPY_DST | BU::MAP_READ);
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&self.grab, 0, &buf, 0, Some(800 * 4));
        self.queue.submit([enc.finish()]);
        buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        let data = buf.slice(..).get_mapped_range().expect("mapped");
        bytemuck::pod_collect_to_vec(&data)
    }

    /// The bent frame at bend resolution, RGBA bytes (tests and snapshots).
    pub fn read_bent(&self) -> Vec<u8> {
        let Some(s) = self.s.as_ref() else { return Vec::new() };
        let size = (self.w * self.h * 4) as u64;
        let buf = storage(&self.device, size, BU::COPY_DST | BU::MAP_READ);
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            s.bent.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(self.w * 4), rows_per_image: Some(self.h) } },
            wgpu::Extent3d { width: self.w, height: self.h, depth_or_array_layers: 1 });
        self.queue.submit([enc.finish()]);
        buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        let data = buf.slice(..).get_mapped_range().expect("mapped").to_vec();
        data
    }
}

/// All dispatches go into one compute pass; it is closed only when a buffer copy has to happen in between.
struct Pass<'a> {
    enc: &'a mut wgpu::CommandEncoder,
    cp: Option<wgpu::ComputePass<'static>>,
}

impl Pass<'_> {
    fn dispatch(&mut self, pipe: &wgpu::ComputePipeline, group: &wgpu::BindGroup, n: u32) {
        if self.cp.is_none() {
            self.cp = Some(self.enc.begin_compute_pass(&Default::default()).forget_lifetime());
        }
        let cp = self.cp.as_mut().unwrap();
        cp.set_pipeline(pipe);
        cp.set_bind_group(0, group, &[]);
        cp.dispatch_workgroups(n.max(1), 1, 1);
    }
    /// The encoder, with the compute pass closed.
    fn enc(&mut self) -> &mut wgpu::CommandEncoder {
        self.cp = None;
        self.enc
    }
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        self.cp = None;
    }
}
