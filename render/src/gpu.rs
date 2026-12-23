use crate::{HEIGHT, WIDTH};
use futures_channel::oneshot;
use vello_gpu::{
    RenderSize, RenderTarget, RenderTargetConfig, Renderer, Resources, Scene, TextureBindings,
};
use wgpu::{Device, Queue, Texture, TextureView};

pub struct Gpu {
    #[cfg(target_arch = "wasm32")]
    context: (wgpu::Instance, wgpu::Adapter),
    device: Device,
    queue: Queue,
    renderer: Renderer,
    pub(crate) resources: Resources,
    bindings: TextureBindings,
    color: Texture,
    view: TextureView,
    depth: TextureView,
    pub adapter: String,
}

impl Gpu {
    pub async fn new() -> Result<Self, String> {
        Self::with_format(wgpu::TextureFormat::Rgba8Unorm).await
    }

    pub(crate) async fn with_format(format: wgpu::TextureFormat) -> Result<Self, String> {
        let instance = wgpu::Instance::default();
        let adapter = instance
            .request_adapter(&Default::default())
            .await
            .map_err(|e| e.to_string())?;
        let info = adapter.get_info();
        let (device, queue) = adapter
            .request_device(&Default::default())
            .await
            .map_err(|e| e.to_string())?;
        let config = RenderTargetConfig {
            width: WIDTH,
            height: HEIGHT,
            format,
        };
        let (renderer, resources) = Renderer::new(&device, &queue, &config);
        let color = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Canvas offscreen"),
            size: wgpu::Extent3d {
                width: WIDTH.into(),
                height: HEIGHT.into(),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: config.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = color.create_view(&Default::default());
        let depth = renderer.create_depth_texture_view(&RenderSize {
            width: WIDTH,
            height: HEIGHT,
        });
        Ok(Self {
            #[cfg(target_arch = "wasm32")]
            context: (instance, adapter),
            device,
            queue,
            renderer,
            resources,
            bindings: TextureBindings::new(),
            color,
            view,
            depth,
            adapter: format!("{:?} {}", info.backend, info.name),
        })
    }

    pub fn submit(&mut self, scene: &Scene) -> Result<(), String> {
        self.render(scene, None)
    }

    fn render(&mut self, scene: &Scene, target: Option<&TextureView>) -> Result<(), String> {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.renderer
            .render(
                scene,
                &mut self.resources,
                &mut encoder,
                RenderTarget {
                    view: target.unwrap_or(&self.view),
                    depth_view: Some(&self.depth),
                },
                &self.bindings,
                Default::default(),
            )
            .map_err(|e| e.to_string())?;
        self.queue.submit([encoder.finish()]);
        Ok(())
    }

    #[cfg(target_arch = "wasm32")]
    pub fn bind(
        &self,
        canvas: web_sys::HtmlCanvasElement,
    ) -> Result<wgpu::Surface<'static>, String> {
        let surface = self
            .context
            .0
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .map_err(|e| e.to_string())?;
        let mut config = surface
            .get_default_config(&self.context.1, WIDTH.into(), HEIGHT.into())
            .ok_or("No canvas format")?;
        config.format = self.color.format();
        surface.configure(&self.device, &config);
        Ok(surface)
    }

    #[cfg(target_arch = "wasm32")]
    pub fn present(&mut self, scene: &Scene, surface: &wgpu::Surface<'_>) -> Result<(), String> {
        use wgpu::CurrentSurfaceTexture::*;
        match surface.get_current_texture() {
            Success(frame) | Suboptimal(frame) => {
                let view = frame.texture.create_view(&Default::default());
                self.render(scene, Some(&view))?;
                self.queue.present(frame);
                Ok(())
            }
            Timeout | Occluded => Ok(()),
            other => Err(format!("Surface unavailable {other:?}")),
        }
    }

    pub async fn complete(&self) -> Result<(), String> {
        let (tx, rx) = oneshot::channel();
        self.queue.on_submitted_work_done(move || {
            let _ = tx.send(());
        });
        self.poll()?;
        rx.await.map_err(|e| e.to_string())
    }

    fn poll(&self) -> Result<(), String> {
        #[cfg(not(target_arch = "wasm32"))]
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    // Copy only validation frames. The chosen width gives a 256-byte aligned row.
    pub async fn pixels(&self) -> Result<Vec<u8>, String> {
        let stride = u32::from(WIDTH) * 4;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Canvas comparison"),
            size: u64::from(stride) * u64::from(HEIGHT),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            self.color.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            self.color.size(),
        );
        self.queue.submit([encoder.finish()]);
        let (tx, rx) = oneshot::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
        self.poll()?;
        rx.await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let pixels = buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|e| e.to_string())?
            .to_vec();
        buffer.unmap();
        Ok(pixels)
    }
}
