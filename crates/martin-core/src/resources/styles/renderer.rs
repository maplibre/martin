//! One `MapLibre` map drawing still images into its own texture, on the thread that owns it (mln-rs).

use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use image::RgbaImage;
pub use mln_rs::mln_engine::camera::CameraOptions;
use mln_rs::mln_engine::camera::{BearingLimit, CameraSettingsOptions, PitchLimit};
use mln_rs::mln_engine::map::MapEvent;
pub use mln_rs::mln_engine::map::MapMode;
pub use mln_rs::mln_style::geo::LatLng;
use mln_rs::mln_style::size::Size;
use mln_rs::{
    BackendType, Context, ContextOptions, DemandMode, Device, DeviceOptions, LogicalExtent, MapOptions, MapTarget,
};
pub use mln_rs::{Error as EngineError, Map as MapHandle};

use crate::resources::styles::StyleError;

/// How long a call into `MapLibre` may take before its renderer is given up on.
const NATIVE_TIMEOUT: Duration = Duration::from_secs(60);

/// The WGS84 point at `lat`, `lon`.
pub fn lat_lng(lat: f64, lon: f64) -> LatLng {
    LatLng::new(lat, lon).expect("tile centers and request coordinates are valid")
}

/// Adds the source `id` from its JSON.
pub fn add_source_json(map: &mut MapHandle, id: &str, json: &str) -> Result<(), EngineError> {
    map.add_style_source_json(id, json)
}

/// Adds the layer of `json` above every other.
pub fn add_layer_json(map: &mut MapHandle, json: &str) -> Result<(), EngineError> {
    map.add_style_layer_json(json, None)
}

/// Removes layer `id`, ignoring a layer the style no longer has.
pub fn remove_layer(map: &mut MapHandle, id: &str) {
    drop(map.remove_style_layer(id));
}

/// Removes source `id`, ignoring a source the style no longer has.
pub fn remove_source(map: &mut MapHandle, id: &str) {
    drop(map.remove_style_source(id));
}

/// The `MapLibre` context shared by every renderer of a pool, with one ambient cache.
#[derive(Debug)]
pub struct Runtime {
    context: Context,
}

impl Runtime {
    /// Creates a context whose ambient cache holds up to `ambient_cache_bytes`
    /// (`None` keeps `MapLibre`'s default, `Some(0)` disables it).
    pub fn new(ambient_cache_bytes: Option<u64>) -> Result<Self, StyleError> {
        let context = mln_rs::context(&ContextOptions::default())?;
        if let Some(bytes) = ambient_cache_bytes {
            context.set_maximum_ambient_cache_size(bytes)?;
        }
        Ok(Self { context })
    }
}

/// The backend that `MARTIN_MLN_BACKEND` names, or `None` to let mln-rs pick the platform's first working one.
fn backend() -> Option<BackendType> {
    match std::env::var("MARTIN_MLN_BACKEND").as_deref() {
        Ok("gl") => Some(BackendType::OpenGL),
        Ok("vulkan") => Some(BackendType::Vulkan),
        Ok("metal") => Some(BackendType::Metal),
        Ok("d3d12") => Some(BackendType::D3D12),
        _ if cfg!(target_os = "linux") => Some(BackendType::OpenGL),
        _ => None,
    }
}

/// One worker's graphics device, created when the worker is built.
#[derive(Debug)]
pub struct WorkerDevice {
    runtime: Arc<Runtime>,
    device: Device,
}

impl WorkerDevice {
    /// Creates the device for a new worker of a pool of `runtime`.
    pub fn new(runtime: Arc<Runtime>) -> Result<Self, StyleError> {
        let options = DeviceOptions {
            // WGL refuses a single context: its sessions have one each. Other backends ignore it.
            gl_single_context: !cfg!(windows),
            ..DeviceOptions::default()
        };
        let device = match backend() {
            Some(backend) => Device::with_backend(backend, options),
            None => Device::new(options),
        }
        .map_err(|err| StyleError::GraphicsUnavailable {
            reason: err.to_string(),
        })?;
        Ok(Self { runtime, device })
    }

    /// Creates a renderer on this worker's device. See [`Renderer::new`].
    pub fn renderer(&self, mode: MapMode, width: u32, height: u32, pixel_ratio: f64) -> Result<Renderer, StyleError> {
        Renderer::new(&self.runtime, &self.device, mode, width, height, pixel_ratio)
    }
}

/// A map in tile or static mode with an offscreen texture it reads its still images back from.
///
/// The map is not `Send`: a renderer stays on the thread that created it.
pub struct Renderer {
    /// The map the camera, style and overlays apply to.
    map: MapHandle,
    /// Raised whenever the map's background work has something for it.
    signal: Arc<Signal>,
}

impl std::fmt::Debug for Renderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Renderer").finish_non_exhaustive()
    }
}

impl Renderer {
    /// Creates a map of `mode` drawing `width` x `height` logical pixels at `pixel_ratio` into a texture on `device`.
    pub fn new(
        runtime: &Runtime,
        device: &Device,
        mode: MapMode,
        width: u32,
        height: u32,
        pixel_ratio: f64,
    ) -> Result<Self, StyleError> {
        let size = Size { width, height };
        let mut map = runtime.context.create_map(MapOptions {
            map_mode: mode,
            size,
            scale_factor: pixel_ratio,
            system_fonts: false,
            ..MapOptions::default()
        })?;
        map.set_camera_settings(&CameraSettingsOptions {
            max_pitch: Some(PitchLimit::Fixed(60.0)),
            bearing: Some(BearingLimit::Free),
            ..CameraSettingsOptions::default()
        })?;
        map.set_target(MapTarget::Offscreen {
            size,
            device: Some(device.clone()),
        })?;
        let signal = Arc::new(Signal::default());
        let raise = Arc::clone(&signal);
        map.set_waker(Some(Arc::new(move || raise.raise())));
        Ok(Self { map, signal })
    }

