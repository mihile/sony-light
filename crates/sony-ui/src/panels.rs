//! Authentic Sony | Sound Connect inspired tabbed panels: clean rows, monochrome discipline,
//! single restrained Sony accent blue, zero noisy nested borders.

use egui::{Color32, CornerRadius, RichText, Stroke, Ui, Vec2};
use sony_mdr_core::*;

use crate::theme::{
    action_button, battery_bar, card, centered_button, hairline, locked_cards_scope, paint_padlock, playback_button,
    playback_marker, reveal, sony_slider, spec_tag, toggle_switch, underline_tab, BG_CANVAS,
    BORDER_HAIRLINE, DIVIDER, SONY_AMBER, SONY_BLUE, SONY_BRONZE, SONY_LOW_RED, SURFACE_CONTROL,
    SURFACE_TRACK, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActiveTab {
    #[default]
    Sound,
    Connect,
    System,
}

impl ActiveTab {
    pub fn label(self) -> &'static str {
        match self {
            Self::Sound => tr("사운드", "Sound"),
            Self::Connect => tr("연결", "Connect"),
            Self::System => tr("시스템", "System"),
        }
    }
}

/// Keep descriptive text clear of the 44-point switch even on narrow screens.
fn toggle_caption(ui: &mut Ui, text: impl FnOnce(&mut Ui)) {
    let width = (ui.available_width() - 60.0).max(90.0);
    ui.vertical(|ui| {
        ui.set_max_width(width);
        ui.spacing_mut().item_spacing.y = 3.0;
        text(ui);
    });
}

/// Clean Sony-style horizontal battery readout strip (monochrome white + red only when <=20%).
pub fn draw_battery_strip(
    ui: &mut Ui,
    state: &DeviceState,
    actions: &mut Vec<DeviceAction>,
    toast: &mut Option<String>,
) {
    let mut items: Vec<(&str, BatteryReading)> = Vec::new();
    if let Some(s) = state.battery.single {
        items.push((tr("헤드폰", "Headset"), s));
    }
    if let Some(l) = state.battery.left {
        items.push(("L", l));
    }
    if let Some(r) = state.battery.right {
        items.push(("R", r));
    }
    if let Some(c) = state.battery.case {
        items.push((tr("케이스", "Case"), c));
    }

    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("배터리", "Battery")).size(12.0).color(TEXT_SECONDARY));
            if state.battery_care.supported && state.battery_care.enabled {
                let care_lbl = match state.battery_care.threshold_pct {
                    Some(p) => {
                        if is_ko() {
                            format!("배터리 관리 {p}%")
                        } else {
                            format!("Battery Care {p}%")
                        }
                    }
                    None => tr("배터리 관리", "Battery Care").to_string(),
                };
                spec_tag(ui, &care_lbl);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if centered_button(
                    ui,
                    tr("새로고침", "Refresh"),
                    Vec2::new(62.0, 23.0),
                    false,
                    SONY_BLUE,
                    SURFACE_TRACK,
                    6.0,
                    11.0,
                )
                .clicked()
                {
                    actions.push(DeviceAction::RefreshBattery);
                    *toast = Some(tr("배터리 정보를 새로고침했습니다.", "Battery info refreshed.").to_string());
                }
            });
        });

        ui.add_space(10.0);

        if items.is_empty() {
            ui.label(
                RichText::new(tr("배터리 정보 불러오는 중...", "Loading battery info..."))
                    .size(12.0)
                    .color(TEXT_MUTED),
            );
            return;
        }

        let cols_n = items.len();
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            ui.columns(cols_n, |cols| {
                for (i, (title, reading)) in items.into_iter().enumerate() {
                    let ui = &mut cols[i];
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(title).size(12.0).strong().color(TEXT_MUTED));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if reading.is_valid() {
                                let col = if reading.charging {
                                    SONY_BLUE
                                } else if reading.level <= 20 {
                                    SONY_LOW_RED
                                } else {
                                    TEXT_PRIMARY
                                };
                                let txt = if reading.charging {
                                    format!("{}% ⚡", reading.level)
                                } else {
                                    format!("{}%", reading.level)
                                };
                                ui.label(RichText::new(txt).size(15.0).strong().color(col));
                            } else {
                                ui.label(RichText::new("--").size(14.0).color(TEXT_MUTED));
                            }
                        });
                    });
                    ui.add_space(5.0);
                    battery_bar(
                        ui,
                        if reading.is_valid() { reading.level } else { 0 },
                        reading.charging,
                    );
                }
            });
        });
    });
}

/// Sony Sound Connect underline tab navigation bar.
pub fn draw_tab_bar(ui: &mut Ui, active: &mut ActiveTab) {
    let mut rects = [egui::Rect::NOTHING; 3];
    ui.columns(3, |cols| {
        for (idx, tab) in [ActiveTab::Sound, ActiveTab::Connect, ActiveTab::System]
            .into_iter()
            .enumerate()
        {
            let w = cols[idx].available_width();
            let tab_response = underline_tab(&mut cols[idx], tab.label(), w, *active == tab);
            rects[idx] = tab_response.rect;
            if tab_response.clicked() {
                *active = tab;
            }
        }
    });
    // Interpolate in tab units so resizing never leaves the line behind.
    let target = *active as usize as f32;
    let id = ui.make_persistent_id("tab_underline");
    let now = ui.input(|i| i.time);
    let pos = ui.data_mut(|data| {
        let motion = data.get_temp_mut_or_insert_with(id, || (target, target, now));
        let (from, to, start) = *motion;
        let t = ((now - start) as f32 / 0.205).clamp(0.0, 1.0);
        let pos = egui::lerp(from..=to, 1.0 - (1.0 - t).powi(3));
        if to != target {
            *motion = (pos, target, now);
        }
        pos
    });
    if pos != target {
        ui.ctx().request_repaint();
    }
    let x = egui::lerp(rects[0].center().x..=rects[2].center().x, pos * 0.5);
    let y = rects[0].bottom() - 1.5;
    let half = rects[0].width() * 0.5 - (rects[0].width() * 0.16).min(18.0);
    ui.painter().line_segment(
        [egui::pos2(x - half, y), egui::pos2(x + half, y)],
        Stroke::new(2.5, SONY_BLUE),
    );
    hairline(ui);
}

fn draw_le_lock_hint(ui: &mut Ui) {
    let outer_w = ui.available_width();
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.set_width((outer_w - 12.0).max(120.0));
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let line_h = ui.text_style_height(&egui::TextStyle::Body);
                let (icon_rect, _) =
                    ui.allocate_exact_size(Vec2::new(14.0, line_h.max(16.0)), egui::Sense::hover());
                paint_padlock(ui.painter(), icon_rect.center(), true, TEXT_MUTED, BG_CANVAS);
                let text_w = ui.available_width().max(120.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(text_w, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(text_w);
                        ui.add(
                            egui::Label::new(
                                RichText::new(tr(
                                    "LE 오디오 연결 중에는 설정이 잠깁니다. 연결 탭에서 '일반 블루투스로 연결'을 눌러 변경하세요.",
                                    "Settings are locked during LE Audio. Switch to Classic Bluetooth in the Connect tab to edit.",
                                ))
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                            )
                            .wrap(),
                        );
                    },
                );
            });
        });
    ui.add_space(6.0);
}

// =============================================================================
// TAB 1: SOUND (ANC / Ambient Sound / Speak-to-Chat)
// =============================================================================

pub fn draw_sound_tab(
    ui: &mut Ui,
    state: &DeviceState,
    le_audio_locked: bool,
    actions: &mut Vec<DeviceAction>,
) {
    if le_audio_locked {
        draw_le_lock_hint(ui);
    }
    locked_cards_scope(
        ui,
        "sound_locked",
        le_audio_locked,
        tr("일반 블루투스로 전환 후 변경하세요.", "Switch to Classic Bluetooth to edit."),
        |ui| {
            draw_ncasm_card(ui, state, le_audio_locked, actions);
            if state.equalizer.supported || state.dsee_supported {
                ui.add_space(10.0);
                draw_eq_and_dsee_card(ui, state, actions);
            }
            if state.speak_to_chat.supported {
                ui.add_space(10.0);
                draw_speak_to_chat_card(ui, state, actions);
            }
        },
    );
}

