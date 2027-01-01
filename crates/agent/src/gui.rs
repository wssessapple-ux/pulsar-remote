//! 被控端本机 GUI（egui/eframe 即时模式桌面框架）。
//!
//! 界面跑在主线程，tokio 运行时放在本结构内；后台会话经共享状态写回，
//! 界面每帧读取渲染。`--headless` 不走这里，保留原命令行模式。

use std::time::Duration;

use eframe::egui;
use pulsar_shared::PairingCode;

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
        Box::new(move |_cc| Ok(Box::new(PulsarApp::new(shared.clone())))),
    )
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
            RunnerConfig {
                broker_url: s.broker_url.clone(),
                code: PairingCode::generate().0,
                mock_source: s.mock_source,
                start_broker: s.start_broker,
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
