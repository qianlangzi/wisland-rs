use wisland_render::ControlAction;
use wisland_win32::{TrayMenuItem, launch_app};

use crate::frame_loop::AppState;
use crate::workers::{ControlCommand, short_clash_node};

impl AppState<'_> {
    pub(crate) fn handle_control_action(&mut self, action: ControlAction) {
        match action {
            ControlAction::VolumeMute => {
                let next_muted = !self.expanded.m4.volume_muted;
                if self.audio.set_muted(next_muted) {
                    self.expanded.m4.volume_muted = next_muted;
                    self.expanded.home.muted = next_muted;
                    self.compact.muted = next_muted;
                    self.last_vol_key = Some((self.expanded.volume_pct, next_muted));
                    self.dirty = true;
                }
            }
            ControlAction::Volume(ratio) => {
                let new_pct = (ratio * 100.0).round().clamp(0.0, 100.0) as u32;
                let unmute = ratio > 0.001 && self.expanded.m4.volume_muted;
                if new_pct == self.expanded.volume_pct && !unmute {
                    return;
                }
                if self.audio.set_volume(ratio) {
                    self.expanded.volume_pct = new_pct;
                    if unmute {
                        let _ = self.audio.set_muted(false);
                        self.expanded.m4.volume_muted = false;
                        self.expanded.home.muted = false;
                        self.compact.muted = false;
                    }
                    self.last_vol_key = Some((
                        self.expanded.volume_pct,
                        self.expanded.m4.volume_muted,
                    ));
                    self.dirty = true;
                }
            }
            ControlAction::Brightness(ratio) => {
                let pct = (ratio * 100.0).round().clamp(0.0, 100.0) as u32;
                if self.expanded.m4.brightness_pct == Some(pct) {
                    return;
                }
                self.expanded.m4.brightness_pct = Some(pct);
                self.last_brightness_edit = Some(std::time::Instant::now());
                self.send_control(ControlCommand::SetBrightness(pct));
                self.dirty = true;
            }
            ControlAction::ClashOpen => {
                if let Some(app) = self.config.get_str("clash.app") {
                    let _ = launch_app(app);
                }
            }
            ControlAction::ClashMode(mode) => {
                self.expanded.m4.clash_mode = mode.to_owned();
                self.send_control(ControlCommand::SetMode(mode));
                self.dirty = true;
            }
            ControlAction::ClashNodeMenu => {
                if !self.clash_snapshot.nodes.is_empty() {
                    let mut items: Vec<TrayMenuItem> = self
                        .clash_snapshot
                        .nodes
                        .iter()
                        .take(40)
                        .enumerate()
                        .map(|(i, n)| {
                            let mark = if *n == self.clash_snapshot.node {
                                "✓ "
                            } else {
                                "   "
                            };
                            let short = short_clash_node(n);
                            let label = if n.contains('@') {
                                let prefix = n.split('@').next().unwrap_or("");
                                format!("{mark}{short}  ({prefix})")
                            } else {
                                format!("{mark}{short}")
                            };
                            TrayMenuItem::Command {
                                id: (i + 1) as u16,
                                label,
                            }
                        })
                        .collect();
                    let delay_id = (items.len() + 1) as u16;
                    items.push(TrayMenuItem::Separator);
                    items.push(TrayMenuItem::Command {
                        id: delay_id,
                        label: "   测试当前节点延迟".into(),
                    });
                    if let Some(choice) = self.window.choose_menu(&items) {
                        if choice == delay_id {
                            self.send_control(ControlCommand::TestDelay(
                                self.clash_snapshot.node.clone(),
                            ));
                        } else if let Some(node) =
                            self.clash_snapshot.nodes.get((choice - 1) as usize)
                        {
                            self.send_control(ControlCommand::SelectNode(
                                self.clash_snapshot.group.clone(),
                                node.clone(),
                            ));
                        }
                    }
                }
            }
            ControlAction::ToggleWifi => {
                if self.expanded.m4.wifi_available {
                    let next = !self.expanded.m4.wifi_on;
                    self.expanded.m4.wifi_on = next;
                    self.send_control(ControlCommand::SetWifi(next));
                    self.dirty = true;
                } else {
                    let _ = launch_app("ms-settings:network-wifi");
                }
            }
            ControlAction::ToggleBluetooth => {
                if self.expanded.m4.bt_available {
                    let next = !self.expanded.m4.bt_on;
                    self.expanded.m4.bt_on = next;
                    self.send_control(ControlCommand::SetBluetooth(next));
                    self.dirty = true;
                } else {
                    let _ = launch_app("ms-settings:bluetooth");
                }
            }
            ControlAction::ToggleSysProxy => {
                let next = !self.expanded.m4.clash_sysproxy;
                let port = self.config.get_u64("clash.proxy_port").unwrap_or(7897) as u16;
                self.expanded.m4.clash_sysproxy = next;
                self.send_control(ControlCommand::SetSysProxy(next, port));
                self.dirty = true;
            }
            ControlAction::ToggleTun => {
                let next = !self.expanded.m4.clash_tun;
                self.expanded.m4.clash_tun = next;
                self.send_control(ControlCommand::SetTun(next));
                self.dirty = true;
            }
            ControlAction::OpenDownloads => {
                let dir = self
                    .download_watcher
                    .as_ref()
                    .map(|w| w.folder().to_path_buf())
                    .or_else(wisland_win32::downloads_folder);
                if let Some(path) = dir {
                    let _ = launch_app(&path.to_string_lossy());
                }
            }
            ControlAction::OpenTaskManager => {
                let _ = launch_app("taskmgr.exe");
            }
            ControlAction::OpenWindowsSettings => {
                let _ = launch_app("ms-settings:");
            }
        }
    }
}