fn draw_eq_and_dsee_card(ui: &mut Ui, state: &DeviceState, actions: &mut Vec<DeviceAction>) {
    card(ui, |ui| {
        let mut need_div = false;

        if state.equalizer.supported {
            let eq = &state.equalizer;
            let mut cur_id = eq.preset_id;
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("이퀄라이저", "Equalizer")).size(15.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let presets: Vec<EqPresetOption> = if eq.presets.is_empty() {
                        [
                            0x00u8, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0xA0, 0xA1,
                            0xA2,
                        ]
                        .into_iter()
                        .map(|id| EqPresetOption {
                            id,
                            name: eq_preset_label(id).to_string(),
                        })
                        .collect()
                    } else {
                        eq.presets.clone()
                    };
                    let selected_name = eq.preset_name(cur_id);
                    egui::ComboBox::from_id_salt("eq_preset_combo")
                        .selected_text(selected_name)
                        .width(165.0)
                        .show_ui(ui, |ui| {
                            for opt in presets {
                                let lbl = if opt.name.is_empty() {
                                    eq_preset_label(opt.id).to_string()
                                } else {
                                    opt.name.clone()
                                };
                                if ui.selectable_value(&mut cur_id, opt.id, &lbl).changed() {
                                    actions.push(DeviceAction::SetEqPreset(cur_id));
                                }
                            }
                        });
                });
            });

            // Show compact EQ band readouts & Clear Bass / Band sliders when preset is active and bands exist
            if !eq.bands.is_empty() && cur_id != 0x00 {
                ui.add_space(10.0);
                let half = eq.half_step();
                let mut bands = eq.bands.clone();
                let mut bands_changed = false;
                let labels_5 = ["400", "1k", "2.5k", "6.3k", "16k"];
                let labels_6 = ["Bass", "400", "1k", "2.5k", "6.3k", "16k"];
                let labels_10 = [
                    "31", "63", "125", "250", "500", "1k", "2k", "4k", "8k", "16k",
                ];

                let n = bands.len();
                let chunk_size = if n > 6 { 5 } else { n };
                for (row_idx, chunk_start) in (0..n).step_by(chunk_size).enumerate() {
                    if row_idx > 0 {
                        ui.add_space(6.0);
                    }
                    let end = (chunk_start + chunk_size).min(n);
                    let cols_n = end - chunk_start;
                    ui.columns(cols_n, |cols| {
                        for (c_i, band_i) in (chunk_start..end).enumerate() {
                            let lbl = match n {
                                5 => labels_5.get(band_i).copied().unwrap_or(""),
                                6 => labels_6.get(band_i).copied().unwrap_or(""),
                                10 => labels_10.get(band_i).copied().unwrap_or(""),
                                _ => "",
                            };
                            let val = bands[band_i];
                            let val_txt = if val == 0 {
                                "0".to_string()
                            } else {
                                format!("{:+}", val)
                            };
                            cols[c_i].vertical_centered(|ui| {
                                ui.label(RichText::new(val_txt).size(11.0).color(if val == 0 {
                                    TEXT_MUTED
                                } else {
                                    TEXT_PRIMARY
                                }));
                                ui.allocate_ui_with_layout(
                                    Vec2::new(48.0, 22.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        if centered_button(
                                            ui,
                                            "−",
                                            Vec2::new(22.0, 22.0),
                                            false,
                                            SONY_BLUE,
                                            SURFACE_CONTROL,
                                            5.0,
                                            12.0,
                                        )
                                        .clicked()
                                            && bands[band_i] > -half
                                        {
                                            bands[band_i] -= 1;
                                            bands_changed = true;
                                        }
                                        if centered_button(
                                            ui,
                                            "+",
                                            Vec2::new(22.0, 22.0),
                                            false,
                                            SONY_BLUE,
                                            SURFACE_CONTROL,
                                            5.0,
                                            12.0,
                                        )
                                        .clicked()
                                            && bands[band_i] < half
                                        {
                                            bands[band_i] += 1;
                                            bands_changed = true;
                                        }
                                    },
                                );
                                ui.label(RichText::new(lbl).size(10.0).color(TEXT_MUTED));
                            });
                        }
                    });
                }

                if bands_changed {
                    actions.push(DeviceAction::SetEqBands {
                        preset_id: cur_id,
                        bands,
                    });
                }
            }
            need_div = true;
        }

        if state.dsee_supported {
            if need_div {
                ui.add_space(12.0);
                hairline(ui);
                ui.add_space(10.0);
            }
            let mut dsee = state.dsee_enabled;
            ui.horizontal(|ui| {
                toggle_caption(ui, |ui| {
                    ui.label(RichText::new("DSEE Extreme").size(13.5).strong());
                    ui.label(
                        RichText::new(tr(
                            "압축 음원의 고음역을 복원해 음질을 향상시킵니다.",
                            "Restores high-range sound lost in compressed audio.",
                        ))
                            .size(11.5)
                            .color(TEXT_MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if toggle_switch(ui, &mut dsee).changed() {
                        actions.push(DeviceAction::SetDsee(dsee));
                    }
                });
            });
        }
    });
}

fn draw_ncasm_card(
    ui: &mut Ui,
    state: &DeviceState,
    le_audio_locked: bool,
    actions: &mut Vec<DeviceAction>,
) {
    if !state.nc_asm.supported {
        return;
    }
    let nc = &state.nc_asm;

    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("주변 사운드 제어", "Ambient Sound Control")).size(15.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !le_audio_locked {
                    let status = match nc.apply_status {
                        NcApplyStatus::Preview => tr("미리보기 · 현재 상태 미확인", "Preview · Unconfirmed"),
                        NcApplyStatus::Queued => tr("적용 대기 중", "Queued"),
                        NcApplyStatus::Applying => tr("적용 중…", "Applying…"),
                        NcApplyStatus::Unconfirmed => tr("적용 미확인 · 다시 시도", "Unconfirmed · Retry"),
                        NcApplyStatus::Ready => match nc.mode {
                            NcAsmMode::NoiseCancelling => tr("노이즈 캔슬링", "Noise Cancelling"),
                            NcAsmMode::AmbientSound => tr("주변 사운드", "Ambient Sound"),
                            NcAsmMode::Off => tr("꺼짐", "Off"),
                        },
                    };
                    let col = match nc.apply_status {
                        NcApplyStatus::Preview => TEXT_MUTED,
                        NcApplyStatus::Queued | NcApplyStatus::Unconfirmed => SONY_AMBER,
                        NcApplyStatus::Ready if nc.mode == NcAsmMode::Off => TEXT_MUTED,
                        _ => SONY_BLUE,
                    };
                    ui.label(RichText::new(status).size(12.0).color(col));
                }
            });
        });
        ui.add_space(12.0);

        let mut next_mode = nc.mode;
        let mut next_level = nc.ambient_level;
        let mut next_voice = nc.focus_on_voice;
        let mut next_auto_amb = nc.auto_ambient;
        let mut next_auto_sens = nc.auto_ambient_sensitivity;
        let mut next_wind = nc.wind_noise_reduction;
        let mut changed = false;

        // Clean matte segmented control track
        let seg_w = (ui.available_width() - 8.0).max(120.0);
        egui::Frame::NONE
            .fill(SURFACE_TRACK)
            .stroke(Stroke::new(1.0, DIVIDER))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(egui::Margin::same(4))
            .show(ui, |ui| {
                ui.set_width(seg_w);
                ui.columns(3, |cols| {
                    let modes = [
                        (NcAsmMode::NoiseCancelling, tr("노이즈 캔슬링", "ANC")),
                        (NcAsmMode::AmbientSound, tr("주변 사운드", "Ambient")),
                        (NcAsmMode::Off, tr("끄기", "Off")),
                    ];
                    for (idx, (m, title)) in modes.into_iter().enumerate() {
                        let selected = next_mode == m;
                        let w = cols[idx].available_width();
                        let active_fill = if m == NcAsmMode::Off {
                            Color32::from_rgb(66, 66, 72)
                        } else {
                            SONY_BLUE
                        };
                        if centered_button(
                            &mut cols[idx],
                            title,
                            Vec2::new(w, 38.0),
                            selected,
                            active_fill,
                            Color32::TRANSPARENT,
                            7.0,
                            13.0,
                        )
                        .clicked()
                            && (!selected || nc.apply_status != NcApplyStatus::Ready)
                        {
                            next_mode = m;
                            if m == NcAsmMode::AmbientSound && next_level == 0 {
                                next_level = 12;
                            }
                            changed = true;
                        }
                    }
                });
            });

        // Ambient Sound controls separated cleanly by hairlines (no box-in-box clutter)
        reveal(ui, "ambient", nc.mode == NcAsmMode::AmbientSound, |ui| {
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("주변 사운드 강도", "Ambient Sound Level")).size(13.5));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{} / {}", next_level, nc.max_ambient_level))
                            .size(14.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                });
            });
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                if centered_button(
                    ui,
                    "−",
                    Vec2::new(30.0, 26.0),
                    false,
                    SONY_BLUE,
                    SURFACE_CONTROL,
                    6.0,
                    15.0,
                )
                .clicked()
                    && next_level > 1
                {
                    next_level -= 1;
                    changed = true;
                }
                let max_l = nc.max_ambient_level.max(1);
                let slider_w = (ui.available_width() - 38.0).max(80.0);
                if sony_slider(ui, &mut next_level, 1, max_l, slider_w).changed() {
                    changed = true;
                }
                if centered_button(
                    ui,
                    "+",
                    Vec2::new(30.0, 26.0),
                    false,
                    SONY_BLUE,
                    SURFACE_CONTROL,
                    6.0,
                    15.0,
                )
                .clicked()
                    && next_level < max_l
                {
                    next_level += 1;
                    changed = true;
                }
            });

            ui.add_space(8.0);
            ui.columns(4, |cols| {
                for (i, (lvl, lbl)) in [(5u8, "5"), (10u8, "10"), (15u8, "15"), (20u8, "20")]
                    .into_iter()
                    .enumerate()
                {
                    let sel = next_level == lvl;
                    let w = cols[i].available_width();
                    if centered_button(
                        &mut cols[i],
                        lbl,
                        Vec2::new(w, 26.0),
                        sel,
                        SONY_BLUE,
                        SURFACE_CONTROL,
                        6.0,
                        12.0,
                    )
                    .clicked()
                        && !sel
                    {
                        next_level = lvl;
                        changed = true;
                    }
                }
            });

            ui.add_space(12.0);
            hairline(ui);
            ui.add_space(10.0);

            // Focus on Voice row
            ui.horizontal(|ui| {
                toggle_caption(ui, |ui| {
                    ui.label(RichText::new(tr("음성 집중", "Focus on Voice")).size(13.5));
                    ui.label(
                        RichText::new(tr(
                            "주변 소음을 줄이고 사람 목소리를 또렷하게 전달합니다.",
                            "Suppresses noise to capture human voices clearly.",
                        ))
                            .size(11.5)
                            .color(TEXT_MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if toggle_switch(ui, &mut next_voice).changed() {
                        changed = true;
                    }
                });
            });

            if nc.supports_auto_ambient {
                ui.add_space(10.0);
                hairline(ui);
                ui.add_space(10.0);

                ui.horizontal(|ui| {
                    toggle_caption(ui, |ui| {
                        ui.label(RichText::new(tr("자동 주변 사운드", "Auto Ambient Sound")).size(13.5));
                        ui.label(
                            RichText::new(tr(
                                "주변 소음에 따라 외부 소리 유입 강도를 자동 조절합니다.",
                                "Automatically adjusts ambient level based on surroundings.",
                            ))
                            .size(11.5)
                            .color(TEXT_MUTED),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if toggle_switch(ui, &mut next_auto_amb).changed() {
                            changed = true;
                        }
                    });
                });

                reveal(ui, "auto_sensitivity", nc.auto_ambient, |ui| {
                    ui.add_space(8.0);
                    ui.columns(3, |cols| {
                        for (i, s) in [
                            AutoAmbientSensitivity::Low,
                            AutoAmbientSensitivity::Standard,
                            AutoAmbientSensitivity::High,
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let w = cols[i].available_width();
                            if centered_button(
                                &mut cols[i],
                                s.label_ko(),
                                Vec2::new(w, 28.0),
                                next_auto_sens == s,
                                SONY_BLUE,
                                SURFACE_CONTROL,
                                6.0,
                                12.0,
                            )
                            .clicked()
                                && next_auto_sens != s
                            {
                                next_auto_sens = s;
                                changed = true;
                            }
                        }
                    });
                });
            }
        });

        reveal(
            ui,
            "wind",
            nc.mode == NcAsmMode::NoiseCancelling && nc.supports_wind_reduction,
            |ui| {
                ui.add_space(12.0);
                hairline(ui);
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("바람 소리 감소", "Wind Noise Reduction")).size(13.5));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if toggle_switch(ui, &mut next_wind).changed() {
                            changed = true;
                        }
                    });
                });
            },
        );

        if changed {
            actions.push(DeviceAction::SetNcAsm {
                mode: next_mode,
                ambient_level: next_level,
                focus_on_voice: next_voice,
                auto_ambient: next_auto_amb,
                auto_ambient_sensitivity: next_auto_sens,
                wind_noise_reduction: next_wind,
            });
        }
    });
}

