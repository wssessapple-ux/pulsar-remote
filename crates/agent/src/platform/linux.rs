//! Linux 被控后端：X11 截屏采集 + uinput 键鼠注入。
//!
//! - **采集**：经 `dlopen` 动态加载 libX11，`XGetImage`（ZPixmap，32bpp）抓取根窗口，
//!   解包为 RGBA [`Frame`]。不直链 libX11，缺库时在首帧给出明确错误而非链接失败。
//! - **注入**：`/dev/uinput` 注册虚拟键鼠设备，把 DataChannel 回传的 [`InputEvent`]
//!   写成 evdev 事件。需要可写 `/dev/uinput`（通常 root，或在 `input` 组）。
//! - **Wayland**：合成器限制下 X11 抓取拿不到桌面；检测到 Wayland 会话时直接报错，
//!   提示使用 X11 会话。
//! - **编码**：编码器（软编/VA-API/NVENC）属独立决策，本模块先不接；
//!   [`LinuxEncode`] 保留 trait 位，待编码器选型落地后补实现。

use super::{CaptureBackend, EncodeBackend, EncodedChunk, Frame, InputBackend};
use pulsar_shared::{InputEvent, PulsarError, VideoCodec};

#[cfg(target_os = "linux")]
use std::sync::Mutex;

// ---------------------------------------------------------------------------
// Linux 真实实现（仅 Linux 目标编译）
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
mod imp {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::raw::{c_char, c_int, c_ulong, c_void};

    use libc::{dlclose, dlopen, dlsym, O_NONBLOCK, O_RDWR};
    use pulsar_shared::{InputEvent, MouseButton, PulsarError};

    use crate::platform::Frame;

    // ------------------------------------------------------------------
    // X11 采集
    // ------------------------------------------------------------------

    const Z_PIXMAP: c_int = 2;

    /// Xlib `XImage` 布局（只取我们读到的字段，尾部字段省略）。
    #[repr(C)]
    struct XImage {
        width: c_int,
        height: c_int,
        xoffset: c_int,
        format: c_int,
        data: *mut c_char,
        byte_order: c_int,
        bitmap_unit: c_int,
        bitmap_bit_order: c_int,
        bitmap_pad: c_int,
        depth: c_int,
        bytes_per_line: c_int,
        bits_per_pixel: c_int,
        red_mask: c_ulong,
        green_mask: c_ulong,
        blue_mask: c_ulong,
    }

    type OpenDisplay = extern "C" fn(*const c_char) -> *mut c_void;
    type DefaultRootWindow = extern "C" fn(*mut c_void) -> c_ulong;
    type DefaultScreen = extern "C" fn(*mut c_void) -> c_int;
    type DisplayWidth = extern "C" fn(*mut c_void, c_int) -> c_int;
    type DisplayHeight = extern "C" fn(*mut c_void, c_int) -> c_int;
    type GetImage = extern "C" fn(
        *mut c_void,
        c_ulong,
        c_int,
        c_int,
        c_int,
        c_int,
        c_ulong,
        c_int,
    ) -> *mut XImage;
    type FreeImage = extern "C" fn(*mut XImage) -> c_int;
    type CloseDisplay = extern "C" fn(*mut c_void);

    pub struct X11Display {
        _handle: *mut c_void,
        display: *mut c_void,
        root: c_ulong,
        width: c_int,
        height: c_int,
        get_image: GetImage,
        free_image: FreeImage,
        close_display: CloseDisplay,
    }

    unsafe fn load_symbol<F>(handle: *mut c_void, name: &str) -> Result<F, PulsarError> {
        let sym = CString::new(name).map_err(|e| PulsarError::Platform(e.to_string()))?;
        let ptr = dlsym(handle, sym.as_ptr());
        if ptr.is_null() {
            return Err(PulsarError::Platform(format!("libX11 缺少符号 {name}")));
        }
        Ok(std::mem::transmute_copy(&ptr))
    }

