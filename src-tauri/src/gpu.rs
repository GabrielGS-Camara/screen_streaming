//! GPU-side conversion of captured frames into NV12 (the pixel format every
//! hardware H.264 encoder wants), using the Direct3D 11 **video processor**
//! — fixed-function hardware present on every GPU that can decode/encode
//! video (Intel/AMD/NVIDIA), the same block media players use to scale and
//! color-convert video.
//!
//! Why this exists: the previous pipeline asked `windows-capture` for a CPU
//! copy of every frame (`Frame::buffer()`), which *allocates a brand new
//! staging texture on every single frame*, reads back full 32-bit BGRA
//! (8 MB per 1080p frame, 33 MB per 4K frame), and then converts
//! RGBA -> NV12 (+ downscales) on one CPU core with `swscale`. That was
//! the real ceiling on the broadcaster's frame rate, worst exactly when a
//! game is already hammering the CPU. Here, the GPU does the scaling and
//! color conversion in one pass, and only the much smaller NV12 result
//! (1.5 bytes/pixel instead of 4) is read back, through textures that are
//! created once and reused for the whole session.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// One NV12 frame read back from the GPU: a full-resolution luma plane
/// followed by a half-resolution interleaved chroma plane, both tightly
/// packed (stride == width).
pub struct Nv12Image {
    pub width: u32,
    pub height: u32,
    /// `width * height` bytes of Y, then `width * height / 2` bytes of UV.
    pub data: Vec<u8>,
}

/// A captured frame, already on the CPU, in whichever format the capture
/// path managed to produce.
pub enum FrameData {
    /// Normal path: converted (and scaled) on the GPU.
    Nv12(Nv12Image),
    /// Fallback path (GPU has no usable video processor — rare, e.g. some
    /// virtual machines/remote desktop adapters): raw BGRA, tightly packed,
    /// at capture resolution. The encoder thread converts/scales it on the
    /// CPU instead.
    Bgra { width: u32, height: u32, data: Vec<u8> },
}

/// Converts BGRA capture textures to NV12 at a fixed output size. Created
/// for one (input size, output size) pair; recreate it when either changes.
pub struct GpuNv12Converter {
    context: ID3D11DeviceContext,
    video_context: ID3D11VideoContext,
    processor: ID3D11VideoProcessor,
    input_texture: ID3D11Texture2D,
    input_view: ID3D11VideoProcessorInputView,
    output_texture: ID3D11Texture2D,
    output_view: ID3D11VideoProcessorOutputView,
    staging: ID3D11Texture2D,
    in_width: u32,
    in_height: u32,
    out_width: u32,
    out_height: u32,
}

// The D3D11 interfaces are free-threaded COM objects; the converter is only
// ever used from one thread at a time (the capture callback).
unsafe impl Send for GpuNv12Converter {}