fn draw_speak_to_chat_card(ui: &mut Ui, state: &DeviceState, actions: &mut Vec<DeviceAction>) {
    if !state.speak_to_chat.supported {
        return;
    }
    let stc = &state.speak_to_chat;
    card(ui, |ui| {
        let mut enabled = stc.enabled;
        ui.horizontal(|ui| {
            toggle_caption(ui, |ui| {
                ui.label(RichText::new("Speak-to-Chat").size(15.0).strong());
                ui.label(
                    RichText::new(tr(
                        "말을 시작하면 음악을 일시정지하고 주변 소리를 들려줍니다.",
                        "Pauses music and lets in ambient sound when you speak.",
                    ))
                        .size(11.5)
                        .color(TEXT_MUTED),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if toggle_switch(ui, &mut enabled).changed() {
                    actions.push(DeviceAction::SetSpeakToChatEnabled(enabled));
                }
            });
        });

        reveal(ui, "speech_config", stc.enabled, |ui| {
            ui.add_space(10.0);
            hairline(ui);
            ui.add_space(10.0);

            let mut sens = stc.sensitivity;
            let mut timeout = stc.timeout;
            let mut voice_focus = stc.voice_focus;
            let mut cfg_changed = false;

            ui.label(
                RichText::new(tr("음성 감지 감도", "Voice Detection Sensitivity"))
                    .size(12.0)
                    .color(TEXT_SECONDARY),
            );
            ui.add_space(5.0);
            ui.columns(3, |cols| {
                for (i, s) in [
                    SpeakToChatSensitivity::Auto,
                    SpeakToChatSensitivity::High,
                    SpeakToChatSensitivity::Low,
                ]
                .into_iter()
                .enumerate()
                {
                    let w = cols[i].available_width();
                    if centered_button(
                        &mut cols[i],
                        s.label_ko(),
                        Vec2::new(w, 28.0),
                        sens == s,
                        SONY_BLUE,
                        SURFACE_CONTROL,
                        6.0,
                        12.0,
                    )
                    .clicked()
                        && sens != s
                    {
                        sens = s;
                        cfg_changed = true;
                    }
                }
            });

            ui.add_space(10.0);
            ui.label(
                RichText::new(tr("대화 종료 후 복귀 시간", "Time to Close Mode"))
                    .size(12.0)
                    .color(TEXT_SECONDARY),
            );
            ui.add_space(5.0);
            ui.columns(4, |cols| {
                for (i, (t, lbl)) in [
                    (SpeakToChatTimeout::Fast, tr("5초", "5s")),
                    (SpeakToChatTimeout::Mid, tr("15초", "15s")),
                    (SpeakToChatTimeout::Slow, tr("30초", "30s")),
                    (SpeakToChatTimeout::None, tr("안 함", "Off")),
                ]
                .into_iter()
                .enumerate()
                {
                    let w = cols[i].available_width();
                    if centered_button(
                        &mut cols[i],
                        lbl,
                        Vec2::new(w, 28.0),
                        timeout == t,
                        SONY_BLUE,
                        SURFACE_CONTROL,
                        6.0,
                        12.0,
                    )
                    .clicked()
                        && timeout != t
                    {
                        timeout = t;
                        cfg_changed = true;
                    }
                }
            });

            if !stc.is_type2 {
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("대화 중 음성 집중", "Focus on Voice in Chat")).size(13.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if toggle_switch(ui, &mut voice_focus).changed() {
                            cfg_changed = true;
                        }
                    });
                });
            }

            if cfg_changed {
                actions.push(DeviceAction::SetSpeakToChatConfig {
                    sensitivity: sens,
                    timeout,
                    voice_focus,
                });
            }
        });
    });
}

// =============================================================================
// TAB 2: CONNECT (Multipoint / Paired Devices / Pairing Mode)
// =============================================================================

pub(crate) fn xm4_le_active(state: &DeviceState) -> bool {
    state.connected && (state.le_audio_bridge || state.audio_codec == "LC3 (LE Audio)")
}

pub(crate) fn gold_button(ui: &mut Ui, label: &str, width: f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 28.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label));
    let fill = if response.is_pointer_button_down_on() { SURFACE_CONTROL } else { Color32::from_rgb(15, 15, 17) };
    ui.painter().rect_filled(rect, 7.0, fill);
    ui.painter().rect_stroke(rect, 7.0, Stroke::new(1.0, SONY_BRONZE), egui::StrokeKind::Inside);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(12.0), SONY_BRONZE);
    response.clicked()
}

// LE permission and the actual media transport are independent.
fn xm6_can_enable_le(state: &DeviceState) -> bool {
    state.connected && state.le_audio_supported && state.le_audio == Some(false)
        && !state.audio_codec.starts_with("LC3")
}

fn xm6_show_pairing_tip(state: &DeviceState) -> bool {
    if !state.connected || state.le_audio_bridge || state.le_audio_pending.is_some() {
        return false;
    }
    match state.audio_codec.split_whitespace().next() {
        Some("AAC" | "SBC" | "LDAC") => true,
        None => state.le_audio == Some(false),
        _ => false,
    }
}