    impl X11Display {
        pub fn open() -> Result<Self, PulsarError> {
            let display_name = std::env::var("DISPLAY").unwrap_or_default();
            if display_name.is_empty() {
                if std::env::var("WAYLAND_DISPLAY").is_ok() {
                    return Err(PulsarError::Platform(
                        "Wayland 会话暂不支持截屏采集，请在 X11 会话中运行".to_string(),
                    ));
                }
                return Err(PulsarError::Platform(
                    "未设置 DISPLAY 环境变量，无法连接 X 服务器".to_string(),
                ));
            }

            let lib_name =
                CString::new("libX11.so.6").map_err(|e| PulsarError::Platform(e.to_string()))?;
            let handle = unsafe { dlopen(lib_name.as_ptr(), O_RDWR | 1) };
            if handle.is_null() {
                return Err(PulsarError::Platform(
                    "无法加载 libX11.so.6（缺 X11 运行库）".to_string(),
                ));
            }

            let result = unsafe { Self::load(handle, &display_name) };
            if result.is_err() {
                unsafe { dlclose(handle) };
            }
            result
        }

        unsafe fn load(handle: *mut c_void, display_name: &str) -> Result<Self, PulsarError> {
            let open_display: OpenDisplay = load_symbol(handle, "XOpenDisplay")?;
            let default_root_window: DefaultRootWindow = load_symbol(handle, "XDefaultRootWindow")?;
            let default_screen: DefaultScreen = load_symbol(handle, "XDefaultScreen")?;
            let display_width: DisplayWidth = load_symbol(handle, "XDisplayWidth")?;
            let display_height: DisplayHeight = load_symbol(handle, "XDisplayHeight")?;
            let get_image: GetImage = load_symbol(handle, "XGetImage")?;
            let free_image: FreeImage = load_symbol(handle, "XFreeImage")?;
            let close_display: CloseDisplay = load_symbol(handle, "XCloseDisplay")?;

            let name =
                CString::new(display_name).map_err(|e| PulsarError::Platform(e.to_string()))?;
            let display = open_display(name.as_ptr());
            if display.is_null() {
                return Err(PulsarError::Platform(format!(
                    "XOpenDisplay 连接失败（DISPLAY={display_name}）"
                )));
            }

            let screen = default_screen(display);
            let root = default_root_window(display);
            let width = display_width(display, screen);
            let height = display_height(display, screen);
            if width <= 0 || height <= 0 {
                return Err(PulsarError::Platform("X 屏幕尺寸读取失败".to_string()));
            }

            Ok(Self {
                _handle: handle,
                display,
                root,
                width,
                height,
                get_image,
                free_image,
                close_display,
            })
        }

        pub fn grab(&self) -> Result<Frame, PulsarError> {
            let w = self.width;
            let h = self.height;
            let img = (self.get_image)(
                self.display,
                self.root,
                0,
                0,
                w,
                h,
                !0u32 as c_ulong,
                Z_PIXMAP,
            );
            if img.is_null() {
                return Err(PulsarError::Platform("XGetImage 返回空图像".to_string()));
            }
            let image = unsafe { &*img };
            if image.bits_per_pixel != 32 {
                let _ = (self.free_image)(img);
                return Err(PulsarError::Platform(format!(
                    "当前 X 色深 {}bpp 暂不支持（仅支持 32bpp）",
                    image.bits_per_pixel
                )));
            }

            let stride = (image.bytes_per_line.max(w * 4)) as usize;
            let mut data = vec![0u8; w as usize * h as usize * 4];
            let src = image.data;

            for y in 0..h {
                for x in 0..w {
                    let src_off = y as usize * stride + x as usize * 4;
                    let px = unsafe { src.add(src_off) as *const u8 };
                    let b = unsafe { *px };
                    let g = unsafe { *px.add(1) };
                    let r = unsafe { *px.add(2) };
                    let dst_off = (y as usize * w as usize + x as usize) * 4;
                    data[dst_off] = r;
                    data[dst_off + 1] = g;
                    data[dst_off + 2] = b;
                    data[dst_off + 3] = 255;
                }
            }

            (self.free_image)(img);
            Ok(Frame {
                width: w as u32,
                height: h as u32,
                data,
            })
        }
    }