fn texture(device: &ID3D11Device, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D, BoxError> {
    let mut texture = None;
    unsafe { device.CreateTexture2D(desc, None, Some(&mut texture))? };
    texture.ok_or_else(|| "CreateTexture2D returned no texture".into())
}

impl GpuNv12Converter {
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        input_format: DXGI_FORMAT,
        in_width: u32,
        in_height: u32,
        out_width: u32,
        out_height: u32,
    ) -> Result<Self, BoxError> {
        let video_device: ID3D11VideoDevice = device.cast()?;
        let video_context: ID3D11VideoContext = context.cast()?;

        let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL { Numerator: 60, Denominator: 1 },
            InputWidth: in_width,
            InputHeight: in_height,
            OutputFrameRate: DXGI_RATIONAL { Numerator: 60, Denominator: 1 },
            OutputWidth: out_width,
            OutputHeight: out_height,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let enumerator = unsafe { video_device.CreateVideoProcessorEnumerator(&content_desc)? };

        let input_support = unsafe { enumerator.CheckVideoProcessorFormat(input_format)? };
        if input_support & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0 as u32 == 0 {
            return Err(format!("video processor can't read {input_format:?}").into());
        }
        let output_support = unsafe { enumerator.CheckVideoProcessorFormat(DXGI_FORMAT_NV12)? };
        if output_support & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32 == 0 {
            return Err("video processor can't write NV12".into());
        }

        let processor = unsafe { video_device.CreateVideoProcessor(&enumerator, 0)? };

        // Our own copy of the captured texture: the capture API's textures
        // are recycled as soon as the callback returns and aren't created
        // with the bind flags a video-processor input view may require.
        let input_texture = texture(
            device,
            &D3D11_TEXTURE2D_DESC {
                Width: in_width,
                Height: in_height,
                MipLevels: 1,
                ArraySize: 1,
                Format: input_format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            },
        )?;
        let output_texture = texture(
            device,
            &D3D11_TEXTURE2D_DESC {
                Width: out_width,
                Height: out_height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            },
        )?;
        let staging = texture(
            device,
            &D3D11_TEXTURE2D_DESC {
                Width: out_width,
                Height: out_height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            },
        )?;

        let input_view_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 },
            },
        };
        let mut input_view = None;
        unsafe {
            video_device.CreateVideoProcessorInputView(
                &input_texture,
                &enumerator,
                &input_view_desc,
                Some(&mut input_view),
            )?
        };
        let input_view = input_view.ok_or("no video processor input view")?;

        let output_view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut output_view = None;
        unsafe {
            video_device.CreateVideoProcessorOutputView(
                &output_texture,
                &enumerator,
                &output_view_desc,
                Some(&mut output_view),
            )?
        };
        let output_view = output_view.ok_or("no video processor output view")?;

        unsafe {
            // Plain progressive desktop content: no deinterlacing, no
            // "auto" enhancements (driver denoise/sharpen/etc. would cost
            // time and alter the image).
            video_context.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);

            let src = RECT { left: 0, top: 0, right: in_width as i32, bottom: in_height as i32 };
            let dst = RECT { left: 0, top: 0, right: out_width as i32, bottom: out_height as i32 };
            video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&src));
            video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dst));
            video_context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&dst));

            // Full-range sRGB in, BT.709 limited ("TV") range out — the
            // combination browsers assume for H.264 without explicit VUI
            // color info, and what the encoder is told in encoder.rs.
            if let Ok(video_context1) = video_context.cast::<ID3D11VideoContext1>() {
                video_context1.VideoProcessorSetStreamColorSpace1(&processor, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
                video_context1.VideoProcessorSetOutputColorSpace1(&processor, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            } else {
                // Legacy bitfield: Usage(1) RGB_Range(1) YCbCr_Matrix(1)
                // YCbCr_xvYCC(1) Nominal_Range(2). Input: full-range RGB
                // (all zero). Output: BT.709 matrix (bit 2) + 16-235
                // nominal range (value 1 at bit 4).
                let input = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
                let output = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: (1 << 2) | (1 << 4) };
                video_context.VideoProcessorSetStreamColorSpace(&processor, 0, &input);
                video_context.VideoProcessorSetOutputColorSpace(&processor, &output);
            }
        }

        Ok(Self {
            context: context.clone(),
            video_context,
            processor,
            input_texture,
            input_view,
            output_texture,
            output_view,
            staging,
            in_width,
            in_height,
            out_width,
            out_height,
        })
    }

    pub fn matches(&self, in_width: u32, in_height: u32, out_width: u32, out_height: u32) -> bool {
        (self.in_width, self.in_height, self.out_width, self.out_height) == (in_width, in_height, out_width, out_height)
    }

    /// Converts `source` (the capture API's texture for this frame — only
    /// its top-left `in_width x in_height` region is used) into NV12 at
    /// the output size and reads it back into `out` (reused across calls to
    /// avoid a multi-megabyte allocation per frame).
    pub fn convert(&mut self, source: &ID3D11Texture2D, out: &mut Vec<u8>) -> Result<(), BoxError> {
        let (w, h) = (self.out_width as usize, self.out_height as usize);
        unsafe {
            let region = D3D11_BOX { left: 0, top: 0, front: 0, right: self.in_width, bottom: self.in_height, back: 1 };
            self.context.CopySubresourceRegion(&self.input_texture, 0, 0, 0, 0, source, 0, Some(&region));

            let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: core::mem::ManuallyDrop::new(Some(self.input_view.clone())),
                ..Default::default()
            };
            let streams = [stream];
            let blt = self.video_context.VideoProcessorBlt(&self.processor, &self.output_view, 0, &streams);
            // `pInputSurface` is ManuallyDrop: release the clone we put in.
            let [mut stream] = streams;
            core::mem::ManuallyDrop::drop(&mut stream.pInputSurface);
            blt?;

            self.context.CopyResource(&self.staging, &self.output_texture);

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let pitch = mapped.RowPitch as usize;
            let base = mapped.pData as *const u8;

            out.resize(w * h * 3 / 2, 0);
            // Luma: `h` rows. Chroma: starts right after the luma plane
            // (row `h` at the same pitch), `h / 2` rows of interleaved UV.
            for row in 0..h {
                let src = std::slice::from_raw_parts(base.add(row * pitch), w);
                out[row * w..(row + 1) * w].copy_from_slice(src);
            }
            let uv_base = base.add(pitch * h);
            let uv_out = w * h;
            for row in 0..h / 2 {
                let src = std::slice::from_raw_parts(uv_base.add(row * pitch), w);
                out[uv_out + row * w..uv_out + (row + 1) * w].copy_from_slice(src);
            }

            self.context.Unmap(&self.staging, 0);
        }
        Ok(())
    }
}