pub fn draw_connect_tab(
    ui: &mut Ui,
    switching_to: Option<&str>,
    confirm_unpair: &mut Option<PairedDevice>,
    removing: Option<&str>,
    state: &DeviceState,
    le_audio_locked: bool,
    request_xm4_le_switch: &mut bool,
    requested_route: &mut Option<crate::AudioRoute>,
    shizuku_state: crate::ShizukuState,
    next_xm4_75ms_codec: &mut Option<bool>,
    speaker_route: bool,
    open_xm6_settings: &mut bool,
    actions: &mut Vec<DeviceAction>,
    toast: &mut Option<String>,
) {
    let is_xm4 = crate::normalize_sony_name(&state.model_name).eq_ignore_ascii_case("WF-1000XM4");
    let is_xm6 = crate::normalize_sony_name(&state.model_name).eq_ignore_ascii_case("WF-1000XM6");
    let speaker_route = speaker_route && is_xm6;
    if speaker_route {
        card(ui, |ui| {
            ui.label(RichText::new(tr("현재 출력 · 휴대폰 스피커", "Output · Phone Speaker")).strong().color(SONY_AMBER));
            ui.label(RichText::new(tr(
                "XM6로 소리가 안 나오면 블루투스 설정에서 XM6의 오디오를 켠 뒤 LE 오디오를 다시 켜세요. 재생이 잠시 멈출 수 있습니다.",
                "If audio doesn't play on XM6, enable XM6 audio in Bluetooth settings, then re-enable LE Audio. Playback may pause briefly.",
            )).size(12.0));
            ui.add_space(6.0);
            if gold_button(ui, tr("블루투스 설정 열기", "Open Bluetooth Settings"), ui.available_width()) {
                *open_xm6_settings = true;
            }
        });
        ui.add_space(10.0);
    }
    if crate::normalize_sony_name(&state.model_name).eq_ignore_ascii_case("WF-1000XM6") {
        let codec = state.audio_codec.split_whitespace().next();
        if xm6_show_pairing_tip(state) {
            card(ui, |ui| {
                ui.label(RichText::new(tr("LE 오디오 페어링 팁", "LE Audio Pairing Tip")).size(12.5).strong().color(TEXT_SECONDARY));
                ui.add_space(3.0);
                let tip = if cfg!(target_os = "android") {
                    tr(
                        "페어링 모드를 켠 뒤 Fast Pair로 연결하면 LE 오디오(LC3)가 활성화됩니다. 기존 페어링을 삭제 후 진행해 주세요.",
                        "Enable pairing mode and connect via Fast Pair to activate LE Audio (LC3). Remove any existing pairing first.",
                    )
                } else {
                    tr(
                        "페어링 모드를 켠 뒤 Windows 블루투스 설정에서 'LE 오디오 사용'을 켜고 다시 연결하면 LC3가 활성화됩니다. 기존 페어링을 삭제 후 진행해 주세요.",
                        "Enable pairing mode, turn on 'Use LE Audio' in Windows Bluetooth settings, and re-pair to activate LC3. Remove any existing pairing first.",
                    )
                };
                ui.label(RichText::new(tip).size(11.5).color(TEXT_MUTED));
            });
            ui.add_space(10.0);
        }
        if cfg!(target_os = "android") {
            if xm6_can_enable_le(state) {
                card(ui, |ui| {
                    let pending = state.le_audio_pending.is_some();
                    let ready = state.le_audio_changeable && !pending;
                    ui.add_enabled_ui(ready, |ui| {
                        let label = if pending {
                            tr("활성화 중…", "Enabling…")
                        } else {
                            tr("이어버드 LE 오디오 활성화", "Enable Earbud LE Audio")
                        };
                        if gold_button(ui, label, ui.available_width()) {
                            actions.push(DeviceAction::SetLeAudio(true));
                        }
                    });
                    if state.le_audio_failed {
                        ui.label(RichText::new(tr("활성화를 확인하지 못했습니다.", "Could not confirm activation.")).size(11.5).color(SONY_AMBER));
                    }
                });
                ui.add_space(10.0);
            }
        } else if let Some(enabled) = state.le_audio {
            let active_le = codec == Some("LC3");
            if active_le || !enabled {
                let target = if active_le { crate::AudioRoute::Classic } else { crate::AudioRoute::Lc3 };
                let pending = state.le_audio_pending.is_some();
                let ready = state.connected && !pending && state.le_audio_changeable;
                card(ui, |ui| {
                    let label = if pending {
                        tr("연결 전환 중…", "Switching connection…")
                    } else if target == crate::AudioRoute::Classic {
                        tr("일반 블루투스로 연결", "Switch to Classic Bluetooth")
                    } else {
                        tr("LE 오디오로 연결", "Switch to LE Audio")
                    };
                    ui.add_enabled_ui(ready, |ui| {
                        if gold_button(ui, label, ui.available_width()) {
                            actions.push(DeviceAction::SetLeAudio(target == crate::AudioRoute::Lc3));
                        }
                    });
                    if state.le_audio_failed {
                        ui.label(RichText::new(tr("전환을 확인하지 못했습니다. 다시 시도해 주세요.", "Could not confirm switch. Please try again.")).size(11.5).color(SONY_AMBER));
                    } else if !ready && !pending {
                        ui.label(RichText::new(tr("양쪽 이어버드를 착용한 뒤 변경할 수 있습니다.", "Wear both earbuds to change this setting.")).size(11.5).color(TEXT_MUTED));
                    }
                });
                ui.add_space(10.0);
            }
        }
    } else if let Some(setting) = state.le_audio {
        let enabled = setting;
        let active = is_xm4 && xm4_le_active(state);
        card(ui, |ui| {
            let can_toggle =
                state.connected && state.le_audio_pending.is_none() && state.le_audio_changeable;
            let mut next_le = state.le_audio_pending.unwrap_or(enabled);
            let (subtitle, sub_color) = match state.le_audio_pending {
                Some(true) => (tr("LE 오디오 켜는 중…", "Enabling LE Audio…"), SONY_BLUE),
                Some(false) => (tr("LE 오디오 끄는 중…", "Disabling LE Audio…"), SONY_BLUE),
                None if !state.le_audio_changeable => (
                    tr("양쪽 이어버드를 착용한 뒤 변경할 수 있습니다.", "Wear both earbuds to change this setting."),
                    TEXT_MUTED,
                ),
                None if state.le_audio_failed => (
                    tr("전환을 확인하지 못했습니다. 다시 시도해 주세요.", "Could not confirm switch. Please try again."),
                    SONY_AMBER,
                ),
                None if active && le_audio_locked => (
                    tr(
                        "설정을 변경하려면 아래 '일반 블루투스로 연결'을 눌러 주세요.",
                        "Press 'Switch to Classic Bluetooth' below to edit settings.",
                    ),
                    TEXT_MUTED,
                ),
                None if is_xm4 && enabled => (
                    "",
                    TEXT_MUTED,
                ),
                None if is_xm4 => (
                    tr(
                        "더 짧은 지연 시간으로 연결하는 LE 오디오를 켭니다.",
                        "Enables LE Audio for lower latency.",
                    ),
                    TEXT_MUTED,
                ),
                None => (
                    tr("저지연 · 저전력 LC3 오디오를 사용합니다.", "Uses low-latency, low-power LC3 audio."),
                    TEXT_MUTED,
                ),
            };
            ui.horizontal(|ui| {
                toggle_caption(ui, |ui| {
                    ui.label(RichText::new(tr("LE 오디오 (LC3)", "LE Audio (LC3)")).size(15.0).strong());
                    if !subtitle.is_empty() {
                        ui.label(RichText::new(subtitle).size(11.5).color(sub_color));
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_enabled_ui(can_toggle, |ui| {
                        if toggle_switch(ui, &mut next_le).changed() && next_le != enabled {
                            if next_le && is_xm4 {
                                *request_xm4_le_switch = true;
                            } else {
                                actions.push(DeviceAction::SetLeAudio(next_le));
                                *toast = Some(if next_le {
                                    tr("LE 오디오를 켭니다.", "Enabling LE Audio.").to_string()
                                } else {
                                    tr("LE 오디오를 끕니다.", "Disabling LE Audio.").to_string()
                                });
                            }
                        }
                    });
                });
            });
            if is_xm4 && (enabled || active) {
                ui.add_space(9.0);
                let label = if active {
                    tr("일반 블루투스로 연결", "Switch to Classic Bluetooth")
                } else {
                    tr("LE 오디오로 연결", "Switch to LE Audio")
                };
                ui.add_enabled_ui(state.le_audio_pending.is_none(), |ui| {
                    if gold_button(ui, label, ui.available_width()) {
                        *requested_route = Some(if active { crate::AudioRoute::Classic } else { crate::AudioRoute::Lc3 });
                    }
                });
                {
                    ui.add_space(7.0);
                    ui.add_enabled_ui(state.connected && state.le_audio_pending.is_none(), |ui| {
                        if centered_button(
                            ui,
                            tr("LE 오디오 페어링 모드", "LE Audio Pairing Mode"),
                            Vec2::new(ui.available_width(), 32.0),
                            false,
                            TEXT_PRIMARY,
                            SURFACE_CONTROL,
                            8.0,
                            13.0,
                        )
                        .clicked()
                        {
                            *requested_route = Some(crate::AudioRoute::LePairing);
                        }
                    });
                }
            }
        });
        ui.add_space(10.0);
        if is_xm4 && (enabled || active) && shizuku_state.supported {
            draw_xm4_shizuku_codec_card(ui, state, shizuku_state, next_xm4_75ms_codec);
            ui.add_space(10.0);
        }
    }

    let xm4_multipoint_locked = is_xm4
        && (state.le_audio == Some(true)
            || state.le_audio_pending == Some(true)
            || xm4_le_active(state));
    let connect_lock_msg = if xm4_multipoint_locked {
        tr("LE 오디오 사용 중에는 사용할 수 없습니다.", "Unavailable while LE Audio is active.")
    } else {
        tr("일반 블루투스로 전환 후 변경하세요.", "Switch to Classic Bluetooth to edit.")
    };
    locked_cards_scope(
        ui,
        "connect_locked",
        le_audio_locked || xm4_multipoint_locked,
        connect_lock_msg,
        |ui| {
        let setting = state.general_settings.iter().find_map(|setting| {
            match (setting.title.as_str(), &setting.value) {
                ("MULTIPOINT_SETTING", GeneralSettingValue::Bool(enabled)) => Some((setting.slot, *enabled)),
                _ => None,
            }
        });
        if setting.is_some() || xm4_multipoint_locked {
            let mut enabled = !xm4_multipoint_locked && setting.is_some_and(|(_, value)| value);
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    toggle_caption(ui, |ui| {
                        ui.label(RichText::new(tr("2대 기기 동시 연결", "Connect to 2 Devices")).size(15.0).strong());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if toggle_switch(ui, &mut enabled).changed() {
                            if let Some((slot, _)) = setting {
                                actions.push(DeviceAction::SetGeneralSettingBool { slot, enabled });
                            }
                        }
                    });
                });
            });
            ui.add_space(10.0);
        }

    if state.multipoint.supported {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("연결된 기기", "Connected Devices")).size(15.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut pm = state.multipoint.pairing_mode;
                    if toggle_switch(ui, &mut pm).changed() {
                        actions.push(DeviceAction::SetPairingMode(pm));
                        *toast = Some(if pm {
                            tr("새 기기 페어링 모드를 시작했습니다.", "Pairing mode started.").to_string()
                        } else {
                            tr("페어링 모드를 종료했습니다.", "Pairing mode stopped.").to_string()
                        });
                    }
                    ui.label(
                        RichText::new(tr("페어링 모드", "Pairing"))
                            .size(12.0)
                            .color(TEXT_SECONDARY),
                    );
                    ui.add_space(4.0);
                    if centered_button(
                        ui,
                        tr("새로고침", "Refresh"),
                        Vec2::new(58.0, 24.0),
                        false,
                        SONY_BLUE,
                        SURFACE_CONTROL,
                        6.0,
                        11.0,
                    )
                    .clicked()
                    {
                        actions.push(DeviceAction::RefreshMultipoint);
                        *toast = Some(tr("연결된 기기 목록을 새로고침했습니다.", "Device list refreshed.").to_string());
                    }
                });
            });
            ui.add_space(10.0);

            if state.multipoint.devices.is_empty() {
                ui.label(
                    RichText::new(tr("등록된 기기 목록을 불러오는 중...", "Loading paired devices..."))
                        .size(12.5)
                        .color(TEXT_MUTED),
                );
            } else {
                let locked_mac = state.multipoint.locked_playback_mac.as_deref();
                let hw_locked = state.multipoint.hardware_locked();

                for (i, dev) in state.multipoint.devices.iter().enumerate() {
                    if i > 0 {
                        ui.add_space(8.0);
                        hairline(ui);
                        ui.add_space(8.0);
                    }
                    let is_locked = locked_mac == Some(dev.mac.as_str())
                        || (hw_locked && dev.is_playback_device && locked_mac.is_none());
                    let is_hidden_local = !dev.connected
                        && state
                            .multipoint
                            .local_mac
                            .as_deref()
                            .is_some_and(|m| m.eq_ignore_ascii_case(&dev.mac));

                    let can_switch = dev.connected && state.multipoint.source_switch_supported;
                    let pending = switching_to == Some(dev.mac.as_str());
                    let removable = state.multipoint.can_unpair(&dev.mac);
                    let buttons = if is_hidden_local {
                        if is_locked { 84.0 } else { 0.0 }
                    } else if can_switch || (!dev.connected && (is_locked || removable)) {
                        140.0
                    } else {
                        56.0
                    };
                    let info_w = (ui.available_width() - buttons - 14.0 - 16.0).max(60.0);
                    ui.push_id(&dev.mac, |ui| {
                        ui.horizontal(|ui| {
                            let accent = playback_marker(
                                ui,
                                dev.is_playback_device,
                                dev.connected || is_hidden_local,
                                is_locked,
                            );

                            // Fixed 2-line layout so toggling lock never wraps text or shifts rows vertically
                            ui.allocate_ui_with_layout(
                                Vec2::new(info_w, 36.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_max_width(info_w);
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&dev.name).strong().size(13.5),
                                        )
                                        .truncate(),
                                    );
                                    let (status_txt, status_col) =
                                        if dev.is_playback_device && is_locked {
                                            if state.multipoint.route_control
                                                == RouteControl::Unavailable
                                            {
                                                (tr("잠금 확인 실패", "Lock check failed"), SONY_AMBER)
                                            } else if state.multipoint.route_control
                                                == RouteControl::Checking
                                            {
                                                (tr("잠금 확인 중", "Checking lock"), SONY_AMBER)
                                            } else if hw_locked {
                                                (
                                                    if is_xm6 {
                                                        tr("선택됨 · 잠금", "Selected · Locked")
                                                    } else {
                                                        tr("재생 중 · 잠금", "Playing · Locked")
                                                    },
                                                    SONY_AMBER,
                                                )
                                            } else {
                                                (
                                                    if is_xm6 {
                                                        tr("선택됨 · 잠금 적용 중", "Selected · Locking")
                                                    } else {
                                                        tr("재생 중 · 잠금 적용 중", "Playing · Locking")
                                                    },
                                                    SONY_AMBER,
                                                )
                                            }
                                        } else if dev.is_playback_device {
                                            (
                                                if is_xm6 {
                                                    tr("선택됨", "Selected")
                                                } else {
                                                    tr("재생 중", "Playing")
                                                },
                                                accent,
                                            )
                                        } else if dev.connected && is_locked {
                                            (tr("연결됨 · 잠금 대기", "Connected · Lock pending"), SONY_AMBER)
                                        } else if dev.connected {
                                            (tr("연결됨", "Connected"), if pending { SONY_BLUE } else { accent })
                                        } else if is_hidden_local && xm4_multipoint_locked {
                                            (tr("이 기기 연결됨", "This device connected"), TEXT_MUTED)
                                        } else if is_hidden_local {
                                            (tr("이 기기 연결됨 (펌웨어 미표시)", "This device connected (unlisted by FW)"), SONY_AMBER)
                                        } else if is_locked {
                                            (tr("잠금 유지 중", "Lock active"), SONY_AMBER)
                                        } else {
                                            ("", TEXT_MUTED)
                                        };
                                    let mut line = egui::text::LayoutJob::default();
                                    let format = |color| egui::TextFormat {
                                        font_id: egui::FontId::proportional(11.0),
                                        color,
                                        ..Default::default()
                                    };
                                    if !status_txt.is_empty() {
                                        line.append(status_txt, 0.0, format(status_col));
                                        line.append("  ·  ", 0.0, format(TEXT_MUTED));
                                    }
                                    line.append(&dev.mac, 0.0, format(TEXT_MUTED));
                                    ui.add(egui::Label::new(line).truncate())
                                        .on_hover_text(&dev.mac);
                                },
                            );

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if dev.connected {
                                        if action_button(ui, tr("해제", "Drop"), false) {
                                            actions.push(DeviceAction::MultipointDisconnect(
                                                dev.mac.clone(),
                                            ));
                                            *toast = Some(if is_ko() {
                                                format!("{} 연결 해제를 요청했습니다.", dev.name)
                                            } else {
                                                format!("Requested disconnect for {}.", dev.name)
                                            });
                                        }
                                        if can_switch {
                                            let show_lock = dev.is_playback_device || is_locked;
                                            if playback_button(ui, show_lock, is_locked, pending) {
                                                if show_lock {
                                                    actions.push(
                                                        DeviceAction::SetLockedPlaybackDevice(
                                                            (!is_locked).then(|| dev.mac.clone()),
                                                        ),
                                                    );
                                                } else if switching_to.is_none() {
                                                    actions.push(
                                                        DeviceAction::MultipointSwitchPlayback(
                                                            dev.mac.clone(),
                                                        ),
                                                    );
                                                }
                                            }
                                        }
                                    } else {
                                        if removable {
                                            if removing == Some(dev.mac.as_str()) {
                                                ui.spinner();
                                                return;
                                            }
                                            if removing.is_none() && centered_button(
                                                ui, tr("삭제", "Forget"), Vec2::new(56.0, 28.0), false,
                                                SONY_LOW_RED, SURFACE_CONTROL, 7.0, 12.0,
                                            ).clicked() {
                                                *confirm_unpair = Some(dev.clone());
                                            }
                                        }
                                        if !is_hidden_local && action_button(ui, tr("연결", "Connect"), false) {
                                            actions.push(DeviceAction::MultipointConnect(
                                                dev.mac.clone(),
                                            ));
                                            *toast = Some(if is_ko() {
                                                format!("{} 연결을 요청했습니다.", dev.name)
                                            } else {
                                                format!("Requested connection to {}.", dev.name)
                                            });
                                        }
                                        if is_locked && playback_button(ui, true, true, false) {
                                            actions
                                                .push(DeviceAction::SetLockedPlaybackDevice(None));
                                        }
                                    }
                                },
                            );
                        });
                    });
                }
            }

            let control_note = match state.multipoint.route_control {
                RouteControl::Checking => Some(tr(
                    "주 이어버드에서 재생 기기를 확인하고 있습니다.",
                    "Checking active playback device on primary earbud.",
                )),
                RouteControl::Unavailable => Some(tr(
                    "주 이어버드에 연결할 수 없어 변경하지 못했습니다. 다시 시도해 주세요.",
                    "Could not reach primary earbud to apply change. Please retry.",
                )),
                RouteControl::Ready => None,
            };
            if let Some(note) = control_note {
                ui.add_space(8.0);
                ui.label(RichText::new(note).size(11.5).color(SONY_AMBER));
            }

            // Actionable switch-failure recovery placed BELOW the device list so rows never jump
            if state.multipoint.last_switch_error {
                if let Some(notice) = &state.multipoint.last_switch_notice {
                    let blocking = state
                        .multipoint
                        .devices
                        .iter()
                        .find(|d| d.connected && d.is_playback_device)
                        .cloned();
                    ui.add_space(10.0);
                    let inner_w = (ui.available_width() - 20.0).max(120.0);
                    egui::Frame::NONE
                        .fill(SURFACE_TRACK)
                        .stroke(Stroke::new(1.0, SONY_LOW_RED))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            ui.set_max_width(inner_w);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(notice).size(11.5).color(TEXT_PRIMARY),
                                )
                                .wrap(),
                            );
                            if let Some(blk) = blocking {
                                ui.add_space(8.0);
                                let force_lbl = if is_ko() {
                                    format!("강제 전환 ({} 잠시 해제 후 재연결)", blk.name)
                                } else {
                                    format!("Force Switch (briefly drop {})", blk.name)
                                };
                                if centered_button(
                                    ui,
                                    &force_lbl,
                                    Vec2::new(inner_w, 30.0),
                                    true,
                                    SONY_BLUE,
                                    SURFACE_CONTROL,
                                    6.0,
                                    12.0,
                                )
                                .clicked()
                                {
                                    actions.push(DeviceAction::MultipointForceSwitch {
                                        blocking_mac: blk.mac.clone(),
                                    });
                                    *toast = Some(if is_ko() {
                                        format!(
                                            "{} 연결을 잠시 해제해 전환합니다 (4초 후 자동 재연결).",
                                            blk.name
                                        )
                                    } else {
                                        format!(
                                            "Briefly disconnecting {} to switch (auto-reconnects in 4s).",
                                            blk.name
                                        )
                                    });
                                }
                                ui.add_space(6.0);
                                let drop_lbl = if is_ko() {
                                    format!("{} 연결 해제하고 소리 넘기기", blk.name)
                                } else {
                                    format!("Disconnect {} and take audio", blk.name)
                                };
                                if centered_button(
                                    ui,
                                    &drop_lbl,
                                    Vec2::new(inner_w, 28.0),
                                    false,
                                    SONY_BLUE,
                                    SURFACE_CONTROL,
                                    6.0,
                                    11.5,
                                )
                                .clicked()
                                {
                                    actions
                                        .push(DeviceAction::MultipointDisconnect(blk.mac.clone()));
                                    *toast = Some(if is_ko() {
                                        format!(
                                            "{} 연결을 해제해 현재 기기로 소리를 전환합니다.",
                                            blk.name
                                        )
                                    } else {
                                        format!(
                                            "Disconnecting {} to move audio to this device.",
                                            blk.name
                                        )
                                    });
                                }
                            }
                        });
                }
            }

            if let Some(lm) = &state.multipoint.locked_playback_mac {
                let locked_dev = state.multipoint.devices.iter().find(|d| d.mac == *lm);
                let waiting_on_other =
                    locked_dev.is_some_and(|d| d.connected && !d.is_playback_device);
                let blocking = if waiting_on_other && !state.multipoint.last_switch_error {
                    state
                        .multipoint
                        .devices
                        .iter()
                        .find(|d| d.connected && d.is_playback_device && d.mac != *lm)
                        .cloned()
                } else {
                    None
                };
                if let Some(blk) = blocking {
                    ui.add_space(8.0);
                    let btn_w = ui.available_width().max(120.0);
                    let lock_lbl = if is_ko() {
                        format!("강제 전환 ({} 잠시 해제 후 잠금)", blk.name)
                    } else {
                        format!("Force Switch (drop {} & lock)", blk.name)
                    };
                    if centered_button(
                        ui,
                        &lock_lbl,
                        Vec2::new(btn_w, 30.0),
                        true,
                        SONY_BLUE,
                        SURFACE_CONTROL,
                        6.0,
                        12.0,
                    )
                    .clicked()
                    {
                        actions.push(DeviceAction::MultipointForceSwitch {
                            blocking_mac: blk.mac.clone(),
                        });
                        *toast = Some(if is_ko() {
                            format!(
                                "{} 연결을 잠시 해제해 잠금을 적용합니다 (4초 후 자동 재연결).",
                                blk.name
                            )
                        } else {
                            format!(
                                "Briefly disconnecting {} to lock (auto-reconnects in 4s).",
                                blk.name
                            )
                        });
                    }
                }
            }
        });
    } else if le_audio_locked || xm4_multipoint_locked {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("연결된 기기", "Connected Devices")).size(15.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut pm = false;
                    let _ = toggle_switch(ui, &mut pm);
                    ui.label(
                        RichText::new(tr("페어링 모드", "Pairing"))
                            .size(12.0)
                            .color(TEXT_SECONDARY),
                    );
                    ui.add_space(4.0);
                    let _ = centered_button(
                        ui,
                        tr("새로고침", "Refresh"),
                        Vec2::new(58.0, 24.0),
                        false,
                        SONY_BLUE,
                        SURFACE_CONTROL,
                        6.0,
                        11.0,
                    );
                });
            });
        });
    } else if state.protocol == ProtocolVersion::Unknown
        || (state.has_table2 && !state.multipoint.capabilities_received)
    {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(tr("연결된 기기 확인 중…", "Checking connected devices…")).strong());
            });
        });
    } else if setting.is_none() && !is_xm4 {
        // The device list can disappear while the multipoint switch is off.
        card(ui, |ui| {
            ui.label(RichText::new(tr("멀티포인트 미지원 기기", "Multipoint not supported")).strong());
        });
    }
    });
}

