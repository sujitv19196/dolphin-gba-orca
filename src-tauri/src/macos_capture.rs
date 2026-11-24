//! macOS per-window capture via ScreenCaptureKit.
//!
//! Captures a single window's own contents (`SCContentFilter` with
//! `desktopIndependentWindow`), so the stream is correct no matter where the
//! window is, whether other windows overlap it, or whether it moves while
//! streaming. Frames are delivered as packed BGRA and written to FFmpeg's
//! stdin (`-f rawvideo -i pipe:0`), mirroring the Wayland PipeWire path.
//!
//! Frame pacing: ScreenCaptureKit only delivers a frame when the window
//! changes, but rawvideo on stdin is timestamped by frame count. A ticker
//! thread therefore writes the latest frame at a constant rate, repeating
//! it when nothing changed, so timestamps track wall-clock time.
//!
//! Needs Screen Recording permission (same as window title detection) and
//! macOS 12.3+. Minimized windows aren't rendered by macOS, so the stream
//! repeats the last frame until the window is restored.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use screencapturekit::cm::CMSampleBufferExt;
use screencapturekit::cv::CVPixelBufferLockFlags;
use screencapturekit::prelude::*;

/// Output frame rate written to FFmpeg.
pub const FPS: u32 = 30;

/// Width every capture is normalized to: 2× the GBA's 240 px, which is
/// exactly the window's Retina pixel width when Dolphin shows GBAs at 1×.
const OUTPUT_WIDTH: u32 = 480;

/// GBA screen aspect ratio (240×160).
const GBA_ASPECT: f64 = 3.0 / 2.0;

/// Frame size and title-bar crop for one window, derived from its bounds.
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    /// Size of the frames written to FFmpeg (whole window, incl. title bar).
    pub width: u32,
    pub height: u32,
    /// Height of the GBA screen at the bottom of the frame. Cropping to the
    /// bottom `content_height` rows removes the title bar.
    pub content_height: u32,
}

impl Geometry {
    /// `w`, `h`: window bounds in points (title bar included).
    pub fn for_window(w: f64, h: f64) -> Option<Self> {
        if w < 1.0 || h < 1.0 {
            return None;
        }
        let even = |v: f64| ((v.round() as u32) & !1).max(2);
        let width = OUTPUT_WIDTH;
        let height = even(f64::from(width) * h / w);
        let content_height = even(f64::from(width) / GBA_ASPECT).min(height);
        Some(Self { width, height, content_height })
    }

    /// FFmpeg filter that keeps only the GBA screen, or `None` when the
    /// window has no title bar to remove.
    pub fn crop_filter(&self) -> Option<String> {
        (self.content_height < self.height).then(|| {
            format!(
                "crop={}:{}:0:{}",
                self.width,
                self.content_height,
                self.height - self.content_height
            )
        })
    }

    fn frame_len(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}

/// A running capture. `stop()` (or drop) ends it; the FFmpeg stdin writer
/// is released when the ticker thread exits.
pub struct WindowCapture {
    stream: Option<SCStream>,
    running: Arc<AtomicBool>,
    ticker: Option<std::thread::JoinHandle<()>>,
}

impl WindowCapture {
    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(stream) = self.stream.take() {
            if let Err(e) = stream.stop_capture() {
                tracing::debug!("[sck] stop_capture: {e:?}");
            }
        }
        if let Some(t) = self.ticker.take() {
            let _ = t.join();
        }
    }
}

