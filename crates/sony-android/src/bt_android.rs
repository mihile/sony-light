//! Android JNI Bluetooth RFCOMM and BLE GATT backend.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use sony_mdr_core::*;
use sony_ui::SonyBackend;
use crate::codec::Standby;

pub(crate) use jni_bridge::is_activity_destroying;

mod jni_bridge {
    use super::*;
    use android_activity::AndroidApp;
    use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue};
    use jni::{JNIEnv, JavaVM};
    use std::sync::OnceLock;

    static JVM: OnceLock<JavaVM> = OnceLock::new();
    static BRIDGE_CLASS: OnceLock<GlobalRef> = OnceLock::new();

    pub fn init(app: &AndroidApp) -> Result<(), String> {
        let vm = unsafe {
            JavaVM::from_raw(app.vm_as_ptr().cast())
                .map_err(|e| format!("JavaVM 획득 실패: {e}"))?
        };
        let mut env = vm
            .attach_current_thread()
            .map_err(|e| format!("JNI 스레드 연결 실패: {e}"))?;

        let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
        let class_loader = env
            .call_method(activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])
            .and_then(|v| v.l())
            .map_err(|e| format!("ClassLoader 획득 실패: {e}"))?;

        let cls_name = env
            .new_string("com.sonylight.app.BluetoothBridge")
            .map_err(|e| e.to_string())?;
        let cls_obj = env
            .call_method(
                class_loader,
                "loadClass",
                "(Ljava/lang/String;)Ljava/lang/Class;",
                &[JValue::Object(&cls_name)],
            )
            .and_then(|v| v.l())
            .map_err(|e| format!("BluetoothBridge 클래스 로드 실패: {e}"))?;

        let global_cls = env
            .new_global_ref(cls_obj)
            .map_err(|e| format!("GlobalRef 생성 실패: {e}"))?;
        drop(env);
        let _ = BRIDGE_CLASS.set(global_cls);
        let _ = JVM.set(vm);
        Ok(())
    }

    fn with_bridge<F, T>(f: F) -> Result<T, String>
    where
        F: FnOnce(&mut JNIEnv<'_>, &JClass<'_>) -> Result<T, String>,
    {
        let vm = JVM.get().ok_or("JNI JVM 미초기화")?;
        let cls_ref = BRIDGE_CLASS.get().ok_or("BluetoothBridge 미초기화")?;
        // Reuse the thread's JVM attachment across calls instead of attaching/detaching
        // a brand-new ART java.lang.Thread on every poll cycle.
        let mut env = match vm.get_env() {
            Ok(env) => env,
            Err(_) => vm
                .attach_current_thread_permanently()
                .map_err(|e| format!("JNI attach 실패: {e}"))?,
        };
        let cls: &JClass = cls_ref.as_obj().into();
        // Pop all temporary JString/JByteArray local references on every call
        // because the thread stays permanently attached.
        env.with_local_frame(16, |env| Ok::<Result<T, String>, jni::errors::Error>(f(env, cls)))
            .map_err(|e| format!("JNI local frame 실패: {e}"))?
    }

    pub fn is_activity_destroying() -> bool {
        with_bridge(|env, cls| {
            env.call_static_method(cls, "isActivityDestroying", "()Z", &[])
                .and_then(|v| v.z())
                .map_err(|e| e.to_string())
        }).unwrap_or(false)
    }

    pub fn is_app_in_foreground() -> bool {
        with_bridge(|env, cls| {
            env.call_static_method(cls, "isAppInForeground", "()Z", &[])
                .and_then(|v| v.z())
                .map_err(|e| e.to_string())
        })
        .unwrap_or(true)
    }

    pub fn set_xm6_monitor(enabled: bool) {
        if let Err(e) = with_bridge(|env, cls| {
            env.call_static_method(cls, "setXm6Monitor", "(Z)V", &[JValue::Bool(enabled.into())])
                .map(|_| ())
                .map_err(|e| e.to_string())
        }) {
            log::warn!("XM6 lock monitor unavailable: {e}");
        }
    }

    pub fn take_timed_out_lock(address: &str) -> bool {
        with_bridge(|env, cls| {
            let addr = env.new_string(address).map_err(|e| e.to_string())?;
            env.call_static_method(cls, "takeTimedOutLock", "(Ljava/lang/String;)Z",
                &[JValue::Object(&addr)])
                .and_then(|v| v.z())
                .map_err(|e| e.to_string())
        }).unwrap_or(false)
    }

    pub fn take_lock_refresh() -> bool {
        with_bridge(|env, cls| {
            env.call_static_method(cls, "takeLockRefresh", "()Z", &[])
                .and_then(|v| v.z())
                .map_err(|e| e.to_string())
        }).unwrap_or(false)
    }

    pub fn wake_reader() {
        let _ = with_bridge(|env, cls| {
            let _ = env.call_static_method(cls, "wakeReader", "()V", &[]);
            Ok(())
        });
    }

    pub fn take_le_bridge_dirty() -> bool {
        with_bridge(|env, cls| {
            env.call_static_method(cls, "takeLeBridgeDirty", "()Z", &[])
                .and_then(|v| v.z())
                .map_err(|e| e.to_string())
        })
        .unwrap_or(false)
    }

    pub fn list_paired_devices() -> Vec<BluetoothDeviceEntry> {
        let raw = with_bridge(|env, cls| {
            let val = env
                .call_static_method(cls, "listPairedDevices", "()Ljava/lang/String;", &[])
                .and_then(|v| v.l())
                .map_err(|e| e.to_string())?;
            let jstr: JString = val.into();
            let s: String = env.get_string(&jstr).map_err(|e| e.to_string())?.into();
            Ok(s)
        })
        .unwrap_or_default();

        let mut list = Vec::new();
        for line in raw.lines() {
            let parts: Vec<&str> = line.split('|').collect();
            if parts.len() >= 3 {
                list.push(BluetoothDeviceEntry {
                    name: parts[0].to_string(),
                    mac: parts[1].to_string(),
                    connected: parts[2] == "1",
                    is_ble: false,
                });
            }
        }
        list
    }

    pub fn connect_with_exclude(mac: &str, exclude_mac: &str) -> Result<String, String> {
        with_bridge(|env, cls| {
            let jmac = env.new_string(mac).map_err(|e| e.to_string())?;
            let jexcl = env.new_string(exclude_mac).map_err(|e| e.to_string())?;
            let val = env
                .call_static_method(
                    cls,
                    "connectWithExclude",
                    "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(&jmac), JValue::Object(&jexcl)],
                )
                .and_then(|v| v.l())
                .map_err(|e| e.to_string())?;
            let jstr: JString = val.into();
            let res: String = env.get_string(&jstr).map_err(|e| e.to_string())?.into();
            if let Some(label) = res.strip_prefix("OK:") {
                Ok(label.to_string())
            } else {
                Err(res.strip_prefix("ERR:").unwrap_or(&res).to_string())
            }
        })
    }

    fn codec_report(method: &str) -> String {
        with_bridge(|env, cls| {
            let val = env
                .call_static_method(cls, method, "()Ljava/lang/String;", &[])
                .and_then(|v| v.l())
                .map_err(|e| e.to_string())?;
            let jstr: JString = val.into();
            let s: String = env.get_string(&jstr).map_err(|e| e.to_string())?.into();
            Ok(s)
        })
        .unwrap_or_default()
    }

    pub fn media_codec() -> String {
        codec_report("mediaCodec")
    }

    pub fn standby_audio() -> Option<Standby> {
        Standby::parse(&codec_report("standbyAudio"))
    }

    pub fn xm4_pair_registered() -> bool {
        with_bridge(|env, cls| {
            env.call_static_method(cls, "xm4PairRegistered", "()Z", &[])
                .and_then(|v| v.z()).map_err(|e| e.to_string())
        }).unwrap_or(false)
    }


    pub fn remember_xm4_le_macs(r_mac: &str, l_mac: &str) {
        let _ = with_bridge(|env, cls| {
            let jr = env.new_string(r_mac).map_err(|e| e.to_string())?;
            let jl = env.new_string(l_mac).map_err(|e| e.to_string())?;
            let _ = env.call_static_method(
                cls,
                "rememberXm4LeMacs",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&jr), JValue::Object(&jl)],
            );
            Ok(())
        });
    }

    pub fn supports_xm4_routing() -> bool {
        with_bridge(|env, cls| {
            env.call_static_method(cls, "supportsXm4Routing", "()Z", &[])
                .and_then(|v| v.z()).map_err(|e| e.to_string())
        }).unwrap_or(false)
    }

    pub fn open_bluetooth_settings() {
        let _ = with_bridge(|env, cls| {
            env.call_static_method(cls, "openBluetoothSettings", "()V", &[])
                .map(|_| ()).map_err(|e| e.to_string())
        });
    }

    pub fn pair_xm4_le_buds(r_mac: &str, l_mac: &str) -> bool {
        with_bridge(|env, cls| {
            let jr = env.new_string(r_mac).map_err(|e| e.to_string())?;
            let jl = env.new_string(l_mac).map_err(|e| e.to_string())?;
            env.call_static_method(
                cls,
                "pairXm4LeBuds",
                "(Ljava/lang/String;Ljava/lang/String;)Z",
                &[JValue::Object(&jr), JValue::Object(&jl)],
            )
            .and_then(|v| v.z())
            .map_err(|e| e.to_string())
        })
        .unwrap_or(false)
    }

    pub fn select_xm4_route(mac: &str, le: bool, prepare: bool) -> Result<bool, String> {
        select_xm4_route_inner(mac, le, prepare, false)
    }

    pub fn select_xm4_route_inner(mac: &str, le: bool, prepare: bool, allow_retry: bool) -> Result<bool, String> {
        with_bridge(|env, cls| {
            let mac = env.new_string(mac).map_err(|e| e.to_string())?;
            let value = env.call_static_method(cls, "selectXm4Route", "(Ljava/lang/String;ZZZ)Ljava/lang/String;",
                &[JValue::Object(&mac), JValue::Bool(le.into()), JValue::Bool(prepare.into()), JValue::Bool(allow_retry.into())])
                .and_then(|v| v.l()).map_err(|e| e.to_string())?;
            let result: JString = value.into();
            let error: String = env.get_string(&result).map_err(|e| e.to_string())?.into();
            match error.as_str() { "" => Ok(false), "MODE" if prepare => Ok(true), _ => Err(error) }
        })
    }

    pub fn connected_mac() -> String {
        with_bridge(|env, cls| {
            let val = env
                .call_static_method(cls, "getConnectedMac", "()Ljava/lang/String;", &[])
                .and_then(|v| v.l())
                .map_err(|e| e.to_string())?;
            let jstr: JString = val.into();
            let s: String = env.get_string(&jstr).map_err(|e| e.to_string())?.into();
            Ok(s)
        })
        .unwrap_or_default()
    }

    pub fn disconnect() {
        let _ = with_bridge(|env, cls| {
            let _ = env.call_static_method(cls, "disconnect", "()V", &[]);
            Ok(())
        });
    }

    pub fn headset_offline(address: &str) -> bool {
        with_bridge(|env, cls| {
            let addr = env.new_string(address).map_err(|e| e.to_string())?;
            env.call_static_method(
                cls,
                "headsetOffline",
                "(Ljava/lang/String;)Z",
                &[JValue::Object(&addr)],
            )
            .and_then(|v| v.z())
            .map_err(|e| e.to_string())
        })
        .unwrap_or(false)
    }

    pub fn get_locked_mac(address: &str) -> Option<String> {
        let s = with_bridge(|env, cls| {
            let addr = env.new_string(address).map_err(|e| e.to_string())?;
            let val = env
                .call_static_method(
                    cls,
                    "getLockedPlaybackMac",
                    "(Ljava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(&addr)],
                )
                .and_then(|v| v.l())
                .map_err(|e| e.to_string())?;
            let jstr: JString = val.into();
            let s: String = env.get_string(&jstr).map_err(|e| e.to_string())?.into();
            Ok(s)
        })
        .unwrap_or_default();
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }

    pub fn set_locked_mac(address: &str, mac: Option<&str>) {
        let val = mac.unwrap_or("");
        let _ = with_bridge(|env, cls| {
            let jmac = env.new_string(val).map_err(|e| e.to_string())?;
            let addr = env.new_string(address).map_err(|e| e.to_string())?;
            let _ = env.call_static_method(
                cls,
                "setLockedPlaybackMac",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&addr), JValue::Object(&jmac)],
            );
            Ok(())
        });
    }

    pub fn xm6_speaker_route() -> bool {
        with_bridge(|env, cls| {
            env.call_static_method(cls, "xm6SpeakerRoute", "()Z", &[])
                .and_then(|v| v.z()).map_err(|e| e.to_string())
        }).unwrap_or(false)
    }

    pub fn xm6_stream_status() -> String { codec_report("xm6StreamStatus") }

    pub fn is_system_korean() -> bool {
        with_bridge(|env, cls| {
            env.call_static_method(cls, "isSystemKorean", "()Z", &[])
                .and_then(|v| v.z())
                .map_err(|e| e.to_string())
        })
        .unwrap_or(false)
    }

    pub fn get_language_pref() -> LanguagePref {
        let raw = codec_report("getLanguagePref");
        LanguagePref::decode(&raw)
    }

    pub fn set_language_pref(pref: LanguagePref) {
        let _ = with_bridge(|env, cls| {
            let jpref = env.new_string(pref.encode()).map_err(|e| e.to_string())?;
            let _ = env.call_static_method(
                cls,
                "setLanguagePref",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&jpref)],
            );
            Ok(())
        });
    }

    pub fn take_open_stream_recovery() -> bool {
        with_bridge(|env, cls| {
            env.call_static_method(cls, "takeOpenStreamRecovery", "()Z", &[])
                .and_then(|v| v.z())
                .map_err(|e| e.to_string())
        })
        .unwrap_or(false)
    }

    pub fn get_shizuku_state() -> sony_ui::ShizukuState {
        let raw = with_bridge(|env, cls| {
            let v = env
                .call_static_method(cls, "getShizukuState", "()Ljava/lang/String;", &[])
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            Ok(env
                .get_string(&JString::from(v))
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default())
        })
        .unwrap_or_default();
        let parts: Vec<&str> = raw.split('|').collect();
        if parts.len() < 7 {
            return sony_ui::ShizukuState::default();
        }
        sony_ui::ShizukuState {
            supported: parts[0] == "1",
            user_enabled: parts[1] == "1",
            installed: parts[2] == "1",
            binder_alive: parts[3] == "1",
            permission_granted: parts[4] == "1",
            xm4_75ms_enabled: parts[5] == "1",
            xm4_75ms_live: parts[6] == "1",
        }
    }

    pub fn set_shizuku_enabled(enabled: bool) -> String {
        with_bridge(|env, cls| {
            let v = env
                .call_static_method(
                    cls,
                    "setShizukuEnabled",
                    "(Z)Ljava/lang/String;",
                    &[JValue::Bool(u8::from(enabled))],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            Ok(env
                .get_string(&JString::from(v))
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default())
        })
        .unwrap_or_else(|e| format!("ERR:{e}"))
    }

    pub fn request_shizuku_permission() -> String {
        with_bridge(|env, cls| {
            let v = env
                .call_static_method(cls, "requestShizukuPermission", "()Ljava/lang/String;", &[])
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            Ok(env
                .get_string(&JString::from(v))
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default())
        })
        .unwrap_or_else(|e| format!("ERR:{e}"))
    }

    pub fn apply_xm4_codec_75ms(enabled: bool) -> String {
        with_bridge(|env, cls| {
            let v = env
                .call_static_method(
                    cls,
                    "applyXm4Codec75ms",
                    "(Z)Ljava/lang/String;",
                    &[JValue::Bool(u8::from(enabled))],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            Ok(env
                .get_string(&JString::from(v))
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default())
        })
        .unwrap_or_else(|e| format!("ERR:{e}"))
    }

    pub fn get_stream_recovery_state() -> sony_ui::StreamRecoveryState {
        let raw = with_bridge(|env, cls| {
            let v = env
                .call_static_method(cls, "getStreamRecoveryState", "()Ljava/lang/String;", &[])
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            Ok(env
                .get_string(&JString::from(v))
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default())
        })
        .unwrap_or_default();
        let parts: Vec<&str> = raw.splitn(9, '|').collect();
        if parts.len() < 9 {
            return sony_ui::StreamRecoveryState::default();
        }
        sony_ui::StreamRecoveryState {
            supported: parts[0] == "1",
            has_diagnostics: parts[1] == "1",
            pair_ready: parts[2] == "1",
            left_associated: parts[3] == "1",
            right_associated: parts[4] == "1",
            left_mac: parts[5].to_string(),
            right_mac: parts[6].to_string(),
            auto_enabled: parts[7] == "1",
            status: parts[8].to_string(),
        }
    }

    pub fn set_stream_recovery_auto(enabled: bool) {
        let _ = with_bridge(|env, cls| {
            env.call_static_method(
                cls,
                "setStreamRecoveryAuto",
                "(Z)Z",
                &[JValue::Bool(u8::from(enabled))],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
        });
    }

    pub fn associate_stream_recovery() -> String {
        with_bridge(|env, cls| {
            let v = env
                .call_static_method(cls, "associateStreamRecovery", "()Ljava/lang/String;", &[])
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            Ok(env
                .get_string(&JString::from(v))
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default())
        })
        .unwrap_or_else(|e| format!("ERR:{e}"))
    }

    pub fn reconnect_stream_bud(mac: &str) -> String {
        with_bridge(|env, cls| {
            let jmac = env.new_string(mac).map_err(|e| e.to_string())?;
            let v = env
                .call_static_method(
                    cls,
                    "reconnectStreamBud",
                    "(Ljava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(&jmac)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            Ok(env
                .get_string(&JString::from(v))
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default())
        })
        .unwrap_or_else(|e| format!("ERR:{e}"))
    }

    pub fn report_bud_charging(charging: bool) {
        let _ = with_bridge(|env, cls| {
            env.call_static_method(
                cls,
                "reportBudCharging",
                "(Z)V",
                &[JValue::Bool(charging.into())],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
        });
    }

    pub fn write_bytes(data: &[u8]) -> Result<(), String> {
        with_bridge(|env, cls| {
            let arr = env.byte_array_from_slice(data).map_err(|e| e.to_string())?;
            let ok = env
                .call_static_method(cls, "writeBytes", "([B)Z", &[JValue::Object(&arr)])
                .and_then(|v| v.z())
                .map_err(|e| e.to_string())?;
            if ok {
                Ok(())
            } else {
                Err(tr("블루투스 전송 실패", "Bluetooth write failed").to_string())
            }
        })
    }

    /// Returns `Ok(Some(bytes))` on data, `Ok(None)` on idle/empty, `Err` when disconnected.
    pub fn read_bytes() -> Result<Option<Vec<u8>>, String> {
        read_bytes_wait(0)
    }

    /// Event-driven blocking read up to `timeout_ms`; wakes immediately on RX, disconnect, or `wake_reader()`.
    pub fn read_bytes_wait(timeout_ms: i32) -> Result<Option<Vec<u8>>, String> {
        with_bridge(|env, cls| {
            let val = env
                .call_static_method(
                    cls,
                    "readBytesWait",
                    "(I)[B",
                    &[JValue::Int(timeout_ms)],
                )
                .and_then(|v| v.l())
                .map_err(|e| e.to_string())?;
            if val.is_null() {
                return Err(tr("블루투스 연결이 종료되었습니다.", "Bluetooth connection closed.").to_string());
            }
            let arr: JByteArray = val.into();
            let bytes = env.convert_byte_array(&arr).map_err(|e| e.to_string())?;
            if bytes.is_empty() {
                Ok(None)
            } else {
                Ok(Some(bytes))
            }
        })
    }

    pub fn find_le_audio_bridge_target(mac: &str) -> Option<(String, String)> {
        let raw = with_bridge(|env, cls| {
            let jmac = env.new_string(mac).map_err(|e| e.to_string())?;
            let val = env
                .call_static_method(
                    cls,
                    "findLeAudioBridgeTarget",
                    "(Ljava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(&jmac)],
                )
                .and_then(|v| v.l())
                .map_err(|e| e.to_string())?;
            let jstr: JString = val.into();
            let s: String = env.get_string(&jstr).map_err(|e| e.to_string())?.into();
            Ok(s)
        })
        .unwrap_or_default();
        let (classic, buds) = raw.split_once('|')?;
        if classic.is_empty() || buds.is_empty() {
            None
        } else {
            Some((classic.to_string(), buds.to_string()))
        }
    }

    pub fn xm4_nc(request: &[u8]) -> Vec<u8> {
        with_bridge(|env, cls| {
            let bytes = env.byte_array_from_slice(request).map_err(|e| e.to_string())?;
            let val = env
                .call_static_method(cls, "xm4Nc", "([B)[B", &[JValue::Object(&bytes)])
                .and_then(|v| v.l())
                .map_err(|e| e.to_string())?;
            let arr: JByteArray = val.into();
            env.convert_byte_array(&arr).map_err(|e| e.to_string())
        })
        .unwrap_or_default()
    }

    pub fn open_le_bridge_monitor(buds_spec: &str) -> String {
        with_bridge(|env, cls| {
            let jspec = env.new_string(buds_spec).map_err(|e| e.to_string())?;
            let val = env
                .call_static_method(
                    cls,
                    "openLeBridgeMonitor",
                    "(Ljava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(&jspec)],
                )
                .and_then(|v| v.l())
                .map_err(|e| e.to_string())?;
            let jstr: JString = val.into();
            let s: String = env.get_string(&jstr).map_err(|e| e.to_string())?.into();
            Ok(s)
        })
        .unwrap_or_else(|_| "0".to_string())
    }

    pub fn poll_le_bridge_monitor() -> String {
        with_bridge(|env, cls| {
            let val = env
                .call_static_method(cls, "pollLeBridgeMonitor", "()Ljava/lang/String;", &[])
                .and_then(|v| v.l())
                .map_err(|e| e.to_string())?;
            let jstr: JString = val.into();
            let s: String = env.get_string(&jstr).map_err(|e| e.to_string())?.into();
            Ok(s)
        })
        .unwrap_or_else(|_| "0".to_string())
    }

    pub fn refresh_le_bridge_battery() -> String {
        with_bridge(|env, cls| {
            let val = env
                .call_static_method(cls, "refreshLeBridgeBattery", "()Ljava/lang/String;", &[])
                .and_then(|v| v.l())
                .map_err(|e| e.to_string())?;
            let jstr: JString = val.into();
            let s: String = env.get_string(&jstr).map_err(|e| e.to_string())?.into();
            Ok(s)
        })
        .unwrap_or_else(|_| "0".to_string())
    }

    pub fn close_le_bridge_monitor() {
        let _ = with_bridge(|env, cls| {
            let _ = env.call_static_method(cls, "closeLeBridgeMonitor", "()V", &[]);
            Ok(())
        });
    }

    pub fn restore_le_audio_buds(buds_spec: &str) -> bool {
        with_bridge(|env, cls| {
            let jspec = env.new_string(buds_spec).map_err(|e| e.to_string())?;
            env.call_static_method(
                cls,
                "restoreLeAudioBuds",
                "(Ljava/lang/String;)Z",
                &[JValue::Object(&jspec)],
            )
            .and_then(|v| v.z())
            .map_err(|e| e.to_string())
        })
        .unwrap_or(false)
    }

    pub fn get_le_bridge_cache(mac: &str) -> Option<String> {
        let s = with_bridge(|env, cls| {
            let jmac = env.new_string(mac).map_err(|e| e.to_string())?;
            let val = env
                .call_static_method(
                    cls,
                    "getLeBridgeCache",
                    "(Ljava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(&jmac)],
                )
                .and_then(|v| v.l())
                .map_err(|e| e.to_string())?;
            let jstr: JString = val.into();
            let s: String = env.get_string(&jstr).map_err(|e| e.to_string())?.into();
            Ok(s)
        })
        .unwrap_or_default();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }

    pub fn set_le_bridge_cache(mac: &str, body: &str) {
        let _ = with_bridge(|env, cls| {
            let jmac = env.new_string(mac).map_err(|e| e.to_string())?;
            let jbody = env.new_string(body).map_err(|e| e.to_string())?;
            let _ = env.call_static_method(
                cls,
                "setLeBridgeCache",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&jmac), JValue::Object(&jbody)],
            );
            Ok(())
        });
    }

    pub fn get_notice_prefs() -> sony_ui::NoticePrefs {
        let mask = with_bridge(|env, cls| {
            env.call_static_method(cls, "getNoticeFlags", "()I", &[])
                .and_then(|v| v.i())
                .map_err(|e| e.to_string())
        })
        .unwrap_or(0);
        sony_ui::NoticePrefs::from_bitmask(mask as u32)
    }

    pub fn set_notice_prefs(prefs: sony_ui::NoticePrefs) {
        let mask = prefs.to_bitmask() as i32;
        let _ = with_bridge(|env, cls| {
            let _ = env.call_static_method(
                cls,
                "setNoticeFlags",
                "(I)V",
                &[JValue::Int(mask)],
            );
            Ok(())
        });
    }
}

fn apply_monitor_snapshot(raw: &str, state: &mut DeviceState) -> (bool, bool) {
    let mut parts = raw.split('|');
    let alive = parts.next() == Some("1");
    let codec = if alive && parts.clone().any(|p| p == "lc3=1") { "LC3 (LE Audio)" } else { "" };
    let mut changed = state.audio_codec != codec;
    if changed { state.audio_codec = codec.into(); }
    for part in parts {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        match k {
            "L" | "R" | "U" => {
                if let Ok(lvl) = v.parse::<u8>() {
                    if lvl <= 100 {
                        let next = Some(BatteryReading {
                            level: lvl,
                            charging: false,
                            threshold: None,
                        });
                        match k {
                            "L" if state.battery.left != next => {
                                state.battery.left = next;
                                changed = true;
                            }
                            "R" if state.battery.right != next => {
                                state.battery.right = next;
                                changed = true;
                            }
                            "U" if state.battery.single != next => {
                                state.battery.single = next;
                                changed = true;
                            }
                            _ => {}
                        }
                    }
                }
            }
            "model" if !v.is_empty() && state.model_name.is_empty() => {
                state.model_name = v.to_string();
                changed = true;
            }
            "fw" if !v.is_empty() && state.fw_version != v => {
                state.fw_version = v.to_string();
                changed = true;
            }
            _ => {}
        }
    }
    (alive, changed)
}

fn xm4_fast_le_ready(session: &MdrSession, fast_le_exit: bool) -> bool {
    fast_le_exit
        && session.state.protocol != ProtocolVersion::Unknown
        && session.state.le_audio == Some(true)
        && session.state.battery.has_live_pair()
        && session.state.xm4_le_macs.is_some()
}

fn xm4_le_confirmed_on_drop(session: &MdrSession, fast_le_exit: bool) -> bool {
    fast_le_exit
        && session.state.protocol != ProtocolVersion::Unknown
        && session.state.le_audio == Some(true)
        && session.state.battery.has_live_pair()
}

fn open_bridge_session(classic_mac: &str, label: &str) -> Result<MdrSession, String> {
    let mut saw_protocol = false;
    open_bridge_session_inner(classic_mac, label, &mut saw_protocol, false)
}

fn open_bridge_session_inner(
    classic_mac: &str,
    label: &str,
    saw_protocol: &mut bool,
    fast_le_exit: bool,
) -> Result<MdrSession, String> {
    use std::time::Instant;
    let mut session = MdrSession::new();
    session.set_persisted_locked_mac(jni_bridge::get_locked_mac(classic_mac));

    for pkt in session.start_handshake(label) {
        if let Err(e) = jni_bridge::write_bytes(&pkt) {
            jni_bridge::disconnect();
            return Err(e);
        }
    }

    let hs_start = Instant::now();
    let mut last_rx = Instant::now();
    let mut finished_on_drop = false;
    while hs_start.elapsed() < Duration::from_millis(3800) {
        match jni_bridge::read_bytes() {
            Ok(Some(bytes)) => {
                last_rx = Instant::now();
                let replies = session.on_bytes_received(&bytes);
                if session.state.protocol != ProtocolVersion::Unknown {
                    *saw_protocol = true;
                }
                if xm4_fast_le_ready(&session, fast_le_exit) {
                    log::info!(
                        "XM4 fast LE check ready in {}ms (skipping remaining Table 1/2 queries)",
                        hs_start.elapsed().as_millis()
                    );
                    break;
                }
                for pkt in replies {
                    if let Err(e) = jni_bridge::write_bytes(&pkt) {
                        if xm4_le_confirmed_on_drop(&session, fast_le_exit) {
                            log::info!(
                                "XM4 LE already confirmed before RFCOMM write close ({}ms)",
                                hs_start.elapsed().as_millis()
                            );
                            finished_on_drop = true;
                            break;
                        }
                        jni_bridge::disconnect();
                        return Err(e);
                    }
                }
                if finished_on_drop {
                    break;
                }
            }
            Ok(None) => {
                for pkt in session.poll_timeout() {
                    if let Err(e) = jni_bridge::write_bytes(&pkt) {
                        if xm4_le_confirmed_on_drop(&session, fast_le_exit) {
                            finished_on_drop = true;
                            break;
                        }
                        jni_bridge::disconnect();
                        return Err(e);
                    }
                }
                if finished_on_drop {
                    break;
                }
                if xm4_fast_le_ready(&session, fast_le_exit)
                    || (session.state.protocol != ProtocolVersion::Unknown
                        && session.is_idle()
                        && last_rx.elapsed() >= Duration::from_millis(160))
                {
                    break;
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                if xm4_le_confirmed_on_drop(&session, fast_le_exit) {
                    log::info!(
                        "XM4 LE already confirmed before RFCOMM read close ({}ms): {e}",
                        hs_start.elapsed().as_millis()
                    );
                    break;
                }
                jni_bridge::disconnect();
                return Err(e);
            }
        }
    }

    if session.state.protocol == ProtocolVersion::Unknown || session.link_unresponsive() {
        jni_bridge::disconnect();
        return Err(tr("이어버드가 제어 요청에 응답하지 않습니다.", "Earbuds did not respond to control request.").into());
    }
    if let Some((r_mac, l_mac)) = &session.state.xm4_le_macs {
        jni_bridge::remember_xm4_le_macs(r_mac, l_mac);
    }
    Ok(session)
}

fn should_abort_xm4_classic_retry(fast_fail: bool, quick_drops: u8) -> bool {
    fast_fail && quick_drops >= 2
}

fn xm4_classic_retry_delay_ms(fast_fail: bool, saw_protocol: bool) -> u64 {
    // Reconnect quickly when MDR already replied (competing app contention on ch.9).
    if saw_protocol {
        650
    } else if fast_fail {
        1100
    } else {
        1500
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Xm4RetryAction {
    ReconnectOnly,
    EnableLeMode,
}

fn xm4_retry_action(le_audio: Option<bool>) -> Xm4RetryAction {
    if le_audio == Some(false) {
        Xm4RetryAction::EnableLeMode
    } else {
        Xm4RetryAction::ReconnectOnly
    }
}

fn open_xm4_classic_session(mac: &str, require_le_flag: bool) -> Result<MdrSession, String> {
    open_xm4_classic_session_inner(mac, require_le_flag, false)
}

fn open_xm4_classic_session_inner(
    mac: &str,
    require_le_flag: bool,
    fast_fail: bool,
) -> Result<MdrSession, String> {
    let mut quick_drops: u8 = 0;
    for attempt in 0..4 {
        let label = jni_bridge::connect_with_exclude(mac, "")?;
        let started = Instant::now();
        let mut saw_protocol = false;
        match open_bridge_session_inner(mac, &label, &mut saw_protocol, require_le_flag && fast_fail) {
            Ok(s) if s.state.battery.has_live_pair() && (!require_le_flag || s.state.le_audio.is_some()) => {
                return Ok(s);
            }
            other => {
                let elapsed = started.elapsed();
                if other.is_err() && elapsed < Duration::from_millis(500) {
                    quick_drops = quick_drops.saturating_add(1);
                } else {
                    quick_drops = 0;
                }
                let partial_le = other.as_ref().ok().and_then(|s| s.state.le_audio);
                log::warn!(
                    "XM4 classic handshake {attempt} ({}ms, proto={saw_protocol}, le={partial_le:?}, quick_drops={quick_drops}): {:?}",
                    elapsed.as_millis(),
                    other.err()
                );
                jni_bridge::disconnect();
                if should_abort_xm4_classic_retry(fast_fail, quick_drops) {
                    return Err(tr("이어버드가 제어 채널을 즉시 종료했습니다.", "Earbuds immediately closed the control channel.").into());
                }
                if attempt < 3 {
                    let delay_ms = xm4_classic_retry_delay_ms(fast_fail, saw_protocol);
                    thread::sleep(Duration::from_millis(delay_ms));
                }
            }
        }
    }
    Err(tr("양쪽 이어버드를 확인하지 못했습니다. 다른 기기 연결을 끊거나 Sound Connect를 닫고 다시 시도하세요.", "Could not verify both earbuds. Disconnect other devices or close Sound Connect and retry.").into())
}

// A profile connection alone does not change the setting stored on the buds.
// Returns `Ok(true)` when first-time setup auto-paired both LE Audio buds.
fn switch_xm4_route(mac: &str, route: sony_ui::AudioRoute, setup: bool) -> Result<bool, String> {
    use sony_ui::AudioRoute;
    let le = route == AudioRoute::Lc3;
    let try_direct_le = le && !setup && jni_bridge::xm4_pair_registered();
    // First registration and manual LE pairing both need a Classic control link, not an existing LE bond.
    let needs_mode = jni_bridge::select_xm4_route_inner(mac, le && !setup, true, try_direct_le)?;
    if setup || route == AudioRoute::LePairing {
        // Verified on WF-1000XM4 2.3.1: 94 00 00 -> 4C 00 02 -> 98 00 2F 01 enables
        // LE Audio AND enters LE Audio pairing discovery (AD flag 0x06 + CSIP RSI)
        // on both L and R without holding both touch sensors.
        let s = open_xm4_classic_session(mac, false)?;
        let le_macs = s.state.xm4_le_macs.clone();
        if let Some((r_mac, l_mac)) = &le_macs {
            jni_bridge::remember_xm4_le_macs(r_mac, l_mac);
        }
        // Guard against Android reporting null names for already-bonded LE buds:
        // now that MDR T1 40 00 supplied the exact R/L MACs, re-check bond state
        // before sending 4C 00 02 (which enters "Bluetooth pairing" mode).
        if setup && route != AudioRoute::LePairing && jni_bridge::xm4_pair_registered() {
            log::info!("XM4 LE buds already bonded by MAC; skipping 4C 00 02 pairing mode");
            let s = ensure_xm4_le_prepped(mac, s, true)?;
            let mode_changed = set_xm4_mode(s, true)?;
            jni_bridge::disconnect();
            if mode_changed {
                thread::sleep(Duration::from_millis(3300));
            }
            jni_bridge::select_xm4_route(mac, true, true)?;
            jni_bridge::select_xm4_route(mac, true, false)?;
            return Ok(true);
        }
        let s = ensure_xm4_le_prepped(mac, s, false)?;
        let reason = if route == AudioRoute::LePairing { "explicit_le_pairing" } else { "setup" };
        let result = start_xm4_le_pairing(s, reason);
        jni_bridge::disconnect();
        // Do NOT reconnect Classic here — reconnecting immediately cancels LE pairing mode.
        result?;
        if route == AudioRoute::LePairing {
            return Ok(false);
        }
        if let Some((r_mac, l_mac)) = le_macs {
            let paired = jni_bridge::pair_xm4_le_buds(&r_mac, &l_mac);
            log::info!("XM4 auto-pair R={r_mac} L={l_mac} -> {paired}");
            return Ok(paired);
        }
        return Ok(false);
    }
    if needs_mode && route != AudioRoute::Classic {
        let fast_fail = le && jni_bridge::xm4_pair_registered();
        let mut s = match open_xm4_classic_session_inner(mac, true, fast_fail) {
            Ok(s) => s,
            Err(e) if le && jni_bridge::xm4_pair_registered() => {
                log::warn!("XM4 MDR unavailable, trying bonded LE group directly: {e}");
                jni_bridge::disconnect();
                jni_bridge::select_xm4_route(mac, true, false)?;
                return Ok(false);
            }
            Err(e) => return Err(e),
        };
        if le {
            s = ensure_xm4_le_prepped(mac, s, true)?;
        }
        let result = set_xm4_mode(s, le);
        jni_bridge::disconnect();
        if result? {
            // The buds may close RFCOMM before the delayed mode readback.
            // Do not replay the write. Verify LE via both links and the media
            // route, or reconnect Classic and read the actual firmware flag.
            // On 2.3.1 a forced Classic reconnect at 3.3s raced the other
            // host during reboot. Allow the buds to rejoin before paging.
            thread::sleep(Duration::from_millis(if le && !setup { 3300 } else { 9000 }));
            if setup {
                jni_bridge::select_xm4_route(mac, false, true)?;
                let label = jni_bridge::connect_with_exclude(mac, "")?;
                let verified = open_bridge_session(mac, &label);
                jni_bridge::disconnect();
                if verified?.state.le_audio != Some(true) {
                    return Err(tr("LE 오디오가 켜졌는지 확인하지 못했습니다.", "Could not confirm LE Audio was enabled.").into());
                }
            }
        }
    }
    // PERI_SET_STATUS only enters Classic discovery. It does not start LE set advertising.
    if setup { return Ok(false); }
    match jni_bridge::select_xm4_route_inner(mac, le, false, le && (needs_mode || try_direct_le)) {
        Err(e) if le && e == "XM4_LE_UNREACHABLE" => {
            // Pulling the buds via Classic already disconnects the other host.
            // Never send 4C 00 02 (LE pairing mode / Fast Pair discoverable) for
            // already-bonded handoff recovery.
            log::info!("XM4 LE group unreachable; checking Classic to release other host");
            if jni_bridge::select_xm4_route(mac, true, true)? {
                let registered = jni_bridge::xm4_pair_registered();
                match open_xm4_classic_session_inner(mac, true, registered) {
                    Ok(s) => {
                        let action = xm4_retry_action(s.state.le_audio);
                        let mode_changed = match action {
                            Xm4RetryAction::EnableLeMode => {
                                log::info!("XM4 LE flag was off during recovery; enabling via mode command");
                                let res = ensure_xm4_le_prepped(mac, s, true)
                                    .and_then(|s| set_xm4_mode(s, true));
                                jni_bridge::disconnect();
                                res?
                            }
                            Xm4RetryAction::ReconnectOnly => {
                                log::info!(
                                    "XM4 LE group unreachable; released other host via Classic (le_audio={:?}), retrying bonded LE without pairing mode",
                                    s.state.le_audio
                                );
                                jni_bridge::disconnect();
                                false
                            }
                        };
                        if mode_changed {
                            thread::sleep(Duration::from_millis(3300));
                        }
                    }
                    Err(e) if registered => {
                        log::warn!("XM4 Classic MDR unavailable during LE recovery, retrying bonded LE directly: {e}");
                        jni_bridge::disconnect();
                    }
                    Err(e) => return Err(e),
                }
            }
            jni_bridge::select_xm4_route(mac, true, false)?;
        }
        other => { other?; }
    }
    if route == AudioRoute::DisableLe {
        for attempt in 0..3 {
            if attempt > 0 { thread::sleep(Duration::from_secs(2)); }
            let label = jni_bridge::connect_with_exclude(mac, "")?;
            let verified = open_bridge_session(mac, &label);
            jni_bridge::disconnect();
            if let Ok(s) = verified {
                log::info!("XM4 Classic after restart: LE={:?}, stereo={}", s.state.le_audio, s.state.battery.has_live_pair());
                if s.state.le_audio == Some(false) && s.state.battery.has_live_pair() {
                    return Ok(false);
                }
            }
        }
        return Err(tr("양쪽의 일반 연결을 확인하지 못했습니다. 다른 기기의 XM4 연결을 잠시 끊어 주세요.", "Could not confirm Classic connection on both earbuds. Temporarily disconnect XM4 from other devices.").into());
    }
    Ok(false)
}

// Disable DSEE Extreme and Multipoint on XM4 before entering LE Audio (state=1).
// Returns Ok(true) if RFCOMM dropped during conditioning, Ok(false) if still open.
fn prepare_xm4_for_le_audio(session: &mut MdrSession) -> Result<bool, String> {
    let actions = sony_mdr_core::v2::xm4_le_prep_actions(&session.state);
    if actions.is_empty() {
        return Ok(false);
    }
    log::info!("XM4 Android LE Audio prep: {} action(s)", actions.len());
    for action in actions {
        let packets = session.apply_action(action);
        for packet in packets {
            if jni_bridge::write_bytes(&packet).is_err() {
                return Ok(true);
            }
        }
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            let replies = match jni_bridge::read_bytes() {
                Ok(Some(bytes)) => session.on_bytes_received(&bytes),
                Ok(None) => {
                    thread::sleep(Duration::from_millis(25));
                    session.poll_timeout()
                }
                Err(_) => return Ok(true),
            };
            for packet in replies {
                if jni_bridge::write_bytes(&packet).is_err() {
                    return Ok(true);
                }
            }
            if session.is_idle() && !session.has_pending_mp_prompt() {
                break;
            }
        }
    }
    Ok(false)
}

// Disable DSEE Extreme and Multipoint on XM4 before entering LE Audio (state=1).
// If disabling Multipoint causes XM4 to reboot Classic Bluetooth (~3.7s), wait and
// reopen a fresh RFCOMM session before proceeding to LE Audio mode/pairing.
fn ensure_xm4_le_prepped(
    mac: &str,
    mut session: MdrSession,
    require_le_flag: bool,
) -> Result<MdrSession, String> {
    if prepare_xm4_for_le_audio(&mut session)? {
        log::info!("XM4 rebooted Classic after LE Audio prep; reconnecting RFCOMM");
        jni_bridge::disconnect();
        thread::sleep(Duration::from_millis(3800));
        return open_xm4_classic_session(mac, require_le_flag);
    }
    Ok(session)
}

// true means a post-write disconnect requires verification after restart.
fn set_xm4_mode(mut session: MdrSession, le: bool) -> Result<bool, String> {
    log::info!("XM4 mode {:?} -> {le}", session.state.le_audio);
    if session.state.le_audio == Some(le) {
        return Ok(false);
    }
    if session.state.le_audio.is_none() || !session.state.le_audio_changeable {
        return Err(tr("LE 오디오 설정을 확인하지 못했습니다. 양쪽 이어버드를 착용해 주세요.", "Could not verify LE Audio setting. Please wear both earbuds.").into());
    }
    let packets = session.apply_action(DeviceAction::SetLeAudio(le));
    if session.state.le_audio_pending != Some(le) {
        return Err(tr("이어버드에서 LE 오디오 변경을 시작할 수 없습니다.", "Cannot start LE Audio mode change on earbuds.").into());
    }
    for packet in packets {
        jni_bridge::write_bytes(&packet)?;
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(12) {
        let packets = match jni_bridge::read_bytes() {
            Ok(Some(bytes)) => session.on_bytes_received(&bytes),
            Ok(None) => {
                thread::sleep(Duration::from_millis(25));
                session.poll_timeout()
            }
            Err(_) => return Ok(true),
        };
        for packet in packets {
            if jni_bridge::write_bytes(&packet).is_err() {
                return Ok(true);
            }
        }
        if session.state.le_audio_pending.is_none() {
            if !session.state.le_audio_failed && session.state.le_audio == Some(le) {
                return Ok(false);
            }
            break;
        }
    }
    Err(tr("이어버드의 LE 오디오 설정 변경을 확인하지 못했습니다.", "Could not confirm LE Audio setting change on earbuds.").into())
}

fn start_xm4_le_pairing(mut session: MdrSession, reason: &str) -> Result<(), String> {
    let started = Instant::now();
    log::info!("XM4 LE pairing begin reason={reason}");
    let packets = session.apply_action(DeviceAction::StartLeAudioPairing);
    if session.state.le_audio_pending != Some(true) {
        return Err(tr("이어버드에서 LE 오디오 페어링 모드를 시작할 수 없습니다.", "Cannot start LE Audio pairing mode on earbuds.").into());
    }
    for packet in packets {
        jni_bridge::write_bytes(&packet)?;
    }
    let start = Instant::now();
    let mut confirmed_at: Option<Instant> = None;
    while start.elapsed() < Duration::from_secs(12) {
        let packets = match jni_bridge::read_bytes() {
            Ok(Some(bytes)) => session.on_bytes_received(&bytes),
            Ok(None) => {
                thread::sleep(Duration::from_millis(25));
                session.poll_timeout()
            }
            // Expected Classic RFCOMM disconnect ~1s after 4D 00 00.
            Err(e) => {
                log::info!("XM4 LE pairing ended ({}ms, rfcomm_drop={e})", started.elapsed().as_millis());
                return Ok(());
            }
        };
        for packet in packets {
            if jni_bridge::write_bytes(&packet).is_err() {
                log::info!("XM4 LE pairing ended ({}ms, write_closed)", started.elapsed().as_millis());
                return Ok(());
            }
        }
        if session.state.le_audio_pending.is_none() && !session.state.le_audio_failed {
            // Keep the socket open until the earbud closes RFCOMM (observed ~1.0s after 4D 00 00);
            // calling disconnect() immediately can abort the transition before flag=06 + RSI starts.
            let done_at = *confirmed_at.get_or_insert_with(Instant::now);
            if done_at.elapsed() >= Duration::from_secs(3) {
                log::info!("XM4 LE pairing ended ({}ms, confirmed_wait_done)", started.elapsed().as_millis());
                return Ok(());
            }
        }
    }
    if confirmed_at.is_some() {
        return Ok(());
    }
    Err(tr("이어버드가 LE 오디오 페어링 모드로 전환되지 않았습니다.", "Earbuds did not enter LE Audio pairing mode.").into())
}

fn execute_android_le_bridge_burst(
    classic_mac: &str,
    device_name: &str,
    batch: &[DeviceAction],
    state: &mut DeviceState,
) -> Result<bool, String> {
    use std::time::Instant;

    let label = jni_bridge::connect_with_exclude(classic_mac, "")?;
    let mut session = open_bridge_session(classic_mac, &label)?;
    let mut exited_le_audio = false;
    for act in batch {
        if matches!(act, DeviceAction::RefreshBattery) {
            continue;
        }
        let exits = le_bridge::action_exits_le_audio(act);
        let pkts = session.apply_action(act.clone());
        for pkt in pkts {
            if let Err(e) = jni_bridge::write_bytes(&pkt) {
                jni_bridge::disconnect();
                return if exits { Ok(true) } else { Err(e) };
            }
        }
        let act_timeout = if exits {
            Duration::from_millis(3200)
        } else {
            Duration::from_millis(2200)
        };
        let act_start = Instant::now();
        let mut act_rx = Instant::now();
        while act_start.elapsed() < act_timeout {
            match jni_bridge::read_bytes() {
                Ok(Some(bytes)) => {
                    act_rx = Instant::now();
                    let replies = session.on_bytes_received(&bytes);
                    for pkt in replies {
                        if let Err(e) = jni_bridge::write_bytes(&pkt) {
                            if exits {
                                exited_le_audio = true;
                                break;
                            }
                            jni_bridge::disconnect();
                            return Err(e);
                        }
                    }
                    if exited_le_audio {
                        break;
                    }
                }
                Ok(None) => {
                    for pkt in session.poll_timeout() {
                        let _ = jni_bridge::write_bytes(&pkt);
                    }
                    if !exits && session.is_idle() && act_rx.elapsed() >= Duration::from_millis(160)
                    {
                        break;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(_) if exits => {
                    exited_le_audio = true;
                    break;
                }
                Err(e) => {
                    jni_bridge::disconnect();
                    return Err(e);
                }
            }
        }
        if exits {
            exited_le_audio = true;
            break;
        }
    }

    if session.state.protocol != ProtocolVersion::Unknown {
        let mut confirmed = session.state.clone();
        if confirmed.model_name.is_empty() {
            confirmed.model_name = device_name.to_string();
        }
        jni_bridge::set_le_bridge_cache(classic_mac, &le_bridge::encode_cached_state(&confirmed));
        *state = confirmed;
    }

    jni_bridge::disconnect();
    Ok(exited_le_audio)
}

fn run_android_le_audio_bridge_session(
    classic_mac: String,
    buds_spec: String,
    device_name: String,
    cmd_rx: Receiver<WorkerCmd>,
    mut evt_tx: sony_ui::DeviceSender,
) {
    use std::time::Instant;

    log::info!("Android entering LE Audio Bridge mode for {device_name}");
    let init_snap = jni_bridge::open_le_bridge_monitor(&buds_spec);
    let mut state = le_bridge::default_xm4_le_bridge_state(&device_name, "");
    if let Some(cached) = jni_bridge::get_le_bridge_cache(&classic_mac) {
        le_bridge::decode_cached_state(&cached, &mut state);
    }
    if !apply_monitor_snapshot(&init_snap, &mut state).0 {
        jni_bridge::close_le_bridge_monitor();
        evt_tx.disconnect(Some(tr("LE 오디오 연결을 확인하지 못했습니다.", "Could not confirm LE Audio connection.").into()));
        return;
    }
    state.connected = true;
    state.le_audio_bridge = true;
    state.le_audio_syncing = false;
            state.le_audio = Some(true);
    state.le_audio_supported = true;
    state.le_audio_changeable = true;
    state.le_audio_pending = None;
    state.le_audio_failed = false;

    let mut pending_batch: Vec<DeviceAction> = Vec::new();
    // The dedicated service is absent on stock XM4. Never probe a pairing
    // characteristic or start Classic to retry an extension operation.
    let mut nc_extension = le_bridge::xm4_open_nc(&mut state, &init_snap, || jni_bridge::xm4_nc(&[]));
    let mut nc_request = None;
    // Stock XM4 firmware drops LE Audio whenever Classic RFCOMM opens, so
    // stay in view-only LE Audio mode until the user explicitly switches back.
    let le_only = device_name.eq_ignore_ascii_case("WF-1000XM4");
    evt_tx.publish(&state);
    let session_started = Instant::now();
    let mut run_burst_now = false;
    let mut last_poll = Instant::now();
    let mut missed_liveness: u8 = 0;
    let mut was_bg = !jni_bridge::is_app_in_foreground();
    let mut urgent_check = false;

    loop {
        let mut changed = false;
        let bg = !jni_bridge::is_app_in_foreground();
        let dirty = jni_bridge::take_le_bridge_dirty();
        if (was_bg && !bg) || dirty {
            urgent_check = true;
        }
        was_bg = bg;
        let poll_interval = if bg {
            Duration::from_secs(60)
        } else {
            Duration::from_secs(2)
        };
        let wait = if urgent_check {
            Duration::ZERO
        } else {
            poll_interval.saturating_sub(last_poll.elapsed()).min(Duration::from_secs(1))
        };
        let first_cmd = if wait.is_zero() {
            match cmd_rx.try_recv() {
                Ok(c) => Some(c),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    jni_bridge::close_le_bridge_monitor();
                    evt_tx.disconnect(None);
                    return;
                }
            }
        } else {
            match cmd_rx.recv_timeout(wait) {
                Ok(c) => Some(c),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    jni_bridge::close_le_bridge_monitor();
                    evt_tx.disconnect(None);
                    return;
                }
            }
        };
        for cmd in first_cmd.into_iter().chain(cmd_rx.try_iter()) {
            match cmd {
                WorkerCmd::Disconnect => {
                    jni_bridge::close_le_bridge_monitor();
                    evt_tx.disconnect(None);
                    return;
                }
                WorkerCmd::Action(DeviceAction::RefreshBattery) => {
                    let snap = jni_bridge::refresh_le_bridge_battery();
                    changed |= apply_monitor_snapshot(&snap, &mut state).1;
                }
                WorkerCmd::Action(act @ DeviceAction::SetNcAsm { .. }) if nc_extension => {
                    nc_request = Some(act);
                }
                WorkerCmd::Action(act) => {
                    if le_bridge::action_is_immediate(&act) {
                        run_burst_now = true;
                    }
                    le_bridge::apply_optimistic(&mut state, &act);
                    if matches!(act, DeviceAction::SetNcAsm { .. }) && le_only {
                        state.nc_asm.apply_status = NcApplyStatus::Queued;
                    }
                    le_bridge::coalesce_action(&mut pending_batch, act);
                    changed = true;
                }
            }
        }

        if let Some(act) = nc_request.take() {
            let mut confirmed = false;
            if let Some(packet) = v2::encode_v2_action(&act, &state).first() {
                let request = &packet.payload;
                if request.len() == 8 && request.starts_with(&[0x68, 0x15])
                    && jni_bridge::xm4_nc(request) == [1]
                {
                    for delay in [60, 100, 180] {
                        thread::sleep(Duration::from_millis(delay));
                        let reply = jni_bridge::xm4_nc(&[]);
                        if !le_bridge::xm4_nc_readback(&mut state, &reply) {
                            break;
                        }
                        if le_bridge::xm4_nc_matches(request, &reply) {
                            confirmed = true;
                            break;
                        }
                    }
                }
            }
            state.status_message = if confirmed {
                tr("LE 오디오 · 이어버드 설정 확인됨", "LE Audio · Settings confirmed").into()
            } else {
                state.nc_asm.apply_status = NcApplyStatus::Unconfirmed;
                tr("이어버드 설정 변경을 확인하지 못했습니다.", "Could not confirm earbud setting change.").into()
            };
            changed = true;
        }

        if changed {
            evt_tx.publish(&state);
        }

        if run_burst_now {
            let batch = std::mem::take(&mut pending_batch);
            run_burst_now = false;
            let intends_exit = batch.iter().any(le_bridge::action_exits_le_audio);

            state.le_audio_syncing = true;
            state.status_message = tr("설정 적용 중", "Applying settings").into();
            evt_tx.publish(&state);

            jni_bridge::close_le_bridge_monitor();
            let burst_res =
                execute_android_le_bridge_burst(&classic_mac, &device_name, &batch, &mut state);

            if intends_exit && burst_res.is_ok() {
                evt_tx.disconnect(None);
                return;
            }

            let restored = jni_bridge::restore_le_audio_buds(&buds_spec);
            let snap = jni_bridge::open_le_bridge_monitor(&buds_spec);
            let (alive, _) = apply_monitor_snapshot(&snap, &mut state);

            state.connected = true;
            state.le_audio_bridge = true;
            state.status_message = tr("LE 오디오 제어 모드", "LE Audio control mode").into();
            state.le_audio_syncing = false;
            state.le_audio = Some(true);
            state.le_audio_supported = true;
            state.le_audio_changeable = true;
            state.le_audio_pending = None;
            state.le_audio_failed = false;
            nc_extension = le_bridge::xm4_open_nc(&mut state, &snap, || jni_bridge::xm4_nc(&[]));
            evt_tx.publish(&state);

            if let Err(e) = burst_res {
                state.status_message = if is_ko() { format!("설정 적용 실패 · {e}") } else { format!("Failed to apply · {e}") };
                pending_batch = batch;
                pending_batch.retain(|act| !le_bridge::action_is_immediate(act));
                if le_only && pending_batch.iter().any(|a| matches!(a, DeviceAction::SetNcAsm { .. })) {
                    state.nc_asm.apply_status = NcApplyStatus::Queued;
                }
                evt_tx.publish(&state);
                log::warn!("Android LE Audio Bridge burst failed (restored={restored}): {e}");
                if !restored && !alive {
                    jni_bridge::close_le_bridge_monitor();
                    evt_tx.disconnect(Some(if is_ko() { format!("LE 오디오 설정 적용 실패: {e}") } else { format!("Failed to apply LE Audio settings: {e}") }));
                    return;
                }
            }
            last_poll = Instant::now();
            missed_liveness = 0;
            continue;
        }

        if urgent_check || last_poll.elapsed() >= poll_interval {
            let immediate = urgent_check;
            urgent_check = false;
            last_poll = Instant::now();
            let snap = jni_bridge::poll_le_bridge_monitor();
            let (alive, changed) = apply_monitor_snapshot(&snap, &mut state);
            if changed {
                evt_tx.publish(&state);
            }
            if alive {
                missed_liveness = 0;
            } else {
                missed_liveness += 1;
                let threshold = if immediate { 1 } else { 2 };
                if missed_liveness >= threshold {
                    log::warn!(
                        "Android LE Bridge lost after {}ms (immediate={immediate})",
                        session_started.elapsed().as_millis()
                    );
                    jni_bridge::close_le_bridge_monitor();
                    evt_tx.disconnect(None);
                    return;
                }
            }
        }
    }
}

enum WorkerCmd {
    Action(DeviceAction),
    Disconnect,
}

struct Discovery {
    devices: Vec<BluetoothDeviceEntry>,
    audio: Option<Standby>,
    xm4_pair_ready: bool,
}

pub struct AndroidBackend {
    setting_up_xm4: bool,
    show_pairing: bool,
    xm4_pair_ready: bool,
    ctx: Option<egui::Context>,
    refresh_rx: Option<Receiver<Discovery>>,
    devices: Vec<BluetoothDeviceEntry>,
    state: Arc<DeviceState>,
    connecting: bool,
    last_error: Option<String>,
    cmd_tx: Option<Sender<WorkerCmd>>,
    evt_rx: Option<sony_ui::DeviceReceiver>,
    notice_prefs: sony_ui::NoticePrefs,
    toast_tx: Sender<String>,
    toast_rx: mpsc::Receiver<String>,
}

impl AndroidBackend {
    pub fn new(app: &android_activity::AndroidApp) -> Self {
        let mut last_error = None;
        if let Err(e) = jni_bridge::init(app) {
            log::error!("Android JNI init failed: {e}");
            last_error = Some(e);
        }
        let (notice_prefs, xm4_pair_ready) = if last_error.is_none() {
            { sony_mdr_core::i18n::set_system_korean(jni_bridge::is_system_korean()); sony_mdr_core::i18n::set_language_pref(jni_bridge::get_language_pref()); (jni_bridge::get_notice_prefs(), jni_bridge::xm4_pair_registered()) }
        } else {
            (sony_ui::NoticePrefs::default(), false)
        };
        let (toast_tx, toast_rx) = mpsc::channel();
        Self {
            setting_up_xm4: false,
            show_pairing: false,
            xm4_pair_ready,
            ctx: None,
            refresh_rx: None,
            devices: Vec::new(),
            state: Arc::default(),
            connecting: false,
            last_error,
            cmd_tx: None,
            evt_rx: None,
            notice_prefs,
            toast_tx,
            toast_rx,
        }
    }
}

impl SonyBackend for AndroidBackend {
    fn xm4_needs_pairing(&self) -> bool {
        !self.xm4_pair_ready
    }

    fn take_xm4_pairing_notice(&mut self) -> bool {
        std::mem::take(&mut self.show_pairing)
    }

    fn open_bluetooth_settings(&self) {
        jni_bridge::open_bluetooth_settings();
    }
    fn shizuku_state(&self) -> sony_ui::ShizukuState {
        jni_bridge::get_shizuku_state()
    }
    fn set_shizuku_enabled(&mut self, enabled: bool) {
        let res = jni_bridge::set_shizuku_enabled(enabled);
        let msg = res
            .strip_prefix("OK:")
            .or_else(|| res.strip_prefix("ERR:"))
            .unwrap_or(&res)
            .to_string();
        if !msg.is_empty() {
            let _ = self.toast_tx.send(msg);
        }
    }
    fn request_shizuku_permission(&mut self) {
        let res = jni_bridge::request_shizuku_permission();
        let msg = res
            .strip_prefix("OK:")
            .or_else(|| res.strip_prefix("ERR:"))
            .unwrap_or(&res)
            .to_string();
        if !msg.is_empty() {
            let _ = self.toast_tx.send(msg);
        }
    }
    fn set_xm4_75ms_codec(&mut self, enabled: bool) {
        let tx = self.toast_tx.clone();
        let ctx = self.ctx.clone();
        thread::spawn(move || {
            let res = jni_bridge::apply_xm4_codec_75ms(enabled);
            let msg = res
                .strip_prefix("OK:")
                .or_else(|| res.strip_prefix("ERR:"))
                .unwrap_or(&res)
                .to_string();
            if !msg.is_empty() {
                let _ = tx.send(msg);
                if let Some(c) = ctx {
                    c.request_repaint();
                }
            }
        });
    }
    fn take_ui_toast(&mut self) -> Option<String> {
        self.toast_rx.try_recv().ok()
    }
    fn stream_recovery_state(&self) -> Option<sony_ui::StreamRecoveryState> {
        Some(jni_bridge::get_stream_recovery_state())
    }
    fn set_stream_recovery_auto(&mut self, enabled: bool) {
        jni_bridge::set_stream_recovery_auto(enabled);
    }
    fn associate_stream_recovery(&mut self) {
        let tx = self.toast_tx.clone();
        let ctx = self.ctx.clone();
        thread::spawn(move || {
            let res = jni_bridge::associate_stream_recovery();
            let msg = res
                .strip_prefix("OK:")
                .or_else(|| res.strip_prefix("ERR:"))
                .unwrap_or(&res)
                .to_string();
            if !msg.is_empty() {
                let _ = tx.send(msg);
                if let Some(c) = ctx {
                    c.request_repaint();
                }
            }
        });
    }
    fn xm6_speaker_route(&self) -> bool { jni_bridge::xm6_speaker_route() }
    fn xm6_stream_status(&self) -> String { jni_bridge::xm6_stream_status() }
    fn reconnect_stream_bud(&mut self, mac: String) {
        let tx = self.toast_tx.clone();
        let ctx = self.ctx.clone();
        thread::spawn(move || {
            let res = jni_bridge::reconnect_stream_bud(&mac);
            let msg = res
                .strip_prefix("OK:")
                .or_else(|| res.strip_prefix("ERR:"))
                .unwrap_or(&res)
                .to_string();
            if !msg.is_empty() {
                let _ = tx.send(msg);
                if let Some(c) = ctx {
                    c.request_repaint();
                }
            }
        });
    }
    fn take_open_stream_recovery(&mut self) -> bool {
        jni_bridge::take_open_stream_recovery()
    }

    fn notice_prefs(&self) -> sony_ui::NoticePrefs {
        self.notice_prefs
    }

    fn update_notice_prefs(&mut self, prefs: sony_ui::NoticePrefs) {
        self.notice_prefs = prefs;
        jni_bridge::set_notice_prefs(prefs);
    }

    fn update_language_pref(&mut self, pref: LanguagePref) {
        sony_mdr_core::i18n::set_language_pref(pref);
        jni_bridge::set_language_pref(pref);
    }

    fn set_egui_ctx(&mut self, ctx: egui::Context) {
        self.ctx = Some(ctx);
    }

    fn is_backgrounded(&self) -> bool {
        !jni_bridge::is_app_in_foreground()
    }

    fn is_refreshing(&self) -> bool {
        self.refresh_rx.is_some()
    }

    fn refresh_devices(&mut self) {
        if self.refresh_rx.is_none() {
            let (tx, rx) = sony_ui::UiSender::channel(self.ctx.clone());
            self.refresh_rx = Some(rx);
            thread::spawn(move || {
                let _ = tx.send(Discovery {
                    devices: jni_bridge::list_paired_devices(),
                    audio: jni_bridge::standby_audio(),
                    xm4_pair_ready: jni_bridge::xm4_pair_registered(),
                });
            });
        }
    }

    fn devices(&self) -> &[BluetoothDeviceEntry] {
        &self.devices
    }

    fn connect(&mut self, device: &BluetoothDeviceEntry) {
        self.connect_route(device, sony_ui::AudioRoute::Auto);
    }

    fn connect_route(&mut self, device: &BluetoothDeviceEntry, route: sony_ui::AudioRoute) {
        self.refresh_rx = None;
        self.disconnect();
        let setup = route == sony_ui::AudioRoute::Lc3 && self.xm4_needs_pairing();
        self.setting_up_xm4 = setup;
        self.connecting = true;
        self.last_error = None;

        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
        let (evt_tx, evt_rx) = sony_ui::DeviceSender::channel(self.ctx.clone());
        self.cmd_tx = Some(cmd_tx);
        self.evt_rx = Some(evt_rx);

        let mac = device.mac.clone();
        let name = device.name.clone();

        thread::spawn(move || {
            // Kotlin owns a single transport. Let the previous worker close it first.
            static TRANSPORT: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _transport = TRANSPORT.lock().unwrap_or_else(|e| e.into_inner());
            let mut auto_paired = false;
            if route != sony_ui::AudioRoute::Auto {
                match switch_xm4_route(&mac, route, setup) {
                    Ok(paired) => auto_paired = paired,
                    Err(error) => {
                        log::warn!("XM4 route failed: {error}");
                        evt_tx.disconnect(Some(error));
                        return;
                    }
                }
            }
            if (setup && !auto_paired) || route == sony_ui::AudioRoute::LePairing {
                evt_tx.disconnect(None);
                return;
            }
            let target = if matches!(route, sony_ui::AudioRoute::Classic | sony_ui::AudioRoute::DisableLe) {
                None
            } else if setup && auto_paired {
                let mut found = None;
                for _ in 0..24 {
                    if let Some(t) = jni_bridge::find_le_audio_bridge_target(&mac) {
                        found = Some(t);
                        break;
                    }
                    thread::sleep(Duration::from_millis(400));
                }
                found
            } else {
                jni_bridge::find_le_audio_bridge_target(&mac)
            };
            if route == sony_ui::AudioRoute::Lc3 && target.is_none() {
                evt_tx.disconnect(Some(tr("LE 오디오 연결을 확인하지 못했습니다.", "Could not confirm LE Audio connection.").into()));
                return;
            }
            if let Some((classic_mac, buds_spec)) = target {
                run_android_le_audio_bridge_session(
                    classic_mac,
                    buds_spec,
                    name,
                    cmd_rx,
                    evt_tx,
                );
                return;
            }

            let mut evt_tx = evt_tx;
            let mut recovery_attempts: u8 = 0;
            let mut exclude_mac = String::new();
            let mut session = MdrSession::new();
            let mut deferred_nc = None;
            let mut deferred_cmd = None;
            let mut cached_snapshot = false;

            'reconnect: loop {
                let label = match jni_bridge::connect_with_exclude(&mac, &exclude_mac) {
                    Ok(l) => l,
                    Err(e) => {
                        evt_tx.disconnect(Some(e));
                        return;
                    }
                };

                let mut on_sibling = label.contains("BLE")
                    && !jni_bridge::connected_mac().eq_ignore_ascii_case(&mac);
                // Both buds belong to the same XM6. Retain the known features,
                // lock and route while resubscribing, then read fresh values.
                let init_pkts = if label.contains("BLE")
                    && session.is_xm6_ble()
                    && session.state.multipoint.capabilities_received
                {
                    session.rebind_xm6(on_sibling)
                } else {
                    session.set_persisted_locked_mac(jni_bridge::get_locked_mac(&mac));
                    let packets = session.start_handshake(&label);
                    session.set_secondary_ble(on_sibling);
                    if !on_sibling && label.contains("BLE") && jni_bridge::take_timed_out_lock(&mac) {
                        session.note_lock_timeout();
                    }
                    packets
                };
                if session.state.model_name.is_empty() {
                    session.state.model_name = name.clone();
                }
                evt_tx.publish(&session.state);

                let mut link_lost_reason: Option<(String, bool)> = None;
                let mut reported_charging = None;
                let mut saved_xm4_le_macs = false;
                let xm4_classic = !label.contains("BLE") && name.eq_ignore_ascii_case("WF-1000XM4");
                let xm6 = sony_ui::normalize_sony_name(&name).eq_ignore_ascii_case("WF-1000XM6");
                let mut codec_poll: Option<Instant> = None;
                let mut local_codec = String::new();

                for pkt in init_pkts {
                    if let Err(e) = jni_bridge::write_bytes(&pkt) {
                        link_lost_reason = Some((e, false));
                        break;
                    }
                }

                if link_lost_reason.is_none() {
                    let mut monitoring = false;
                    let mut was_bg = !jni_bridge::is_app_in_foreground();
                    if was_bg {
                        let _ = session.set_background(true);
                    }
                    loop {
                        let bg = !jni_bridge::is_app_in_foreground();
                        if bg != was_bg {
                            was_bg = bg;
                            let resume_pkts = session.set_background(bg);
                            for pkt in resume_pkts {
                                if let Err(e) = jni_bridge::write_bytes(&pkt) {
                                    link_lost_reason = Some((e, false));
                                    break;
                                }
                            }
                            if link_lost_reason.is_some() {
                                break;
                            }
                            if !bg {
                                codec_poll = None;
                            }
                        }
                        let watch_lock = session.monitors_xm6_lock();
                        if watch_lock != monitoring {
                            monitoring = watch_lock;
                            jni_bridge::set_xm6_monitor(monitoring);
                        }
                        if monitoring && session.is_idle() && !session.lock_timer_pending()
                            && jni_bridge::take_lock_refresh()
                        {
                            log::info!("XM6 playback event, checking source and lock");
                            for pkt in session.apply_action(DeviceAction::RefreshMultipoint) {
                                if let Err(e) = jni_bridge::write_bytes(&pkt) {
                                    link_lost_reason = Some((e, false));
                                    break;
                                }
                            }
                            if link_lost_reason.is_some() { break; }
                        }
                        let poll_interval = Duration::from_secs(5);
                        if !bg && (xm4_classic || xm6) && codec_poll.is_none_or(|t: Instant| t.elapsed() >= poll_interval) {
                            codec_poll = Some(Instant::now());
                            let previous = local_codec;
                            local_codec = jni_bridge::media_codec();
                            if (xm6 || !local_codec.is_empty() || !previous.is_empty())
                                && local_codec != session.state.audio_codec {
                                session.state.audio_codec.clone_from(&local_codec);
                                evt_tx.publish(&session.state);
                            }
                        }
                        // Queue only the latest sound request during the handshake.
                        // Other actions (especially Disconnect) must not wait behind it.
                        let ready = if session.state.nc_asm.supported {
                            deferred_nc.take()
                        } else {
                            None
                        };
                        for cmd in ready
                            .into_iter()
                            .chain(deferred_cmd.take())
                            .chain(cmd_rx.try_iter())
                        {
                            if matches!(cmd, WorkerCmd::Action(DeviceAction::SetNcAsm { .. }))
                                && !session.state.nc_asm.supported
                            {
                                deferred_nc = Some(cmd);
                                continue;
                            }
                            match cmd {
                                WorkerCmd::Disconnect => {
                                    jni_bridge::disconnect();
                                    evt_tx.disconnect(None);
                                    return;
                                }
                                WorkerCmd::Action(act) => {
                                    let should_persist_lock = matches!(
                                        act,
                                        DeviceAction::SetLockedPlaybackDevice(_)
                                            | DeviceAction::MultipointSwitchPlayback(_)
                                    );
                                    if matches!(
                                        act,
                                        DeviceAction::SetLockedPlaybackDevice(_)
                                            | DeviceAction::MultipointSwitchPlayback(_)
                                            | DeviceAction::MultipointForceSwitch { .. }
                                            | DeviceAction::MultipointDisconnect(_)
                                            | DeviceAction::MultipointConnect(_)
                                    ) {
                                        log::info!("Android MDR action: {:?}", act);
                                    }
                                    let pkts = session.apply_action(act);
                                    if should_persist_lock {
                                        jni_bridge::set_locked_mac(
                                            &mac,
                                            session
                                                .state
                                                .multipoint
                                                .locked_playback_mac
                                                .as_deref(),
                                        );
                                    }
                                    evt_tx.publish(&session.state);
                                    for pkt in pkts {
                                        if let Err(e) = jni_bridge::write_bytes(&pkt) {
                                            link_lost_reason = Some((e, false));
                                            break;
                                        }
                                    }
                                    if link_lost_reason.is_some() {
                                        break;
                                    }
                                }
                            }
                        }
                        if link_lost_reason.is_some() {
                            break;
                        }

                        // LE Audio recovery is independent of the MDR control endpoint.
                        if session.needs_primary_control() && label.contains("BLE") {
                            // Re-subscribe for sound or playback changes.
                            // Do not disconnect the LE Audio stream or change multipoint.
                            let reclaim_exclude = if on_sibling {
                                jni_bridge::connected_mac()
                            } else {
                                String::new()
                            };
                            log::info!("Reclaiming primary GATT (secondary={on_sibling}, exclude={reclaim_exclude})");
                            match jni_bridge::connect_with_exclude(&mac, &reclaim_exclude) {
                                Ok(_) => {
                                    on_sibling =
                                        !jni_bridge::connected_mac().eq_ignore_ascii_case(&mac);
                                    let packets = session.rebind_xm6(on_sibling);
                                    monitoring = false;
                                    reported_charging = None;
                                    evt_tx.publish(&session.state);
                                    for packet in packets {
                                        if let Err(e) = jni_bridge::write_bytes(&packet) {
                                            link_lost_reason = Some((e, false));
                                            break;
                                        }
                                    }
                                }
                                Err(e) => link_lost_reason = Some((e, false)),
                            }
                            if link_lost_reason.is_some() {
                                break;
                            }
                        }

                        let wait_ms = if !session.is_idle()
                            || session.lock_timer_pending()
                            || session.state.protocol == ProtocolVersion::Unknown
                            || session.state.le_audio_pending.is_some()
                            || session.state.multipoint.route_control == RouteControl::Checking
                        {
                            120
                        } else if bg {
                            5000
                        } else {
                            500
                        };
                        match jni_bridge::read_bytes_wait(wait_ms) {
                            Ok(Some(bytes)) => {
                                let prev_lock =
                                    session.state.multipoint.locked_playback_mac.clone();
                                let replies = session.on_bytes_received(&bytes);
                                // XM4 can retain the previous host's LC3 indicator after switching
                                // to RFCOMM. Actual LE sessions use the separate LE monitor.
                                if xm6 || !local_codec.is_empty() || (xm4_classic && session.state.audio_codec.starts_with("LC3")) {
                                    session.state.audio_codec.clone_from(&local_codec);
                                }
                                if session.is_xm6_ble() {
                                    let battery = &session.state.battery;
                                    let charging = [battery.left, battery.right]
                                        .into_iter()
                                        .flatten()
                                        .any(|b| b.is_valid() && b.charging);
                                    if reported_charging != Some(charging) {
                                        jni_bridge::report_bud_charging(charging);
                                        reported_charging = Some(charging);
                                    }
                                }
                                if let Some((r_mac, l_mac)) = &session.state.xm4_le_macs {
                                    if !saved_xm4_le_macs {
                                        jni_bridge::remember_xm4_le_macs(r_mac, l_mac);
                                        saved_xm4_le_macs = true;
                                    }
                                }
                                if session.state.multipoint.locked_playback_mac != prev_lock {
                                    jni_bridge::set_locked_mac(
                                        &mac,
                                        session.state.multipoint.locked_playback_mac.as_deref(),
                                    );
                                }
                                if session.state.protocol != ProtocolVersion::Unknown
                                    && session.is_idle()
                                {
                                    if !cached_snapshot
                                        && session.state.protocol == ProtocolVersion::V2
                                        && session.state.nc_asm.supported
                                    {
                                        jni_bridge::set_le_bridge_cache(
                                            &mac,
                                            &le_bridge::encode_cached_state(&session.state),
                                        );
                                        cached_snapshot = true;
                                    }
                                    recovery_attempts = 0;
                                    exclude_mac.clear();
                                }
                                evt_tx.publish(&session.state);
                                for pkt in replies {
                                    if let Err(e) = jni_bridge::write_bytes(&pkt) {
                                        link_lost_reason = Some((e, false));
                                        break;
                                    }
                                }
                                if link_lost_reason.is_some() {
                                    break;
                                }
                            }
                            Ok(None) => {
                                let prev_le = session.state.le_audio_pending;
                                let prev_control = session.state.multipoint.route_control;
                                let retries = session.poll_timeout();
                                if session.link_unresponsive() {
                                    log::warn!(
                                        "Android MDR link unresponsive on {}",
                                        jni_bridge::connected_mac()
                                    );
                                    link_lost_reason = Some((
                                        tr("블루투스 응답이 끊어졌습니다. 다시 연결해 주세요.", "Bluetooth connection timed out. Please reconnect.")
                                            .to_string(),
                                        true,
                                    ));
                                    break;
                                }
                                if !retries.is_empty()
                                    || session.state.le_audio_pending != prev_le
                                    || session.state.multipoint.route_control != prev_control
                                {
                                    evt_tx.publish(&session.state);
                                }
                                for pkt in retries {
                                    if let Err(e) = jni_bridge::write_bytes(&pkt) {
                                        link_lost_reason = Some((e, false));
                                        break;
                                    }
                                }
                                if link_lost_reason.is_some() {
                                    break;
                                }
                            }
                            Err(e) => {
                                link_lost_reason = Some((e, false));
                                break;
                            }
                        }
                    }
                }

                let (err_msg, prefer_other_bud) = link_lost_reason
                    .unwrap_or_else(|| (tr("블루투스 연결이 종료되었습니다.", "Bluetooth connection closed.").to_string(), false));
                let failed_mac = jni_bridge::connected_mac();
                jni_bridge::disconnect();

                let starting_xm4 = xm4_classic && session.state.le_audio.is_none()
                    && !cached_snapshot;
                let mp_restart = xm4_classic && session.expecting_mp_restart();
                if !starting_xm4 && !mp_restart && session.yield_on_control_loss() {
                    log::info!("MDR closed, waiting for manual takeover: {err_msg}");
                    evt_tx.disconnect(None);
                    return;
                }

                let quick_xm4_auto_reject = starting_xm4
                    && route == sony_ui::AudioRoute::Auto
                    && session.state.protocol == ProtocolVersion::Unknown
                    && recovery_attempts >= 1;
                if !quick_xm4_auto_reject && recovery_attempts < 2 {
                    recovery_attempts += 1;
                    exclude_mac = if (prefer_other_bud || session.is_xm6_ble())
                        && recovery_attempts == 1
                    {
                        failed_mac
                    } else {
                        String::new()
                    };
                    log::info!(
                        "Retrying initial Android MDR handshake (attempt {}/2, exclude='{}')",
                        recovery_attempts,
                        exclude_mac
                    );
                    session.state.status_message = tr("이어버드 재연결 중...", "Reconnecting earbuds...").to_string();
                    evt_tx.publish(&session.state);
                    // Keep the first action that wakes recovery, leaving the rest in order.
                    if deferred_cmd.is_none() {
                        let delay = if mp_restart { 6500 } else if starting_xm4 { 1900 } else { 450 };
                        match cmd_rx.recv_timeout(Duration::from_millis(delay)) {
                            Ok(WorkerCmd::Disconnect)
                            | Err(mpsc::RecvTimeoutError::Disconnected) => {
                                evt_tx.disconnect(None);
                                return;
                            }
                            Ok(cmd) => deferred_cmd = Some(cmd),
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                        }
                    }
                    if jni_bridge::headset_offline(&mac) {
                        log::info!("Headset offline, refreshing system device list");
                        evt_tx.disconnect(None);
                        return;
                    }
                    continue 'reconnect;
                }

                let final_err = if !label.contains("BLE")
                    && session.state.protocol == ProtocolVersion::Unknown
                {
                    tr("이어버드가 제어 연결을 닫았습니다. 다른 기기(PC 등) 연결을 끊거나 Sound Connect를 닫고 다시 시도해 주세요.", "Earbuds closed the control connection. Disconnect other devices (e.g. PC) or close Sound Connect and retry.")
                        .to_string()
                } else {
                    err_msg
                };
                evt_tx.disconnect(Some(final_err));
                return;
            }
        });
    }

    fn disconnect(&mut self) {
        self.setting_up_xm4 = false;
        self.show_pairing = false;
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(WorkerCmd::Disconnect);
            jni_bridge::wake_reader();
        }
        self.evt_rx = None;
        self.connecting = false;
        self.state = Arc::default();
    }

    fn send_action(&mut self, action: DeviceAction) {
        if let DeviceAction::SetLeAudio(le) = action {
            if self.state.model_name.eq_ignore_ascii_case("WF-1000XM4") && jni_bridge::supports_xm4_routing() {
                if let Some(device) = self.devices.iter().find(|d| d.name.eq_ignore_ascii_case("WF-1000XM4")).cloned() {
                    let route = if le { sony_ui::AudioRoute::Lc3 } else { sony_ui::AudioRoute::DisableLe };
                    self.connect_route(&device, route);
                    return;
                }
            }
        }
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(WorkerCmd::Action(action));
            jni_bridge::wake_reader();
        }
    }

    fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.refresh_rx {
            match rx.try_recv() {
                Ok(scan) => {
                    self.devices = scan.devices;
                    self.xm4_pair_ready = scan.xm4_pair_ready;
                    if self.cmd_tx.is_none() && !self.connecting {
                        if let Some(audio) = scan.audio {
                            self.state = Arc::new(audio.state);
                        } else {
                            self.state = Arc::default();
                        }
                    }
                    self.refresh_rx = None;
                    changed = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.refresh_rx = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let event = self.evt_rx.as_ref().and_then(sony_ui::DeviceReceiver::take);
        if let Some(sony_ui::DeviceEvent::Updated(snapshot)) = event {
            if snapshot.le_audio_bridge && snapshot.le_audio == Some(true) {
                self.xm4_pair_ready = true;
                self.setting_up_xm4 = false;
                self.show_pairing = false;
            }
            self.connecting = false;
            self.state = snapshot;
            changed = true;
        } else if let Some(sony_ui::DeviceEvent::Disconnected(err)) = event {
            self.show_pairing = std::mem::take(&mut self.setting_up_xm4)
                && err.is_none()
                && self.xm4_needs_pairing();
            changed = true;
            self.connecting = false;
            self.cmd_tx = None;
            self.evt_rx = None;
            self.state = Arc::default();
            if let Some(msg) = err {
                self.last_error = Some(msg);
                self.refresh_devices();
            }
        }

        changed
    }

    fn state(&self) -> &DeviceState {
        &self.state
    }

    fn is_connecting(&self) -> bool {
        self.connecting
    }

    fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    fn clear_error(&mut self) {
        self.last_error = None;
    }
}
