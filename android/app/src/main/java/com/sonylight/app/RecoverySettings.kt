package com.sonylight.app

import android.companion.AssociationInfo
import android.companion.AssociationRequest
import android.companion.BluetoothDeviceFilter
import android.companion.CompanionDeviceManager
import android.content.Context
import android.content.IntentSender
import android.util.Log
import androidx.annotation.RequiresApi

/**
 * Headless helper for stream recovery state/actions and Android's mandatory
 * CompanionDeviceManager consent flow. All menus and confirmations render in
 * Sony Light's own in-app UI (no native AlertDialogs or Toasts).
 */
@RequiresApi(33)
internal class RecoverySettings(private val host: MainActivity) {
    companion object {
        fun stateString(context: Context): String {
            val recovery = EarbudLinkReceiver.streams()
                ?: return "0|0|0|0|0|||0|블루투스 권한 필요"
            val supported = if (recovery.supported()) 1 else 0
            val diag = if (recovery.hasDiagnostics()) 1 else 0
            val pair = recovery.pairAddresses()
            val pairReady = if (pair != null) 1 else 0
            val leftAssoc = if (pair != null && recovery.associated(pair.first)) 1 else 0
            val rightAssoc = if (pair != null && recovery.associated(pair.second)) 1 else 0
            val leftMac = pair?.first.orEmpty()
            val rightMac = pair?.second.orEmpty()
            val auto = if (recovery.enabled) 1 else 0
            val status = recovery.status.replace("|", " ").replace("\n", " ").trim()
            return "$supported|$diag|$pairReady|$leftAssoc|$rightAssoc|$leftMac|$rightMac|$auto|$status"
        }

        fun setAutoEnabled(context: Context, enabled: Boolean): Boolean {
            val recovery = EarbudLinkReceiver.streams() ?: return false
            recovery.enabled = enabled
            return true
        }

        fun manualReconnect(context: Context, mac: String, done: (String) -> Unit) {
            val recovery = EarbudLinkReceiver.streams()
                ?: return done("ERR:블루투스 권한을 확인하세요.")
            recovery.manual(mac) { ok ->
                done(if (ok) "OK:재연결을 요청했습니다." else "ERR:연결 상태와 기기 연동을 확인하세요.")
            }
        }
    }

    fun associateMissing(done: (String) -> Unit) {
        val recovery = EarbudLinkReceiver.streams()
            ?: return done("ERR:블루투스 권한을 확인하세요.")
        val pair = recovery.pairAddresses()
            ?: return done("ERR:양쪽 이어버드를 연결하고 재생한 뒤 시도하세요.")
        val needed = listOf("왼쪽" to pair.first, "오른쪽" to pair.second)
            .filterNot { recovery.associated(it.second) }
        if (needed.isEmpty()) return done("OK:양쪽 기기 연동이 완료되어 있습니다.")
        associate(needed, { err ->
            done(if (err == null) "OK:기기 연동이 완료되었습니다." else "ERR:$err")
        })
    }

    fun associate(
        remaining: List<Pair<String, String>>,
        done: (String?) -> Unit = {},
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
