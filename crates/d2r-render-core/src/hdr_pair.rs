//! The scene HDR colour as a ping-pong pair.
//!
//! Several original full-screen REPLACE passes read the scene colour they are about to overwrite: the PPR
//! reflection resolve (t43) and each weighted transparent resolve (t10 base: grunge, player hair, cow fur,
//! particles, foliage). The host used to copy the whole 4K Rgba16Float target into a separate texture before
//! each one (0.14 ms per copy on the RTX 5080, GPU hold cpc8). With the pair, such a pass reads the current
//! target and writes the other one, then [`flip`]s. Its program, bindings and blend state are unchanged.
//!
//! Exactness: these resolves write every pixel (full-screen quad, no discard, blend None), so nothing stale
//! survives a flip. The frame always ends in the fixed target 0: the scene calls [`finish_frame`], which copies
//! the other target back once when the number of flips is odd. Display, SMAA, DLSS SR / NR, frame dumps and
//! recording therefore keep reading the target they were built with.
//!
//! Protocol (map-viewer only; other hosts never register a pair and keep the copies):
//! - the scene [`register`]s target 0 (its `hdr`) and target 1 after creating them;
//! - [`begin_frame`] resets to target 0;
//! - every pass after the first flip takes the textures from [`current`];
//! - passes with pair support recognise a pair member through [`index_of`] and call [`flip`].
//!
//! Off switch: `D2R_HDR_PINGPONG=0` (the scene registers nothing; every pass keeps its present copy).
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;

struct Pair {
    tex: [wgpu::Texture; 2],
    view: [wgpu::TextureView; 2],
}

static PAIR: Mutex<Option<Pair>> = Mutex::new(None);
static CUR: AtomicUsize = AtomicUsize::new(0);
static FLIPS: AtomicUsize = AtomicUsize::new(0);
/// Bumped by every [`register`] / [`unregister`]: bind groups built over the pair's views remember it and are
/// used only while it matches (a live DLSS SR switch remakes the scene targets, dlsskeys `live`).
static GEN: AtomicU64 = AtomicU64::new(0);

/// `D2R_HDR_PINGPONG=0` turns the pair off (the per-pass copies as before). ON by default.
pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_HDR_PINGPONG").map_or(true, |v| v.trim() != "0");
        println!(
            "906 HDR_PINGPONG {} (full-screen resolves read one HDR target and write the other; D2R_HDR_PINGPONG=0 = pre-pass copies)",
            if on { "on" } else { "off" }
        );
        on
    })
}

/// Registers the pair (target 0 = the scene's fixed HDR target). Both: same size, Rgba16Float.
pub fn register(t0: &wgpu::Texture, t1: &wgpu::Texture) {
    let view = [t0.create_view(&Default::default()), t1.create_view(&Default::default())];
    if let Ok(mut g) = PAIR.lock() {
        *g = Some(Pair { tex: [t0.clone(), t1.clone()], view });
    }
    CUR.store(0, Ordering::Relaxed);
    GEN.fetch_add(1, Ordering::Relaxed);
}

/// Drops the pair: every pass falls back to its copy path.
pub fn unregister() {
    if let Ok(mut g) = PAIR.lock() {
        *g = None;
    }
    CUR.store(0, Ordering::Relaxed);
    GEN.fetch_add(1, Ordering::Relaxed);
}

/// The scene's HDR target `t0` was (re)made: make the second target with the same descriptor and register the
/// pair (a live DLSS SR switch, dlsskeys `live` step 3). Off switch: nothing. `t0` must allow COPY_DST
/// (the copy back of [`finish_frame`]), else the pair is dropped and the copies stay.
pub fn remake(device: &wgpu::Device, t0: &wgpu::Texture) {
    if !on() {
        return;
    }
    if !t0.usage().contains(wgpu::TextureUsages::COPY_DST) {
        println!("906 HDR_PINGPONG off for this target (no COPY_DST on the remade HDR target): pre-pass copies");
        unregister();
        return;
    }
    let t1 = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("906 HDR o0 pair 1 (perf)"),
        size: t0.size(),
        mip_level_count: t0.mip_level_count(),
        sample_count: t0.sample_count(),
        dimension: t0.dimension(),
        format: t0.format(),
        usage: t0.usage(),
        texture_binding_view_dimension: None,
        view_formats: &[],
    });
    register(t0, &t1);
}

/// The pair generation (see [`GEN`]).
pub fn generation() -> u64 {
    GEN.load(Ordering::Relaxed)
}

/// The pair's views with the generation they belong to.
pub fn views_gen() -> Option<([wgpu::TextureView; 2], u64)> {
    let g = PAIR.lock().ok()?;
    g.as_ref().map(|p| (p.view.clone(), GEN.load(Ordering::Relaxed)))
}

/// The current target when `t0` is the registered target 0, else None (a remade scene target without a pair).
pub fn current_for(t0: &wgpu::Texture) -> Option<(wgpu::Texture, wgpu::TextureView)> {
    let g = PAIR.lock().ok()?;
    let p = g.as_ref()?;
    let i = CUR.load(Ordering::Relaxed) & 1;
    (p.tex[0] == *t0).then(|| (p.tex[i].clone(), p.view[i].clone()))
}