// =============================================================================
// TAB 3: SYSTEM (Battery Care, Touch Sensor, Auto Power Off, Wearing, Power Off)
// =============================================================================

pub(super) fn draw_language_row(
    ui: &mut Ui,
    current: LanguagePref,
    next: &mut Option<LanguagePref>,
) {
    ui.label(RichText::new(tr("언어", "Language")).size(13.5));
    ui.add_space(6.0);
    ui.columns(3, |cols| {
        let items = [
            (LanguagePref::Auto, tr("자동", "Auto")),
            (LanguagePref::Korean, "한국어"),
            (LanguagePref::English, "English"),
        ];
        for (idx, (pref, label)) in items.into_iter().enumerate() {
            let selected = current == pref;
            let w = cols[idx].available_width();
            if centered_button(
                &mut cols[idx],
                label,
                Vec2::new(w, 28.0),
                selected,
                SONY_BLUE,
                SURFACE_CONTROL,
                6.0,
                12.0,
            )
            .clicked()
                && !selected
            {
                *next = Some(pref);
            }
        }
    });
}

pub(super) fn draw_notice_reset_row(
    ui: &mut Ui,
    notice_prefs: crate::NoticePrefs,
    reset_notices: &mut bool,
) {
    let can_reset = notice_prefs.any_hidden();
    ui.horizontal(|ui| {
        let caption_w = (ui.available_width() - 76.0).max(90.0);
        ui.vertical(|ui| {
            ui.set_max_width(caption_w);
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.label(RichText::new(tr("안내 팝업 초기화", "Reset Notices")).size(13.5));
            ui.label(
                RichText::new(tr(
                    "'다시 보지 않기'로 숨긴 안내를 다시 표시합니다.",
                    "Show notices hidden with 'Don't show again'.",
                ))
                    .size(11.5)
                    .color(TEXT_MUTED),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_enabled_ui(can_reset, |ui| {
                if centered_button(
                    ui,
                    tr("초기화", "Reset"),
                    Vec2::new(64.0, 28.0),
                    false,
                    SONY_BLUE,
                    SURFACE_CONTROL,
                    7.0,
                    12.0,
                )
                .clicked()
                {
                    *reset_notices = true;
                }
            });
        });
    });
}

pub(super) fn draw_shizuku_settings_row(
    ui: &mut Ui,
    shizuku: crate::ShizukuState,
    next_enabled: &mut Option<bool>,
    req_permission: &mut bool,
) {
    let mut enabled = shizuku.user_enabled;
    let (subtitle, sub_col) = if !shizuku.user_enabled {
        (
            tr(
                "WF-1000XM4 7.5ms 왜곡 방지 코덱 설정에 사용합니다.",
                "Used for WF-1000XM4 7.5ms anti-distortion codec.",
            ),
            TEXT_MUTED,
        )
    } else if !shizuku.installed {
        (tr("Shizuku 앱이 설치되어 있지 않습니다.", "Shizuku app is not installed."), SONY_AMBER)
    } else if !shizuku.binder_alive {
        (tr("Shizuku 서비스가 실행 중이지 않습니다.", "Shizuku service is not running."), SONY_AMBER)
    } else if !shizuku.permission_granted {
        (tr("Shizuku 권한 승인이 필요합니다.", "Shizuku permission is required."), SONY_AMBER)
    } else {
        (
            tr(
                "연동됨 · 연결 탭에서 7.5ms 코덱 고정 가능",
                "Connected · 7.5ms codec lock available in Connect tab",
            ),
            SONY_BLUE,
        )
    };

    ui.horizontal(|ui| {
        toggle_caption(ui, |ui| {
            ui.label(RichText::new(tr("Shizuku 사용", "Use Shizuku")).size(13.5));
            ui.label(RichText::new(subtitle).size(11.5).color(sub_col));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if toggle_switch(ui, &mut enabled).changed() {
                *next_enabled = Some(enabled);
            }
        });
    });

    if shizuku.user_enabled && shizuku.binder_alive && !shizuku.permission_granted {
        ui.add_space(8.0);
        if centered_button(
            ui,
            tr("Shizuku 권한 승인 요청", "Request Shizuku Permission"),
            Vec2::new(ui.available_width(), 28.0),
            true,
            SONY_BLUE,
            SURFACE_CONTROL,
            7.0,
            12.0,
        )
        .clicked()
        {
            *req_permission = true;
        }
    }
}

fn draw_xm4_shizuku_codec_card(
    ui: &mut Ui,
    state: &DeviceState,
    shizuku: crate::ShizukuState,
    next_xm4_75ms: &mut Option<bool>,
) {
    let ready = shizuku.is_ready() && state.le_audio_pending.is_none();
    card(ui, |ui| {
        let mut on = shizuku.is_ready() && shizuku.xm4_75ms_enabled;
        let (tag, subtitle, sub_col) = if !shizuku.user_enabled {
            (
                tr("Shizuku 꺼짐", "Shizuku Off"),
                tr(
                    "상단 설정에서 'Shizuku 사용'을 켜면 활성화됩니다.",
                    "Enable 'Use Shizuku' in App Settings above.",
                ),
                TEXT_MUTED,
            )
        } else if !shizuku.installed {
            (
                tr("미설치", "Not Installed"),
                tr(
                    "Shizuku 앱이 설치되어 있지 않아 비활성화되었습니다.",
                    "Disabled because the Shizuku app is not installed.",
                ),
                SONY_AMBER,
            )
        } else if !shizuku.binder_alive {
            (
                tr("미연결", "Not Running"),
                tr(
                    "Shizuku 서비스가 실행 중이지 않아 비활성화되었습니다.",
                    "Disabled because the Shizuku service is not running.",
                ),
                SONY_AMBER,
            )
        } else if !shizuku.permission_granted {
            (
                tr("권한 필요", "Permission Needed"),
                tr(
                    "상단 설정에서 Shizuku 권한을 승인하면 활성화됩니다.",
                    "Approve Shizuku permission in App Settings above.",
                ),
                SONY_AMBER,
            )
        } else if shizuku.xm4_75ms_live {
            (
                tr("Shizuku 연동", "Shizuku Active"),
                tr(
                    "적용 중 · 48kHz / 7.5ms / 192kbps (좌우 더블링 방지)",
                    "Active · 48kHz / 7.5ms / 192kbps (anti-doubling)",
                ),
                SONY_BLUE,
            )
        } else if shizuku.xm4_75ms_enabled {
            (
                tr("Shizuku 연동", "Shizuku Active"),
                tr(
                    "켜짐 · LE 오디오 연결 시 48kHz / 7.5ms / 192kbps로 고정합니다.",
                    "On · Locks 48kHz / 7.5ms / 192kbps when LE Audio connects.",
                ),
                TEXT_SECONDARY,
            )
        } else {
            (
                tr("Shizuku 연동", "Shizuku Active"),
                tr(
                    "48kHz · 7.5ms · 192kbps로 고정해 좌우 더블링을 방지합니다.",
                    "Locks 48kHz · 7.5ms · 192kbps to prevent L/R doubling.",
                ),
                TEXT_MUTED,
            )
        };

        ui.add_enabled_ui(ready, |ui| {
            ui.horizontal(|ui| {
                toggle_caption(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(tr("7.5ms 왜곡 방지 코덱", "7.5ms Anti-Distortion Codec")).size(15.0).strong());
                        spec_tag(ui, tag);
                    });
                    ui.label(RichText::new(subtitle).size(11.5).color(sub_col));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if toggle_switch(ui, &mut on).changed() {
                        *next_xm4_75ms = Some(on);
                    }
                });
            });
        });
    });
}

