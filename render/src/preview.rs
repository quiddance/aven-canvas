use crate::{Board, Camera, Gpu, HEIGHT, Scene, WIDTH, bench};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct Preview {
    gpu: Gpu,
    surface: wgpu::Surface<'static>,
    scene: Scene,
    board: Board,
    camera: Camera,
}

#[wasm_bindgen]
impl Preview {
    pub async fn create(canvas: web_sys::HtmlCanvasElement) -> Result<Self, String> {
        console_error_panic_hook::set_once();
        let gpu = Gpu::new().await?;
        let surface = gpu.bind(canvas)?;
        Ok(Self {
            gpu,
            surface,
            scene: Scene::new(WIDTH, HEIGHT),
            board: bench::board(10000),
            camera: Camera {
                origin: [0., 0.],
                scale: 2.,
            },
        })
    }

    pub fn draw(&mut self) -> Result<usize, String> {
        let [cards, _] = self.board.paint(&mut self.scene, self.camera);
        self.gpu.present(&self.scene, &self.surface)?;
        Ok(cards)
    }

    pub fn zoom(&self) -> f64 {
        self.camera.scale
    }

    pub fn fit(&mut self) {
        self.camera = bench::sample(&mut self.board, "overview-10k", 60);
    }

    pub fn home(&mut self) {
        self.camera = Camera {
            origin: [0., 0.],
            scale: 2.,
        };
    }

    pub fn pan(&mut self, dx: f64, dy: f64) {
        for (axis, delta) in [dx, dy].into_iter().enumerate() {
            if delta.is_finite() {
                self.camera.origin[axis] =
                    (self.camera.origin[axis] - delta / self.camera.scale).clamp(-1e6, 1e6);
            }
        }
    }

    pub fn scale_about(&mut self, x: f64, y: f64, factor: f64) {
        if !factor.is_finite() {
            return;
        }
        let old = self.camera.scale;
        self.camera.scale = (old * factor).clamp(0.08, 8.);
        let ratio = self.camera.scale / old - 1.;
        self.pan(x * ratio, y * ratio);
    }

    pub fn begin(&mut self, x: f64, y: f64) -> bool {
        self.board.begin(self.world(x, y)).is_ok()
    }

    pub fn drag(&mut self, x: f64, y: f64) -> Result<(), String> {
        self.board
            .drag(self.world(x, y))
            .map_err(|e| format!("{e:?}"))
    }

    pub fn finish(&mut self, commit: bool) -> Result<(), String> {
        self.board.finish(commit).map_err(|e| format!("{e:?}"))
    }

    fn world(&self, x: f64, y: f64) -> [f64; 2] {
        [
            self.camera.origin[0] + x / self.camera.scale,
            self.camera.origin[1] + y / self.camera.scale,
        ]
    }
}
