//! Windows metrics 可见合成窗口的快捷键回放。事件仅进入本帧 egui 输入，
//! 不向系统发送按键，不抢焦点，不接触用户键位、剪贴板、工作流或后端。
use super::{App, RawInput, desktop::SAMPLES};
use anyhow::{Result, ensure};
use egui::{Event, Key, Modifiers};

// 先证明默认键可用，再验证换键后旧键不能打开或关闭面板。每一步都要通过
// 客户区回读才推进到下一步，避免慢帧把几个组合键挤到同一帧而相互抵消。
const STEPS: [(bool, bool); SAMPLES] = [
    (false, true),
    (false, false),
    (false, false),
    (true, true),
    (false, true),
    (true, false),
];

#[derive(Default)]
pub(super) struct Replay {
    pressed: usize,
    released: usize,
}

impl Replay {
    pub(super) fn input(
        &mut self,
        checked: usize,
        seconds: f32,
        app: &mut App,
        raw: &mut RawInput,
    ) -> Result<()> {
        raw.focused = true;
        if checked == SAMPLES || self.released > checked || seconds < 0.5 + 2. * checked as f32 {
            return Ok(());
        }
        let pressed = self.pressed == checked;
        if pressed {
            let previous = checked > 0 && STEPS[checked - 1].1;
            ensure!(
                app.shortcut_panel_open() == previous,
                "按键前的面板状态不符"
            );
            if checked == 2 {
                // 通过正式读取入口加载，文件仅在读取期间存在。不存在自定义
                // 路径入口，异常返回时临时目录及合成配置也会一起释放。
                let folder = tempfile::tempdir()?;
                let path = folder.path().join("probe.json");
                std::fs::write(
                    &path,
                    r#"{
                    "name":"probe",
                    "newBindings":[{"commandId":"Workspace.ToggleBottomPanel.Shortcuts","combo":{"key":"k","ctrl":true,"alt":true,"shift":false}}],
                    "unsetBindings":[{"commandId":"Workspace.ToggleBottomPanel.Shortcuts","combo":{"key":"k","ctrl":true,"alt":false,"shift":true}}]
                }"#,
                )?;
                app.probe_keybindings(&path)?;
                ensure!(!app.shortcut_panel_open(), "载入键位不应打开面板");
            }
            self.pressed += 1;
        } else {
            self.released += 1;
        }
        let extra = if STEPS[checked].0 {
            Modifiers::ALT
        } else {
            Modifiers::SHIFT
        };
        let chord = Modifiers::CTRL | Modifiers::COMMAND | extra;
        raw.events.push(Event::Key {
            key: Key::K,
            physical_key: Some(Key::K),
            pressed,
            repeat: false,
            modifiers: chord,
        });
        if pressed {
            raw.events.insert(0, Event::ModifiersChanged(chord));
        } else {
            raw.events.push(Event::ModifiersChanged(Modifiers::NONE));
        }
        Ok(())
    }

    /// 每个按下帧即核对状态，松开后再允许抽检，以便发现按键释放时的二次触发。
    pub(super) fn ready(&self, checked: usize, open: bool) -> Result<bool> {
        if self.pressed <= checked {
            return Ok(false);
        }
        ensure!(
            open == STEPS[checked].1,
            "快捷键回放第 {} 步面板状态错误",
            checked + 1
        );
        Ok(self.released > checked)
    }

    pub(super) fn verify(&self) -> Result<()> {
        ensure!(
            self.pressed == SAMPLES && self.released == SAMPLES,
            "快捷键回放不完整"
        );
        println!(
            "keymap_probe=egui default_toggle=2 rebound_toggle=2 old_ignored=2 client_checks={SAMPLES}"
        );
        Ok(())
    }
}

#[test]
fn keymap_requires_release_and_rejects_old_shortcut() {
    let mut playback = Replay {
        pressed: 3,
        released: 2,
    };
    assert!(playback.ready(2, true).is_err());
    assert!(!playback.ready(2, false).unwrap());
    playback.released = 3;
    assert!(playback.ready(2, false).unwrap());
    assert!(!playback.ready(3, false).unwrap());
    assert!(playback.verify().is_err());
}

/// 通过真实窗口按键打开设置、关闭并切换小地图。只绑定本次创建的临时文件，
/// 生命周期覆盖全部六次回读。最后还须看到两次切换均到达磁盘，不能只核对内存。
#[derive(Default)]
pub(super) struct Settings {
    folder: Option<tempfile::TempDir>,
    down: usize,
    up: usize,
}

impl Settings {
    pub(super) fn input(
        &mut self,
        ctx: &egui::Context,
        step: usize,
        seconds: f32,
        app: &mut App,
        raw: &mut RawInput,
    ) -> Result<()> {
        raw.focused = true;
        if step >= SAMPLES || self.up > step || seconds < 0.5 + 2. * step as f32 {
            return Ok(());
        }
        if self.folder.is_none() {
            let folder = tempfile::tempdir()?;
            let path = folder.path().join("settings.json");
            std::fs::write(
                &path,
                br#"{"Comfy.Minimap.Visible":false,"Comfy.Graph.ZoomSpeed":1.35}"#,
            )?;
            app.load_preferences(ctx, &path);
            ensure!(
                crate::canvas::camera::Navigation::read(ctx).wheel == 1.35,
                "测试配置未生效"
            );
            self.folder = Some(folder);
        }
        let (key, modifiers) = match step % 3 {
            0 => (Key::Comma, Modifiers::COMMAND | Modifiers::CTRL),
            1 => (Key::Escape, Modifiers::NONE),
            _ => (Key::M, Modifiers::ALT | Modifiers::SHIFT),
        };
        let pressed = self.down == step;
        if pressed {
            self.down += 1;
            raw.events.push(Event::ModifiersChanged(modifiers));
        } else {
            self.up += 1;
        }
        raw.events.push(Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        });
        if !pressed {
            raw.events.push(Event::ModifiersChanged(Modifiers::NONE));
        }
        Ok(())
    }

    pub(super) fn ready(&self, step: usize, app: &App) -> Result<bool> {
        if self.up <= step {
            return Ok(false);
        }
        ensure!(
            app.settings_open() == step.is_multiple_of(3)
                && app.minimap.visible == (2..5).contains(&step),
            "设置窗口或小地图状态错误，步骤 {}",
            step + 1
        );
        Ok(true)
    }

    /// 仅在抽检时读盘，避免每帧 I/O 干扰计时。
    pub(super) fn check_disk(&self, step: usize) -> Result<()> {
        let path = self.folder.as_ref().unwrap().path().join("settings.json");
        let values: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
        ensure!(
            values["Comfy.Minimap.Visible"] == (2..5).contains(&step)
                && values["Comfy.Graph.ZoomSpeed"] == 1.35,
            "磁盘设置与界面不同"
        );
        Ok(())
    }
    pub(super) fn verify(&self) -> Result<()> {
        ensure!(self.up == SAMPLES && self.down == SAMPLES, "设置回放未完成");
        println!("settings_probe=egui open=2 close=2 minimap=2 persisted={SAMPLES}");
        Ok(())
    }
}
