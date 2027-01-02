//! 被控端本机 GUI（egui/eframe 即时模式桌面框架）。
//!
//! 界面跑在主线程，tokio 运行时放在本结构内；后台会话经共享状态写回，
//! 界面每帧读取渲染。`--headless` 不走这里，保留原命令行模式。

use std::time::Duration;

use eframe::egui;
use pulsar_shared::{FrameRate, PairingCode};

use crate::config::EncoderKind;
use crate::gui_state::GuiState;
use crate::runner::{run_session, RunnerConfig};
use crate::runtime::SessionState;
use crate::SharedState;

/// 启动原生桌面窗口。
pub fn run() -> eframe::Result {
    let shared: SharedState = std::sync::Arc::new(std::sync::Mutex::new(GuiState::new()));
    eframe::run_native(
        "Pulsar Agent",
        eframe::NativeOptions::default(),
        Box::new(move |cc| {
            cc.egui_ctx.set_fonts(cjk_font_definitions());
            Ok(Box::new(PulsarApp::new(shared.clone())))
        }),
    )
}

/// 加载系统中文字体并挂到默认字体族回退列表末尾；找不到则沿用内置拉丁字体。
///
/// 内置 `default_fonts` 只带拉丁与 emoji 字体，不包含 CJK 字形，中文会渲染成方框；
/// 这里按平台尝试常见中文字体文件，读取成功才挂接，失败静默回退，不影响启动。
fn cjk_font_definitions() -> egui::FontDefinitions {
    let mut defs = egui::FontDefinitions::default();

    let candidates: &[&str] = match std::env::consts::OS {
        "windows" => &[
            "C:\\Windows\\Fonts\\msyh.ttc",
            "C:\\Windows\\Fonts\\simhei.ttf",
            "C:\\Windows\\Fonts\\simsun.ttc",
            "C:\\Windows\\Fonts\\Deng.ttf",
        ],
        "macos" => &[
            "/System/Library/Fonts/PingFang.ttc",
            "/Library/Fonts/Arial Unicode.ttf",
        ],
        _ => &[
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/wqy-zenhei/wqy-zenhei.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        ],
    };

    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            if !bytes.is_empty() {
                defs.font_data
                    .insert("pulsar-cjk".to_owned(), egui::FontData::from_owned(bytes));
                for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                    if let Some(fallback) = defs.families.get_mut(&family) {
                        fallback.push("pulsar-cjk".to_owned());
                    }
                }
                return defs;
            }
        }
    }

    defs
}

struct PulsarApp {
    shared: SharedState,
    rt: tokio::runtime::Runtime,
    handle: Option<tokio::task::JoinHandle<()>>,
}

impl PulsarApp {
    fn new(shared: SharedState) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime 初始化失败");
        Self {
            shared,
            rt,
            handle: None,
        }
    }

    fn start(&mut self) {
        let cfg = {
            let s = self.shared.lock().unwrap();
            let mut session = s.session.clone();
            session.width = (session.width.clamp(640, 1920)) & !1;
            session.height = (session.height.clamp(480, 1080)) & !1;
            session.max_bitrate_kbps = session.max_bitrate_kbps.clamp(500, 8000);
            let encoder_threads = s.encoder_threads.clamp(1, 4);
            RunnerConfig {
                broker_url: s.broker_url.clone(),
                code: PairingCode::generate().0,
                mock_source: s.mock_source,
                start_broker: s.start_broker,
                session,
                encoder_threads,
                encoder_kind: s.encoder_kind,
            }
        };
        let shared = self.shared.clone();
        self.handle = Some(self.rt.spawn(async move {
            run_session(shared, cfg).await;
        }));
    }

    fn stop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
        let mut s = self.shared.lock().unwrap();
        s.reset_to_idle();
        s.push_log("已手动停止");
    }
}

fn state_label(state: SessionState) -> &'static str {
    match state {
        SessionState::Idle => "空闲",
        SessionState::WaitingPairing => "等待配对",
        SessionState::Connected => "已连接",
        SessionState::Rejected => "已拒绝",
    }
}