/// The pair's views (index 0, 1) when registered, for passes that build their bind groups once.
pub fn views() -> Option<[wgpu::TextureView; 2]> {
    PAIR.lock().ok()?.as_ref().map(|p| p.view.clone())
}

/// Which pair target `t` is (None: not a pair member, or no pair).
pub fn index_of(t: &wgpu::Texture) -> Option<usize> {
    PAIR.lock().ok()?.as_ref().and_then(|p| p.tex.iter().position(|x| x == t))
}

/// The pair's texture and view at `i`.
pub fn get(i: usize) -> Option<(wgpu::Texture, wgpu::TextureView)> {
    PAIR.lock().ok()?.as_ref().map(|p| (p.tex[i & 1].clone(), p.view[i & 1].clone()))
}

/// The current target (the one holding the scene so far). None without a pair.
pub fn current() -> Option<(wgpu::Texture, wgpu::TextureView)> {
    get(CUR.load(Ordering::Relaxed))
}

/// The current view if `v` is one of the pair's views (a pass that captured the view before a flip inside
/// the same call), else `v` itself.
pub fn follow(v: &wgpu::TextureView) -> wgpu::TextureView {
    match PAIR.lock().ok().as_ref().and_then(|g| g.as_ref()) {
        Some(p) if p.view.contains(v) => p.view[CUR.load(Ordering::Relaxed) & 1].clone(),
        _ => v.clone(),
    }
}

/// Index of the current target.
pub fn cur() -> usize {
    CUR.load(Ordering::Relaxed) & 1
}

/// A pass wrote the other target in full: it becomes current.
pub fn flip() {
    CUR.fetch_xor(1, Ordering::Relaxed);
    FLIPS.fetch_add(1, Ordering::Relaxed);
}

/// Flips so far this frame.
pub fn flips() -> usize {
    FLIPS.load(Ordering::Relaxed)
}

/// Frame start: target 0 is current.
pub fn begin_frame() {
    CUR.store(0, Ordering::Relaxed);
    FLIPS.store(0, Ordering::Relaxed);
}

/// Frame end of the scene passes: when target 1 is current, one copy brings it back into target 0, so every
/// later reader sees the frame in its fixed target. Returns the number of flips this frame.
pub fn finish_frame(encoder: &mut wgpu::CommandEncoder) -> usize {
    let flips = FLIPS.load(Ordering::Relaxed);
    if cur() == 1 {
        if let Some(p) = PAIR.lock().ok().as_ref().and_then(|g| g.as_ref()) {
            encoder.copy_texture_to_texture(p.tex[1].as_image_copy(), p.tex[0].as_image_copy(), p.tex[0].size());
        }
        CUR.store(0, Ordering::Relaxed);
    }
    flips
}

#[cfg(test)]
mod tests {
    /// Root 06:55 proof 1 (CPU frame-order test): in the shared Scene core's frame (`world_host/scene.rs`, the
    /// one the viewer and the client host run since the Scene core move), between the first pass that can flip (PPR)
    /// and the frame finish, no pass reads or writes the fixed `self.hdr` / `self.hdr_v`; each takes
    /// `hdr_now(..)` (sizes from `self.hdr.width()` / `height()` are fine: both targets have one size).
    #[test]
    fn no_fixed_hdr_reader_between_first_flip_and_finish() {
        let src = include_str!("../../d2r-render/src/world_host/scene.rs");
        assert_eq!(src.matches("HDR_PAIR FIRST FLIP").count(), 1, "one first-flip marker in world_host/scene.rs");
        assert_eq!(src.matches("HDR_PAIR FINISH").count(), 1, "one finish marker in world_host/scene.rs");
        let a = src.find("HDR_PAIR FIRST FLIP").expect("first-flip marker in world_host/scene.rs");
        let b = src.find("HDR_PAIR FINISH").expect("finish marker in world_host/scene.rs");
        assert!(a < b, "the first flip comes before the finish");
        let flip_line = src[..a].rsplit('\n').next().unwrap_or("");
        assert!(flip_line.contains("&self.hdr, &self.hdr_v"), "the first flip pass is the last one on the fixed target 0: {flip_line}");
        let start = src[..a].rfind('\n').map_or(0, |i| i + 1);
        let mut bad = vec![];
        let mut takers = 0;
        for line in src[start..b].lines().skip(1) {
            let code = line.split("//").next().unwrap_or("");
            takers += code.matches("hdr_now(&self.hdr, &self.hdr_v)").count();
            let rest = code.replace("hdr_now(&self.hdr, &self.hdr_v)", "").replace("self.hdr.width()", "").replace("self.hdr.height()", "");
            if rest.contains("self.hdr") {
                bad.push(line.trim().to_string());
            }
        }
        assert!(bad.is_empty(), "fixed HDR target used after the first flip: {bad:#?}");
        // water, grunge, foliage, hair, cow fur, particles
        assert!(takers >= 6, "passes taking the current pair target: {takers}");
    }

    #[test]
    fn flips_alternate_and_frame_start_resets() {
        super::begin_frame();
        assert_eq!(super::cur(), 0);
        super::flip();
        assert_eq!(super::cur(), 1);
        super::flip();
        assert_eq!(super::cur(), 0);
        super::flip();
        super::begin_frame();
        assert_eq!(super::cur(), 0);
    }
}
