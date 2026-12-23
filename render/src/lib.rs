//! Shared canvas renderer and offscreen benchmark for native and WebAssembly.
mod bench;
#[cfg(feature = "folio")]
mod collaboration;
#[cfg(feature = "folio")]
mod folio;
mod gpu;
#[cfg(feature = "folio")]
mod inline;
#[cfg(feature = "folio")]
mod link_paint;
#[cfg(feature = "folio")]
mod marks;
#[cfg(feature = "folio")]
mod media;
#[cfg(feature = "folio")]
mod morph;
#[cfg(all(target_arch = "wasm32", not(feature = "viewer")))]
mod preview;
#[cfg(feature = "folio")]
mod recognition;
#[cfg(feature = "folio")]
mod routing;
mod scene;
#[cfg(feature = "folio")]
mod style;
use drawing::Scene;
use gpu::Gpu;
pub use scene::{Board, Camera};
use vello_gpu as drawing;
#[cfg(all(target_arch = "wasm32", not(feature = "viewer")))]
use wasm_bindgen::prelude::*;
use web_time::Instant;

pub const WIDTH: u16 = 1280;
pub const HEIGHT: u16 = 768;
const WARMUP: usize = 20;
const SAMPLES: usize = 120;

#[cfg_attr(all(target_arch = "wasm32", not(feature = "viewer")), wasm_bindgen)]
pub struct Benchmark {
    gpu: Gpu,
    scene: Scene,
}

#[cfg_attr(all(target_arch = "wasm32", not(feature = "viewer")), wasm_bindgen)]
impl Benchmark {
    pub async fn create() -> Result<Self, String> {
        #[cfg(target_arch = "wasm32")]
        console_error_panic_hook::set_once();
        Ok(Self {
            gpu: Gpu::new().await?,
            scene: Scene::new(WIDTH, HEIGHT),
        })
    }

    pub fn cases(&self) -> usize {
        bench::CASES.len()
    }

    pub async fn run(&mut self, case: usize) -> Result<String, String> {
        let name = *bench::CASES.get(case).ok_or("invalid case")?;
        let count = if name.ends_with("-1k") { 1000 } else { 10000 };
        let setup = Instant::now();
        let mut board = bench::board(count);
        if name.starts_with("drag") {
            board.begin([493., 402.]).unwrap();
        }
        let setup_ms = setup.elapsed().as_secs_f64() * 1000.;
        let mut frames = Vec::with_capacity(SAMPLES);
        for step in 0..WARMUP + SAMPLES {
            let start = Instant::now();
            let camera = bench::sample(&mut board, name, (step + SAMPLES - WARMUP) % SAMPLES);
            let [cards, links] = board.paint(&mut self.scene, camera);
            let scene_ms = start.elapsed().as_secs_f64() * 1000.;
            self.gpu.submit(&self.scene)?;
            let submit_ms = start.elapsed().as_secs_f64() * 1000.;
            self.gpu.complete().await?;
            let complete_ms = start.elapsed().as_secs_f64() * 1000.;
            if step >= WARMUP {
                frames.push((cards, links, scene_ms, submit_ms, complete_ms));
            }
        }
        Ok(
            serde_json::json!({"name":name,"adapter":self.gpu.adapter,"setup_ms":setup_ms,
           "extent":[WIDTH,HEIGHT],"warmup":WARMUP,"frames":frames})
            .to_string(),
        )
    }

    pub async fn pixels(&self) -> Result<Vec<u8>, String> {
        self.gpu.pixels().await
    }
}