    impl Drop for X11Display {
        fn drop(&mut self) {
            unsafe {
                (self.close_display)(self.display);
                dlclose(self._handle);
            }
        }
    }

    // ------------------------------------------------------------------
    // uinput 注入
    // ------------------------------------------------------------------

    const EV_SYN: u16 = 0;
    const EV_KEY: u16 = 1;
    const EV_REL: u16 = 2;
    const SYN_REPORT: u16 = 0;

    const BTN_LEFT: u16 = 0x110;
    const BTN_RIGHT: u16 = 0x111;
    const BTN_MIDDLE: u16 = 0x112;
    const REL_X: u16 = 0x00;
    const REL_Y: u16 = 0x01;
    const REL_WHEEL: u16 = 0x08;

    const BUS_USB: u16 = 0x03;
    const UI_SET_EVBIT: c_int = 0x5560;
    const UI_SET_KEYBIT: c_int = 0x5561;
    const UI_SET_RELBIT: c_int = 0x5562;
    const UI_DEV_SETUP: c_int = 0x5503;
    const UI_DEV_CREATE: c_int = 0x5501;
    const UI_DEV_DESTROY: c_int = 0x5502;

    const KEY_ESC: u16 = 1;
    const KEY_0: u16 = 11;
    const KEY_1: u16 = 2;
    const KEY_TAB: u16 = 15;
    const KEY_Q: u16 = 16;
    const KEY_W: u16 = 17;
    const KEY_E: u16 = 18;
    const KEY_R: u16 = 19;
    const KEY_T: u16 = 20;
    const KEY_Y: u16 = 21;
    const KEY_U: u16 = 22;
    const KEY_I: u16 = 23;
    const KEY_O: u16 = 24;
    const KEY_P: u16 = 25;
    const KEY_A: u16 = 30;
    const KEY_S: u16 = 31;
    const KEY_D: u16 = 32;
    const KEY_F: u16 = 33;
    const KEY_G: u16 = 34;
    const KEY_H: u16 = 35;
    const KEY_J: u16 = 36;
    const KEY_K: u16 = 37;
    const KEY_L: u16 = 38;
    const KEY_Z: u16 = 44;
    const KEY_X: u16 = 45;
    const KEY_C: u16 = 46;
    const KEY_V: u16 = 47;
    const KEY_B: u16 = 48;
    const KEY_N: u16 = 49;
    const KEY_M: u16 = 50;
    const KEY_BACKSPACE: u16 = 14;
    const KEY_ENTER: u16 = 28;
    const KEY_LEFTSHIFT: u16 = 42;
    const KEY_LEFTCTRL: u16 = 29;
    const KEY_LEFTALT: u16 = 56;
    const KEY_SPACE: u16 = 57;
    const KEY_LEFT: u16 = 105;
    const KEY_UP: u16 = 103;
    const KEY_RIGHT: u16 = 106;
    const KEY_DOWN: u16 = 108;
    const KEY_DELETE: u16 = 111;

    /// 浏览器 `keyCode`（A–Z 65–90）到 evdev 键码，按字母序。
    const LETTER_EVDEV: [u16; 26] = [
        KEY_A, KEY_B, KEY_C, KEY_D, KEY_E, KEY_F, KEY_G, KEY_H, KEY_I, KEY_J, KEY_K, KEY_L, KEY_M,
        KEY_N, KEY_O, KEY_P, KEY_Q, KEY_R, KEY_S, KEY_T, KEY_U, KEY_V, KEY_W, KEY_X, KEY_Y, KEY_Z,
    ];
    /// 浏览器数字 `keyCode` 49–57（1–9）到 evdev 键码。
    const DIGIT_EVDEV: [u16; 9] = [KEY_1, 3, 4, 5, 6, 7, 8, 9, 10];