#[cfg(test)]
mod locked_shake_tests {
    use crate::theme::locked_card_feedback;

    #[test]
    fn card_feedback_shakes_glows_and_fades_out() {
        assert_eq!(locked_card_feedback(1.0, None), (0.0, 0.0, 0.0, false));
        let (dx, alpha, glow, active) = locked_card_feedback(1.024, Some(1.0));
        assert!(active && dx.abs() > 2.5 && alpha > 0.1 && glow > 0.2);
        let (dx_late, alpha_late, _, active_late) = locked_card_feedback(3.1, Some(1.0));
        assert!(active_late && dx_late == 0.0 && alpha_late > 0.0 && alpha_late < 1.0);
        assert_eq!(locked_card_feedback(4.0, Some(1.0)), (0.0, 0.0, 0.0, false));
    }
}

pub(super) fn draw_desktop_options(ui: &mut Ui, next: &mut crate::DesktopPrefs) {
    ui.horizontal(|ui| {
        toggle_caption(ui, |ui| {
            ui.label(RichText::new(tr("창 닫을 때 트레이로 최소화", "Minimize to tray on close")).size(13.5));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            toggle_switch(ui, &mut next.close_to_tray);
        });
    });

    ui.add_space(10.0);
    hairline(ui);
    ui.add_space(10.0);

    ui.horizontal(|ui| {
        toggle_caption(ui, |ui| {
            ui.label(RichText::new(tr("Windows 시작 시 트레이로 자동 실행", "Start in tray with Windows")).size(13.5));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            toggle_switch(ui, &mut next.start_with_windows);
        });
    });

    ui.add_space(10.0);
    hairline(ui);
    ui.add_space(10.0);
}

