//! Windows 被控后端：GDI 截屏采集 + SendInput 键鼠注入。
//!
//! - **采集**：GDI `BitBlt` 把主屏幕复制到兼容位图，`GetDIBits` 取 32bpp BGRA，
//!   解包为 RGBA [`Frame`]。当前只覆盖主显示器；DXGI Desktop Duplication（低延迟、
//!   多屏、硬件加速）留待后续里程碑。
//! - **注入**：`SendInput` 合成鼠标移动/按键/滚轮与键盘按键；浏览器 `keyCode` 映射
//!   到 Win32 虚拟键码（VK）。
//! - **编码**：Media Foundation H.264 硬编（见 `mf` 模块）；OpenH264 软编为兜底。
//!
//! 已知边界：UAC 提权桌面、锁屏界面 GDI 抓不到；多显示器与高分屏坐标映射后续补。

use super::{CaptureBackend, EncodeBackend, EncodedChunk, Frame, InputBackend};
use pulsar_shared::{InputEvent, PulsarError, SessionConfig, VideoCodec};

#[cfg(target_os = "windows")]
use std::sync::Mutex;

// ---------------------------------------------------------------------------
// Windows 原生实现（仅 Windows 目标编译）
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
mod imp {
    use std::ffi::c_void;
    use std::os::raw::{c_int, c_uint};

    use pulsar_shared::{InputEvent, MouseButton, PulsarError};

    use super::Frame;

    type HDC = *mut c_void;
    type HBITMAP = *mut c_void;
    type HGDIOBJ = *mut c_void;
    type HWND = *mut c_void;

    const SRCCOPY: u32 = 0x00CC0020;
    const DIB_RGB_COLORS: u32 = 0;
    const BI_RGB: u32 = 0;
    const SM_CXSCREEN: c_int = 0;
    const SM_CYSCREEN: c_int = 1;

    #[repr(C)]
    pub struct BitmapInfoHeader {
        pub bi_size: u32,
        pub bi_width: i32,
        pub bi_height: i32,
        pub bi_planes: u16,
        pub bi_bit_count: u16,
        pub bi_compression: u32,
        pub bi_size_image: u32,
        pub bi_x_pels_per_meter: i32,
        pub bi_y_pels_per_meter: i32,
        pub bi_clr_used: u32,
        pub bi_clr_important: u32,
    }

    #[repr(C)]
    pub struct BitmapInfo {
        pub bmi_header: BitmapInfoHeader,
        pub bmi_colors: [u32; 1],
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateCompatibleDC(hdc: HDC) -> HDC;
        fn DeleteDC(hdc: HDC) -> c_int;
        fn CreateCompatibleBitmap(hdc: HDC, w: c_int, h: c_int) -> HBITMAP;
        fn SelectObject(hdc: HDC, obj: HGDIOBJ) -> HGDIOBJ;
        fn DeleteObject(obj: HGDIOBJ) -> c_int;
        fn BitBlt(
            hdc: HDC,
            x: c_int,
            y: c_int,
            w: c_int,
            h: c_int,
            src: HDC,
            sx: c_int,
            sy: c_int,
            rop: u32,
        ) -> c_int;
        fn GetDIBits(
            hdc: HDC,
            bmp: HBITMAP,
            start: c_uint,
            lines: c_uint,
            bits: *mut c_void,
            info: *mut BitmapInfo,
            usage: u32,
        ) -> c_int;
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetDC(hwnd: HWND) -> HDC;
        fn ReleaseDC(hwnd: HWND, hdc: HDC) -> c_int;
        fn GetSystemMetrics(index: c_int) -> c_int;
    }

    /// 主屏幕尺寸（宽, 高）。
    pub fn screen_size() -> (i32, i32) {
        unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
    }

    /// 复用的 GDI 设备上下文；随采集器持有，Drop 时释放。
    pub struct CaptureDc {
        screen: HDC,
        mem: HDC,
        width: c_int,
        height: c_int,
    }

