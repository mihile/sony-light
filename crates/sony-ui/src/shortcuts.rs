use egui::{Align, Context, Event, Key, KeyboardShortcut, Layout, Modifiers, RichText, Ui, Vec2};
use sony_mdr_core::{tr, DeviceAction, DeviceState, NcAsmMode};

use crate::theme::{centered_button, hairline, toggle_switch, SONY_BLUE, SURFACE_CONTROL};

fn shortcut_label(index: usize) -> &'static str {
    match index {
        0 => tr("노이즈 캔슬링 (ANC)", "Noise Cancelling (ANC)"),
        1 => tr("주변 사운드", "Ambient Sound"),
        2 => tr("주변 사운드 제어 끄기", "Ambient Sound Control Off"),
        _ => tr("배터리 잔량 새로고침", "Refresh Battery"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcuts {
    enabled: bool,
    keys: [Option<KeyboardShortcut>; 4],
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self {
            enabled: false,
            keys: [Key::Num1, Key::Num2, Key::Num3, Key::R]
                .map(|key| Some(KeyboardShortcut::new(Modifiers::NONE, key))),
        }
    }
}

impl Shortcuts {
    pub fn enabled_keys(&self) -> impl Iterator<Item = (usize, KeyboardShortcut)> + '_ {
        self.keys
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(idx, key)| key.filter(|_| self.enabled).map(|key| (idx, key)))
    }
    pub fn encode(self) -> String {
        let mut value = self.enabled.to_string();
        for binding in self.keys {
            let Some(shortcut) = binding else {
                value.push_str(",false:");
                continue;
            };
            let m = shortcut.modifiers;
            value.push_str(",true:");
            if m.ctrl {
                value.push_str("Ctrl+");
            }
            if m.alt {
                value.push_str("Alt+");
            }
            if m.shift {
                value.push_str("Shift+");
            }
            value.push_str(shortcut.logical_key.name());
        }
        value
    }

    pub fn decode(value: &str) -> Option<Self> {
        let mut fields = value.split(',');
        let mut result = Self {
            enabled: fields.next()?.parse().ok()?,
            ..Self::default()
        };
        for index in 0..result.keys.len() {
            let (active, combo) = fields.next()?.split_once(':')?;
            // Previously disabled rows also load as unassigned.
            if !active.parse::<bool>().ok()? {
                result.keys[index] = None;
                continue;
            }
            let mut parts = combo.split('+');
            let key = Key::from_name(parts.next_back()?)?;
            let mut modifiers = Modifiers::NONE;
            for part in parts {
                match part {
                    "Ctrl" => modifiers.ctrl = true,
                    "Alt" => modifiers.alt = true,
                    "Shift" => modifiers.shift = true,
                    _ => return None,
                }
            }
            let shortcut = Some(KeyboardShortcut::new(modifiers, key));
            if key == Key::Escape || result.keys[..index].contains(&shortcut) {
                return None;
            }
            result.keys[index] = shortcut;
        }
        fields.next().is_none().then_some(result)
    }

    pub(super) fn assign(&mut self, index: usize, key: KeyboardShortcut) {
        if key.logical_key == Key::Escape {
            self.keys[index] = None;
        } else if let Some(other) = self.keys.iter().position(|k| *k == Some(key)) {
            self.keys.swap(index, other);
        } else {
            self.keys[index] = Some(key);
        }
    }

    pub(super) fn action(
        &self,
        ctx: &Context,
        state: &DeviceState,
    ) -> Option<(DeviceAction, &'static str)> {
        if !self.enabled {
            return None;
        }
        let index = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(pressed)
                .find_map(|combo| self.keys.iter().position(|&k| k == Some(combo)))
        })?;
        self.action_for(index, state)
    }

    pub fn action_for(
        &self,
        index: usize,
        state: &DeviceState,
    ) -> Option<(DeviceAction, &'static str)> {
        if !self.enabled || self.keys.get(index)?.is_none() {
            return None;
        }
        if index == 3 {
            return Some((
                DeviceAction::RefreshBattery,
                tr("배터리 정보를 새로고침했습니다.", "Battery info refreshed."),
            ));
        }
        let nc = &state.nc_asm;
        if !nc.supported {
            return None;
        }
        let mode = [
            NcAsmMode::NoiseCancelling,
            NcAsmMode::AmbientSound,
            NcAsmMode::Off,
        ][index];
        Some((
            DeviceAction::SetNcAsm {
                mode,
                ambient_level: if mode == NcAsmMode::AmbientSound {
                    nc.ambient_level.max(10)
                } else {
                    nc.ambient_level
                },
                focus_on_voice: nc.focus_on_voice,
                auto_ambient: nc.auto_ambient,
                auto_ambient_sensitivity: nc.auto_ambient_sensitivity,
                wind_noise_reduction: nc.wind_noise_reduction,
            },
            shortcut_label(index),
        ))
    }
}