    /// 浏览器 legacy keyCode → evdev 键码；未收录返回 `None`。
    pub fn evdev_key(browser: u32) -> Option<u16> {
        match browser {
            65..=90 => Some(LETTER_EVDEV[(browser - 65) as usize]),
            48 => Some(KEY_0),
            49..=57 => Some(DIGIT_EVDEV[(browser - 49) as usize]),
            13 => Some(KEY_ENTER),
            27 => Some(KEY_ESC),
            8 => Some(KEY_BACKSPACE),
            9 => Some(KEY_TAB),
            32 => Some(KEY_SPACE),
            37 => Some(KEY_LEFT),
            38 => Some(KEY_UP),
            39 => Some(KEY_RIGHT),
            40 => Some(KEY_DOWN),
            46 => Some(KEY_DELETE),
            16 => Some(KEY_LEFTSHIFT),
            17 => Some(KEY_LEFTCTRL),
            18 => Some(KEY_LEFTALT),
            _ => None,
        }
    }

    #[repr(C)]
    struct EvdevEvent {
        tv_sec: i64,
        tv_usec: i64,
        type_: u16,
        code: u16,
        value: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct AbsSetup {
        code: u32,
        info: AbsInfo,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct AbsInfo {
        value: i32,
        minimum: i32,
        maximum: i32,
        fuzz: i32,
        flat: i32,
        resolution: i32,
    }

    #[repr(C)]
    struct UinputSetup {
        bustype: u16,
        vendor: u16,
        product: u16,
        version: u16,
        name: [u8; 80],
        ff_effects_max: u32,
        absmin: [AbsSetup; 64],
    }

    pub struct Uinput {
        fd: std::fs::File,
    }

    fn last_os_error() -> String {
        std::io::Error::last_os_error().to_string()
    }

    impl Uinput {
        pub fn open() -> Result<Self, PulsarError> {
            let path =
                CString::new("/dev/uinput").map_err(|e| PulsarError::Platform(e.to_string()))?;
            let raw = unsafe { libc::open(path.as_ptr(), O_RDWR | O_NONBLOCK, 0) };
            if raw < 0 {
                return Err(PulsarError::Platform(format!(
                    "无法打开 /dev/uinput（需 root 或 input 组权限）：{}",
                    last_os_error()
                )));
            }
            let fd = unsafe { std::fs::File::from_raw_fd(raw) };

            // 事件类型：按键、相对移动、同步。
            for ev in [EV_KEY, EV_REL, EV_SYN] {
                ioctl(raw, UI_SET_EVBIT, ev as c_ulong)?;
            }
            // 鼠标按键。
            for btn in [BTN_LEFT, BTN_RIGHT, BTN_MIDDLE] {
                ioctl(raw, UI_SET_KEYBIT, btn as c_ulong)?;
            }
            // 键盘：注册映射表内出现的全部键码。
            for &key in LETTER_EVDEV.iter().chain(DIGIT_EVDEV.iter()) {
                ioctl(raw, UI_SET_KEYBIT, key as c_ulong)?;
            }
            for key in [
                KEY_0,
                KEY_ENTER,
                KEY_ESC,
                KEY_BACKSPACE,
                KEY_TAB,
                KEY_SPACE,
                KEY_LEFT,
                KEY_UP,
                KEY_RIGHT,
                KEY_DOWN,
                KEY_DELETE,
                KEY_LEFTSHIFT,
                KEY_LEFTCTRL,
                KEY_LEFTALT,
            ] {
                ioctl(raw, UI_SET_KEYBIT, key as c_ulong)?;
            }
            // 相对轴。
            for rel in [REL_X, REL_Y, REL_WHEEL] {
                ioctl(raw, UI_SET_RELBIT, rel as c_ulong)?;
            }

            let device_name = b"Pulsar Agent";
            let mut name = [0u8; 80];
            name[..device_name.len()].copy_from_slice(device_name);
            let mut setup = UinputSetup {
                bustype: BUS_USB,
                vendor: 0x5055,
                product: 0x4147,
                version: 1,
                name,
                ff_effects_max: 0,
                absmin: [AbsSetup {
                    code: 0,
                    info: AbsInfo {
                        value: 0,
                        minimum: 0,
                        maximum: 0,
                        fuzz: 0,
                        flat: 0,
                        resolution: 0,
                    },
                }; 64],
            };
            let ret = unsafe {
                libc::ioctl(
                    raw,
                    UI_DEV_SETUP as c_ulong,
                    &mut setup as *mut _ as c_ulong,
                )
            };
            if ret < 0 {
                return Err(PulsarError::Platform(format!(
                    "uinput UI_DEV_SETUP 失败：{}",
                    last_os_error()
                )));
            }
            let ret = unsafe { libc::ioctl(raw, UI_DEV_CREATE as c_ulong, 0) };
            if ret < 0 {
                return Err(PulsarError::Platform(format!(
                    "uinput UI_DEV_CREATE 失败：{}",
                    last_os_error()
                )));
            }

            Ok(Self { fd })
        }

        fn emit(&self, type_: u16, code: u16, value: i32) -> Result<(), PulsarError> {
            let event = EvdevEvent {
                tv_sec: 0,
                tv_usec: 0,
                type_,
                code,
                value,
            };
            let bytes = unsafe {
                std::slice::from_raw_parts(
                    &event as *const _ as *const u8,
                    std::mem::size_of::<EvdevEvent>(),
                )
            };
            let written = unsafe {
                libc::write(
                    self.fd.as_raw_fd(),
                    bytes.as_ptr() as *const c_void,
                    bytes.len(),
                )
            };
            if written < 0 {
                return Err(PulsarError::Io(format!(
                    "uinput 写入事件失败：{}",
                    last_os_error()
                )));
            }
            Ok(())
        }

        fn sync(&self) -> Result<(), PulsarError> {
            self.emit(EV_SYN, SYN_REPORT, 0)
        }

        pub fn inject(&self, event: &InputEvent, last: &mut (i32, i32)) -> Result<(), PulsarError> {
            match event {
                InputEvent::MouseMove { x, y } => {
                    let nx = *x as i32;
                    let ny = *y as i32;
                    let dx = nx - last.0;
                    let dy = ny - last.1;
                    *last = (nx, ny);
                    if dx != 0 {
                        self.emit(EV_REL, REL_X, dx)?;
                    }
                    if dy != 0 {
                        self.emit(EV_REL, REL_Y, dy)?;
                    }
                    self.sync()?;
                }
                InputEvent::MouseDown { button, .. } | InputEvent::MouseUp { button, .. } => {
                    let code = match button {
                        MouseButton::Left => BTN_LEFT,
                        MouseButton::Right => BTN_RIGHT,
                        MouseButton::Middle => BTN_MIDDLE,
                    };
                    let value = matches!(event, InputEvent::MouseDown { .. }) as i32;
                    self.emit(EV_KEY, code, value)?;
                    self.sync()?;
                }
                InputEvent::MouseWheel { delta_y } => {
                    self.emit(EV_REL, REL_WHEEL, *delta_y)?;
                    self.sync()?;
                }
                InputEvent::KeyDown { key_code } | InputEvent::KeyUp { key_code } => {
                    let Some(code) = evdev_key(*key_code) else {
                        return Err(PulsarError::Platform(format!(
                            "未映射的按键 keyCode={key_code}"
                        )));
                    };
                    let value = matches!(event, InputEvent::KeyDown { .. }) as i32;
                    self.emit(EV_KEY, code, value)?;
                    self.sync()?;
                }
            }
            Ok(())
        }
    }

    impl Drop for Uinput {
        fn drop(&mut self) {
            unsafe {
                libc::ioctl(self.fd.as_raw_fd(), UI_DEV_DESTROY as c_ulong, 0);
            }
        }
    }

    fn ioctl(fd: i32, request: c_int, arg: c_ulong) -> Result<(), PulsarError> {
        let ret = unsafe { libc::ioctl(fd, request as c_ulong, arg) };
        if ret < 0 {
            Err(PulsarError::Platform(format!(
                "uinput ioctl {request:#x} 失败：{}",
                last_os_error()
            )))
        } else {
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------
// 后端 trait 接入
// ---------------------------------------------------------------------------

/// Linux 截屏采集后端；X 连接首帧惰性打开。
#[derive(Default)]
pub struct LinuxCapture {
    #[cfg(target_os = "linux")]
    state: Mutex<Option<imp::X11Display>>,
}

impl CaptureBackend for LinuxCapture {
    #[cfg(target_os = "linux")]
    fn capture_frame(&mut self) -> Result<Frame, PulsarError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|e| PulsarError::Io(e.to_string()))?;
        if guard.is_none() {
            *guard = Some(imp::X11Display::open()?);
        }
        let dpy = guard.as_ref().unwrap();
        dpy.grab()
    }

    #[cfg(not(target_os = "linux"))]
    fn capture_frame(&mut self) -> Result<Frame, PulsarError> {
        Err(PulsarError::Platform(
            "Linux 采集后端仅在 Linux 目标可用".to_string(),
        ))
    }
}

/// Linux 编码后端占位：编码器选型落地后补软编/硬件编码。
#[derive(Default)]
pub struct LinuxEncode;

impl EncodeBackend for LinuxEncode {
    #[cfg(target_os = "linux")]
    fn encode(&mut self, _frame: &Frame) -> Result<EncodedChunk, PulsarError> {
        Err(PulsarError::Platform(
            "Linux 编码器待接入（软编/VA-API/NVENC 选型落地后实现）".to_string(),
        ))
    }

    #[cfg(not(target_os = "linux"))]
    fn encode(&mut self, _frame: &Frame) -> Result<EncodedChunk, PulsarError> {
        Err(PulsarError::Platform(
            "Linux 编码后端仅在 Linux 目标可用".to_string(),
        ))
    }

    fn preferred_codec(&self) -> VideoCodec {
        VideoCodec::H264
    }
}

/// Linux 键鼠注入后端；uinput 设备首条事件惰性创建。
#[derive(Default)]
pub struct LinuxInput {
    #[cfg(target_os = "linux")]
    state: Mutex<Option<imp::Uinput>>,
    #[cfg(target_os = "linux")]
    last: Mutex<(i32, i32)>,
}

impl InputBackend for LinuxInput {
    #[cfg(target_os = "linux")]
    fn inject(&mut self, event: InputEvent) -> Result<(), PulsarError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|e| PulsarError::Io(e.to_string()))?;
        if guard.is_none() {
            *guard = Some(imp::Uinput::open()?);
        }
        let device = guard.as_ref().unwrap();
        let mut last = self
            .last
            .lock()
            .map_err(|e| PulsarError::Io(e.to_string()))?;
        device.inject(&event, &mut last)
    }