pub fn draw_system_tab(
    ui: &mut Ui,
    state: &DeviceState,
    le_audio_locked: bool,
    confirm_power_off: &mut bool,
    actions: &mut Vec<DeviceAction>,
) {
    if le_audio_locked {
        draw_le_lock_hint(ui);
    }
    locked_cards_scope(
        ui,
        "system_locked",
        le_audio_locked,
        tr("일반 블루투스로 전환 후 변경하세요.", "Switch to Classic Bluetooth to edit."),
        |ui| {
    // 1. Battery Care Card
    if state.battery_care.supported {
        let bc = &state.battery_care;
        let mut enabled = bc.enabled;
        card(ui, |ui| {
            ui.horizontal(|ui| {
                toggle_caption(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("배터리 관리", "Battery Care")).size(15.0).strong());
                        if let Some(pct) = bc.threshold_pct {
                            let tag_txt = if is_ko() {
                                format!("{pct}% 제한")
                            } else {
                                format!("{pct}% limit")
                            };
                            spec_tag(ui, &tag_txt);
                        }
                    });
                    let desc = match bc.kind {
                        Some(BatteryCareKind::CaringChargeWithThresholdV2T2 { threshold_pct }) => {
                            if is_ko() {
                                format!("충전을 약 {threshold_pct}%에서 제한해 배터리 열화를 완화합니다.")
                            } else {
                                format!("Limits charging around {threshold_pct}% to reduce battery wear.")
                            }
                        }
                        Some(BatteryCareKind::CaringChargeV2T1) => {
                            tr(
                                "완충 스트레스를 줄여 배터리 수명을 보호합니다.",
                                "Reduces full-charge stress to extend battery lifespan.",
                            )
                            .to_string()
                        }
                        Some(BatteryCareKind::BatterySafeModeV2T1) => {
                            tr(
                                "배터리 보호 모드로 충전 수명을 유지합니다.",
                                "Preserves battery longevity with safe charging mode.",
                            )
                            .to_string()
                        }
                        None => tr("배터리 수명 보호 기능", "Battery lifespan protection").to_string(),
                    };
                    ui.label(RichText::new(desc).size(11.5).color(TEXT_MUTED));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if toggle_switch(ui, &mut enabled).changed() {
                        actions.push(DeviceAction::SetBatteryCare { enabled });
                    }
                });
            });
        });
        ui.add_space(10.0);
    }

    // 2. Touch Sensor Presets Card
    if state.touch_sensor.supported && !state.touch_sensor.presets.is_empty() {
        card(ui, |ui| {
            ui.label(RichText::new(tr("터치 센서 기능 변경", "Change Touch Sensor Function")).size(15.0).strong());
            ui.add_space(10.0);
            let mut presets = state.touch_sensor.presets.clone();
            let mut changed = false;
            for (idx, preset) in presets.iter_mut().enumerate() {
                if idx > 0 {
                    ui.add_space(8.0);
                    hairline(ui);
                    ui.add_space(8.0);
                }
                let side = match (state.touch_sensor.presets.len(), idx) {
                    (2, 0) => tr("왼쪽 (L)", "Left (L)"),
                    (2, 1) => tr("오른쪽 (R)", "Right (R)"),
                    (1, 0) => tr("헤드폰 버튼", "Headphone Button"),
                    _ => tr("센서", "Sensor"),
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(side).size(13.5));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_enabled_ui(state.touch_sensor.write_status != TouchWriteStatus::Pending, |ui| {
                            egui::ComboBox::from_id_salt(("touch_preset", idx))
                                .selected_text(preset.label_ko())
                                .width(190.0)
                                .show_ui(ui, |ui| {
                                    for &cand in TouchPreset::common_presets() {
                                        if ui.selectable_value(preset, cand, cand.label_ko()).changed() {
                                            changed = true;
                                        }
                                    }
                                });
                        });
                    });
                });
            }
            if changed {
                actions.push(DeviceAction::SetTouchPresets(presets));
            }
            if state.touch_sensor.ambient_cycle_supported {
                if let Some(current_cycle) = state.touch_sensor.ambient_cycle {
                    ui.add_space(10.0);
                    hairline(ui);
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("주변 사운드 제어 전환 모드", "Ambient Control Cycle")).size(13.5));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(tr("터치 시 전환 · 최소 2개", "Tap to cycle · min 2"))
                                    .size(11.5)
                                    .color(TEXT_MUTED),
                            );
                        });
                    });
                    ui.add_space(8.0);
                    let (nc_on, asm_on, off_on) = current_cycle.flags();
                    let active_count = usize::from(nc_on) + usize::from(asm_on) + usize::from(off_on);
                    let pending = state.touch_sensor.ambient_cycle_status == TouchWriteStatus::Pending;
                    let mut next = (nc_on, asm_on, off_on);
                    let mut cycle_changed = false;
                    let hint_id = egui::Id::new("ambient_cycle_min2_hint");
                    let now_t = ui.input(|i| i.time);
                    ui.add_enabled_ui(!pending, |ui| {
                        ui.columns(3, |cols| {
                            let items = [
                                (0usize, tr("노이즈 캔슬링", "ANC"), nc_on),
                                (1usize, tr("주변 사운드", "Ambient"), asm_on),
                                (2usize, tr("끄기", "Off"), off_on),
                            ];
                            for (idx, base_label, selected) in items {
                                let can_toggle = !selected || active_count > 2;
                                let w = cols[idx].available_width();
                                let label = if selected {
                                    format!("✓ {base_label}")
                                } else {
                                    base_label.to_string()
                                };
                                let resp = centered_button(
                                    &mut cols[idx],
                                    &label,
                                    Vec2::new(w, 34.0),
                                    selected,
                                    SONY_BLUE,
                                    SURFACE_CONTROL,
                                    7.0,
                                    12.5,
                                );
                                if resp.clicked() {
                                    if can_toggle {
                                        match idx {
                                            0 => next.0 = !next.0,
                                            1 => next.1 = !next.1,
                                            _ => next.2 = !next.2,
                                        }
                                        cycle_changed = true;
                                    } else {
                                        cols[idx].ctx().data_mut(|d| d.insert_temp(hint_id, now_t + 2.5));
                                        cols[idx].ctx().request_repaint_after(std::time::Duration::from_millis(2600));
                                    }
                                }
                            }
                        });
                    });
                    if cycle_changed {
                        if let Some(target_mode) = AmbientCycleMode::from_flags(next.0, next.1, next.2) {
                            let allowed = state.touch_sensor.ambient_cycle_options.is_empty()
                                || state.touch_sensor.ambient_cycle_options.contains(&target_mode);
                            if allowed {
                                actions.push(DeviceAction::SetAmbientCycleMode(target_mode));
                            }
                        }
                    }
                    let show_min2_hint = ui
                        .ctx()
                        .data(|d| d.get_temp::<f64>(hint_id))
                        .is_some_and(|until| now_t < until);
                    let cycle_notice = match state.touch_sensor.ambient_cycle_status {
                        TouchWriteStatus::Pending => Some(tr(
                            "전환 모드 변경을 적용 중입니다.",
                            "Applying cycle mode change.",
                        )),
                        TouchWriteStatus::Rejected => Some(tr(
                            "이어버드가 전환 모드 변경을 거부했습니다.",
                            "Earbuds rejected the cycle mode change.",
                        )),
                        TouchWriteStatus::Unconfirmed => Some(tr(
                            "전환 모드 변경 결과를 확인하지 못했습니다. 다시 시도해 주세요.",
                            "Could not confirm cycle mode change. Please retry.",
                        )),
                        TouchWriteStatus::Ready if show_min2_hint => Some(tr(
                            "최소 2개 모드가 켜져 있어야 합니다.",
                            "At least 2 modes must stay enabled.",
                        )),
                        TouchWriteStatus::Ready => None,
                    };
                    if let Some(msg) = cycle_notice {
                        ui.add_space(6.0);
                        ui.label(RichText::new(msg).size(11.5).color(SONY_AMBER));
                    }
                }
            }
            let notice = match state.touch_sensor.write_status {
                TouchWriteStatus::Ready => None,
                TouchWriteStatus::Pending => Some(tr(
                    "이어버드에서 변경 결과를 확인 중입니다.",
                    "Confirming change with earbuds.",
                )),
                TouchWriteStatus::Rejected => Some(tr(
                    "이어버드에 변경이 적용되지 않았습니다. 양쪽을 케이스에 넣고 뚜껑을 닫았다가 꺼내 다시 시도해 주세요.",
                    "Change was not applied. Place both earbuds in the case, close the lid, then take them out and retry.",
                )),
                TouchWriteStatus::Unconfirmed => Some(tr(
                    "이어버드에서 변경 결과를 확인하지 못했습니다. 연결 상태를 확인한 뒤 다시 시도해 주세요.",
                    "Could not confirm change with earbuds. Check the connection and retry.",
                )),
            };
            if let Some(notice) = notice {
                ui.add_space(8.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(notice)
                        .size(11.5)
                        .color(SONY_AMBER),
                    )
                    .wrap(),
                );
            }
        });
        ui.add_space(10.0);
    }

    // 3. System Settings Card (clean hairline rows!)
    let other_gs: Vec<&GeneralSetting> = state
        .general_settings
        .iter()
        .filter(|g| g.title != "MULTIPOINT_SETTING")
        .collect();

    if state.wearing_pause_supported
        || state.auto_power_off.supported
        || state.voice_guidance.supported
        || !other_gs.is_empty()
        || state.power_off_supported
    {
        card(ui, |ui| {
            ui.label(RichText::new(tr("시스템", "System")).size(15.0).strong());
            let mut need_div = false;

            if state.voice_guidance.supported {
                ui.add_space(10.0);
                let mut vg = state.voice_guidance.enabled;
                ui.horizontal(|ui| {
                    toggle_caption(ui, |ui| {
                        ui.label(RichText::new(tr("음성 안내 및 알림음", "Notification & Voice Guide")).size(13.5));
                        ui.label(
                            RichText::new(tr(
                                "전원·블루투스 연결·배터리 부족 등의 음성 안내를 재생합니다.",
                                "Plays voice guidance for power, Bluetooth, and low battery.",
                            ))
                            .size(11.5)
                            .color(TEXT_MUTED),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if toggle_switch(ui, &mut vg).changed() {
                            actions.push(DeviceAction::SetVoiceGuidance(vg));
                        }
                    });
                });
                need_div = true;
            }

            if state.wearing_pause_supported {
                if need_div {
                    ui.add_space(10.0);
                    hairline(ui);
                }
                ui.add_space(10.0);
                let mut pause = state.wearing_pause_enabled;
                ui.horizontal(|ui| {
                    toggle_caption(ui, |ui| {
                        ui.label(RichText::new(tr("착용 감지 일시정지", "Pause When Removed")).size(13.5));
                        ui.label(
                            RichText::new(tr(
                                "이어폰을 벗으면 재생을 일시정지합니다.",
                                "Pauses playback when headphones are taken off.",
                            ))
                                .size(11.5)
                                .color(TEXT_MUTED),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if toggle_switch(ui, &mut pause).changed() {
                            actions.push(DeviceAction::SetWearingPause(pause));
                        }
                    });
                });
                need_div = true;
            }

            if state.auto_power_off.supported {
                if need_div {
                    ui.add_space(10.0);
                    hairline(ui);
                }
                ui.add_space(10.0);

                let mut current = state.auto_power_off.current;
                let options: Vec<AutoPowerOffOption> = if state.auto_power_off.candidates.is_empty()
                {
                    if state.auto_power_off.with_wearing_detection {
                        vec![
                            AutoPowerOffOption::WhenRemoved,
                            AutoPowerOffOption::Min5,
                            AutoPowerOffOption::Min15,
                            AutoPowerOffOption::Disable,
                        ]
                    } else {
                        vec![
                            AutoPowerOffOption::Min5,
                            AutoPowerOffOption::Min15,
                            AutoPowerOffOption::Min30,
                            AutoPowerOffOption::Min60,
                            AutoPowerOffOption::Disable,
                        ]
                    }
                } else {
                    state.auto_power_off.candidates.clone()
                };

                if options.len() <= 3 {
                    ui.label(RichText::new(tr("자동 전원 끄기", "Automatic Power Off")).size(13.5));
                    ui.add_space(6.0);
                    ui.columns(options.len(), |cols| {
                        for (i, opt) in options.iter().enumerate() {
                            let short_lbl = match opt {
                                AutoPowerOffOption::WhenRemoved => tr("벗으면 자동 종료", "When removed"),
                                AutoPowerOffOption::Disable => tr("끄기", "Off"),
                                other => other.label_ko(),
                            };
                            let sel = current == *opt;
                            let w = cols[i].available_width();
                            if centered_button(
                                &mut cols[i],
                                short_lbl,
                                Vec2::new(w, 30.0),
                                sel,
                                SONY_BLUE,
                                SURFACE_CONTROL,
                                6.0,
                                12.0,
                            )
                            .clicked()
                                && !sel
                            {
                                current = *opt;
                                actions.push(DeviceAction::SetAutoPowerOff(current));
                            }
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("자동 전원 끄기", "Automatic Power Off")).size(13.5));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            egui::ComboBox::from_id_salt("auto_power_off")
                                .selected_text(current.label_ko())
                                .show_ui(ui, |ui| {
                                    for opt in options {
                                        if ui
                                            .selectable_value(&mut current, opt, opt.label_ko())
                                            .changed()
                                        {
                                            actions.push(DeviceAction::SetAutoPowerOff(current));
                                        }
                                    }
                                });
                        });
                    });
                }
                need_div = true;
            }

            for gs in other_gs {
                if need_div {
                    ui.add_space(10.0);
                    hairline(ui);
                }
                ui.add_space(10.0);
                let (title_ko, sub_ko) = localize_gs(&gs.title, &gs.subtitle);
                match &gs.value {
                    GeneralSettingValue::Bool(val) => {
                        let mut v = *val;
                        ui.horizontal(|ui| {
                            toggle_caption(ui, |ui| {
                                ui.label(RichText::new(title_ko).size(13.5));
                                if !sub_ko.is_empty() {
                                    ui.label(RichText::new(sub_ko).size(11.5).color(TEXT_MUTED));
                                }
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if toggle_switch(ui, &mut v).changed() {
                                        actions.push(DeviceAction::SetGeneralSettingBool {
                                            slot: gs.slot,
                                            enabled: v,
                                        });
                                    }
                                },
                            );
                        });
                    }
                    GeneralSettingValue::List { selected, options } => {
                        let mut idx = *selected;
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(title_ko).size(13.5));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let cur = options
                                        .get(idx)
                                        .map(String::as_str)
                                        .unwrap_or(tr("선택", "Select"));
                                    egui::ComboBox::from_id_salt(("gs_list", gs.slot))
                                        .selected_text(cur)
                                        .show_ui(ui, |ui| {
                                            for (i, opt) in options.iter().enumerate() {
                                                if ui.selectable_value(&mut idx, i, opt).changed() {
                                                    actions.push(
                                                        DeviceAction::SetGeneralSettingList {
                                                            slot: gs.slot,
                                                            index: i as u8,
                                                        },
                                                    );
                                                }
                                            }
                                        });
                                },
                            );
                        });
                    }
                }
                need_div = true;
            }

            if state.power_off_supported {
                if need_div {
                    ui.add_space(12.0);
                    hairline(ui);
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if *confirm_power_off {
                        ui.label(
                            RichText::new(tr("기기 전원을 끄시겠습니까?", "Power off device?"))
                                .color(SONY_LOW_RED)
                                .size(13.0),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if action_button(ui, tr("취소", "Cancel"), false) {
                                *confirm_power_off = false;
                            }
                            if centered_button(
                                ui,
                                tr("전원 끄기", "Power Off"),
                                Vec2::new(82.0, 28.0),
                                true,
                                SONY_LOW_RED,
                                SONY_LOW_RED,
                                7.0,
                                12.0,
                            )
                            .clicked()
                            {
                                *confirm_power_off = false;
                                actions.push(DeviceAction::PowerOffDevice);
                            }
                        });
                    } else {
                        ui.label(RichText::new(tr("기기 전원", "Device Power")).size(13.5).color(TEXT_SECONDARY));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let btn = egui::Button::new(
                                RichText::new(tr("전원 끄기", "Power Off")).size(12.0).color(SONY_LOW_RED),
                            )
                            .fill(SURFACE_TRACK)
                            .stroke(Stroke::new(1.0, BORDER_HAIRLINE))
                            .corner_radius(CornerRadius::same(7));
                            if ui.add(btn).clicked() {
                                *confirm_power_off = true;
                            }
                        });
                    }
                });
            }
        });
    }
    });
}