fn pressed(event: &Event) -> Option<KeyboardShortcut> {
    let Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    // On Windows, egui mirrors Ctrl into command. Keep a single canonical form.
    let mods = Modifiers {
        ctrl: modifiers.ctrl,
        alt: modifiers.alt,
        shift: modifiers.shift,
        ..Modifiers::NONE
    };
    Some(KeyboardShortcut::new(mods, *key))
}

pub(super) fn capture(ctx: &Context) -> Option<KeyboardShortcut> {
    ctx.input_mut(|i| {
        let index = i.events.iter().position(|event| pressed(event).is_some())?;
        pressed(&i.events.remove(index))
    })
}

pub(super) fn draw(ui: &mut Ui, prefs: &mut Shortcuts, recording: &mut Option<usize>) {
    let mut expand = false;
    let id = ui.make_persistent_id("shortcut_bindings");
    let mut header = egui::collapsing_header::CollapsingState::load_with_default_open(
        ui.ctx(), id, prefs.enabled,
    ).show_header(ui, |ui| {
        let title = RichText::new(tr("키보드 단축키", "Keyboard Shortcuts")).size(13.5);
        expand = ui.add(egui::Label::new(title).sense(egui::Sense::click())).clicked();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if toggle_switch(ui, &mut prefs.enabled).changed() {
                *recording = None;
            }
        });
    });
    if expand {
        header.toggle();
    }
    if !header.is_open() {
        *recording = None;
    }
    header.body_unindented(|ui| draw_bindings(ui, prefs, recording));
}