    impl CaptureDc {
        pub fn open() -> Result<Self, PulsarError> {
            // HWND 为 NULL 取整个屏幕的 DC。
            let screen = unsafe { GetDC(std::ptr::null_mut()) };
            if screen.is_null() {
                return Err(PulsarError::Platform("GetDC(屏幕) 返回空 DC".to_string()));
            }
            let mem = unsafe { CreateCompatibleDC(screen) };
            if mem.is_null() {
                unsafe { ReleaseDC(std::ptr::null_mut(), screen) };
                return Err(PulsarError::Platform("CreateCompatibleDC 失败".to_string()));
            }
            let (width, height) = screen_size();
            if width <= 0 || height <= 0 {
                unsafe {
                    DeleteDC(mem);
                    ReleaseDC(std::ptr::null_mut(), screen);
                }
                return Err(PulsarError::Platform("屏幕尺寸读取失败".to_string()));
            }
            Ok(Self {
                screen,
                mem,
                width,
                height,
            })
        }

        pub fn grab(&self) -> Result<Frame, PulsarError> {
            let w = self.width;
            let h = self.height;
            let bmp = unsafe { CreateCompatibleBitmap(self.screen, w, h) };
            if bmp.is_null() {
                return Err(PulsarError::Platform(
                    "CreateCompatibleBitmap 失败".to_string(),
                ));
            }
            let old = unsafe { SelectObject(self.mem, bmp as HGDIOBJ) };

            let copied = unsafe { BitBlt(self.mem, 0, 0, w, h, self.screen, 0, 0, SRCCOPY) };
            if copied == 0 {
                unsafe {
                    SelectObject(self.mem, old);
                    DeleteObject(bmp);
                }
                return Err(PulsarError::Platform("BitBlt 截屏失败".to_string()));
            }

            let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
            let mut info = BitmapInfo {
                bmi_header: BitmapInfoHeader {
                    bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                    bi_width: w,
                    bi_height: h,
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: BI_RGB,
                    bi_size_image: 0,
                    bi_x_pels_per_meter: 0,
                    bi_y_pels_per_meter: 0,
                    bi_clr_used: 0,
                    bi_clr_important: 0,
                },
                bmi_colors: [0; 1],
            };

            let rows = unsafe {
                GetDIBits(
                    self.mem,
                    bmp,
                    0,
                    h as c_uint,
                    buf.as_mut_ptr() as *mut c_void,
                    &mut info,
                    DIB_RGB_COLORS,
                )
            };
            unsafe {
                SelectObject(self.mem, old);
                DeleteObject(bmp);
            }
            if rows == 0 {
                return Err(PulsarError::Platform("GetDIBits 取位图失败".to_string()));
            }

            // GetDIBits 32bpp 为 BGRA、自下而上；这里转成 RGBA、自上而下的 Frame。
            let mut data = vec![0u8; (w as usize) * (h as usize) * 4];
            let stride = (w as usize) * 4;
            for y in 0..h as usize {
                let src_y = (h as usize) - 1 - y;
                for x in 0..w as usize {
                    let src_off = src_y * stride + x * 4;
                    let dst_off = y * stride + x * 4;
                    data[dst_off] = buf[src_off + 2]; // R
                    data[dst_off + 1] = buf[src_off + 1]; // G
                    data[dst_off + 2] = buf[src_off]; // B
                    data[dst_off + 3] = 255; // A
                }
            }

            Ok(Frame {
                width: w as u32,
                height: h as u32,
                data,
            })
        }
    }

    impl Drop for CaptureDc {
        fn drop(&mut self) {
            unsafe {
                DeleteDC(self.mem);
                ReleaseDC(std::ptr::null_mut(), self.screen);
            }
        }
    }

    // ------------------------------------------------------------------
    // SendInput 注入
    // ------------------------------------------------------------------

    const INPUT_MOUSE: u32 = 0;
    const INPUT_KEYBOARD: u32 = 1;