    /// Loads the style at `path` and waits until `MapLibre` has loaded or rejected it.
    pub fn load_style(&mut self, path: &Path) -> Result<(), StyleError> {
        if !path.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("Path {} is not a file", path.display()),
            )
            .into());
        }
        let Some(path) = path.to_str() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("Path {} is not valid UTF-8", path.display()),
            )
            .into());
        };
        drop(self.map.drain_events());
        self.map.set_style_url(&format!("file://{path}"));
        self.wait_for_style()
    }

    /// Loads the style document `json` and waits until `MapLibre` has loaded or rejected it.
    pub fn load_style_json(&mut self, json: &str) -> Result<(), StyleError> {
        drop(self.map.drain_events());
        self.map
            .set_style_json(json)
            .map_err(|err| StyleError::StyleLoadError {
                message: err.message().to_owned(),
            })?;
        self.wait_for_style()
    }

    /// Waits until the map reports that its style loaded or failed to load.
    fn wait_for_style(&mut self) -> Result<(), StyleError> {
        let until = Instant::now() + NATIVE_TIMEOUT;
        loop {
            let seen = self.signal.seen();
            for event in self.map.drain_events() {
                if matches!(event, MapEvent::StyleLoaded) {
                    return Ok(());
                }
                if let MapEvent::LoadingFailed(err) = event {
                    return Err(StyleError::StyleLoadError {
                        message: err.message().to_owned(),
                    });
                }
            }
            if Instant::now() >= until {
                return Err(StyleError::Timeout {
                    call: "style load",
                    timeout: NATIVE_TIMEOUT,
                });
            }
            self.signal.wait_past(seen, until);
        }
    }

    /// Resizes the drawing to `width` x `height` logical pixels, keeping the map and its style.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), StyleError> {
        let scale_factor = self.map.scale_factor();
        self.map
            .resize(LogicalExtent::new(Size { width, height }, scale_factor))?;
        Ok(())
    }

    /// The map, for adding and removing overlay sources and layers.
    pub fn map_mut(&mut self) -> &mut MapHandle {
        &mut self.map
    }

    /// The style's root property `name` as JSON, or `None` when the style leaves it unset.
    pub fn root_property(&self, name: &str) -> Result<Option<String>, StyleError> {
        Ok(self.map.style_root_property(name)?)
    }

    /// Sets the style's root property `name` to `json` without reloading the style.
    pub fn set_root_property(&mut self, name: &str, json: &str) -> Result<(), StyleError> {
        Ok(self.map.set_style_root_property(name, json)?)
    }

    /// Moves the camera to `camera` and renders the still image `MapLibre` produces once everything it shows has loaded.
    pub fn render(&mut self, camera: CameraOptions) -> Result<RgbaImage, StyleError> {
        self.map.jump_to(&camera);
        self.map.request_still_image()?;
        let until = Instant::now() + NATIVE_TIMEOUT;
        loop {
            let seen = self.signal.seen();
            self.map.process_events();
            if let Some(result) = self.map.take_still_image() {
                result?;
                break;
            }
            if let Err(err) = self.map.render(DemandMode::IfChanged) {
                drop(self.map.take_still_image());
                return Err(err.into());
            }
            if let Some(result) = self.map.take_still_image() {
                result?;
                break;
            }
            if self.map.pending_still_image().is_none() {
                return Err(EngineError::failed("the still image request ended without a result").into());
            }
            if Instant::now() >= until {
                return Err(StyleError::Timeout {
                    call: "still image",
                    timeout: NATIVE_TIMEOUT,
                });
            }
            if !self.map.has_reports() {
                self.signal.wait_past(seen, until);
            }
        }
        let readback = self.map.read_pixels()?;
        Ok(unpremultiply(readback.size.width, readback.size.height, readback.data))
    }
}

/// Converts `MapLibre`'s premultiplied readback to straight alpha, rounding as `MapLibre`'s own `unpremultiply` does.
fn unpremultiply(width: u32, height: u32, mut data: Vec<u8>) -> RgbaImage {
    for pixel in data.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        if alpha != 0 && alpha != 255 {
            for channel in &mut pixel[..3] {
                *channel = u8::try_from((255 * u16::from(*channel) + alpha / 2) / alpha).unwrap_or(u8::MAX);
            }
        }
    }
    RgbaImage::from_raw(width, height, data).expect("readback holds width x height RGBA pixels")
}

/// A counter that a renderer's thread waits on to move past, raised by its map's waker.
#[derive(Debug, Default)]
struct Signal {
    /// How often the signal was raised.
    raised: Mutex<u64>,
    /// Notified on every raise.
    changed: Condvar,
}

impl Signal {
    /// Records one more raise and wakes the waiting thread.
    fn raise(&self) {
        *self.raised.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        self.changed.notify_all();
    }

    /// The raise count, to pass to [`Signal::wait_past`] after checking what the raise announces.
    fn seen(&self) -> u64 {
        *self.raised.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Blocks until the signal was raised after `seen`, or until `until`.
    fn wait_past(&self, seen: u64, until: Instant) {
        let raised = self.raised.lock().unwrap_or_else(PoisonError::into_inner);
        let timeout = until.saturating_duration_since(Instant::now());
        drop(
            self.changed
                .wait_timeout_while(raised, timeout, |raised| *raised == seen)
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}