    #[cfg(not(target_os = "linux"))]
    fn inject(&mut self, _event: InputEvent) -> Result<(), PulsarError> {
        Err(PulsarError::Platform(
            "Linux 注入后端仅在 Linux 目标可用".to_string(),
        ))
    }
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use super::imp::evdev_key;

    #[test]
    fn letter_key_maps_to_evdev() {
        assert_eq!(evdev_key(65), Some(30)); // A → KEY_A
        assert_eq!(evdev_key(90), Some(44)); // Z → KEY_Z
        assert_eq!(evdev_key(66), Some(48)); // B → KEY_B
    }

    #[test]
    fn digit_key_maps_to_evdev() {
        assert_eq!(evdev_key(48), Some(11)); // 0 → KEY_0
        assert_eq!(evdev_key(49), Some(2)); // 1 → KEY_1
        assert_eq!(evdev_key(57), Some(10)); // 9 → KEY_9
    }

    #[test]
    fn common_keys_map() {
        assert_eq!(evdev_key(13), Some(28)); // Enter
        assert_eq!(evdev_key(32), Some(57)); // Space
        assert_eq!(evdev_key(27), Some(1)); // Esc
    }

    #[test]
    fn unknown_key_unmapped() {
        assert_eq!(evdev_key(999), None);
    }
}