    const MOUSEEVENTF_MOVE: u32 = 0x0001;
    const MOUSEEVENTF_ABSOLUTE: u32 = 0x8000;
    const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
    const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
    const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
    const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
    const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
    const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
    const MOUSEEVENTF_WHEEL: u32 = 0x0800;

    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const WHEEL_DELTA: i32 = 120;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct MouseInput {
        dx: i32,
        dy: i32,
        mouse_data: u32,
        flags: u32,
        time: u32,
        extra: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct KeybdInput {
        vk: u16,
        scan: u16,
        flags: u32,
        time: u32,
        extra: usize,
    }

    #[repr(C)]
    pub union InputUnion {
        mi: MouseInput,
        ki: KeybdInput,
    }

    #[repr(C)]
    pub struct Input {
        type_: u32,
        union_: InputUnion,
    }

    #[link(name = "user32")]
    extern "system" {
        fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
    }

    /// 浏览器 legacy `keyCode` → Win32 虚拟键码；未收录返回 `None`。
    pub fn vk_code(browser: u32) -> Option<u16> {
        match browser {
            65..=90 => Some(browser as u16), // A–Z
            48..=57 => Some(browser as u16), // 0–9
            13 => Some(0x0D),                // Enter
            27 => Some(0x1B),                // Esc
            8 => Some(0x08),                 // Backspace
            9 => Some(0x09),                 // Tab
            32 => Some(0x20),                // Space
            37 => Some(0x25),                // Left
            38 => Some(0x26),                // Up
            39 => Some(0x27),                // Right
            40 => Some(0x28),                // Down
            46 => Some(0x2E),                // Delete
            16 => Some(0x10),                // Shift
            17 => Some(0x11),                // Control
            18 => Some(0x12),                // Alt
            _ => None,
        }
    }

    fn send(inputs: &[Input]) -> Result<(), PulsarError> {
        let inserted = unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<Input>() as i32,
            )
        };
        if inserted == 0 {
            Err(PulsarError::Platform("SendInput 注入失败".to_string()))
        } else {
            Ok(())
        }
    }

    /// 把画面绝对坐标映射成 SendInput 归一化绝对坐标（0..65535）。
    fn absolute(x: u32, y: u32, w: i32, h: i32) -> (i32, i32) {
        let w = w.max(1) as u32;
        let h = h.max(1) as u32;
        let nx = (x as u64 * 65535 / w as u64) as i32;
        let ny = (y as u64 * 65535 / h as u64) as i32;
        (nx, ny)
    }

    pub fn inject(event: &InputEvent) -> Result<(), PulsarError> {
        let (screen_w, screen_h) = screen_size();
        match event {
            InputEvent::MouseMove { x, y } => {
                let (nx, ny) = absolute(*x, *y, screen_w, screen_h);
                send(&[Input {
                    type_: INPUT_MOUSE,
                    union_: InputUnion {
                        mi: MouseInput {
                            dx: nx,
                            dy: ny,
                            mouse_data: 0,
                            flags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
                            time: 0,
                            extra: 0,
                        },
                    },
                }])
            }
            InputEvent::MouseDown { button, x, y } | InputEvent::MouseUp { button, x, y } => {
                let down = matches!(event, InputEvent::MouseDown { .. });
                let (down_flag, up_flag) = match button {
                    MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
                    MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
                    MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
                };
                let flag = if down { down_flag } else { up_flag };
                let (nx, ny) = absolute(*x, *y, screen_w, screen_h);
                // 先定位再按键，保证落点与画面坐标一致。
                send(&[
                    Input {
                        type_: INPUT_MOUSE,
                        union_: InputUnion {
                            mi: MouseInput {
                                dx: nx,
                                dy: ny,
                                mouse_data: 0,
                                flags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
                                time: 0,
                                extra: 0,
                            },
                        },
                    },
                    Input {
                        type_: INPUT_MOUSE,
                        union_: InputUnion {
                            mi: MouseInput {
                                dx: 0,
                                dy: 0,
                                mouse_data: 0,
                                flags: flag,
                                time: 0,
                                extra: 0,
                            },
                        },
                    },
                ])
            }
            InputEvent::MouseWheel { delta_y } => {
                let data = (delta_y * WHEEL_DELTA) as u32;
                send(&[Input {
                    type_: INPUT_MOUSE,
                    union_: InputUnion {
                        mi: MouseInput {
                            dx: 0,
                            dy: 0,
                            mouse_data: data,
                            flags: MOUSEEVENTF_WHEEL,
                            time: 0,
                            extra: 0,
                        },
                    },
                }])
            }
            InputEvent::KeyDown { key_code } | InputEvent::KeyUp { key_code } => {
                let Some(vk) = vk_code(*key_code) else {
                    return Err(PulsarError::Platform(format!(
                        "未映射的按键 keyCode={key_code}"
                    )));
                };
                let up = matches!(event, InputEvent::KeyUp { .. });
                let flags = if up { KEYEVENTF_KEYUP } else { 0 };
                send(&[Input {
                    type_: INPUT_KEYBOARD,
                    union_: InputUnion {
                        ki: KeybdInput {
                            vk,
                            scan: 0,
                            flags,
                            time: 0,
                            extra: 0,
                        },
                    },
                }])
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Media Foundation H.264 硬编（仅 Windows 目标编译）
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
mod mf {
    use std::mem::ManuallyDrop;
    use std::time::{SystemTime, UNIX_EPOCH};

    use pulsar_shared::{PulsarError, SessionConfig, VideoCodec};
    use windows::Win32::Media::MediaFoundation::{
        CODECAPI_AVEncCommonRealTime, CODECAPI_AVEncNumWorkerThreads,
        CODECAPI_AVEncVideoMaxKeyframeDistance, IMFActivate, IMFMediaBuffer, IMFSample,
        IMFTransform, MFCreateAlignedMemoryBuffer, MFCreateMediaType, MFCreateSample,
        MFMediaType_Video, MFShutdown, MFStartup, MFTEnumEx, MFVideoFormat_H264,
        MFVideoFormat_NV12, MFSTARTUP_FULL, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG,
        MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_LOCALMFT, MFT_ENUM_FLAG_SYNCMFT,
        MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
        MFT_OUTPUT_DATA_BUFFER, MFT_REGISTER_TYPE_INFO, MF_E_TRANSFORM_NEED_MORE_INPUT,
        MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
        MF_VERSION,
    };
    use windows::Win32::System::Com::{
        CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED,
    };

    use super::super::EncodedChunk;
    use super::Frame;

    /// 打包 MF 宽高比（高在高位、宽在低位）。
    fn packed_size(w: u32, h: u32) -> u64 {
        ((h as u64) << 32) | (w as u64)
    }

    /// 打包 MF 帧率比（分母在高位、分子在低位）。
    fn packed_rate(num: u32, den: u32) -> u64 {
        ((den as u64) << 32) | (num as u64)
    }

    /// MF H.264 编码器；持有 MFT 变换对象与跨帧复用的输入样例、缓冲、NV12 缓冲。
    ///
    /// COM 对象本身不实现 Send，由外层包装统一收口；编码器在 Mutex 串行下被调用。
    pub struct MfEncoder {
        transform: IMFTransform,
        input_sample: IMFSample,
        input_buffer: IMFMediaBuffer,
        nv12: Vec<u8>,
        frame_duration_100ns: i64,
    }

    impl MfEncoder {
        /// 初始化 MF/COM，枚举 H.264 编码器 MFT（先硬件后本机软件），配置 NV12 输入 / H.264 输出。
        pub fn new(session: &SessionConfig) -> Result<Self, PulsarError> {
            unsafe {
                MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(map_err)?;
                CoInitializeEx(None, COINIT_MULTITHREADED).map_err(map_err)?;

                let w = session.width & !1;
                let h = session.height & !1;
                if w == 0 || h == 0 {
                    return Err(PulsarError::Platform("MF 编码器输入尺寸为 0".to_string()));
                }
                let fps = session.fps.as_fps().max(1) as u32;

                let input_info = MFT_REGISTER_TYPE_INFO {
                    guidMajorType: MFMediaType_Video,
                    guidSubtype: MFVideoFormat_NV12,
                };
                let output_info = MFT_REGISTER_TYPE_INFO {
                    guidMajorType: MFMediaType_Video,
                    guidSubtype: MFVideoFormat_H264,
                };

                let transform = enumerate(&input_info, &output_info)?;
                configure(&transform, session, w, h, fps)?;

                let nv12_len = (w as usize) * (h as usize) * 3 / 2;
                let input_sample = MFCreateSample().map_err(map_err)?;
                let input_buffer =
                    MFCreateAlignedMemoryBuffer(nv12_len as u32, 16).map_err(map_err)?;
                input_sample.AddBuffer(&input_buffer).map_err(map_err)?;

                Ok(Self {
                    transform,
                    input_sample,
                    input_buffer,
                    nv12: Vec::with_capacity(nv12_len),
                    frame_duration_100ns: (10_000_000 / fps.max(1)) as i64,
                })
            }
        }

        /// 提交一帧 RGBA，取回 H.264 码流；编码器缓冲中暂无输出时返回错误，上层跳过本帧。
        pub fn encode(&mut self, frame: &Frame) -> Result<EncodedChunk, PulsarError> {
            let w = frame.width as usize;
            let h = frame.height as usize;
            if w == 0 || h == 0 {
                return Err(PulsarError::Platform("MF 编码帧尺寸为 0".to_string()));
            }
            let nv12_len = w * h * 3 / 2;
            self.nv12.resize(nv12_len, 0);
            rgba_to_nv12(frame, w, h, &mut self.nv12)?;

            unsafe {
                let mut ptr: *mut u8 = std::ptr::null_mut();
                self.input_buffer
                    .Lock(&mut ptr, None, None)
                    .map_err(map_err)?;
                std::ptr::copy_nonoverlapping(self.nv12.as_ptr(), ptr, nv12_len);
                self.input_buffer
                    .SetCurrentLength(nv12_len as u32)
                    .map_err(map_err)?;
                self.input_buffer.Unlock().map_err(map_err)?;

                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|e| PulsarError::Io(e.to_string()))?;
                self.input_sample
                    .SetSampleTime(now.as_micros() as i64)
                    .map_err(map_err)?;
                self.input_sample
                    .SetSampleDuration(self.frame_duration_100ns)
                    .map_err(map_err)?;
                self.transform
                    .ProcessInput(0, &self.input_sample, 0)
                    .map_err(map_err)?;

                let mut out_bytes = Vec::new();
                loop {
                    let mut outputs = [MFT_OUTPUT_DATA_BUFFER {
                        dwStreamID: 0,
                        pSample: ManuallyDrop::new(None),
                        dwStatus: 0,
                        pEvents: ManuallyDrop::new(None),
                    }];
                    match self
                        .transform
                        .ProcessOutput(0, &mut outputs, std::ptr::null_mut())
                    {
                        Ok(()) => {
                            let Some(out_sample) = outputs[0].pSample.take() else {
                                break;
                            };
                            read_sample(&out_sample, &mut out_bytes)?;
                        }
                        Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => break,
                        Err(e) => return Err(map_err(e)),
                    }
                }

                if out_bytes.is_empty() {
                    return Err(PulsarError::Platform("MF 编码器暂无输出帧".to_string()));
                }

                Ok(EncodedChunk {
                    codec: VideoCodec::H264,
                    bytes: out_bytes,
                    timestamp_ms: now.as_millis() as u64,
                })
            }
        }
    }

    /// 两轮枚举：先硬件编码器，再本机软件编码器；首个能激活的 MFT 即采用。
    fn enumerate(
        input: &MFT_REGISTER_TYPE_INFO,
        output: &MFT_REGISTER_TYPE_INFO,
    ) -> Result<IMFTransform, PulsarError> {
        // MFT_ENUM_FLAG 未实现 BitOr，按内部 i32 直接组合。
        let passes = [
            MFT_ENUM_FLAG(MFT_ENUM_FLAG_SYNCMFT.0 | MFT_ENUM_FLAG_HARDWARE.0),
            MFT_ENUM_FLAG(MFT_ENUM_FLAG_SYNCMFT.0 | MFT_ENUM_FLAG_LOCALMFT.0),
        ];
        for flags in passes {
            unsafe {
                let mut activates: *mut Option<IMFActivate> = std::ptr::null_mut();
                let mut count: u32 = 0;
                MFTEnumEx(
                    MFT_CATEGORY_VIDEO_ENCODER,
                    flags,
                    Some(input as *const MFT_REGISTER_TYPE_INFO),
                    Some(output as *const MFT_REGISTER_TYPE_INFO),
                    &mut activates,
                    &mut count,
                )
                .map_err(map_err)?;
                if activates.is_null() || count == 0 {
                    continue;
                }

                let mut picked: Option<IMFTransform> = None;
                for i in 0..count {
                    let slot = &mut *activates.add(i as usize);
                    if let Some(activate) = slot.take() {
                        if let Ok(transform) = activate.ActivateObject::<IMFTransform>() {
                            picked = Some(transform);
                            break;
                        }
                    }
                }
                CoTaskMemFree(Some(activates as *const std::ffi::c_void));
                if let Some(transform) = picked {
                    return Ok(transform);
                }
            }
        }
        Err(PulsarError::Platform(
            "未枚举到可用的 MF H.264 编码器 MFT".to_string(),
        ))
    }

    /// 配置编码器：实时模式、单线程、关键帧间隔；输入/输出媒体类型与码率。
    fn configure(
        transform: &IMFTransform,
        session: &SessionConfig,
        w: u32,
        h: u32,
        fps: u32,
    ) -> Result<(), PulsarError> {
        unsafe {
            let attrs = transform.GetAttributes().map_err(map_err)?;
            attrs.SetUINT32(&CODECAPI_AVEncCommonRealTime, 1).ok();
            attrs.SetUINT32(&CODECAPI_AVEncNumWorkerThreads, 1).ok();
            attrs
                .SetUINT32(&CODECAPI_AVEncVideoMaxKeyframeDistance, fps)
                .ok();

            let input_media = MFCreateMediaType().map_err(map_err)?;
            input_media
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(map_err)?;
            input_media
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
                .map_err(map_err)?;
            input_media
                .SetUINT64(&MF_MT_FRAME_SIZE, packed_size(w, h))
                .map_err(map_err)?;
            input_media
                .SetUINT64(&MF_MT_FRAME_RATE, packed_rate(fps, 1))
                .map_err(map_err)?;
            transform
                .SetInputType(0, &input_media, 0)
                .map_err(map_err)?;

            let output_media = MFCreateMediaType().map_err(map_err)?;
            output_media
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(map_err)?;
            output_media
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                .map_err(map_err)?;
            output_media
                .SetUINT64(&MF_MT_FRAME_SIZE, packed_size(w, h))
                .map_err(map_err)?;
            output_media
                .SetUINT64(&MF_MT_FRAME_RATE, packed_rate(fps, 1))
                .map_err(map_err)?;
            output_media
                .SetUINT32(
                    &MF_MT_AVG_BITRATE,
                    session.max_bitrate_kbps.saturating_mul(1000),
                )
                .map_err(map_err)?;
            transform
                .SetOutputType(0, &output_media, 0)
                .map_err(map_err)?;

            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .map_err(map_err)?;
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .map_err(map_err)?;
        }
        Ok(())
    }

    /// 读取输出样例内唯一缓冲的码流字节。
    fn read_sample(sample: &IMFSample, out: &mut Vec<u8>) -> Result<(), PulsarError> {
        unsafe {
            let buf = sample.GetBufferByIndex(0).map_err(map_err)?;
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut len: u32 = 0;
            buf.Lock(&mut ptr, None, Some(&mut len)).map_err(map_err)?;
            out.extend_from_slice(std::slice::from_raw_parts(ptr, len as usize));
            buf.Unlock().map_err(map_err)?;
        }
        Ok(())
    }

    /// RGBA（自上而下、stride 4）转 NV12；Y 取 BT.601 有限范围，UV 按 2×2 块共享。
    fn rgba_to_nv12(frame: &Frame, w: usize, h: usize, dst: &mut [u8]) -> Result<(), PulsarError> {
        let src_stride = frame.width as usize * 4;
        if frame.data.len() < h * src_stride {
            return Err(PulsarError::Platform(format!(
                "帧数据长度不足：{} < {}",
                frame.data.len(),
                h * src_stride
            )));
        }

        let y_plane = &mut dst[..w * h];
        for y in 0..h {
            for x in 0..w {
                let off = y * src_stride + x * 4;
                let r = frame.data[off] as f32;
                let g = frame.data[off + 1] as f32;
                let b = frame.data[off + 2] as f32;
                let luma = 16.0 + (65.481 * r + 128.553 * g + 24.966 * b) / 255.0;
                y_plane[y * w + x] = luma.clamp(16.0, 235.0).round() as u8;
            }
        }

        let uv_plane = &mut dst[w * h..];
        let half_w = w / 2;
        for y in (0..h).step_by(2) {
            for x in (0..w).step_by(2) {
                let mut sr = 0.0;
                let mut sg = 0.0;
                let mut sb = 0.0;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let off = (y + dy) * src_stride + (x + dx) * 4;
                        sr += frame.data[off] as f32;
                        sg += frame.data[off + 1] as f32;
                        sb += frame.data[off + 2] as f32;
                    }
                }
                sr /= 4.0;
                sg /= 4.0;
                sb /= 4.0;
                let cb = 128.0 + (-37.797 * sr - 74.203 * sg + 112.0 * sb) / 255.0;
                let cr = 128.0 + (112.0 * sr - 93.786 * sg - 18.214 * sb) / 255.0;
                let uv_idx = (y / 2) * half_w + x / 2;
                uv_plane[uv_idx * 2] = cb.clamp(16.0, 240.0).round() as u8;
                uv_plane[uv_idx * 2 + 1] = cr.clamp(16.0, 240.0).round() as u8;
            }
        }
        Ok(())
    }

    fn map_err(e: windows::core::Error) -> PulsarError {
        PulsarError::Platform(format!("Media Foundation: {e}"))
    }

    impl Drop for MfEncoder {
        fn drop(&mut self) {
            unsafe {
                CoUninitialize();
                let _ = MFShutdown();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 后端 trait 接入
// ---------------------------------------------------------------------------

/// Windows 截屏采集后端；GDI 设备上下文首帧惰性打开。
#[derive(Default)]
pub struct WindowsCapture {
    #[cfg(target_os = "windows")]
    state: Mutex<Option<imp::CaptureDc>>,
}

impl CaptureBackend for WindowsCapture {
    #[cfg(target_os = "windows")]
    fn capture_frame(&mut self) -> Result<Frame, PulsarError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|e| PulsarError::Io(e.to_string()))?;
        if guard.is_none() {
            *guard = Some(imp::CaptureDc::open()?);
        }
        guard.as_ref().unwrap().grab()
    }

    #[cfg(not(target_os = "windows"))]
    fn capture_frame(&mut self) -> Result<Frame, PulsarError> {
        Err(PulsarError::Platform(
            "Windows 采集后端仅在 Windows 目标可用".to_string(),
        ))
    }
}

/// Windows Media Foundation H.264 硬件编码器。
///
/// 优先枚举硬件 MFT，枚举不到再回落本机软件 H.264 MFT；均不可用时由上层策略回落 OpenH264。
#[cfg(target_os = "windows")]
pub struct MfH264Encoder {
    inner: mf::MfEncoder,
}

#[cfg(not(target_os = "windows"))]
pub struct MfH264Encoder;

impl MfH264Encoder {
    pub fn new(session: &SessionConfig) -> Result<Self, PulsarError> {
        #[cfg(target_os = "windows")]
        {
            Ok(Self {
                inner: mf::MfEncoder::new(session)?,
            })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = session;
            Err(PulsarError::Platform(
                "Windows MF 编码器仅在 Windows 目标可用".to_string(),
            ))
        }
    }
}

impl EncodeBackend for MfH264Encoder {
    #[cfg(target_os = "windows")]
    fn encode(&mut self, frame: &Frame) -> Result<EncodedChunk, PulsarError> {
        self.inner.encode(frame)
    }

    #[cfg(not(target_os = "windows"))]
    fn encode(&mut self, _frame: &Frame) -> Result<EncodedChunk, PulsarError> {
        Err(PulsarError::Platform(
            "Media Foundation 编码器仅在 Windows 目标可用".to_string(),
        ))
    }

    fn preferred_codec(&self) -> VideoCodec {
        VideoCodec::H264
    }

    fn backend_label(&self) -> &'static str {
        "Media Foundation 硬编"
    }
}

#[cfg(target_os = "windows")]
unsafe impl Send for MfH264Encoder {}

/// Windows 键鼠注入后端；SendInput 本身线程安全，无内部状态。
#[derive(Default)]
pub struct WindowsInput;

impl InputBackend for WindowsInput {
    #[cfg(target_os = "windows")]
    fn inject(&mut self, event: InputEvent) -> Result<(), PulsarError> {
        imp::inject(&event)
    }

    #[cfg(not(target_os = "windows"))]
    fn inject(&mut self, _event: InputEvent) -> Result<(), PulsarError> {
        Err(PulsarError::Platform(
            "Windows 注入后端仅在 Windows 目标可用".to_string(),
        ))
    }
}

#[cfg(target_os = "windows")]
unsafe impl Send for WindowsCapture {}
#[cfg(target_os = "windows")]
unsafe impl Send for WindowsInput {}
#[cfg(target_os = "windows")]
unsafe impl Sync for WindowsInput {}

#[cfg(test)]
#[cfg(target_os = "windows")]
mod tests {
    use super::imp::vk_code;

    #[test]
    fn letter_key_maps_to_vk() {
        assert_eq!(vk_code(65), Some(0x41)); // A
        assert_eq!(vk_code(90), Some(0x5A)); // Z
    }

    #[test]
    fn common_keys_map() {
        assert_eq!(vk_code(13), Some(0x0D)); // Enter
        assert_eq!(vk_code(32), Some(0x20)); // Space
        assert_eq!(vk_code(27), Some(0x1B)); // Esc
    }

    #[test]
    fn unknown_key_unmapped() {
        assert_eq!(vk_code(999), None);
    }
}