impl eframe::App for PulsarApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let running = self.shared.lock().unwrap().running;

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Pulsar 被控端");
            ui.separator();

            ui.horizontal(|ui| {
                ui.label("Broker 地址");
                let mut s = self.shared.lock().unwrap();
                ui.text_edit_singleline(&mut s.broker_url);
            });
            ui.checkbox(
                &mut self.shared.lock().unwrap().start_broker,
                "进程内一键启动 Broker",
            );
            ui.checkbox(
                &mut self.shared.lock().unwrap().mock_source,
                "模拟采集源（mock，不采真屏）",
            );

            {
                let mut s = self.shared.lock().unwrap();
                ui.group(|ui| {
                    ui.add_enabled_ui(!running, |ui| {
                        ui.label("媒体参数");
                        ui.horizontal(|ui| {
                            ui.label("分辨率");
                            ui.add(
                                egui::Slider::new(&mut s.session.width, 640..=1920)
                                    .step_by(2.0)
                                    .integer(),
                            );
                            ui.label("×");
                            ui.add(
                                egui::Slider::new(&mut s.session.height, 480..=1080)
                                    .step_by(2.0)
                                    .integer(),
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.label("帧率");
                            egui::ComboBox::from_id_source("fps")
                                .selected_text(format!("{} fps", s.session.fps.as_fps()))
                                .show_ui(ui, |ui| {
                                    for f in [FrameRate::Fps30, FrameRate::Fps60, FrameRate::Fps90]
                                    {
                                        ui.selectable_value(
                                            &mut s.session.fps,
                                            f,
                                            format!("{} fps", f.as_fps()),
                                        );
                                    }
                                });
                            ui.separator();
                            ui.label("码率");
                            ui.add(
                                egui::Slider::new(&mut s.session.max_bitrate_kbps, 500..=8000)
                                    .suffix(" kbps")
                                    .integer(),
                            );
                            ui.label("编码线程");
                            ui.add(egui::Slider::new(&mut s.encoder_threads, 1..=4).integer());
                        });
                        ui.horizontal(|ui| {
                            ui.label("编码器");
                            egui::ComboBox::from_id_source("encoder_kind")
                                .selected_text(s.encoder_kind.label())
                                .show_ui(ui, |ui| {
                                    for kind in [
                                        EncoderKind::Auto,
                                        EncoderKind::Hardware,
                                        EncoderKind::Soft,
                                    ] {
                                        ui.selectable_value(
                                            &mut s.encoder_kind,
                                            kind,
                                            kind.label(),
                                        );
                                    }
                                });
                        });
                    });
                });
            }

            ui.horizontal(|ui| {
                if !running && ui.button("启动被控端").clicked() {
                    self.start();
                }
                if running && ui.button("停止").clicked() {
                    self.stop();
                }
            });

            ui.separator();

            let snap = self.shared.lock().unwrap().clone();
            ui.label(format!("状态：{}", state_label(snap.state)));
            ui.label(format!("指纹：{}", snap.fingerprint));
            ui.label(format!(
                "会话：{}×{} @ {}fps，{}",
                snap.session.width,
                snap.session.height,
                snap.session.fps.as_fps(),
                snap.session.codec.label()
            ));
            if !snap.backend_label.is_empty() {
                ui.label(format!("编码器：{}", snap.backend_label));
            }
            ui.label(format!(
                "采集 {} / 编码 {} / 注入 {}",
                snap.frames_captured, snap.frames_encoded, snap.events_injected
            ));

            if !snap.code.is_empty() {
                ui.separator();
                ui.label("配对码");
                ui.horizontal(|ui| {
                    ui.monospace(egui::RichText::new(&snap.code).size(28.0));
                    if ui.button("复制").clicked() {
                        ctx.output_mut(|o| o.copied_text = snap.code.clone());
                    }
                });
                ui.label(format!("掩码：{}", snap.masked));
            }

            if let Some(err) = &snap.last_error {
                ui.colored_label(egui::Color32::RED, format!("错误：{err}"));
            }

            ui.separator();
            ui.label("日志");
            egui::ScrollArea::vertical()
                .max_height(160.0)
                .show(ui, |ui| {
                    for line in &snap.logs {
                        ui.monospace(line);
                    }
                });
        });

        // 后台会话运行期间定时刷新界面，让状态/计数/日志跟上。
        if running {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}