fn localize_gs<'a>(title: &'a str, subtitle: &'a str) -> (&'a str, &'a str) {
    match title {
        "MULTIPOINT_SETTING" => (tr("2대 기기 동시 연결", "Connect to 2 Devices"), ""),
        "SIDETONE_SETTING" => (
            tr("통화 중 내 목소리 듣기", "Capture Voice During a Phone Call"),
            tr(
                "통화 시 자신의 목소리를 자연스럽게 들려줍니다.",
                "Hear your own voice naturally during calls.",
            ),
        ),
        "TWS_ONE_SIDE_USE_NCASM_SETTING" => (
            tr("한쪽 착용 시 노이즈 캔슬링", "Noise Cancelling with One Earbud"),
            tr(
                "이어버드를 한쪽만 착용해도 ANC를 유지합니다.",
                "Keeps ANC active when wearing a single earbud.",
            ),
        ),
        "TAP_SENSITIVITY_SETTING" => (tr("탭 감도 설정", "Tap Sensitivity"), ""),
        "TOUCH_SENSOR_SETTING" => (tr("터치 센서 사용", "Touch Sensor"), ""),
        _ => (title, subtitle),
    }
}

#[cfg(test)]
mod connection_tests {
    use super::*;

    #[test]
    fn xm6_pairing_tip_tracks_the_actual_connection() {
        let mut state = DeviceState {
            connected: true,
            le_audio: Some(true),
            ..Default::default()
        };
        assert!(!xm6_show_pairing_tip(&state));
        for codec in ["LDAC", "AAC", "SBC"] {
            state.audio_codec = codec.into();
            assert!(xm6_show_pairing_tip(&state));
        }
        state.le_audio_pending = Some(true);
        assert!(!xm6_show_pairing_tip(&state));
        state.le_audio_pending = None;
        state.le_audio = Some(false);
        state.audio_codec = "LC3 (LE Audio)".into();
        assert!(!xm6_show_pairing_tip(&state));
        state.audio_codec.clear();
        assert!(xm6_show_pairing_tip(&state));
        state.le_audio_bridge = true;
        assert!(!xm6_show_pairing_tip(&state));
        state.le_audio_bridge = false;
        state.le_audio = None;
        assert!(!xm6_show_pairing_tip(&state));
        state.audio_codec = "AAC".into();
        state.connected = false;
        assert!(!xm6_show_pairing_tip(&state));
    }

    #[test]
    fn xm6_enable_is_for_classic_only_headsets() {
        let mut state = DeviceState {
            connected: true, le_audio_supported: true, le_audio: Some(false),
            audio_codec: "AAC".into(), ..Default::default()
        };
        assert!(xm6_can_enable_le(&state));
        state.le_audio = Some(true);
        assert!(!xm6_can_enable_le(&state));
        state.le_audio = None;
        assert!(!xm6_can_enable_le(&state));
        state.le_audio = Some(false);
        state.audio_codec = "LC3 (LE Audio)".into();
        assert!(!xm6_can_enable_le(&state));
    }

    #[test]
    fn xm4_route_tracks_connection_independently_of_le_permission() {
        let mut state = DeviceState {
            connected: true,
            le_audio: Some(true),
            ..Default::default()
        };
        for codec in ["AAC", "SBC", "LDAC", "aptX", "aptX HD", ""] {
            state.audio_codec = codec.into();
            assert!(!xm4_le_active(&state));
        }
        state.audio_codec = audio_codec_label(0x30).into();
        assert!(xm4_le_active(&state));
        state.audio_codec.clear();
        state.le_audio_bridge = true;
        assert!(xm4_le_active(&state));
        state.connected = false;
        assert!(!xm4_le_active(&state));
    }
}