impl Drop for WindowCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Start capturing `window_id` (a `CGWindowID`) at `geometry`'s size and
/// feed packed BGRA frames to `write`. `write` returning `false` (FFmpeg
/// gone) ends the capture.
pub fn start(
    window_id: u32,
    geometry: Geometry,
    mut write: Box<dyn FnMut(&[u8]) -> bool + Send>,
) -> Result<WindowCapture, String> {
    let content = SCShareableContent::get()
        .map_err(|e| format!("ScreenCaptureKit: cannot list windows ({e:?}). Is Screen Recording allowed?"))?;
    let window = content
        .windows()
        .into_iter()
        .find(|w| w.window_id() == window_id)
        .ok_or_else(|| format!("ScreenCaptureKit: window {window_id} not found"))?;

    let filter = SCContentFilter::create()
        .with_window(&window)
        .build()
        .map_err(|e| format!("ScreenCaptureKit filter: {e:?}"))?;

    let config = SCStreamConfiguration::new()
        .with_width(geometry.width)
        .with_height(geometry.height)
        .with_pixel_format(PixelFormat::BGRA)
        .with_shows_cursor(false)
        .with_queue_depth(3)
        .with_minimum_frame_interval(&CMTime::new(1, FPS as i32));

    // Latest captured frame, packed (no row padding). The ticker repeats it.
    let latest: Arc<Mutex<Option<Arc<Vec<u8>>>>> = Arc::new(Mutex::new(None));

    let latest_for_handler = Arc::clone(&latest);
    let (w, h) = (geometry.width as usize, geometry.height as usize);
    let warned_size = AtomicBool::new(false);
    let handler = move |sample: CMSampleBuffer, kind: SCStreamOutputType| {
        if !matches!(kind, SCStreamOutputType::Screen) {
            return;
        }
        // Idle/blank frames carry no pixel buffer; keep repeating the last one.
        let Some(pb) = sample.pixel_buffer() else { return };
        if pb.width() != w || pb.height() != h {
            if !warned_size.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    "[sck window {window_id}] got {}x{} frames, expected {w}x{h}; dropping them",
                    pb.width(), pb.height()
                );
            }
            return;
        }
        let Ok(guard) = pb.lock(CVPixelBufferLockFlags::READ_ONLY) else { return };
        // SAFETY: read-only lock held for the duration of the copy; nothing
        // else writes this buffer while ScreenCaptureKit hands it to us.
        let Some(src) = (unsafe { guard.as_slice() }) else { return };
        let stride = pb.bytes_per_row();
        let row = w * 4;
        if stride < row || src.len() < stride * (h - 1) + row {
            return;
        }
        let mut packed = Vec::with_capacity(row * h);
        for y in 0..h {
            packed.extend_from_slice(&src[y * stride..y * stride + row]);
        }
        *latest_for_handler.lock().unwrap() = Some(Arc::new(packed));
    };

    let mut stream = SCStream::new(&filter, &config)
        .map_err(|e| format!("ScreenCaptureKit stream: {e:?}"))?;
    stream
        .add_output_handler(handler, SCStreamOutputType::Screen)
        .map_err(|e| format!("ScreenCaptureKit handler: {e:?}"))?;
    stream
        .start_capture()
        .map_err(|e| format!("ScreenCaptureKit start: {e:?}"))?;

    let running = Arc::new(AtomicBool::new(true));
    let running_for_ticker = Arc::clone(&running);
    let expected = geometry.frame_len();
    let ticker = std::thread::Builder::new()
        .name(format!("sck-ticker-{window_id}"))
        .spawn(move || {
            let interval = Duration::from_secs_f64(1.0 / f64::from(FPS));
            let mut next = Instant::now();
            while running_for_ticker.load(Ordering::Relaxed) {
                let frame = latest.lock().unwrap().clone();
                if let Some(frame) = frame {
                    if frame.len() == expected && !write(&frame) {
                        tracing::info!("[sck window {window_id}] FFmpeg stdin closed, stopping capture");
                        running_for_ticker.store(false, Ordering::Relaxed);
                        break;
                    }
                }
                next += interval;
                let now = Instant::now();
                if next > now {
                    std::thread::sleep(next - now);
                } else {
                    // Fell behind (slow encoder): don't try to catch up.
                    next = now;
                }
            }
        })
        .map_err(|e| format!("ticker thread: {e}"))?;

    tracing::info!(
        "[sck window {window_id}] capturing {}x{} (GBA screen {}x{})",
        geometry.width, geometry.height, geometry.width, geometry.content_height
    );

    Ok(WindowCapture { stream: Some(stream), running, ticker: Some(ticker) })
}