fn draw_bindings(ui: &mut Ui, prefs: &mut Shortcuts, recording: &mut Option<usize>) {
    for index in 0..4 {
        let title = shortcut_label(index);
        ui.add_space(6.0);
        if index != 0 {
            hairline(ui);
            ui.add_space(6.0);
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).size(13.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let selected = *recording == Some(index);
                let combo = match prefs.keys[index] {
                    None => "X".to_owned(),
                    Some(key) if key == KeyboardShortcut::new(Modifiers::NONE, Key::X) => {
                        "[X]".to_owned()
                    }
                    Some(key) => ui.ctx().format_shortcut(&key),
                };
                let label = if selected { "…" } else { &combo };
                let text_width = ui.fonts(|fonts| {
                    fonts
                        .layout_no_wrap(
                            combo.clone(),
                            egui::FontId::proportional(12.0),
                            egui::Color32::WHITE,
                        )
                        .size()
                        .x
                });
                let width = (text_width + 20.0)
                    .max(76.0)
                    .min(ui.available_width().max(48.0));
                let size = 12.0 * ((width - 10.0) / text_width.max(1.0)).min(1.0);
                let button = centered_button(
                    ui,
                    label,
                    Vec2::new(width, 26.0),
                    selected,
                    SONY_BLUE,
                    SURFACE_CONTROL,
                    7.0,
                    size,
                );
                if button.clicked() {
                    button.surrender_focus();
                    *recording = (!selected).then_some(index);
                } else if selected && button.clicked_elsewhere() {
                    *recording = None;
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_key(key: Key, modifiers: Modifiers, f: impl Fn(&Context)) {
        let input = egui::RawInput {
            events: vec![Event::Key {
                key,
                modifiers,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
            }],
            ..Default::default()
        };
        let _ = Context::default().run(input, f);
    }

    #[test]
    fn shortcut_toggles_and_exact_modifiers() {
        let mut prefs = Shortcuts::default();
        let mut state = DeviceState::default();
        state.nc_asm.supported = true;
        assert!(!prefs.enabled);
        with_key(Key::Num1, Modifiers::NONE, |ctx| {
            assert!(prefs.action(ctx, &state).is_none())
        });
        prefs.enabled = true;
        for (key, expected) in [
            (Key::Num1, NcAsmMode::NoiseCancelling),
            (Key::Num2, NcAsmMode::AmbientSound),
            (Key::Num3, NcAsmMode::Off),
        ] {
            with_key(key, Modifiers::NONE, |ctx| {
                assert!(
                    matches!(prefs.action(ctx, &state), Some((DeviceAction::SetNcAsm {mode, ..}, _)) if mode == expected)
                );
            });
        }
        prefs.assign(1, KeyboardShortcut::new(Modifiers::NONE, Key::Escape));
        prefs.enabled = false;
        with_key(Key::R, Modifiers::NONE, |ctx| {
            assert!(prefs.action(ctx, &state).is_none())
        });
        prefs.enabled = true;
        with_key(Key::Num2, Modifiers::NONE, |ctx| {
            assert!(prefs.action(ctx, &state).is_none())
        });
        with_key(Key::R, Modifiers::SHIFT, |ctx| {
            assert!(prefs.action(ctx, &state).is_none())
        });
        with_key(Key::R, Modifiers::NONE, |ctx| {
            assert!(matches!(
                prefs.action(ctx, &state),
                Some((DeviceAction::RefreshBattery, _))
            ))
        });
    }

    #[test]
    fn click_key_button_then_rebind_without_triggering_an_action() {
        let ctx = Context::default();
        let mut prefs = Shortcuts::default();
        let mut recording = None;
        let frame = |events, prefs: &mut Shortcuts, recording: &mut Option<usize>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(380.0, 560.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                if let Some(index) = *recording {
                    if let Some(combo) = capture(ctx) {
                        prefs.assign(index, combo);
                        *recording = None;
                    }
                }
                assert!(prefs.action(ctx, &DeviceState::default()).is_none());
                egui::CentralPanel::default().show(ctx, |ui| {
                    let id = ui.make_persistent_id("shortcut_bindings");
                    egui::collapsing_header::CollapsingState::load_with_default_open(ctx, id, true)
                        .store(ctx);
                    draw(ui, prefs, recording);
                });
            })
        };
        let output = frame(vec![], &mut prefs, &mut recording);
        let pos = output
            .shapes
            .iter()
            .find_map(|item| match &item.shape {
                egui::Shape::Text(t) if t.galley.text() == "R" => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap();
        for pressed in [true, false] {
            frame(
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
                &mut prefs,
                &mut recording,
            );
        }
        assert_eq!(recording, Some(3));
        let key = Key::F8;
        frame(
            vec![Event::Key {
                key,
                modifiers: Modifiers::CTRL,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
            }],
            &mut prefs,
            &mut recording,
        );
        assert_eq!(recording, None);
        assert_eq!(
            prefs.keys[3],
            Some(KeyboardShortcut::new(Modifiers::CTRL, key))
        );
        assert!(!prefs.enabled);
        prefs.enabled = true;
        recording = Some(3);
        let output = frame(
            vec![Event::Key {
                key: Key::Escape,
                modifiers: Modifiers::NONE,
                physical_key: Some(Key::Escape),
                pressed: true,
                repeat: false,
            }],
            &mut prefs,
            &mut recording,
        );
        assert_eq!(recording, None);
        assert_eq!(prefs.keys[3], None);
        assert!(output
            .shapes
            .iter()
            .any(|item| matches!(&item.shape, egui::Shape::Text(t) if t.galley.text() == "X")));
        let restored = Shortcuts::decode(&prefs.encode()).unwrap();
        assert_eq!(restored, prefs);
        with_key(key, Modifiers::CTRL, |ctx| {
            assert!(restored.action(ctx, &DeviceState::default()).is_none());
        });
    }

    #[test]
    fn recording_consumes_key_and_normalizes_windows_ctrl() {
        let mods = Modifiers::CTRL | Modifiers::SHIFT | Modifiers::COMMAND;
        with_key(Key::F8, mods, |ctx| {
            let combo = capture(ctx).unwrap();
            assert_eq!(combo.modifiers, Modifiers::CTRL | Modifiers::SHIFT);
            assert!(capture(ctx).is_none());
            let mut prefs = Shortcuts::default();
            prefs.enabled = true;
            prefs.assign(3, combo);
            assert!(prefs.action(ctx, &DeviceState::default()).is_none());
            assert_eq!(Shortcuts::decode(&prefs.encode()), Some(prefs));
            with_key(Key::F8, mods, |next| {
                assert!(matches!(
                    prefs.action(next, &DeviceState::default()),
                    Some((DeviceAction::RefreshBattery, _))
                ))
            });
        });
    }

    #[test]
    fn rebinding_swaps_conflicts_and_supports_empty_slots() {
        let mut prefs = Shortcuts::default();
        prefs.assign(0, prefs.keys[3].unwrap());
        assert_eq!(prefs.keys[3].unwrap().logical_key, Key::Num1);
        assert_eq!(prefs.keys[0].unwrap().logical_key, Key::R);
        prefs.assign(0, KeyboardShortcut::new(Modifiers::NONE, Key::Escape));
        prefs.assign(3, KeyboardShortcut::new(Modifiers::NONE, Key::Escape));
        assert_eq!(
            Shortcuts::decode("false,false:1,true:2,true:3,false:R"),
            Some(prefs)
        );
        assert_eq!(Shortcuts::decode(&prefs.encode()), Some(prefs));
        assert!(Shortcuts::decode("true,true:1,true:1,true:3,true:R").is_none());
        for &key in Key::ALL {
            if key != Key::Escape {
                prefs.assign(1, KeyboardShortcut::new(Modifiers::ALT, key));
                assert_eq!(Shortcuts::decode(&prefs.encode()), Some(prefs), "{key:?}");
            }
        }
    }
}
