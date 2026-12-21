package com.sonylight.app

import android.app.AlertDialog
import android.companion.AssociationInfo
import android.companion.AssociationRequest
import android.companion.BluetoothDeviceFilter
import android.companion.CompanionDeviceManager
import android.content.Intent
import android.content.IntentSender
import android.provider.Settings
import android.util.Log
import android.widget.Toast
import android.widget.TextView
import androidx.annotation.RequiresApi

@RequiresApi(33)
internal class RecoverySettings(private val host: MainActivity) {
    private fun message(text: String) {
        host.runOnUiThread { Toast.makeText(host, text, Toast.LENGTH_LONG).show() }
    }

    fun show() {
        if (host.isFinishing || host.isDestroyed) return
        val recovery = EarbudLinkReceiver.streams() ?: return message("블루투스 권한을 확인하세요.")
        val pair = recovery.snapshot
        val choices = mutableListOf<Pair<String, () -> Unit>>()
        val description = when {
            !recovery.hasDiagnostics() -> "진단 권한이 없어 기본 연결 복구만 동작합니다."
            !recovery.supported() -> "자동·수동 재연결은 Android 17 이상에서 지원합니다."
            pair == null -> "양쪽 이어버드를 연결하고 오디오를 재생하면 상태를 확인할 수 있습니다."
            else -> {
                val ears = listOf("왼쪽" to pair.left, "오른쪽" to pair.right)
                val needed = ears.filterNot { recovery.associated(it.second) }
                if (needed.isNotEmpty()) {
                    choices.add("기기 연동 승인하기 (${2-needed.size}/2)" to { associate(needed) })
                }
                choices.add((if (recovery.enabled) "자동 복구 끄기" else "자동 복구 켜기") to {
                    recovery.enabled = !recovery.enabled
                    message(if (recovery.enabled) "자동 복구 켜짐" else "자동 복구 꺼짐")
                })
                for ((side, address) in ears - needed.toSet()) {
                    choices.add("$side 재연결" to {
                        AlertDialog.Builder(host).setTitle("$side 이어버드 재연결")
                            .setMessage("양쪽 재생이 잠시 끊길 수 있습니다. 통화·충전 중에는 실행하지 않습니다.")
                            .setNegativeButton("취소", null)
                            .setPositiveButton("재연결") { _, _ ->
                                recovery.manual(address) { ok ->
                                    message(if (ok) "재연결을 요청했습니다." else "연결 상태와 기기 연동 권한을 확인하세요.")
                                }
                            }.show()
                    })
                }
                if (needed.isEmpty()) "양쪽 연동 완료 · 자동 복구 " + if (recovery.enabled) "켜짐" else "꺼짐"
                else "자동 재연결을 위해 이어버드별로 안드로이드 연동을 승인해 주세요."
            }
        }
        choices.add("블루투스 설정 열기" to { host.startActivity(Intent(Settings.ACTION_BLUETOOTH_SETTINGS)) })
        val pad = (22 * host.resources.displayMetrics.density).toInt()
        val title = TextView(host).apply {
            setPadding(pad, pad, pad, pad / 2)
            textSize = 16f
            text = "연결 오류 복구\n\n${recovery.status}\n$description"
        }
        AlertDialog.Builder(host)
            .setCustomTitle(title)
            .setItems(choices.map { it.first }.toTypedArray()) { _, i ->
                choices[i].second()
            }.setNegativeButton("닫기", null).show()
    }

    fun associate(
        remaining: List<Pair<String, String>>,
        done: (String?) -> Unit = { error -> if (error == null) show() else message(error) },
        cancelled: () -> Boolean = { false }
    ) {
        if (host.isFinishing || host.isDestroyed || cancelled()) return done("연동이 중단되었습니다.")
        val (side, address) = remaining.firstOrNull() ?: return done(null)
        val cdm = host.getSystemService(CompanionDeviceManager::class.java)
            ?: return done("이 기기에서는 기기 연동을 지원하지 않습니다.")
        val request = AssociationRequest.Builder().setSingleDevice(true)
            .addDeviceFilter(BluetoothDeviceFilter.Builder().setAddress(address).build()).build()
        Log.i("SonyLightStream", "Requesting $side association")
        runCatching {
            cdm.associate(request, host.mainExecutor, object : CompanionDeviceManager.Callback() {
                override fun onAssociationPending(intentSender: IntentSender) {
                    if (host.isFinishing || host.isDestroyed || cancelled()) return done("연동이 중단되었습니다.")
                    runCatching { host.startIntentSenderForResult(intentSender, 4201, null, 0, 0, 0) }
                        .onFailure { done("안드로이드 승인 화면을 열 수 없습니다.") }
                }

                override fun onAssociationCreated(info: AssociationInfo) {
                    if (info.deviceMacAddress?.toString().equals(address, true)) {
                        Log.i("SonyLightStream", "$side association confirmed")
                        EarbudLinkReceiver.chargingChanged()
                        host.window.decorView.postDelayed({ associate(remaining.drop(1), done, cancelled) }, 700)
                    } else done("이어버드 주소가 일치하지 않아 연동을 중단했습니다.")
                }

                override fun onFailure(error: CharSequence?) {
                    Log.w("SonyLightStream", "$side association cancelled or unavailable")
                    done("$side 연동이 취소되었거나 기기를 찾지 못했습니다.")
                }
            })
        }.onFailure { done("$side 연동을 시작할 수 없습니다.") }
    }
}
