//! One offscreen compute pass. The worker only receives scene parameters.
//! Never wait on the driver in the lock, authentication or Wayland event loop.
use super::show::{Animation, Frame, Shader};
use std::{
    fmt::Write,
    sync::mpsc::{self, Receiver, SyncSender},
    time::Duration,
};

pub(super) const WIDTH: u32 = 360;
pub(super) const MAX_HEIGHT: u32 = 720;
pub(super) const INK_WIDTH: u32 = super::LOGO_WIDTH as u32;
const INK_ROWS: u32 = super::LOGO_HEIGHT as u32;

fn pixel_count(height: u32) -> usize {
    (WIDTH * height + INK_WIDTH * INK_ROWS) as usize
}

fn program() -> String {
    let mut source =
        format!("const INK_WIDTH: u32 = {INK_WIDTH}u;\nconst INK_ROWS: u32 = {INK_ROWS}u;\n");
    for &scene in Animation::ALL {
        let name = format!("{scene:?}").to_ascii_uppercase();
        writeln!(source, "const B_{name}: u32 = {}u;", scene as u32).unwrap();
    }
    for &ink in Shader::ALL {
        let name = format!("{ink:?}").to_ascii_uppercase();
        writeln!(source, "const SH_{name}: u32 = {}u;", ink as u32).unwrap();
    }
    source.push_str(concat!(
        include_str!("shaders/common.wgsl"),
        "\n",
        include_str!("shaders/ink.wgsl"),
        "\n",
        include_str!("shaders/backdrop.wgsl"),
        "\n",
        include_str!("shaders/cosmos.wgsl"),
        "\n",
        include_str!("shaders/render.wgsl")
    ));
    source
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    group: wgpu::BindGroup,
    params: wgpu::Buffer,
    output: wgpu::Buffer,
    readback: wgpu::Buffer,
}

impl Gpu {
    fn new() -> Option<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            ..Default::default()
        }))
        .ok()?;
        // Don't turn a missing GPU into a software ray marcher on every core.
        if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
            return None;
        }
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).ok()?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Spacelock"),
            source: wgpu::ShaderSource::Wgsl(program().into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &module,
            entry_point: Some("render"),
            compilation_options: Default::default(),
            cache: None,
        });
        if let Some(err) = pollster::block_on(scope.pop()) {
            eprintln!("spacelock: {err}");
            return None;
        }
        let buffer = |size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        use wgpu::BufferUsages as Usage;
        // Reserve once for portrait outputs too. Only copy the active region.
        let size = pixel_count(MAX_HEIGHT) as u64 * 4;
        let params = buffer(32, Usage::UNIFORM | Usage::COPY_DST);
        let output = buffer(size, Usage::STORAGE | Usage::COPY_SRC);
        let readback = buffer(size, Usage::MAP_READ | Usage::COPY_DST);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        Some(Self {
            device,
            queue,
            pipeline,
            group,
            params,
            output,
            readback,
        })
    }

    fn render(&self, frame: Frame, height: u32, pixels: &mut Vec<u32>) -> Option<()> {
        let params = [
            WIDTH,
            height,
            frame.scene as u32,
            frame.ink as u32,
            frame.time.to_bits(),
            frame.elapsed.to_bits(),
            frame.fade.to_bits(),
            frame.ink_fade.to_bits(),
        ];
        self.queue
            .write_buffer(&self.params, 0, bytemuck::cast_slice(&params));
        let mut commands = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = commands.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.group, &[]);
            pass.dispatch_workgroups(WIDTH.div_ceil(8), (height + INK_ROWS).div_ceil(8), 1);
        }
        let bytes = pixel_count(height) as u64 * 4;
        commands.copy_buffer_to_buffer(&self.output, 0, &self.readback, 0, bytes);
        let submission = self.queue.submit([commands.finish()]);
        let slice = self.readback.slice(..bytes);
        let (tx, rx) = mpsc::sync_channel(1);
        slice.map_async(wgpu::MapMode::Read, move |status| {
            let _ = tx.send(status);
        });
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(2)),
            })
            .ok()?;
        rx.try_recv().ok()?.ok()?;
        pixels.clear();
        pixels.extend_from_slice(bytemuck::cast_slice(&slice.get_mapped_range().ok()?));
        self.readback.unmap();
        Some(())
    }
}

pub(super) struct Worker {
    request: SyncSender<(Frame, u32, Vec<u32>)>,
    response: Receiver<Vec<u32>>,
    front: Vec<u32>,
    spare: Option<Vec<u32>>,
}

impl Worker {
    pub fn new() -> Option<Self> {
        let (request, work) = mpsc::sync_channel(1);
        let (ready, response) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("spacelock-fx".into())
            .spawn(move || {
                let Some(gpu) = Gpu::new() else { return };
                while let Ok((frame, height, mut pixels)) = work.recv() {
                    if gpu.render(frame, height, &mut pixels).is_none()
                        || ready.send(pixels).is_err()
                    {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            request,
            response,
            front: vec![],
            spare: Some(vec![]),
        })
    }

    // One in-flight frame and one display buffer. A slow GPU drops ticks.
    pub fn update(&mut self, frame: Frame, height: u32) -> bool {
        match self.response.try_recv() {
            Ok(pixels) => self.spare = Some(std::mem::replace(&mut self.front, pixels)),
            Err(mpsc::TryRecvError::Disconnected) => return false,
            Err(mpsc::TryRecvError::Empty) => (),
        }
        // An in-flight frame can arrive after a resize. Recycle its storage.
        if self.front.len() != pixel_count(height) {
            self.front.clear();
        }
        if let Some(spare) = self.spare.take() {
            let _ = self.request.try_send((frame, height, spare));
        }
        true
    }

    pub fn layers(&self) -> Option<(&[u32], &[u32])> {
        let offset = self
            .front
            .len()
            .checked_sub((INK_WIDTH * INK_ROWS) as usize)?;
        Some(self.front.split_at(offset))
    }
}

#[test]
fn validate_shader_without_a_device() {
    use wgpu::naga::{
        front::wgsl,
        valid::{Capabilities, ValidationFlags, Validator},
    };
    let source = program();
    let module =
        wgsl::parse_str(&source).unwrap_or_else(|err| panic!("{}", err.emit_to_string(&source)));
    Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .unwrap();
}

#[test]
#[ignore = "requires a Vulkan device"]
fn render_every_scene_and_ink() {
    use super::Show;
    let gpu = Gpu::new().expect("Spacelock Vulkan backend");
    let mut pixels = vec![];
    let portrait = Show::new(Animation::Stars, Shader::Gold);
    gpu.render(portrait.frame(1.), MAX_HEIGHT, &mut pixels)
        .unwrap();
    assert_eq!(pixels.len(), pixel_count(MAX_HEIGHT));
    for (i, &mode) in Animation::ALL.iter().enumerate() {
        let ink = Shader::ALL[i % Shader::ALL.len()];
        let show = Show::new(mode, ink);
        gpu.render(show.frame(2.), 202, &mut pixels).unwrap();
        assert_eq!(pixels.len(), pixel_count(202));
        assert!(pixels.iter().all(|p| p >> 24 == 255));
        let first = pixels.clone();
        gpu.render(show.frame(3.), 202, &mut pixels).unwrap();
        assert!(first[360 * 202..] != pixels[360 * 202..], "{ink:?}");
        if mode != Animation::Rain {
            assert!(first[..360 * 202] != pixels[..360 * 202], "{mode:?}");
        }
    }
}