/// CPU fallback readback: copies the capture texture into a reusable
/// staging texture and reads back tightly-packed BGRA. Replaces
/// `windows-capture`'s own `Frame::buffer()`, which creates a new staging
/// texture on every call.
pub struct CpuReadback {
    context: ID3D11DeviceContext,
    staging: ID3D11Texture2D,
    width: u32,
    height: u32,
}

unsafe impl Send for CpuReadback {}

impl CpuReadback {
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
    ) -> Result<Self, BoxError> {
        let staging = texture(
            device,
            &D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            },
        )?;
        Ok(Self { context: context.clone(), staging, width, height })
    }

    pub fn matches(&self, width: u32, height: u32) -> bool {
        (self.width, self.height) == (width, height)
    }

    pub fn read(&mut self, source: &ID3D11Texture2D, out: &mut Vec<u8>) -> Result<(), BoxError> {
        let (w, h) = (self.width as usize, self.height as usize);
        unsafe {
            let region = D3D11_BOX { left: 0, top: 0, front: 0, right: self.width, bottom: self.height, back: 1 };
            self.context.CopySubresourceRegion(&self.staging, 0, 0, 0, 0, source, 0, Some(&region));
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let pitch = mapped.RowPitch as usize;
            let base = mapped.pData as *const u8;
            out.resize(w * h * 4, 0);
            for row in 0..h {
                let src = std::slice::from_raw_parts(base.add(row * pitch), w * 4);
                out[row * w * 4..(row + 1) * w * 4].copy_from_slice(src);
            }
            self.context.Unmap(&self.staging, 0);
        }
        Ok(())
    }
}

/// Asks the GPU scheduler to favor this device's work (capture copies,
/// color conversion) over other processes' — the difference between a
/// smooth stream and a stuttering one when a game keeps the GPU at 100%.
/// Best effort: silently ignored where the driver/OS refuses.
pub fn raise_gpu_priority(device: &ID3D11Device) {
    if let Ok(dxgi) = device.cast::<windows::Win32::Graphics::Dxgi::IDXGIDevice>() {
        unsafe {
            let _ = dxgi.SetGPUThreadPriority(7);
        }
    }
}
